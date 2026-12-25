//! The Connect state machine. See the contract at the top of
//! [`crate::connect`].
//!
//! # Shape
//!
//! Every device has exactly one *upstream*: the room it submits ops to. That
//! is either its own embedded [`Room`] over an in-process loopback (tier 1,
//! alone; or tier 2 when this device is the elected LAN coordinator, with
//! peers connected inbound to its listener) or a remote room over a socket
//! (tier 2 as a LAN client, tier 3 the hosted coordinator). The client-side
//! logic is identical for both; only the delivery differs.
//!
//! When the remote goes away the engine falls back to its own room at once
//! (playback never stops because a socket dropped), remembers the last
//! remotely confirmed state ([`SyncBase`]) and every op confirmed only
//! locally since. On rejoin it replays those ops as a fast-forward when
//! nobody else moved the session, adopts the room's document when it was
//! merely behind, and files its own state as a saved queue when both sides
//! moved (a diverged device never merges and never overwrites).
//!
//! Ops are optimistic: applied locally at submission, confirmed by `OpAck`,
//! rolled back on `OpReject` or when someone else's op commits first.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::api::{
    ConnectionState, ConnectionTier, DeviceId, DeviceInfo, DeviceVolume, EpochMs, LibraryItemState,
    Ms, PositionStamp, QueueKey, SavedQueue, SavedQueueDeletions, SessionDocument, Setting,
    StashEntry, TrackRef, TransportLease, TransportState, UndoEntry,
};
use crate::connect::auth::{self, Psk, Role};
use crate::connect::channel::{self, Channel, End, Ephemeral};
use crate::connect::clock::{extrapolate, resume_position, ClockSample, OffsetEstimator};
use crate::connect::diagnostics::{self, ReplyPart};
use crate::connect::discovery::{scope_hash, PeerAdvert};
use crate::connect::election::{elect_id, Candidate};
use crate::connect::lease::{cadence_slack_ms, lease_window_ms, HeldLease, LEASE_DURATION_MS};
use crate::connect::replica::ReplicaExt;
use crate::connect::room::{Room, RoomAuth, RoomConfig, RoomInput, RoomOutput};
use crate::connect::transport::Backoff;
use crate::connect::wire::{
    hash_saved_queues, hash_scrobbles, hash_session_doc, hash_settings, hash_stash,
    merge_saved_sets, merge_settings, AnalysisEntry, Extra, LastStamp, Msg, PlayLogMark,
    PlayRecord, PlaylistEdit, RefuseReason, RejectReason, ReplicaState, SavedSet, TransportCommand,
    WireMessage, HELLO_CADENCE_KEY, HELLO_HASHES_KEY, PROTOCOL, PROTOCOL_MIN, UC_DOCUMENT,
    UC_SAVED_QUEUES, UC_SCROBBLES, UC_SETTINGS, UC_STASH, WELCOME_UNCHANGED_KEY,
};
use crate::connect::{
    apply_op, apply_op_with_effects, doc_is_trivial, op_context, same_session_state, PeerId,
    ReducerHandle, SessionOp, SyncPoint, LOOPBACK,
};
use crate::util::Clock;

/// Default pre-buffer fan-out cap.
pub const DEFAULT_PREBUFFER_FANOUT: usize = 4;
/// Targets discard a pre-buffer nobody picked after this long.
pub const DEFAULT_PREBUFFER_TIMEOUT_MS: f64 = 60_000.0;
/// Scrobbles reached while cut off from the room wait this long for the
/// dedupe log before being submitted on local judgement.
pub const DEFAULT_SCROBBLE_GRACE_MS: f64 = 600_000.0;
/// A *shared* play (one this device resumed or took over from another
/// device, or handed away and got back) reached while no authority is
/// reachable waits this long before being judged locally: another device
/// may hold the same play and judge it too, so only a room both can reach
/// (the coordinator, or a LAN room with a proven peer) may decide it.
pub const DEFAULT_SHARED_SCROBBLE_GRACE_MS: f64 = 3_600_000.0;
/// How many play identities seen on other devices are remembered.
const SHARED_PLAYS_CAP: usize = 256;
/// Cap on pending shared verdicts persisted through [`Engine::known_scrobbled`].
const PENDING_SHARED_CAP: usize = 64;
/// An attached upstream that says nothing for this long is dead (at the
/// normal cadence: a slower accepted cadence adds [`cadence_slack_ms`], as
/// the room only answers our pings).
pub const DEFAULT_UPSTREAM_IDLE_MS: f64 = 30_000.0;
/// A scrobble dedupe query without an answer is asked again after this long.
pub const SCROBBLE_QUERY_RETRY_MS: f64 = 10_000.0;
/// A LAN leader whose members have all been silent this long (two missed
/// heartbeat/ping periods) may be the one that is cut off: its own room
/// stops being authoritative for scrobble verdicts until they speak again.
/// Members that announced a slower cadence get [`cadence_slack_ms`] on top.
pub const MEMBER_QUIET_MS: f64 = 12_000.0;
/// After the engine starts (or LAN discovery is switched on) mDNS needs a
/// moment to report the peers already on the network: until then being
/// alone proves nothing, and our own room is not the scrobble authority (a
/// restarted device would otherwise judge its outbox in a room of one).
pub const LAN_SETTLE_MS: f64 = 5_000.0;
/// Clock ping (and lease heartbeat) cadence once synced, with other devices
/// in the room.
const PING_INTERVAL_MS: f64 = 5_000.0;
/// Cadence with the battery saver's `SlowSync` on and other devices around:
/// the radio idles between beats more often. The offset estimate only uses
/// samples from the last [`SAMPLE_MAX_AGE_MS`](crate::connect::clock::SAMPLE_MAX_AGE_MS)
/// (or the latest one), so it is at most one period old: at a worst-case
/// relative crystal drift of ~100 ppm that is ~1.5 ms at 15 s (~4.5 ms at
/// the solo 45 s, re-measured by a fresh burst the moment anyone joins),
/// well inside [`RESYNC_TOLERANCE_MS`](crate::media_session::RESYNC_TOLERANCE_MS).
pub const SLOW_SYNC_CADENCE_MS: f64 = 15_000.0;
/// Cadence while nobody else is in the room: a cellular radio drops to idle
/// about 10 s after the last packet, so 5 s keepalives would hold it awake
/// through a whole screen-off listen. 45 s stays inside what carrier NATs
/// keep an idle TCP mapping for. Back to normal the moment someone joins.
pub const SOLO_CADENCE_MS: f64 = 45_000.0;
/// Pings sent quickly after joining to converge the offset.
const PING_BURST: u32 = 3;
const PING_BURST_INTERVAL_MS: f64 = 300.0;
/// Connect / handshake give up after this long. The actor also abandons the
/// connect task itself after this long, so a socket stuck in the OS connect
/// timeout does not linger.
pub const CONNECT_TIMEOUT_MS: f64 = 15_000.0;
/// While on the LAN tier with a coordinator configured, retry it this often.
const COORDINATOR_RETRY_MS: f64 = 60_000.0;
/// A LAN peer that failed the mutual proof (or refused our challenge) is
/// left out of elections for this long. Its advert alone earns no trust,
/// so a flapping advert cannot reset the clock.
pub const LAN_BLOCK_MS: f64 = 600_000.0;
/// A LAN leader that keeps turning us away before the proof (`Bye`,
/// `Refuse{Full}`) is blocked after this many consecutive attempts, so an
/// unauthenticated advert cannot keep every device busy knocking. The
/// block starts short (an honest peer mid-election is turned away too)
/// and doubles each time, up to [`LAN_BLOCK_MS`].
const LAN_STRIKES: u32 = 3;
const LAN_STRIKE_BLOCK_MS: f64 = 30_000.0;
/// How many times a queue edit the room refused is submitted again.
const MAX_REPLAYS: u8 = 3;

/// Cap on locally confirmed ops kept for a fast-forward replay.
const UNSYNCED_CAP: usize = 500;
/// Advertise the session revision at most this often.
const ADVERT_MIN_INTERVAL_MS: f64 = 10_000.0;
/// Pulling playback here first asks the owner to hand off (exact position,
/// clean release). Without a takeover by then (a room or owner too old to
/// know the request, an owner that is gone or wedged) this device takes the
/// lease over itself, from the owner's last stamp.
pub const PULL_FALLBACK_MS: f64 = 3_000.0;
/// Headphone handoff: headphones connecting here pull playback from a
/// device that is playing, or that paused at most this long ago (its output
/// went away, most likely the same headphones leaving it).
pub const HEADPHONE_PULL_WINDOW_MS: f64 = 15_000.0;

/// Diagnostics answer parts waiting to be sent, at most (two whole answers).
const DIAGNOSTICS_QUEUE_PARTS: usize = 2 * diagnostics::MAX_PARTS as usize;

/// Persisted next to the document: the last state confirmed with a remote room.
pub type SyncBase = SyncPoint;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub device: DeviceInfo,
    /// The account the session belongs to: the room's scope
    /// ([`crate::connect::auth`]).
    pub scope: String,
    pub coordinator_url: Option<String>,
    /// `ConnectCoordinator` / `DisconnectCoordinator`.
    pub coordinator_enabled: bool,
    pub lan_enabled: bool,
    pub prebuffer_fanout: usize,
    pub prebuffer_timeout_ms: f64,
    pub scrobble_grace_ms: f64,
    /// Grace for shared plays (see [`DEFAULT_SHARED_SCROBBLE_GRACE_MS`]).
    pub shared_scrobble_grace_ms: f64,
    pub upstream_idle_ms: f64,
    pub backoff: Backoff,
    /// How this device proves itself to rooms (and checks them).
    pub auth: ConnectAuth,
    /// Use a `ws://` coordinator on a private (non-loopback) host: the
    /// `connect.allowInsecureCoordinator` setting.
    /// A `ws://` coordinator on a public host is never used.
    pub allow_insecure_coordinator: bool,
    /// Battery saver `SlowSync`: keep in touch every
    /// [`SLOW_SYNC_CADENCE_MS`] even with other devices around
    /// ([`Input::SetSlowSync`]).
    pub slow_sync: bool,
    /// The device has a network the core may use ([`Input::SetNetwork`]):
    /// false while offline or in offline mode, when the coordinator is not
    /// dialled at all (the LAN tier stays up).
    pub network_online: bool,
    /// The physical network supports local LAN / mDNS discovery (false on
    /// cellular or when the device radio is offline).
    pub lan_network_available: bool,
}

impl EngineConfig {
    pub fn new(device: DeviceInfo, scope: impl Into<String>) -> Self {
        EngineConfig {
            device,
            scope: scope.into(),
            coordinator_url: None,
            coordinator_enabled: true,
            lan_enabled: true,
            prebuffer_fanout: DEFAULT_PREBUFFER_FANOUT,
            prebuffer_timeout_ms: DEFAULT_PREBUFFER_TIMEOUT_MS,
            scrobble_grace_ms: DEFAULT_SCROBBLE_GRACE_MS,
            shared_scrobble_grace_ms: DEFAULT_SHARED_SCROBBLE_GRACE_MS,
            upstream_idle_ms: DEFAULT_UPSTREAM_IDLE_MS,
            backoff: Backoff::default(),
            auth: ConnectAuth::default(),
            allow_insecure_coordinator: false,
            slow_sync: false,
            network_online: true,
            lan_network_available: true,
        }
    }

    fn room_auth(&self) -> RoomAuth {
        match &self.auth.lan_psk {
            Some(psk) => RoomAuth::Psk {
                device_id: self.device.id.clone(),
                psk: psk.clone(),
            },
            None => RoomAuth::Closed,
        }
    }
}

/// How a device authenticates in its account's rooms ([`crate::connect::auth`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConnectAuth {
    /// The LAN room's key: [`auth::derive_lan_key`] of the Navidrome
    /// password, or [`auth::join_psk`] of the join key for YouTube Music.
    /// `None`: this device neither serves nor follows LAN peers (it
    /// advertises nothing and refuses inbound sockets).
    pub lan_psk: Option<Psk>,
    /// The hosted coordinator's room key, from its join key
    /// ([`auth::join_psk`]). The coordinator proves it knows it too.
    pub coordinator_psk: Option<Psk>,
    /// A Navidrome login for the coordinator's `ping` check, used when
    /// there is no join key.
    pub login: Option<CoordinatorLogin>,
}

impl ConnectAuth {
    /// Whether the hosted coordinator at `url` could admit this device: with
    /// the join key anywhere, with only a login where the credential may go
    /// ([`auth::credential_url_ok`]: `wss://`, or loopback).
    pub fn coordinator_ready(&self, url: &str) -> bool {
        self.coordinator_psk.is_some() || (self.login.is_some() && auth::credential_url_ok(url))
    }
}

/// The account's Navidrome login, for [`auth::mint_credential`]. Never printed.
#[derive(Clone, PartialEq)]
pub struct CoordinatorLogin {
    pub username: String,
    pub password: crate::api::Secret,
}

impl std::fmt::Debug for CoordinatorLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoordinatorLogin")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// A `(track, startedAt)` pair this device knows was scrobbled, and by whom.
/// Persist [`Engine::known_scrobbled`] and hand it back through
/// [`Engine::restore_known_scrobbled`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownScrobble {
    pub track_id: TrackRef,
    pub started_at: EpochMs,
    pub device_id: DeviceId,
    /// Set on an entry that is *not* a scrobble: a shared play of this
    /// device whose verdict is still deferred (waiting since this local
    /// time). It rides the same persisted list so a restart keeps waiting
    /// for an authority instead of judging the play on its own at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting_since: Option<EpochMs>,
}

/// What the actor feeds the engine.
///
/// Variants carry whole frames and documents on purpose (handled once, then
/// dropped); boxing would only move the allocation.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    // -- configuration ----------------------------------------------------
    SetCoordinatorUrl(Option<String>),
    ConnectCoordinator,
    DisconnectCoordinator,
    SetLanDiscovery(bool),
    /// The keys or the login changed (a join key set or forgotten, the
    /// password entered again): rooms that proved the old ones are left.
    /// A login the coordinator rejected ([`Output::LoginRejected`]) stays
    /// unused until it changes, or [`Input::RetryLogin`].
    SetAuth(ConnectAuth),
    /// The account's server just accepted its password (signed in again):
    /// a login the coordinator rejected is tried again.
    RetryLogin,
    /// The `connect.allowInsecureCoordinator` setting changed.
    SetAllowInsecureCoordinator(bool),
    /// Battery saver `SlowSync`: ping and heartbeat every
    /// [`SLOW_SYNC_CADENCE_MS`] even with other devices around.
    SetSlowSync(bool),
    /// Mobile app backgrounded: slow keepalive cadence and pause idle mDNS
    /// discovery to avoid keeping the radio awake while no screen is visible.
    SetBackground(bool),
    /// Whether the device's physical network supports LAN / mDNS discovery
    /// (false on cellular or when completely offline).
    SetLanAvailable(bool),
    /// The device's network changed. Offline (or in offline mode) the
    /// coordinator is dropped and not redialled; on any network, an upstream
    /// waiting out its reconnect backoff tries again at once.
    SetNetwork {
        online: bool,
    },

    // -- I/O reports -------------------------------------------------------
    /// The upstream socket requested by `Output::Connect` is open.
    /// `attempt_id` echoes the request's; a report for any attempt but the
    /// one in flight is stale.
    Connected {
        attempt_id: u64,
        peer: PeerId,
        url: String,
    },
    ConnectFailed {
        attempt_id: u64,
        error: String,
    },
    /// Any socket closed (upstream or inbound).
    Disconnected {
        peer: PeerId,
    },
    ListenerStarted {
        port: u16,
    },
    ListenerStopped,
    /// An inbound socket to our listener.
    PeerConnected {
        peer: PeerId,
    },
    WireIn {
        peer: PeerId,
        msg: WireMessage,
    },
    PeerDiscovered(PeerAdvert),
    PeerLost {
        device_id: DeviceId,
    },

    // -- session -----------------------------------------------------------
    LocalOp {
        op: SessionOp,
    },
    /// Transport changed on this device (play/pause/seek/track). Never on a timer.
    /// `taken_at` is local time; `started_at` is a session-clock identity token
    /// (from [`Engine::now_session_ms`] or a `TakeTransport`).
    LocalStamp {
        key: Option<QueueKey>,
        track_id: Option<TrackRef>,
        position: PositionStamp,
        played_ms: Ms,
        started_at: EpochMs,
        scrobbled: bool,
        /// This device's volume, for the other devices' volume controls.
        volume: Option<DeviceVolume>,
        /// The remote renderer (a Cast device) this device plays through.
        renderer: Option<String>,
    },
    /// The user wants to play here (nobody owns, or a deliberate takeover).
    ClaimTransport {
        takeover: bool,
    },
    /// This device stopped on purpose.
    ReleaseTransport,
    /// Play/pause/seek from this device's UI when it may not own transport.
    TransportRequest(TransportCommand),
    /// Prime a track's first seconds on whichever device owns playback
    /// (this one when nobody else holds a live lease).
    PrimeRequest {
        track_id: TrackRef,
    },

    // -- handoff -----------------------------------------------------------
    OpenPicker,
    ClosePicker,
    HandoffTo {
        device_id: DeviceId,
    },
    /// Headphones connected to this device (headphone handoff; the
    /// actor checks the setting). Pulls playback here when another device
    /// plays, or paused within [`HEADPHONE_PULL_WINDOW_MS`].
    HeadphonesConnected {
        name: Option<String>,
    },
    PreBufferReady {
        key: QueueKey,
    },
    PreBufferFailed {
        key: QueueKey,
    },
    ResumeHere,
    DismissResume,

    // -- scrobbling, LWW sets, undo ---------------------------------------
    ScrobbleReached {
        track_id: TrackRef,
        started_at: EpochMs,
    },
    /// The local saved queues and what was deleted from them, whole.
    SavedQueuesChanged {
        queues: Vec<SavedQueue>,
        deletions: SavedQueueDeletions,
    },
    SettingChanged(Setting),
    /// Batch of synced settings (e.g. when `SYNC_ENABLED` turns on).
    SettingsChanged(Vec<Setting>),
    /// The local stash, whole (tombstones included).
    StashChanged(Vec<StashEntry>),
    UndoEntryCreated {
        entry: UndoEntry,
        before_revision: u32,
        before: Option<SessionDocument>,
    },
    /// This device changed ratings, loves or playlists: tell the other
    /// devices in the room (fire and forget; nothing is sent while alone).
    LibraryEdited {
        items: Vec<LibraryItemState>,
        playlists: Vec<PlaylistEdit>,
    },
    /// Offer plays to the shared room (see [`Output::PlaysSyncReady`]).
    /// Dropped while there is no shared room; the actor keeps them until a
    /// `PlaysPushed` for `batch` says the room has them.
    PushPlays {
        batch: u32,
        plays: Vec<PlayRecord>,
    },
    /// Ask the shared room for the plays after these marks. Dropped while
    /// there is no shared room.
    RequestPlays {
        marks: Vec<PlayLogMark>,
    },

    // -- developer diagnostics ---------------------------------------------
    /// Ask the room and every other device in it for diagnostics. Answers
    /// arrive as [`Output::DiagnosticsReply`].
    RequestDiagnostics {
        request_id: String,
    },
    /// Answer an [`Output::DiagnosticsRequested`]: `text` (capped, sent in
    /// parts, one per tick) or `declined`.
    AnswerDiagnostics {
        request_id: String,
        to: DeviceId,
        text: String,
        declined: Option<String>,
    },

    // -- AutoMix analysis ----------------------------------------------------
    /// Ask the coordinator for these tracks' records (dropped unless
    /// [`Output::AnalysisStore`] last said `true`). Answered with
    /// [`Output::AnalysisRecords`].
    FetchAnalysis {
        wants: Vec<crate::connect::wire::AnalysisWant>,
    },
    /// Share records this device produced with the coordinator (dropped
    /// unless [`Output::AnalysisStore`] last said `true`).
    UploadAnalysis {
        records: Vec<AnalysisEntry>,
    },

    Tick,
}

/// Why the document changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocChange {
    /// A local op applied optimistically.
    Local,
    /// A remote op committed.
    Remote,
    /// Local ops were rolled back.
    Rollback,
    /// Adopted the room's document (join, resync).
    Sync,
}

/// A dormant resume offer, before the actor resolves the track summary.
#[derive(Debug, Clone, PartialEq)]
pub struct ResumeOfferDraft {
    pub device_id: DeviceId,
    pub device_name: String,
    pub key: QueueKey,
    pub track_id: TrackRef,
    pub position_ms: Ms,
    pub played_ms: Ms,
    pub started_at: EpochMs,
    pub scrobbled: bool,
    pub last_seen: EpochMs,
}

/// What the actor must do.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    WireOut {
        peer: PeerId,
        msg: WireMessage,
    },
    /// Open one upstream socket, trying candidates in order; report with
    /// `Connected` or `ConnectFailed` carrying the same `attempt_id`.
    Connect {
        attempt_id: u64,
        candidates: Vec<String>,
    },
    Disconnect {
        peer: PeerId,
    },
    StartListener,
    StopListener,
    /// Publish (or withdraw) our mDNS record.
    Advertise(Option<PeerAdvert>),

    DocumentChanged {
        document: SessionDocument,
        cause: DocChange,
        /// Audio position for a `PlayTracks` that started this change. The
        /// document does not store it, so a remote owner would otherwise load
        /// at 0. Zero for every other change.
        start_position_ms: Ms,
    },
    /// A remote stamp: extrapolate from it.
    TransportChanged {
        transport: TransportState,
    },
    LeaseChanged {
        lease: TransportLease,
        owns: bool,
        detached: bool,
    },
    ConnectionChanged(ConnectionState),
    /// The coordinator's server said the login is wrong
    /// ([`RefuseReason::LoginRejected`]): it isn't sent again until
    /// [`Input::SetAuth`] brings another one, or [`Input::RetryLogin`].
    LoginRejected {
        message: String,
    },
    DevicesChanged(Vec<DeviceInfo>),
    PickerChanged {
        open: bool,
        targets: Vec<DeviceInfo>,
    },
    ResumeOffer(Option<ResumeOfferDraft>),
    /// Snapshot this document as a saved queue; never merge it.
    FilePreviousStateAsSavedQueue {
        document: SessionDocument,
        reason: String,
    },

    PreBuffer {
        key: QueueKey,
        track_id: TrackRef,
        position_ms: Ms,
    },
    DiscardPreBuffer,
    /// This device now owns transport and should play from here.
    TakeTransport {
        key: QueueKey,
        track_id: TrackRef,
        position_ms: Ms,
        played_ms: Ms,
        started_at: EpochMs,
        scrobbled: bool,
        play: bool,
    },
    /// This device lost or gave up transport: pause, keep the document.
    ReleaseTransport,
    /// Headphones connecting here pulled playback from `from`, which was
    /// playing (or had paused, most likely as the headphones left it).
    HeadphonePull {
        from: DeviceId,
        from_name: String,
        was_playing: bool,
    },
    /// Remote control for the transport owner (this device).
    TransportCommand(TransportCommand),
    /// Prime this track's first seconds into the stream cache here.
    Prime {
        track_id: TrackRef,
    },
    /// Verdict on a `ScrobbleReached`.
    Scrobble {
        track_id: TrackRef,
        started_at: EpochMs,
        allowed: bool,
    },
    /// The saved queues (and deletions) after merging a remote copy, whole.
    SavedQueuesMerged {
        queues: Vec<SavedQueue>,
        deletions: SavedQueueDeletions,
    },
    SettingsMerged(Vec<Setting>),
    /// The stash after merging a remote copy (whole).
    StashMerged(Vec<StashEntry>),
    UndoEntryReceived {
        entry: UndoEntry,
        before_revision: u32,
        before: Option<SessionDocument>,
    },
    /// Another device changed ratings, loves or playlists: apply to the
    /// mirror (never to the outbox: the sender owns the server write).
    LibraryEditReceived {
        from: DeviceId,
        items: Vec<LibraryItemState>,
        playlists: Vec<PlaylistEdit>,
    },
    /// A room other devices share is reachable now (the coordinator or a
    /// LAN leader we follow, or our own room the moment it gains a member):
    /// request what its play log has past our mark, and push the plays it
    /// has not acknowledged yet.
    PlaysSyncReady,
    /// The room keeps everything in `PlaysPush { batch }`, in log `log_id`.
    /// The room keeps everything in `PlaysPush { batch }`, in log `log_id`.
    PlaysPushed {
        batch: u32,
        log_id: String,
        prev_seq: u32,
        last_seq: u32,
    },
    /// Plays from the shared log: record each one not yet known. When
    /// `after` is at or below the mark kept for `log_id`, the mark moves to
    /// the last play's `seq`.
    PlaysReceived {
        log_id: String,
        after: u32,
        plays: Vec<PlayRecord>,
    },
    /// Another device asks for this device's diagnostics: answer with
    /// [`Input::AnswerDiagnostics`] (or decline).
    DiagnosticsRequested {
        request_id: String,
        from: DeviceId,
    },
    /// One part of an answer to our [`Input::RequestDiagnostics`].
    DiagnosticsReply(ReplyPart),
    /// Our embedded room's replica changed (persist if you like). Without
    /// its play log, which every device already holds in its own history.
    ReplicaChanged(ReplicaState),
    /// Whether the room we are attached to is a coordinator with an
    /// analysis store (sent on every change).
    AnalysisStore(bool),
    /// The coordinator's answer to [`Input::FetchAnalysis`], or one batch
    /// of it (empty: nothing found).
    AnalysisRecords(Vec<AnalysisEntry>),
    Log {
        level: &'static str,
        message: String,
    },
}

#[derive(Debug, Clone)]
struct PendingOp {
    op_id: String,
    op: SessionOp,
    /// Session time and playback position the op was made with; replicas
    /// apply it with the same values.
    at: EpochMs,
    position_ms: Ms,
}

/// Our ops the room fenced while we hold the lease, kept until its
/// `LeaseFenced` (which always follows) says whether the lease is still ours
/// to reclaim: a lease that only lapsed on a stalled link (nobody took over)
/// is claimed back and the ops replayed under the new epoch, instead of
/// rolling the queue back to the room's copy and stopping.
#[derive(Debug, Clone)]
struct FencedOps {
    /// In order: the fenced op, those chained after it, and local ops made
    /// since (held back rather than sent on a base the room never saw).
    ops: Vec<PendingOp>,
    /// How many of `ops` (from the front) went to the room; the rest were
    /// made since and never sent.
    sent: usize,
    /// The room that fenced them is our own: only its grant replays them.
    from_loopback: bool,
    /// Offline changes were in flight: a final rollback files the local
    /// state as a saved queue.
    had_unsynced: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum RemoteState {
    Connecting {
        since: EpochMs,
        attempt: u32,
        /// The `Output::Connect` this state waits on.
        id: u64,
    },
    Handshaking {
        peer: PeerId,
        since: EpochMs,
        attempt: u32,
    },
    Attached {
        peer: PeerId,
    },
    Backoff {
        until: EpochMs,
        attempt: u32,
    },
}

/// Where the mutual proof with an upstream room stands.
#[derive(Debug, Clone, PartialEq)]
struct LanHandshake {
    /// The nonce we challenged the leader with.
    our_nonce: String,
    /// The leader answered it correctly.
    leader_proven: bool,
    /// The nonce the leader challenged us with.
    their_nonce: Option<String>,
    /// Our proof and Hello went out.
    hello_sent: bool,
    /// On the LAN: our ephemeral key for the sealed channel, and the
    /// leader's once its proof named it.
    eph: Option<Ephemeral>,
    leader_eph: Option<String>,
}

#[derive(Debug, Clone)]
struct Remote {
    tier: ConnectionTier,
    candidates: Vec<String>,
    leader: Option<DeviceId>,
    state: RemoteState,
    /// Until our Hello went out.
    handshake: Option<LanHandshake>,
}

#[derive(Debug, Clone)]
struct CurrentStamp {
    key: Option<QueueKey>,
    track_id: Option<TrackRef>,
    /// Session clock.
    position: PositionStamp,
    played_ms: Ms,
    started_at: EpochMs,
    scrobbled: bool,
    volume: Option<DeviceVolume>,
    renderer: Option<String>,
    /// The session-clock offset `position.taken_at` was taken with.
    offset: f64,
}

#[derive(Debug, Clone)]
struct Picker {
    key: QueueKey,
    track_id: TrackRef,
    targets: Vec<(DeviceId, bool)>,
}

#[derive(Debug, Clone)]
struct PreBuffer {
    from: DeviceId,
    key: QueueKey,
    since: EpochMs,
}

#[derive(Debug, Clone)]
struct TakeInfo {
    key: QueueKey,
    track_id: TrackRef,
    position_ms: Ms,
    played_ms: Ms,
    started_at: EpochMs,
    scrobbled: bool,
}

#[derive(Debug, Clone)]
struct DeferredScrobble {
    track_id: TrackRef,
    started_at: EpochMs,
    since: EpochMs,
    /// A shared play: waits for a room another holder can reach too, and
    /// for the longer grace.
    shared: bool,
}

/// An outstanding dedupe query.
#[derive(Debug, Clone)]
struct ScrobbleQuery {
    track_id: TrackRef,
    started_at: EpochMs,
    /// When it was last sent (retries after [`SCROBBLE_QUERY_RETRY_MS`]).
    sent_at: EpochMs,
    /// When this device started waiting for a verdict on the pair: the
    /// grace for a claim our own room keeps unconfirmed counts from here.
    since: EpochMs,
    shared: bool,
}

/// The Connect engine. One per core.
pub struct Engine {
    cfg: EngineConfig,
    clock: Arc<dyn Clock>,
    reducer: ReducerHandle,
    room: Room,
    listener_port: Option<u16>,
    listener_wanted: bool,
    started: bool,
    /// When the last inbound member left while we were serving: a leader
    /// that lost everyone is as cut off as a client that lost its room, so
    /// its own room stops being authoritative for scrobble verdicts.
    lost_members_at: Option<EpochMs>,
    /// Flush deferred scrobble queries at this time (a beat after members
    /// return, so their announcements land in our log first).
    flush_deferred_at: Option<EpochMs>,
    inbound: Vec<PeerId>,

    doc: SessionDocument,
    confirmed: SessionDocument,
    /// Snapshot of `self.doc` and the section hashes at the moment an in-flight
    /// remote `Hello` was sent, so local ops or settings/stash/saved-queue edits
    /// committed during the handshake never get masked by `UC_*` flags in `on_welcome`.
    hello_doc: Option<SessionDocument>,
    hello_hashes: Option<[u64; 5]>,
    /// Recent pre-op confirmed documents by `(session_id, revision)` (populated
    /// only when peers are present), so remote peers can apply `UndoEntryShared`
    /// without transmitting full `SessionDocument`s per skip.
    doc_history: VecDeque<(crate::api::SessionId, u32, Arc<SessionDocument>)>,
    /// `(session_id, base_revision)` of the latest clean (non-pipelined,
    /// non-fenced) `on_local_op`, consumed by the matching `UndoEntryCreated` so
    /// it can omit `before` on the wire even if `OpAck` landed synchronously.
    last_clean_op_base: Option<(crate::api::SessionId, u32)>,
    /// True while the mobile app has no visible screen (`Input::SetBackground`).
    background: bool,
    pending: VecDeque<PendingOp>,
    /// Ops rolled back locally that the room may still accept: it commits
    /// them if their base happens to match after someone else's op, and then
    /// only the originator ever hears of it (an `OpAck`). Bounded.
    abandoned: VecDeque<PendingOp>,
    /// Replayed queue edits by op id: how many times each has gone again.
    replays: HashMap<String, u8>,
    /// The latest of our ops (its counter) that moved each queue key: a
    /// refused move another of ours has since superseded is not replayed.
    moved: HashMap<QueueKey, u32>,
    unsynced: Vec<PendingOp>,
    unsynced_overflow: bool,
    /// See [`FencedOps`].
    fenced: Option<FencedOps>,
    sync_base: Option<SyncBase>,
    /// Per-run part of every op id. The counter restarts at 0 with the
    /// engine, so without it a restarted device reissued op ids (and the
    /// queue keys derived from them) that earlier runs had already used.
    op_nonce: String,
    op_counter: u32,

    remote: Option<Remote>,
    upstream_ready: bool,
    last_upstream_msg_at: EpochMs,
    offset: OffsetEstimator,
    /// Offset implied by the welcome, used until the first pong lands.
    provisional_offset: Option<f64>,
    last_ping_at: EpochMs,
    pings_in_burst: u32,
    /// The cadence last announced to the attached room ([`Msg::Cadence`]).
    cadence_announced: f64,
    /// The cadence the attached room last acknowledged. We only slow down
    /// to what it acknowledged; a room that doesn't know `Cadence` keeps us
    /// at [`PING_INTERVAL_MS`].
    cadence_acked: f64,
    last_reported_offset: Option<(f64, Option<f64>)>,
    last_error: Option<String>,
    coordinator_failures: u32,
    coordinator_retry_at: EpochMs,
    /// The login the coordinator rejected, taken out of `cfg.auth` until a
    /// [`Input::SetAuth`] brings another or [`Input::RetryLogin`].
    rejected_login: Option<CoordinatorLogin>,
    /// Last `attempt_id` handed out with `Output::Connect`.
    connect_seq: u64,

    lease: TransportLease,
    held: Option<HeldLease>,
    /// Whether the lease we hold was granted by a remote room (as opposed to
    /// our own, while alone or cut off).
    held_from_remote: bool,
    /// The room plays were last synced with (see [`Engine::plays_target`]).
    plays_target: Option<PeerId>,
    detached: bool,
    held_remote_epoch: Option<u32>,
    stamp: Option<CurrentStamp>,
    /// Position a remote `PlayContext` or `RestoreSavedQueue` starts at. The
    /// actor takes it when that op's document lands; the document itself does
    /// not store it.
    resume_load_ms: Option<Ms>,
    /// Reducer effects from the last `Input::LocalOp` (`None` when the op was
    /// rejected or not applicable). Taken by the actor right after `handle`.
    last_local_effects: Option<Vec<crate::session::Effect>>,
    /// Switched rooms while playing here: the room only has whatever stamp
    /// it kept from before, so re-send ours once it grants the lease. Holds
    /// whether that grant comes from our own room (`true`) or a remote one.
    restamp_on_grant: Option<bool>,
    /// A rejoin's takeover claim is still unanswered: the `LeaseFenced` for
    /// owner ops resubmitted ahead of it (stamped with the epoch we held
    /// while cut off) names the old owner, and must not make us let go
    /// before the grant lands.
    takeover_in_flight: bool,
    /// When play last started here (session clock, at the offset beside it):
    /// a stamp turning to playing, or a take. Later stamps of the same play
    /// (a track change, a seek) leave it be. `None` while paused.
    playing_since: Option<(EpochMs, f64)>,
    /// When we last gave a lease up (released, lost or handed off). A grant
    /// answering a claim sent before then is for a lease we no longer want.
    let_go_at: Option<EpochMs>,
    /// The epoch of such a grant, given back: the room's broadcast of it
    /// follows the answer and is no grant either.
    given_back: Option<u32>,
    remote_transport: TransportState,
    /// The last stamp another device sent (for resume offers when its lease lapses).
    last_remote_stamp: Option<LastStamp>,
    pending_take: Option<TakeInfo>,
    /// When this device asked the owner to hand playback here (local
    /// time); see [`PULL_FALLBACK_MS`].
    pull_since: Option<EpochMs>,

    devices: Vec<DeviceInfo>,
    picker: Option<Picker>,
    prebuffer: Option<PreBuffer>,
    resume: Option<ResumeOfferDraft>,

    deferred_scrobbles: Vec<DeferredScrobble>,
    /// Outstanding dedupe queries by id. Re-sent after
    /// [`SCROBBLE_QUERY_RETRY_MS`] without an answer.
    scrobble_queries: BTreeMap<String, ScrobbleQuery>,
    /// Scrobbles decided locally while cut off; told to the room on rejoin.
    unreported_scrobbles: Vec<(TrackRef, EpochMs)>,
    /// Every `(track, startedAt)` this device knows was scrobbled by someone:
    /// seeds our own room's dedupe log when we host it (LAN leadership moves
    /// the room between devices; the log must move with the session).
    known_scrobbled: Vec<(TrackRef, EpochMs, DeviceId)>,
    /// `startedAt` of every play identity this device has seen another
    /// device hold (its stamps, a handoff either way, a resume). A play of
    /// ours with one of these is *shared*: another device may reach its
    /// scrobble threshold too. Newest last, bounded.
    shared_plays: VecDeque<EpochMs>,
    /// Shared plays whose verdict was still deferred when the state was
    /// persisted: `(track, startedAt, waiting since)`, until the outbox asks
    /// about them again.
    restored_waits: Vec<(TrackRef, EpochMs, EpochMs)>,
    saved_queues: Vec<SavedQueue>,
    saved_queue_deletions: SavedQueueDeletions,
    settings: Vec<Setting>,
    stash: Vec<StashEntry>,

    lan_peers: Vec<PeerAdvert>,
    /// LAN peers that failed the mutual proof (or refused us), with the
    /// local time until which the election ignores them.
    lan_blocklist: BTreeMap<DeviceId, EpochMs>,
    /// The sealed LAN channel to our leader's socket, from our proof on.
    /// Kept until the end of the `handle` that loses the socket, so frames
    /// queued for it before are still sealed.
    upstream_channel: Option<(PeerId, Channel)>,
    /// Consecutive pre-proof turn-aways per LAN leader (see [`LAN_STRIKES`])
    /// and how many blocks that earned so far (doubling the next one).
    lan_strikes: BTreeMap<DeviceId, (u32, u32)>,
    /// We followed a LAN leader while a coordinator is configured: that
    /// leader carries the LAN session to the coordinator, so on the next
    /// coordinator welcome we adopt without filing and without replaying.
    lan_deferred: bool,
    /// Until when LAN discovery is still settling (see [`LAN_SETTLE_MS`]).
    lan_settle_until: EpochMs,
    /// LAN devices that proved the scope's key in a room with us (joined
    /// ours, or we joined theirs, or we met them there). Only these are
    /// waited for before a lone leader judges scrobbles: an advert alone
    /// (a rogue's, say) earns no such patience.
    lan_proven: BTreeSet<DeviceId>,
    last_known_lan: HashMap<DeviceId, String>,
    last_advert: Option<PeerAdvert>,
    last_advert_at: EpochMs,

    to_room: VecDeque<WireMessage>,
    from_room: VecDeque<WireMessage>,
    /// Parts of diagnostics answers still to send, one per tick.
    diagnostics_out: VecDeque<Msg>,
    /// The coordinator we are attached to keeps AutoMix analysis records.
    analysis_store: bool,
    out: Vec<Output>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("device", &self.cfg.device.id)
            .field("revision", &self.doc.revision)
            .field("remote", &self.remote)
            .field("upstream_ready", &self.upstream_ready)
            .field("inbound", &self.inbound.len())
            .field("owns", &self.held.is_some())
            .field("detached", &self.detached)
            .field("lan_deferred", &self.lan_deferred)
            .field(
                "lan_blocklist",
                &self.lan_blocklist.keys().collect::<Vec<_>>(),
            )
            .field("lost_members_at", &self.lost_members_at)
            .field("deferred_scrobbles", &self.deferred_scrobbles.len())
            .field("scrobble_queries", &self.scrobble_queries.len())
            .field(
                "lan_peers",
                &self
                    .lan_peers
                    .iter()
                    .map(|p| (p.device_id.clone(), p.serving, p.session_revision))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Engine {
    /// `document` is the device's persisted session document, `sync_base`
    /// what was persisted next to it (or `None` on first run).
    pub fn new(
        cfg: EngineConfig,
        clock: Arc<dyn Clock>,
        reducer: ReducerHandle,
        document: SessionDocument,
        sync_base: Option<SyncBase>,
    ) -> Self {
        let now = clock.now_ms();
        let mut room_cfg = RoomConfig::new(cfg.scope.clone());
        room_cfg.auth = cfg.room_auth();
        // Our room is reached on the LAN only, over plain ws://.
        room_cfg.require_channel = true;
        room_cfg.session_id = Some(document.session_id.clone());
        let room = Room::new(room_cfg, clock.clone(), reducer.clone(), None);
        let mut e = Engine {
            cfg,
            clock,
            reducer,
            room,
            listener_port: None,
            listener_wanted: false,
            started: false,
            lost_members_at: None,
            flush_deferred_at: None,
            inbound: vec![],
            confirmed: document.clone(),
            doc: document,
            hello_doc: None,
            hello_hashes: None,
            doc_history: VecDeque::with_capacity(16),
            last_clean_op_base: None,
            background: false,
            pending: VecDeque::new(),
            abandoned: VecDeque::new(),
            replays: HashMap::new(),
            moved: HashMap::new(),
            unsynced: vec![],
            unsynced_overflow: false,
            fenced: None,
            sync_base,
            op_nonce: format!("{:x}", now.max(0.0) as u64),
            op_counter: 0,
            remote: None,
            upstream_ready: false,
            last_upstream_msg_at: now,
            offset: OffsetEstimator::new(),
            provisional_offset: None,
            last_ping_at: 0.0,
            pings_in_burst: 0,
            cadence_announced: PING_INTERVAL_MS,
            cadence_acked: PING_INTERVAL_MS,
            last_reported_offset: None,
            last_error: None,
            coordinator_failures: 0,
            rejected_login: None,
            coordinator_retry_at: 0.0,
            connect_seq: 0,
            lease: TransportLease::default(),
            held: None,
            held_from_remote: false,
            plays_target: None,
            detached: false,
            held_remote_epoch: None,
            stamp: None,
            resume_load_ms: None,
            last_local_effects: None,
            restamp_on_grant: None,
            takeover_in_flight: false,
            playing_since: None,
            let_go_at: None,
            given_back: None,
            remote_transport: TransportState::default(),
            last_remote_stamp: None,
            pending_take: None,
            pull_since: None,
            devices: vec![],
            picker: None,
            prebuffer: None,
            resume: None,
            deferred_scrobbles: vec![],
            scrobble_queries: BTreeMap::new(),
            unreported_scrobbles: vec![],
            known_scrobbled: vec![],
            shared_plays: VecDeque::new(),
            restored_waits: vec![],
            saved_queues: vec![],
            saved_queue_deletions: Default::default(),
            settings: vec![],
            stash: vec![],
            lan_peers: vec![],
            lan_blocklist: BTreeMap::new(),
            upstream_channel: None,
            lan_strikes: BTreeMap::new(),
            lan_deferred: false,
            lan_settle_until: now + LAN_SETTLE_MS,
            lan_proven: BTreeSet::new(),
            last_known_lan: HashMap::new(),
            last_advert: None,
            last_advert_at: 0.0,
            to_room: VecDeque::new(),
            from_room: VecDeque::new(),
            diagnostics_out: VecDeque::new(),
            analysis_store: false,
            out: vec![],
        };
        e.attach_loopback();
        e.drain_loops();
        e.out.clear();
        e
    }

    // -- accessors ----------------------------------------------------------

    pub fn config(&self) -> &EngineConfig {
        &self.cfg
    }

    pub fn device_id(&self) -> &str {
        &self.cfg.device.id
    }

    /// The live session document (with optimistic ops applied).
    pub fn document(&self) -> &SessionDocument {
        &self.doc
    }

    /// Position from the remote play op just applied, once.
    pub fn take_resume_load_ms(&mut self) -> Option<Ms> {
        self.resume_load_ms.take()
    }

    pub fn take_local_effects(&mut self) -> Option<Vec<crate::session::Effect>> {
        self.last_local_effects.take()
    }

    /// Persist this next to the document.
    pub fn sync_base(&self) -> Option<&SyncBase> {
        self.sync_base.as_ref()
    }

    /// Every scrobble this device knows about, its own room's dedupe log
    /// included (what it judged for LAN members while it led); persist it
    /// with the sync base so a restarted LAN leader still answers dedupe
    /// queries. At most 500 entries, newest last.
    pub fn known_scrobbled(&self) -> Vec<KnownScrobble> {
        let mut out: Vec<KnownScrobble> = vec![];
        let own_room = self
            .room
            .replica()
            .scrobbles
            .iter()
            // A claim no member acknowledged yet may still be withdrawn:
            // persisting it would suppress our own outbox after a restart.
            .filter(|r| !self.room.is_unconfirmed_scrobble(&r.track_id, r.started_at))
            .map(|r| (&r.track_id, r.started_at, &r.device_id));
        let known = self.known_scrobbled.iter().map(|(t, s, d)| (t, *s, d));
        for (track_id, started_at, device_id) in known.chain(own_room) {
            if out
                .iter()
                .any(|k| &k.track_id == track_id && (k.started_at - started_at).abs() < 1000.0)
            {
                continue;
            }
            out.push(KnownScrobble {
                track_id: track_id.clone(),
                started_at,
                device_id: device_id.clone(),
                awaiting_since: None,
            });
        }
        let excess = out.len().saturating_sub(500);
        out.drain(..excess);
        out.extend(self.pending_shared());
        out
    }

    /// Our shared plays still waiting for a verdict, as persistable entries.
    fn pending_shared(&self) -> Vec<KnownScrobble> {
        let me = &self.cfg.device.id;
        let mut out: Vec<KnownScrobble> = vec![];
        let waiting = self
            .deferred_scrobbles
            .iter()
            .filter(|d| d.shared)
            .map(|d| (&d.track_id, d.started_at, d.since))
            .chain(
                self.scrobble_queries
                    .values()
                    .filter(|q| q.shared)
                    .map(|q| (&q.track_id, q.started_at, q.since)),
            )
            .chain(self.restored_waits.iter().map(|(t, s, w)| (t, *s, *w)));
        for (track_id, started_at, since) in waiting {
            if out
                .iter()
                .any(|k| &k.track_id == track_id && (k.started_at - started_at).abs() < 1000.0)
            {
                continue;
            }
            out.push(KnownScrobble {
                track_id: track_id.clone(),
                started_at,
                device_id: me.clone(),
                awaiting_since: Some(since),
            });
        }
        let excess = out.len().saturating_sub(PENDING_SHARED_CAP);
        out.drain(..excess);
        out
    }

    /// Restore what [`Engine::known_scrobbled`] returned before a restart
    /// (call right after [`Engine::new`]). Seeds the embedded room's log
    /// with all of it; other devices' scrobbles also become known locally.
    /// Our own entries only go to the room: they may be claims we never got
    /// to submit (killed between the room's answer and the submission), and
    /// the outbox asking again must hear "yours" from the room rather than
    /// "already done" from us.
    ///
    /// Entries marked `awaiting_since` are not scrobbles but shared plays
    /// whose verdict was still deferred: they stay shared, and when the
    /// outbox asks about them again their wait resumes where it was.
    /// The last connect `attempt_id` handed out.
    pub fn connect_seq(&self) -> u64 {
        self.connect_seq
    }

    /// Continue connect `attempt_id`s after `last` (an earlier engine's on
    /// this device): a report of an old engine's attempt never matches one
    /// of this engine's.
    pub fn continue_connect_ids(&mut self, last: u64) {
        self.connect_seq = self.connect_seq.max(last);
    }

    pub fn restore_known_scrobbled(&mut self, known: Vec<KnownScrobble>) {
        let me = self.cfg.device.id.clone();
        let mut seed: Vec<(TrackRef, EpochMs, DeviceId)> = vec![];
        for k in known {
            if let Some(since) = k.awaiting_since {
                self.mark_shared(k.started_at);
                self.restored_waits.push((k.track_id, k.started_at, since));
                continue;
            }
            if k.device_id != me {
                self.learn_scrobbled(&k.track_id, k.started_at, &k.device_id);
            }
            seed.push((k.track_id, k.started_at, k.device_id));
        }
        self.room.seed_scrobbles(&seed);
    }

    pub fn owns_transport(&self) -> bool {
        self.held.is_some()
    }

    /// The epoch this device believes it holds, if any.
    pub fn held_epoch(&self) -> Option<u32> {
        self.held.as_ref().map(|h| h.epoch)
    }

    /// The lease window of the last renewal the room answered (longer than
    /// [`LEASE_DURATION_MS`] while we keep a slower cadence).
    pub fn held_window_ms(&self) -> Option<f64> {
        self.held.as_ref().map(|h| h.window_ms)
    }

    /// Whether the battery saver's `SlowSync` is on ([`Input::SetSlowSync`]).
    pub fn slow_sync(&self) -> bool {
        self.cfg.slow_sync
    }

    /// The keepalive cadence pings and heartbeats run at right now.
    pub fn keepalive_cadence_ms(&self) -> f64 {
        self.cadence()
    }

    /// The lease we hold was granted by the remote room we are attached to
    /// (false while it came from our own room: alone, serving, or cut off).
    pub fn held_from_remote(&self) -> bool {
        self.held.is_some() && self.held_from_remote
    }

    /// Owning transport but unable to reach the room it took it from.
    pub fn is_detached(&self) -> bool {
        self.detached
    }

    pub fn lease(&self) -> &TransportLease {
        &self.lease
    }

    /// Attached to a remote room (or serving one) and past the handshake.
    pub fn is_connected(&self) -> bool {
        matches!(
            self.remote,
            Some(Remote {
                state: RemoteState::Attached { .. },
                ..
            })
        ) && self.upstream_ready
    }

    /// Serving our own room to inbound LAN peers.
    pub fn is_serving(&self) -> bool {
        self.remote.is_none() && !self.inbound.is_empty()
    }

    pub fn room(&self) -> &Room {
        &self.room
    }

    /// Optimistic ops awaiting the room's verdict (fenced ones included,
    /// until the lease is settled: see [`FencedOps`]).
    pub fn pending_count(&self) -> usize {
        self.pending.len() + self.fenced.as_ref().map_or(0, |f| f.ops.len())
    }

    /// Locally confirmed ops not yet confirmed by a remote room.
    pub fn has_unsynced(&self) -> bool {
        !self.unsynced.is_empty() || self.unsynced_overflow
    }

    /// The LAN leader this device follows (tier 2 client), if any.
    pub fn lan_leader(&self) -> Option<&DeviceId> {
        match &self.remote {
            Some(Remote {
                tier: ConnectionTier::Lan,
                leader,
                ..
            }) => leader.as_ref(),
            _ => None,
        }
    }

    pub fn saved_queues(&self) -> &[SavedQueue] {
        &self.saved_queues
    }

    pub fn saved_queue_deletions(&self) -> &SavedQueueDeletions {
        &self.saved_queue_deletions
    }

    /// Merges `theirs` into the engine's saved-queue set; true if that changed it.
    fn merge_saved_in(&mut self, queues: &[SavedQueue], deletions: &SavedQueueDeletions) -> bool {
        let now = self.now_session_ms();
        let (merged, buried, changed) = merge_saved_sets(
            SavedSet::new(&self.saved_queues, &self.saved_queue_deletions),
            SavedSet::new(queues, deletions),
            now,
        );
        if changed {
            self.saved_queues = merged;
            self.saved_queue_deletions = buried;
        }
        changed
    }

    fn saved_sync_msg(&self) -> Msg {
        Msg::SavedQueuesSync {
            queues: self.saved_queues.clone(),
            deletions: self.saved_queue_deletions.clone(),
        }
    }

    fn saved_merged_output(&self) -> Output {
        Output::SavedQueuesMerged {
            queues: self.saved_queues.clone(),
            deletions: self.saved_queue_deletions.clone(),
        }
    }

    pub fn settings(&self) -> &[Setting] {
        &self.settings
    }

    pub fn stash(&self) -> &[StashEntry] {
        &self.stash
    }

    pub fn now_local_ms(&self) -> EpochMs {
        self.clock.now_ms()
    }

    /// Session time: local plus the estimated offset (zero on our own room).
    pub fn now_session_ms(&self) -> EpochMs {
        self.clock.now_ms() + self.offset_ms()
    }

    pub fn offset_ms(&self) -> f64 {
        if !self.is_connected() {
            0.0
        } else if self.offset.sample_count() > 0 {
            self.offset.offset_ms()
        } else {
            self.provisional_offset.unwrap_or(0.0)
        }
    }

    /// The transport as this device knows it: its own stamp when it owns
    /// transport, the last remote stamp otherwise. Positions are on the
    /// session clock.
    pub fn transport(&self) -> TransportState {
        if let (Some(_), Some(s)) = (&self.held, &self.stamp) {
            let volume = s.volume.unwrap_or_default();
            TransportState {
                lease: self.lease.clone(),
                position: s.position.clone(),
                buffering: false,
                played_ms: s.played_ms,
                volume: volume.volume,
                muted: volume.muted,
                volume_device: s.volume.map(|_| self.cfg.device.id.clone()),
                renderer: s.renderer.clone(),
                transition: None,
            }
        } else {
            let mut t = self.remote_transport.clone();
            t.lease = self.lease.clone();
            // Nobody holds the lease, so nothing plays, whatever the last
            // stamp said: a lapsed owner's "playing" would otherwise run on
            // to the end of the track here. A lease still naming us after we
            // let go (the room has yet to hear) is nobody's either.
            if t.lease
                .owner
                .as_ref()
                .is_none_or(|o| *o == self.cfg.device.id)
            {
                t.position.is_playing = false;
            }
            // The renderer rides with the stamps (as the volume does): it is
            // the owner's only once the owner has stamped, never a previous
            // owner's carried over.
            if t.volume_device != t.lease.owner {
                t.renderer = None;
            }
            t
        }
    }

    /// Current position of whatever is playing in the session.
    pub fn position_ms(&self) -> Ms {
        extrapolate(&self.transport().position, self.now_session_ms())
    }

    pub fn connection_state(&self) -> ConnectionState {
        let tier = match &self.remote {
            Some(r) => r.tier,
            None if !self.inbound.is_empty() => ConnectionTier::Lan,
            None => ConnectionTier::Local,
        };
        ConnectionState {
            tier,
            connected: self.is_connected() || self.is_serving(),
            coordinator_url: self.cfg.coordinator_url.clone(),
            join_key: self.cfg.auth.coordinator_psk.is_some(),
            clock_offset_ms: self.offset_ms(),
            round_trip_ms: if self.is_connected() {
                self.offset.round_trip_ms()
            } else {
                None
            },
            peer_count: self.devices.iter().filter(|d| !d.is_self).count() as u32,
            error: self.last_error.clone(),
        }
    }

    /// Everyone present, self included.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let mut me = self.cfg.device.clone();
        me.is_self = true;
        me.playing = self.held.is_some();
        me.ready = false;
        me.last_seen = self.now_session_ms();
        let mut out = vec![me];
        out.extend(
            self.devices
                .iter()
                .filter(|d| d.id != self.cfg.device.id)
                .cloned(),
        );
        out
    }

    pub fn resume_offer(&self) -> Option<&ResumeOfferDraft> {
        self.resume.as_ref()
    }

    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// Our mDNS record, once the listener has a port (and only with a LAN
    /// key: without one nobody could join us).
    pub fn advert(&self) -> Option<PeerAdvert> {
        let port = self.listener_port?;
        self.cfg.auth.lan_psk.as_ref()?;
        Some(PeerAdvert {
            device_id: self.cfg.device.id.clone(),
            device_name: self.cfg.device.name.clone(),
            platform: self.cfg.device.platform,
            scope_hash: scope_hash(&self.cfg.scope),
            port,
            protocol: PROTOCOL,
            session_revision: self.doc.revision,
            serving: self.is_serving(),
            addresses: vec![],
        })
    }

    // -- driving ------------------------------------------------------------

    /// Drive the engine. Act on every output in order.
    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        match input {
            Input::SetCoordinatorUrl(url) => {
                self.cfg.coordinator_url = url;
                self.coordinator_failures = 0;
                self.reevaluate();
            }
            Input::ConnectCoordinator => {
                self.cfg.coordinator_enabled = true;
                self.coordinator_failures = 0;
                self.reevaluate();
            }
            Input::DisconnectCoordinator => {
                self.cfg.coordinator_enabled = false;
                self.reevaluate();
            }
            Input::SetLanDiscovery(enabled) => {
                if enabled && !self.cfg.lan_enabled {
                    self.lan_settle_until = self.now_local_ms() + LAN_SETTLE_MS;
                }
                self.cfg.lan_enabled = enabled;
                if !enabled {
                    self.lan_peers.clear();
                }
                self.reevaluate();
            }
            Input::SetAuth(auth) => self.on_set_auth(auth),
            Input::RetryLogin => self.on_retry_login(),
            Input::SetAllowInsecureCoordinator(allow) => {
                self.cfg.allow_insecure_coordinator = allow;
                self.coordinator_failures = 0;
                self.reevaluate();
            }
            Input::SetSlowSync(on) => {
                self.cfg.slow_sync = on;
                self.sync_cadence();
            }
            Input::SetBackground(bg) => {
                if self.background != bg {
                    self.background = bg;
                    self.sync_cadence();
                    self.reevaluate();
                }
            }
            Input::SetLanAvailable(avail) => {
                if self.cfg.lan_network_available != avail {
                    self.cfg.lan_network_available = avail;
                    if !avail {
                        self.lan_peers.clear();
                    }
                    self.reevaluate();
                }
            }
            Input::SetNetwork { online } => {
                self.cfg.network_online = online;
                if online {
                    let now = self.now_local_ms();
                    self.coordinator_retry_at = now;
                    if let Some(r) = &mut self.remote {
                        if let RemoteState::Backoff { .. } = r.state {
                            r.state = RemoteState::Backoff {
                                until: now,
                                attempt: 0,
                            };
                        }
                    }
                }
                self.reevaluate();
            }
            Input::Connected {
                attempt_id,
                peer,
                url,
            } => self.on_connected(attempt_id, peer, url),
            Input::ConnectFailed { attempt_id, error } => self.on_connect_failed(attempt_id, error),
            Input::Disconnected { peer } => self.on_disconnected(peer),
            Input::ListenerStarted { port } => {
                self.listener_port = Some(port);
                self.maybe_advertise(true);
            }
            Input::ListenerStopped => {
                self.listener_port = None;
                self.maybe_advertise(true);
            }
            Input::PeerConnected { peer } => self.on_peer_connected(peer),
            Input::WireIn { peer, msg } => self.on_wire_in(peer, msg),
            Input::PeerDiscovered(advert) => self.on_peer_discovered(advert),
            Input::PeerLost { device_id } => {
                self.lan_peers.retain(|p| p.device_id != device_id);
                // The block outlives the advert on purpose; strikes don't.
                self.lan_strikes.remove(&device_id);
                self.reevaluate();
            }
            Input::LocalOp { op } => self.on_local_op(op),
            Input::LocalStamp {
                key,
                track_id,
                position,
                played_ms,
                started_at,
                scrobbled,
                volume,
                renderer,
            } => self.on_local_stamp(CurrentStamp {
                key,
                track_id,
                position,
                played_ms,
                started_at,
                scrobbled,
                volume,
                renderer,
                // Local time; `on_local_stamp` moves it onto the session clock.
                offset: 0.0,
            }),
            Input::ClaimTransport { takeover } => {
                if self.held.is_none() || takeover {
                    self.claim(None, takeover);
                }
            }
            Input::ReleaseTransport => {
                self.roll_back_fenced();
                self.restamp_on_grant = None;
                if let Some(h) = self.held.take() {
                    self.keep_own_stamp();
                    self.let_go_at = Some(self.now_local_ms());
                    self.upstream_send(Msg::LeaseRelease { epoch: h.epoch });
                    self.detached = false;
                    self.emit_lease();
                }
            }
            Input::TransportRequest(cmd) => {
                if self.held.is_some() {
                    self.out.push(Output::TransportCommand(cmd));
                } else if self.remote_owner().is_some() {
                    let from = self.cfg.device.id.clone();
                    self.upstream_send(Msg::TransportRequest { command: cmd, from });
                } else {
                    self.log("debug", "transport request with no owner to ask");
                }
            }
            Input::PrimeRequest { track_id } => {
                let me = self.cfg.device.id.clone();
                let now = self.now_session_ms();
                let remote_owner = self
                    .lease
                    .owner
                    .as_ref()
                    .is_some_and(|o| *o != me && self.lease.expires_at > now);
                if self.held.is_none() && remote_owner {
                    self.upstream_send(Msg::PrimeRequest { track_id, from: me });
                } else {
                    self.out.push(Output::Prime { track_id });
                }
            }
            Input::OpenPicker => self.open_picker(),
            Input::ClosePicker => self.close_picker(true),
            Input::HandoffTo { device_id } => self.handoff_to(device_id),
            Input::HeadphonesConnected { name } => self.on_headphones_connected(name),
            Input::PreBufferReady { key } => self.on_prebuffer_result(key, true),
            Input::PreBufferFailed { key } => self.on_prebuffer_result(key, false),
            Input::ResumeHere => {
                if let Some(r) = self.resume.clone() {
                    // Resuming another device's play: it is shared.
                    self.mark_shared(r.started_at);
                    self.pending_take = Some(TakeInfo {
                        key: r.key,
                        track_id: r.track_id,
                        position_ms: r.position_ms,
                        played_ms: r.played_ms,
                        started_at: r.started_at,
                        scrobbled: r.scrobbled,
                    });
                    self.claim(None, true);
                }
            }
            Input::DismissResume => {
                if self.resume.take().is_some() {
                    self.out.push(Output::ResumeOffer(None));
                }
            }
            Input::ScrobbleReached {
                track_id,
                started_at,
            } => self.on_scrobble_reached(track_id, started_at),
            Input::SavedQueuesChanged { queues, deletions } => {
                // Local wins ties: `theirs` here is what the engine held.
                let now = self.now_session_ms();
                let before_queues = self.saved_queues.clone();
                let before_del = self.saved_queue_deletions.clone();
                let (merged, buried, _) = merge_saved_sets(
                    SavedSet::new(&queues, &deletions),
                    SavedSet::new(&self.saved_queues, &self.saved_queue_deletions),
                    now,
                );
                let local_behind = buried != deletions
                    || queues.iter().any(|q| !merged.iter().any(|m| m.id == q.id));
                self.saved_queues = merged;
                self.saved_queue_deletions = buried;
                if local_behind {
                    let out = self.saved_merged_output();
                    self.out.push(out);
                }
                let delta_queues: Vec<SavedQueue> = self
                    .saved_queues
                    .iter()
                    .filter(|q| before_queues.iter().find(|b| b.id == q.id) != Some(*q))
                    .cloned()
                    .collect();
                let del_changed = self.saved_queue_deletions != before_del;
                if !delta_queues.is_empty() || del_changed {
                    self.upstream_send(Msg::SavedQueuesSync {
                        queues: delta_queues,
                        deletions: if del_changed {
                            self.saved_queue_deletions.clone()
                        } else {
                            Default::default()
                        },
                    });
                }
            }
            Input::SettingChanged(setting) => {
                let before = self.settings.clone();
                let (merged, _) = merge_settings(&[setting], &self.settings);
                let delta: Vec<Setting> = merged
                    .iter()
                    .filter(|s| before.iter().find(|b| b.key == s.key) != Some(*s))
                    .cloned()
                    .collect();
                self.settings = merged;
                if !delta.is_empty() {
                    self.upstream_send(Msg::SettingsSync { settings: delta });
                }
            }
            Input::SettingsChanged(list) => {
                let before = self.settings.clone();
                let (merged, _) = merge_settings(&list, &self.settings);
                let delta: Vec<Setting> = merged
                    .iter()
                    .filter(|s| before.iter().find(|b| b.key == s.key) != Some(*s))
                    .cloned()
                    .collect();
                self.settings = merged;
                if !delta.is_empty() {
                    self.upstream_send(Msg::SettingsSync { settings: delta });
                }
            }
            Input::StashChanged(list) => {
                let before = self.stash.clone();
                let (mut merged, _) = crate::stash::merge(&list, &self.stash);
                crate::stash::prune(&mut merged, self.clock.now_ms());
                let delta: Vec<StashEntry> = merged
                    .iter()
                    .filter(|e| before.iter().find(|b| b.entry_id == e.entry_id) != Some(*e))
                    .cloned()
                    .collect();
                self.stash = merged;
                if !delta.is_empty() {
                    self.upstream_send(Msg::StashSync { entries: delta });
                }
            }
            Input::UndoEntryCreated {
                entry,
                before_revision,
                before,
            } => {
                // Undo entries are purely peer-relayed (never stored by the room).
                // Connected peers snapshot confirmed pre-op docs locally by
                // `(session_id, revision)`; omit `before` on the common clean path
                // and fall back to sending `before` when speculative ops are in
                // flight so peers never restore the wrong document.
                if !self.alone_in_room() {
                    let clean = self.last_clean_op_base.take().is_some_and(|(sid, rev)| {
                        sid == self.confirmed.session_id && rev == before_revision
                    });
                    let wire_before = if clean { None } else { before };
                    self.upstream_send(Msg::UndoEntryShared {
                        entry,
                        before_revision,
                        before: wire_before,
                    });
                } else {
                    self.last_clean_op_base = None;
                }
            }
            Input::LibraryEdited { items, playlists } => {
                // Relayed to peers only (never stored by the room).
                if !self.alone_in_room() && (!items.is_empty() || !playlists.is_empty()) {
                    let device_id = self.cfg.device.id.clone();
                    self.upstream_send(Msg::LibraryEdited {
                        device_id,
                        items,
                        playlists,
                    });
                }
            }
            Input::PushPlays { batch, plays } => {
                if self.plays_target().is_some() && !plays.is_empty() {
                    self.upstream_send(Msg::PlaysPush { batch, plays });
                }
            }
            Input::RequestPlays { marks } => {
                if self.plays_target().is_some() {
                    self.upstream_send(Msg::PlaysRequest { marks });
                }
            }
            Input::RequestDiagnostics { request_id } => {
                let from = self.cfg.device.id.clone();
                self.upstream_send(Msg::DiagnosticsRequest { request_id, from });
            }
            Input::AnswerDiagnostics {
                request_id,
                to,
                text,
                declined,
            } => self.answer_diagnostics(request_id, to, text, declined),
            Input::FetchAnalysis { wants } => {
                if self.analysis_store && !wants.is_empty() {
                    self.upstream_send(Msg::AnalysisFetch { wants });
                }
            }
            Input::UploadAnalysis { records } => {
                if self.analysis_store && !records.is_empty() {
                    self.upstream_send(Msg::AnalysisUpload { records });
                }
            }
            Input::Tick => self.on_tick(),
        }
        self.drain_loops();
        self.seal_upstream();
        let target = self.plays_target();
        if target != self.plays_target {
            self.plays_target = target.clone();
            if target.is_some() {
                self.out.push(Output::PlaysSyncReady);
            }
        }
        std::mem::take(&mut self.out)
    }

    /// The room whose play log other devices share: the one we follow, or
    /// our own while it serves members. `None` while alone (our own room
    /// would be a log nobody reads).
    fn plays_target(&self) -> Option<PeerId> {
        if let Some(peer) = self.upstream_peer() {
            return Some(peer);
        }
        self.is_serving().then(|| LOOPBACK.to_string())
    }

    // -- upstream plumbing ---------------------------------------------------

    fn upstream_peer(&self) -> Option<PeerId> {
        match &self.remote {
            Some(Remote {
                state: RemoteState::Attached { peer },
                ..
            }) => Some(peer.clone()),
            _ => None,
        }
    }

    /// The room we are attached to is the one whose revisions anchor
    /// `sync_base`: the coordinator, or a LAN leader when no coordinator is
    /// configured at all. While a coordinator exists, a LAN room is a
    /// stopgap whose leader carries the session back to it, so followers
    /// keep their coordinator sync point untouched.
    fn records_sync_base(&self) -> bool {
        match &self.remote {
            Some(r) if self.is_connected() => {
                r.tier == ConnectionTier::Coordinator || self.coordinator_target().is_none()
            }
            _ => false,
        }
    }

    /// Attached to a LAN leader while a coordinator is configured.
    fn lan_follower_of_stopgap(&self) -> bool {
        matches!(
            &self.remote,
            Some(Remote {
                tier: ConnectionTier::Lan,
                ..
            })
        ) && self.is_connected()
            && self.coordinator_target().is_some()
    }

    /// Whether the upstream we submit to is the one whose verdicts count for
    /// scrobble dedupe: a remote room we are attached to, or our own when no
    /// remote is wanted at all (no coordinator configured, no LAN peers).
    fn upstream_authoritative(&self) -> bool {
        if self.is_connected() {
            return true;
        }
        if self.remote.is_some() || self.coordinator_target().is_some() {
            return false; // a remote room is wanted and we are not attached to it
        }
        // LAN or alone: our own room is the authority when we are the leader
        // (or nobody else is around) and, if we have members, we have heard
        // from one recently. Members all silent, or all gone a moment ago,
        // means we may be the one who is cut off.
        let now = self.now_local_ms();
        if self.cfg.lan_enabled && self.cfg.auth.lan_psk.is_some() && now < self.lan_settle_until {
            return false; // nobody around yet may just mean not heard yet
        }
        if !self.inbound.is_empty() {
            if !self.room.member_heard_within(MEMBER_QUIET_MS) {
                return false;
            }
        } else if let Some(lost) = self.lost_members_at {
            if now - lost < self.cfg.scrobble_grace_ms {
                return false;
            }
        }
        match self.elect_lan_leader() {
            None => true,
            Some(l) if l != self.cfg.device.id => false,
            Some(_) => {
                // We lead, but alone while a device we have shared a room
                // with is in view: it is on its way to us (or cut off from
                // us, in a room of its own), and what it knows was
                // scrobbled only reaches our room once it joins. Its
                // announcements, or the grace period, decide.
                !(self.inbound.is_empty() && self.proven_peer_in_view(now))
            }
        }
    }

    /// A LAN peer that proved the key with us before is advertising (and is
    /// not blocked).
    fn proven_peer_in_view(&self, now: EpochMs) -> bool {
        self.lan_peers.iter().any(|p| {
            self.lan_proven.contains(&p.device_id)
                && self
                    .lan_blocklist
                    .get(&p.device_id)
                    .map(|until| now >= *until)
                    .unwrap_or(true)
        })
    }

    /// Remember the devices in our own room as proven LAN peers.
    fn note_proven_members(&mut self) {
        let me = self.cfg.device.id.clone();
        for id in self.room.member_device_ids() {
            if id != me {
                self.lan_proven.insert(id);
            }
        }
    }

    /// Everything this device knows was scrobbled, as room announcements.
    fn announce_known_scrobbles(&mut self, already_in_room: &[(TrackRef, u64)]) {
        // Our own room's log too: a LAN leader carries what its members
        // scrobbled to the coordinator it joins. Skip anything the room just
        // confirmed it already holds in Welcome.
        let known: Vec<KnownScrobble> = self
            .known_scrobbled()
            .into_iter()
            .filter(|k| {
                k.awaiting_since.is_none()
                    && !already_in_room.iter().any(|(t, s)| {
                        t == &k.track_id && s.abs_diff(k.started_at.round() as u64) <= 1
                    })
            })
            .rev()
            .take(64)
            .collect();
        for KnownScrobble {
            track_id,
            started_at,
            device_id,
            ..
        } in known
        {
            self.upstream_send(Msg::ScrobbleSubmitted {
                track_id,
                started_at,
                device_id,
            });
        }
    }

    /// Queue a diagnostics answer: capped, in parts, the first at once and
    /// the rest one per tick so heartbeats and stamps keep flowing. A newer
    /// answer to the same device replaces what is left of an older one, and
    /// at most [`DIAGNOSTICS_QUEUE_PARTS`] parts wait in all (the oldest go).
    fn answer_diagnostics(
        &mut self,
        request_id: String,
        to: DeviceId,
        text: String,
        declined: Option<String>,
    ) {
        let from = self.cfg.device.id.clone();
        let from_name = self.cfg.device.name.clone();
        self.diagnostics_out
            .retain(|m| !matches!(m, Msg::DiagnosticsReply { to: t, .. } if *t == to));
        let parts = match declined {
            Some(_) => vec![String::new()],
            None => diagnostics::parts(&text),
        };
        let count = parts.len() as u32;
        for (i, text) in parts.into_iter().enumerate() {
            self.diagnostics_out.push_back(Msg::DiagnosticsReply {
                request_id: request_id.clone(),
                from: from.clone(),
                from_name: from_name.clone(),
                to: to.clone(),
                part: i as u32,
                parts: count,
                text,
                declined: declined.clone(),
                asked: vec![],
                report_grant: None,
            });
        }
        while self.diagnostics_out.len() > DIAGNOSTICS_QUEUE_PARTS {
            self.diagnostics_out.pop_front();
        }
        if let Some(m) = self.diagnostics_out.pop_front() {
            self.upstream_send(m);
        }
    }

    fn upstream_send(&mut self, msg: Msg) {
        let m = WireMessage::new(msg);
        match self.upstream_peer() {
            Some(peer) => self.out.push(Output::WireOut { peer, msg: m }),
            None => self.to_room.push_back(m),
        }
    }

    fn drain_loops(&mut self) {
        let mut guard = 0;
        loop {
            let mut progressed = false;
            while let Some(m) = self.to_room.pop_front() {
                progressed = true;
                let outs = self.room.handle(RoomInput::Message(LOOPBACK.into(), m));
                self.process_room_outputs(outs);
            }
            while let Some(m) = self.from_room.pop_front() {
                progressed = true;
                self.on_upstream_message(m, true);
            }
            guard += 1;
            if !progressed || guard > 10_000 {
                break;
            }
        }
    }

    fn process_room_outputs(&mut self, outs: Vec<RoomOutput>) {
        let was_serving = self.is_serving();
        for o in outs {
            match o {
                RoomOutput::Send(peer, msg) => {
                    if peer == LOOPBACK {
                        self.from_room.push_back(msg);
                    } else {
                        self.out.push(Output::WireOut { peer, msg });
                    }
                }
                RoomOutput::Close(peer) => {
                    if peer != LOOPBACK {
                        self.inbound.retain(|p| p != &peer);
                        self.out.push(Output::Disconnect { peer });
                    }
                }
                // Our room never takes credentials (only the coordinator's do).
                RoomOutput::Verify {
                    peer, device_id, ..
                } => {
                    let outs = self.room.handle(RoomInput::Verified {
                        peer,
                        device_id,
                        verdict: Err((
                            RefuseReason::Unauthorised,
                            "this room takes no logins".into(),
                        )),
                    });
                    self.process_room_outputs(outs);
                }
                RoomOutput::ReplicaChanged => {
                    let replica = self.room.replica_without_plays();
                    self.out.push(Output::ReplicaChanged(replica))
                }
                // Heartbeat-only: nothing worth persisting on a device.
                RoomOutput::ReplicaTouched => {}
            }
        }
        if was_serving && !self.is_serving() {
            // The room timed our last member out: we may be the one cut off.
            self.lost_members_at = Some(self.now_local_ms());
        }
    }

    /// A peer's `scrobbled` flag for a play (in a stamp or a handoff) says
    /// the play was scrobbled, not who did it. When we reached that play
    /// ourselves and our own verdict is still pending, the flag is most
    /// likely our own reach coming back around: recording it under the
    /// peer's name would have us announce "the peer did it" and then get
    /// our own query answered "duplicate", and nobody would submit.
    fn learn_scrobbled_from_peer(
        &mut self,
        track_id: &TrackRef,
        started_at: EpochMs,
        device_id: &str,
    ) {
        let same = |t: &TrackRef, s: EpochMs| t == track_id && (s - started_at).abs() < 1000.0;
        let own_pending = self
            .deferred_scrobbles
            .iter()
            .any(|d| same(&d.track_id, d.started_at))
            || self
                .scrobble_queries
                .values()
                .any(|q| same(&q.track_id, q.started_at));
        if !own_pending {
            self.learn_scrobbled(track_id, started_at, device_id);
        }
    }

    fn learn_scrobbled(&mut self, track_id: &TrackRef, started_at: EpochMs, device_id: &str) {
        if !self
            .known_scrobbled
            .iter()
            .any(|(t, s, _)| t == track_id && (s - started_at).abs() < 1000.0)
        {
            self.known_scrobbled
                .push((track_id.clone(), started_at, device_id.to_string()));
            if self.known_scrobbled.len() > 500 {
                self.known_scrobbled.remove(0);
            }
        }
    }

    /// Another device held (or is about to hold) the play started at
    /// `started_at`: if this device reaches its threshold, the play is
    /// shared. Keyed by the start alone (the track is not always known where
    /// the evidence arrives); two plays started within a second of each
    /// other at worst both count as shared, which only delays a verdict.
    fn mark_shared(&mut self, started_at: EpochMs) {
        if started_at <= 0.0 || self.is_shared(started_at) {
            return;
        }
        self.shared_plays.push_back(started_at);
        while self.shared_plays.len() > SHARED_PLAYS_CAP {
            self.shared_plays.pop_front();
        }
    }

    fn is_shared(&self, started_at: EpochMs) -> bool {
        self.shared_plays
            .iter()
            .any(|s| (s - started_at).abs() < 1000.0)
    }

    /// Whether a shared play may be judged now: only by a room another
    /// holder of the play could reach as well. That is a remote room we are
    /// attached to (the coordinator, or a LAN leader that proved the key),
    /// or our own room while it serves at least one proven member it heard
    /// from recently. Our own room alone is never enough: a device that
    /// took the play over from us may be in a room of its own right now.
    fn shared_authoritative(&self) -> bool {
        if !self.upstream_authoritative() {
            return false;
        }
        if self.is_connected() {
            return true;
        }
        let me = &self.cfg.device.id;
        self.remote.is_none()
            && !self.inbound.is_empty()
            && self.room.member_device_ids().iter().any(|id| id != me)
    }

    /// Whether a deferred verdict may be asked for now.
    fn may_ask(&self, shared: bool) -> bool {
        if shared {
            self.shared_authoritative()
        } else {
            self.upstream_authoritative()
        }
    }

    /// Ask for every deferred verdict that may be asked for now; the rest
    /// (shared plays without a common authority) keep waiting.
    fn flush_deferred(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_scrobbles);
        for d in deferred {
            if self.may_ask(d.shared) {
                self.query_scrobble(d.track_id, d.started_at, d.since, d.shared);
            } else {
                self.deferred_scrobbles.push(d);
            }
        }
    }

    /// Point the upstream at our own room and run the handshake over the loopback.
    fn attach_loopback(&mut self) {
        self.upstream_ready = false;
        self.room.adopt_document(self.doc.clone());
        let known = self.known_scrobbled.clone();
        self.room.seed_scrobbles(&known);
        let outs = self.room.handle(RoomInput::Connected(LOOPBACK.into()));
        self.process_room_outputs(outs);
        let hello = self.hello_msg();
        self.to_room.push_back(WireMessage::new(hello));
    }

    fn current_hello_hashes(&self) -> [u64; 5] {
        let doc_h = hash_session_doc(&self.doc);
        let sq_h = hash_saved_queues(&self.saved_queues, &self.saved_queue_deletions);
        let set_h = hash_settings(&self.settings);
        let st_h = hash_stash(&self.stash);
        let sc_h = hash_scrobbles(
            self.known_scrobbled
                .iter()
                .map(|(t, s, d)| (t, *s, d.as_str())),
        );
        [doc_h, sq_h, set_h, st_h, sc_h]
    }

    fn hello_msg(&self) -> Msg {
        let [doc_h, sq_h, set_h, st_h, sc_h] = self.current_hello_hashes();
        // Do not assume solo cadence from a previous room's device list; if
        // the room turns out to be solo, `Welcome` + `sync_cadence()` slows down.
        let desired_cadence = if self.background && !self.playing_here() {
            SOLO_CADENCE_MS
        } else if self.cfg.slow_sync || self.background {
            SLOW_SYNC_CADENCE_MS
        } else {
            PING_INTERVAL_MS
        };
        let mut extra = Extra::new();
        extra.insert(
            diagnostics::HELLO_FLAG.to_string(),
            serde_json::Value::Bool(true),
        );
        extra.insert(
            HELLO_HASHES_KEY.to_string(),
            serde_json::json!([doc_h, sq_h, set_h, st_h, sc_h]),
        );
        extra.insert(
            HELLO_CADENCE_KEY.to_string(),
            serde_json::Value::from(desired_cadence),
        );
        Msg::Hello {
            device: self.cfg.device.clone(),
            protocol_min: PROTOCOL_MIN,
            protocol_max: PROTOCOL,
            scope: self.cfg.scope.clone(),
            session_id: Some(self.doc.session_id.clone()),
            session_revision: self.doc.revision,
            held_epoch: self.held_remote_epoch,
            extra,
        }
    }

    fn emit_connection(&mut self) {
        let s = self.connection_state();
        self.out.push(Output::ConnectionChanged(s));
    }

    fn emit_lease(&mut self) {
        self.out.push(Output::LeaseChanged {
            lease: self.lease.clone(),
            owns: self.held.is_some(),
            detached: self.detached,
        });
    }

    fn emit_devices(&mut self) {
        let d = self.devices();
        self.out.push(Output::DevicesChanged(d));
    }

    fn log(&mut self, level: &'static str, message: impl Into<String>) {
        self.out.push(Output::Log {
            level,
            message: message.into(),
        });
    }

    // -- tier selection ------------------------------------------------------

    /// The coordinator URL we may use: configured, enabled, and acceptable
    /// (`wss://`, or `ws://` on loopback, or a private host with the
    /// insecure override).
    fn coordinator_target(&self) -> Option<String> {
        if !self.cfg.coordinator_enabled || !self.cfg.network_online {
            return None;
        }
        let url = self.cfg.coordinator_url.clone()?;
        if !self.cfg.auth.coordinator_ready(&url) {
            return None;
        }
        auth::coordinator_url_check(&url, self.cfg.allow_insecure_coordinator)
            .ok()
            .map(|_| url)
    }

    fn elect_lan_leader(&self) -> Option<DeviceId> {
        if !self.cfg.lan_enabled || self.cfg.auth.lan_psk.is_none() || self.lan_peers.is_empty() {
            return None;
        }
        let now = self.now_local_ms();
        let mut cands: Vec<Candidate> = self
            .lan_peers
            .iter()
            .filter(|p| {
                self.lan_blocklist
                    .get(&p.device_id)
                    .map(|until| now >= *until)
                    .unwrap_or(true)
            })
            .map(|p| Candidate {
                device_id: p.device_id.clone(),
                session_revision: p.session_revision,
                serving: p.serving,
            })
            .collect();
        cands.push(Candidate {
            device_id: self.cfg.device.id.clone(),
            session_revision: self.doc.revision,
            serving: self.is_serving(),
        });
        elect_id(&cands)
    }

    /// Decide the upstream and start moving towards it.
    fn reevaluate(&mut self) {
        let now = self.now_local_ms();
        let coordinator = self.coordinator_target();
        if coordinator.is_none() && self.cfg.coordinator_enabled {
            if let Some(url) = &self.cfg.coordinator_url {
                let why = auth::coordinator_url_check(url, self.cfg.allow_insecure_coordinator)
                    .err()
                    .or_else(|| {
                        let login_only = self.cfg.auth.coordinator_psk.is_none()
                            && self.cfg.auth.login.is_some();
                        (login_only && !self.cfg.auth.coordinator_ready(url)).then(|| {
                            "a login is only sent over wss://; scan its join link to use it over ws://"
                                .to_string()
                        })
                    });
                if let Some(e) = why {
                    let msg = format!("coordinator URL not used: {e}");
                    if self.last_error.as_deref() != Some(msg.as_str()) {
                        self.last_error = Some(msg.clone());
                        self.log("warn", msg);
                    }
                }
            }
        }
        let leader = self.elect_lan_leader();
        let lan_alternative = leader
            .as_ref()
            .map(|l| l != &self.cfg.device.id)
            .unwrap_or(false)
            || (leader.is_some() && !self.lan_peers.is_empty());
        let coordinator_usable = coordinator.is_some()
            && (self.coordinator_failures < 2
                || now >= self.coordinator_retry_at
                || !lan_alternative);

        // Stop mDNS + LAN listener when LAN discovery is off, the physical
        // network has no LAN (cellular), or the mobile app is backgrounded
        // while not playing and with no active LAN peers.
        let lan_in_use = !self.inbound.is_empty()
            || self
                .remote
                .as_ref()
                .is_some_and(|r| r.tier == ConnectionTier::Lan);
        let want_listener = self.cfg.lan_enabled
            && self.cfg.lan_network_available
            && (!self.background || lan_in_use || self.playing_here());
        if want_listener != self.listener_wanted {
            self.listener_wanted = want_listener;
            if !want_listener {
                self.lan_peers.clear();
                if self.last_advert.take().is_some() {
                    self.out.push(Output::Advertise(None));
                }
            }
            self.out.push(if want_listener {
                Output::StartListener
            } else {
                Output::StopListener
            });
        }

        let desired: Option<(ConnectionTier, Vec<String>, Option<DeviceId>)> = if coordinator_usable
        {
            coordinator.map(|u| (ConnectionTier::Coordinator, vec![u], None))
        } else if let Some(l) = leader.filter(|l| l != &self.cfg.device.id) {
            let advert = self.lan_peers.iter().find(|p| p.device_id == l).cloned();
            advert.map(|a| {
                let urls = a.urls(self.last_known_lan.get(&l).map(|s| s.as_str()));
                (ConnectionTier::Lan, urls, Some(l))
            })
        } else {
            None
        };

        match (desired, &self.remote) {
            (None, None) => {}
            (None, Some(_)) => {
                self.drop_remote(None);
                self.on_became_local();
                self.emit_connection();
            }
            (Some((tier, candidates, leader)), Some(r)) if r.tier == tier && r.leader == leader => {
                // Same target; refresh candidates for the next attempt.
                if let Some(r) = &mut self.remote {
                    r.candidates = candidates;
                }
            }
            (Some((tier, candidates, leader)), _) => {
                if self.remote.is_some() {
                    self.drop_remote(None);
                }
                self.connect_seq += 1;
                let attempt_id = self.connect_seq;
                self.remote = Some(Remote {
                    tier,
                    candidates: candidates.clone(),
                    leader,
                    state: RemoteState::Connecting {
                        since: now,
                        attempt: 0,
                        id: attempt_id,
                    },
                    handshake: None,
                });
                self.out.push(Output::Connect {
                    attempt_id,
                    candidates,
                });
                self.emit_connection();
            }
        }
        self.maybe_advertise(false);
    }

    /// Inbound members are back: our room is in touch with the session
    /// again. Their scrobble announcements arrive right after their Hello;
    /// flush our deferred queries a beat later so they are judged against them.
    fn members_returned(&mut self) {
        self.lost_members_at = None;
    }

    /// Our own room is now the authority (alone by choice, or elected LAN
    /// coordinator): nothing is "detached" from anywhere any more, and
    /// scrobbles waiting for a remote verdict get ours.
    fn on_became_local(&mut self) {
        if self.remote.is_some() {
            return;
        }
        if self.lan_deferred {
            // We followed a LAN leader that is gone: whatever the LAN did
            // since our coordinator sync point is now ours to carry, and
            // only a whole-document push can reproduce it.
            self.lan_deferred = false;
            let moved = self
                .sync_base
                .as_ref()
                .map(|b| {
                    b.session_id != self.confirmed.session_id
                        || b.revision != self.confirmed.revision
                })
                .unwrap_or(false);
            if moved {
                self.unsynced_overflow = true;
                self.unsynced.clear();
            }
        }
        if self.detached || self.held_remote_epoch.is_some() {
            self.detached = false;
            self.held_remote_epoch = None;
            if self.held.is_some() {
                self.emit_lease();
            }
        }
        if !self.inbound.is_empty() {
            self.members_returned();
        }
        // Only our own room's verdicts count now; if we lost our members
        // recently they wait for them (or the grace) instead.
        if self.upstream_authoritative() && self.flush_deferred_at.is_none() {
            self.flush_deferred();
        }
    }

    /// Leave the remote (if any) and return to our own room.
    fn drop_remote(&mut self, error: Option<String>) {
        self.set_analysis_store(false);
        let was_attached = self.is_connected();
        if let Some(r) = self.remote.take() {
            match r.state {
                RemoteState::Attached { peer } | RemoteState::Handshaking { peer, .. } => {
                    self.out.push(Output::WireOut {
                        peer: peer.clone(),
                        msg: WireMessage::new(Msg::Bye {
                            reason: "leaving".into(),
                        }),
                    });
                    self.out.push(Output::Disconnect { peer });
                }
                _ => {}
            }
        }
        self.last_error = error;
        self.upstream_ready = false;
        if was_attached {
            self.on_left_remote();
        } else if !self.upstream_ready {
            self.attach_loopback();
        }
    }

    /// We were attached remotely and now aren't: fall back to our own room.
    fn on_left_remote(&mut self) {
        if let Some(h) = &self.held {
            self.held_remote_epoch = Some(h.epoch);
            self.detached = true;
            self.held_from_remote = false;
        }
        self.offset.reset();
        self.rebase_stamp();
        // Our own room heard nothing while we followed the remote.
        self.restamp_on_grant = self.held.is_some().then_some(true);
        self.devices.clear();
        self.emit_devices();
        if self.picker.is_some() {
            self.close_picker(false);
        }
        if self.prebuffer.take().is_some() {
            self.out.push(Output::DiscardPreBuffer);
        }
        // Queries the vanished room never answered are asked again on rejoin.
        let now = self.now_local_ms();
        for (_, q) in std::mem::take(&mut self.scrobble_queries) {
            self.deferred_scrobbles.push(DeferredScrobble {
                track_id: q.track_id,
                started_at: q.started_at,
                // A shared play keeps counting from its first wait: the
                // long grace must not restart on every flap.
                since: if q.shared { q.since } else { now },
                shared: q.shared,
            });
        }
        // Pending ops will never be acked by the room that's gone: confirm them
        // through our own room instead (same ids, same keys).
        let mut pending: Vec<PendingOp> = self.fenced.take().map(|f| f.ops).unwrap_or_default();
        pending.extend(self.pending.drain(..));
        self.doc = self.confirmed.clone();
        self.attach_loopback();
        self.drain_loops();
        for p in pending {
            self.resubmit(p);
        }
        if self.held.is_some() {
            self.claim(None, true);
        }
        self.emit_lease();
        self.emit_connection();
    }

    fn set_analysis_store(&mut self, on: bool) {
        if self.analysis_store != on {
            self.analysis_store = on;
            self.out.push(Output::AnalysisStore(on));
        }
    }

    /// A connect attempt failed. Only the attempt in flight counts: one the
    /// engine already timed out (or replaced) finishing late must not tear
    /// down whatever came after it.
    fn on_connect_failed(&mut self, attempt_id: u64, error: String) {
        let current = matches!(
            &self.remote,
            Some(Remote { state: RemoteState::Connecting { id, .. }, .. }) if *id == attempt_id
        );
        if !current {
            self.log(
                "debug",
                format!("ignoring a stale connect failure (attempt {attempt_id}): {error}"),
            );
            return;
        }
        self.on_upstream_lost(Some(error));
    }

    fn on_upstream_lost(&mut self, error: Option<String>) {
        self.hello_doc = None;
        self.hello_hashes = None;
        self.set_analysis_store(false);
        let now = self.now_local_ms();
        let Some(r) = &self.remote else { return };
        let attempt = match &r.state {
            RemoteState::Connecting { attempt, .. } | RemoteState::Handshaking { attempt, .. } => {
                *attempt
            }
            RemoteState::Attached { .. } => 0,
            RemoteState::Backoff { attempt, .. } => *attempt,
        };
        let was_attached = matches!(r.state, RemoteState::Attached { .. });
        let tier = r.tier;
        let delay = self.cfg.backoff.delay_ms(attempt);
        self.log(
            "debug",
            format!(
                "upstream {tier:?} {} lost (attempt {attempt}): {}; retry in {delay:.0} ms",
                r.leader.as_deref().unwrap_or("coordinator"),
                error.as_deref().unwrap_or("closed")
            ),
        );
        if let Some(r) = &mut self.remote {
            r.state = RemoteState::Backoff {
                until: now + delay,
                attempt: attempt + 1,
            };
        }
        if tier == ConnectionTier::Coordinator && !was_attached {
            self.coordinator_failures += 1;
            self.coordinator_retry_at = now + COORDINATOR_RETRY_MS;
        }
        self.last_error = error;
        if was_attached {
            self.on_left_remote();
        } else {
            self.emit_connection();
        }
        // Losing the coordinator may hand the LAN its turn.
        if tier == ConnectionTier::Coordinator
            && self.coordinator_failures >= 2
            && !self.lan_peers.is_empty()
        {
            self.reevaluate();
        }
    }

    fn on_connected(&mut self, attempt_id: u64, peer: PeerId, url: String) {
        let now = self.now_local_ms();
        let Some(r) = &mut self.remote else {
            self.out.push(Output::Disconnect { peer });
            return;
        };
        let current = matches!(r.state, RemoteState::Connecting { id, .. } if id == attempt_id);
        if !r.candidates.contains(&url) || !current {
            // A socket from an attempt the election has since superseded (or a
            // duplicate): it leads to the wrong room. Never adopt it.
            self.log("debug", format!("dropping a stale connection to {url}"));
            self.out.push(Output::Disconnect { peer });
            return;
        }
        let attempt = match &r.state {
            RemoteState::Connecting { attempt, .. } => *attempt,
            _ => 0,
        };
        r.state = RemoteState::Handshaking {
            peer: peer.clone(),
            since: now,
            attempt,
        };
        if let Some(l) = &r.leader {
            self.last_known_lan.insert(l.clone(), url.clone());
        }
        let tier = r.tier;
        self.last_upstream_msg_at = now;
        // Say nothing but a nonce until the room proves it knows the key
        // (or, for the coordinator without a join key, TLS vouches for it).
        // The Hello follows its proof. On the LAN this goes out in clear
        // before any channel exists, so it names no scope (the account's
        // server and username): the leader's room checks the MACs against
        // its own scope, and mDNS carried only a hash of it. The coordinator
        // is reached over TLS and needs the scope to pick the room.
        let keyed = match tier {
            ConnectionTier::Coordinator => self
                .cfg
                .coordinator_url
                .as_deref()
                .is_some_and(|u| self.cfg.auth.coordinator_ready(u)),
            _ => self.cfg.auth.lan_psk.is_some(),
        };
        if !keyed {
            self.out.push(Output::Disconnect { peer });
            self.drop_remote(Some("no key for this room".into()));
            self.emit_connection();
            return;
        }
        let eph = (tier == ConnectionTier::Lan).then(Ephemeral::new);
        let nonce = auth::new_nonce();
        let our_eph = eph.as_ref().map(|e| e.public.clone());
        self.upstream_channel = None;
        if let Some(r) = &mut self.remote {
            r.handshake = Some(LanHandshake {
                our_nonce: nonce.clone(),
                leader_proven: false,
                their_nonce: None,
                hello_sent: false,
                eph,
                leader_eph: None,
            });
        }
        self.out.push(Output::WireOut {
            peer,
            msg: WireMessage::new(Msg::Challenge {
                nonce,
                scope: (tier == ConnectionTier::Coordinator).then(|| self.cfg.scope.clone()),
                eph: our_eph,
            }),
        });
    }

    /// The LAN leader we are talking to failed the proof (or refused us):
    /// forget it until its advert goes away and re-run the election.
    fn reject_lan_leader(&mut self, reason: &str) {
        let Some(r) = &self.remote else { return };
        if r.tier != ConnectionTier::Lan {
            return;
        }
        if let Some(l) = r.leader.clone() {
            self.log(
                "warn",
                format!("LAN peer {l} rejected: {reason}; ignoring it for a while"),
            );
            let until = self.now_local_ms() + LAN_BLOCK_MS;
            self.lan_blocklist.insert(l.clone(), until);
            self.lan_strikes.remove(&l);
        }
        self.drop_remote(Some(format!("LAN peer rejected: {reason}")));
        self.reevaluate();
        self.emit_connection();
    }

    /// The LAN leader turned us away before the proof (`Bye`, full): an
    /// ordinary loss the first times, a block once it keeps happening.
    /// Returns whether it was blocked.
    fn lan_leader_strike(&mut self, reason: &str) -> bool {
        let Some(l) = self.remote.as_ref().and_then(|r| r.leader.clone()) else {
            return false;
        };
        // Only a peer that claims to serve is lying when it turns us away.
        // One that advertises it is not serving (it follows someone else,
        // mid-election) is honest about it: plain backoff, no strike, or
        // honest devices that all chased the same bad advert would end up
        // ignoring each other.
        let claims_serving = self.lan_peers.iter().any(|p| p.device_id == l && p.serving);
        if !claims_serving {
            return false;
        }
        let (strikes, blocks) = self.lan_strikes.entry(l.clone()).or_insert((0, 0));
        *strikes += 1;
        if *strikes < LAN_STRIKES {
            return false;
        }
        *strikes = 0;
        let level = *blocks;
        *blocks = blocks.saturating_add(1);
        let block = (LAN_STRIKE_BLOCK_MS * 2f64.powi(level.min(16) as i32)).min(LAN_BLOCK_MS);
        self.log(
            "warn",
            format!(
                "LAN peer {l} {reason}; ignoring it for {:.0} s",
                block / 1000.0
            ),
        );
        let until = self.now_local_ms() + block;
        self.lan_blocklist.insert(l, until);
        self.drop_remote(Some(format!("LAN peer rejected: {reason}")));
        self.reevaluate();
        self.emit_connection();
        true
    }

    /// Frames from an upstream room before our Hello went out: only its
    /// proof and challenge are acceptable. Returns `true` when the frame was
    /// consumed here.
    fn on_lan_handshake_frame(&mut self, msg: &Msg) -> bool {
        let Some(Remote {
            tier,
            leader,
            state: RemoteState::Handshaking { peer, .. },
            handshake: Some(h),
            ..
        }) = &self.remote
        else {
            return false;
        };
        if h.hello_sent {
            return false;
        }
        let lan = *tier == ConnectionTier::Lan;
        let peer = peer.clone();
        let leader = leader.clone();
        let mut h = h.clone();
        let reject = |e: &mut Engine, why: &str| {
            if lan {
                e.reject_lan_leader(why);
            } else {
                e.log("warn", format!("coordinator rejected: {why}"));
                e.out.push(Output::Disconnect { peer: peer.clone() });
                e.on_upstream_lost(Some(format!("coordinator rejected: {why}")));
            }
        };
        match msg {
            Msg::Proof {
                device_id,
                mac,
                eph,
                ..
            } => {
                let scope = self.cfg.scope.clone();
                let ok = if h.leader_proven {
                    false
                } else if lan {
                    // The leader must answer our channel key with its own,
                    // bound into its proof.
                    let (Some(ours), Some(theirs)) = (&h.eph, eph) else {
                        reject(self, "it didn't set up a sealed channel");
                        return true;
                    };
                    if !channel::valid_key(theirs) {
                        reject(self, "it sent a bad channel key");
                        return true;
                    }
                    h.leader_eph = Some(theirs.clone());
                    let signed = auth::bind_nonce(
                        &h.our_nonce,
                        &channel::leader_binding(&ours.public, theirs, &h.our_nonce, device_id),
                    );
                    Some(device_id) == leader.as_ref()
                        && match (&self.cfg.auth.lan_psk, mac) {
                            (Some(psk), Some(mac)) => {
                                auth::verify(psk, Role::Leader, &scope, &signed, device_id, mac)
                            }
                            _ => false,
                        }
                } else {
                    // With the join key the coordinator proves it holds it
                    // too; with only a login, TLS vouches for it.
                    device_id == auth::COORDINATOR_ID
                        && match (&self.cfg.auth.coordinator_psk, mac) {
                            (Some(psk), Some(mac)) => auth::verify(
                                psk,
                                Role::Leader,
                                &scope,
                                &h.our_nonce,
                                device_id,
                                mac,
                            ),
                            (Some(_), None) => false,
                            (None, _) => true,
                        }
                };
                if !ok {
                    let why = if !lan && self.cfg.auth.coordinator_psk.is_some() {
                        "it doesn't hold our join key (scan its join link again)"
                    } else {
                        "its proof did not check out"
                    };
                    reject(self, why);
                    return true;
                }
                h.leader_proven = true;
            }
            Msg::Challenge { nonce, .. } => {
                if !auth::nonce_valid(nonce) || h.their_nonce.is_some() {
                    reject(self, "bad challenge");
                    return true;
                }
                h.their_nonce = Some(nonce.clone());
            }
            Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                message,
            } if lan => {
                // Refused before we said anything but a nonce: it has no
                // key, or not ours.
                let _ = message;
                self.reject_lan_leader("it refused our challenge");
                return true;
            }
            Msg::Refuse { .. } | Msg::Bye { .. } if lan => {
                // Not serving right now (mid-election, full): an ordinary
                // loss with backoff, unless it keeps happening.
                return self.lan_leader_strike("it keeps turning us away");
            }
            Msg::Refuse { .. } | Msg::Bye { .. } => return false,
            other => {
                reject(
                    self,
                    &format!("sent {} before proving itself", other.name()),
                );
                return true;
            }
        }
        let mut channel = None;
        let peer_for_channel = peer.clone();
        if h.leader_proven && !h.hello_sent {
            if let Some(theirs) = h.their_nonce.clone() {
                let me = self.cfg.device.id.clone();
                // On the LAN the proof binds the whole transcript, and the
                // channel keys come from it.
                let mut signed = theirs.clone();
                if let (Some(ours), Some(leader_eph), Some(l)) = (&h.eph, &h.leader_eph, &leader) {
                    let t = channel::joiner_binding(
                        &ours.public,
                        leader_eph,
                        &h.our_nonce,
                        &theirs,
                        l,
                        &me,
                    );
                    signed = auth::bind_nonce(&theirs, &t);
                    channel = Channel::new(End::Joiner, ours, leader_eph, &t);
                    if channel.is_none() {
                        reject(self, "its channel key didn't agree");
                        return true;
                    }
                }
                let scope = self.cfg.scope.clone();
                let a = &self.cfg.auth;
                let (mac, credential) = match (lan, &a.lan_psk, &a.coordinator_psk, &a.login) {
                    (true, Some(psk), _, _) | (false, _, Some(psk), _) => (
                        Some(auth::prove(psk, Role::Joiner, &scope, &signed, &me)),
                        None,
                    ),
                    (false, _, None, Some(login))
                        if self
                            .cfg
                            .coordinator_url
                            .as_deref()
                            .is_some_and(auth::credential_url_ok) =>
                    {
                        (
                            None,
                            Some(auth::mint_credential(
                                &login.username,
                                login.password.expose(),
                            )),
                        )
                    }
                    _ => {
                        reject(self, "no key for this room");
                        return true;
                    }
                };
                self.out.push(Output::WireOut {
                    peer: peer.clone(),
                    msg: WireMessage::new(Msg::Proof {
                        device_id: me,
                        mac,
                        credential,
                        eph: None,
                    }),
                });
                // Everything from here on is sealed (the Hello included).
                self.hello_doc = Some(self.doc.clone());
                self.hello_hashes = Some(self.current_hello_hashes());
                let hello = self.hello_msg();
                let mut hello = WireMessage::new(hello);
                if let Some(ch) = &mut channel {
                    hello = ch.seal(&hello);
                }
                self.out.push(Output::WireOut { peer, msg: hello });
                h.hello_sent = true;
            }
        }
        if let Some(r) = &mut self.remote {
            r.handshake = Some(h);
        }
        if let Some(ch) = channel {
            self.upstream_channel = Some((peer_for_channel, ch));
        }
        true
    }

    // -- keys ---------------------------------------------------------------

    /// [`Input::RetryLogin`]: the rejected login is used again.
    fn on_retry_login(&mut self) {
        let Some(login) = self.rejected_login.take() else {
            return;
        };
        let auth = ConnectAuth {
            login: Some(login),
            ..self.cfg.auth.clone()
        };
        self.on_set_auth(auth);
        self.reevaluate();
    }

    /// The coordinator's server rejected the login this device sent: it
    /// goes out of use (the platform asks to sign in again).
    fn on_login_rejected(&mut self, message: &str) {
        let Some(login) = self.cfg.auth.login.take() else {
            return;
        };
        self.rejected_login = Some(login);
        self.out.push(Output::LoginRejected {
            message: message.to_string(),
        });
    }

    /// New keys or login: rooms that proved the old ones are left (and the
    /// LAN room closes to everyone who proved the old key).
    fn on_set_auth(&mut self, mut auth: ConnectAuth) {
        if auth.login.is_some() && auth.login == self.rejected_login {
            // Still the login the coordinator rejected.
            auth.login = None;
        } else {
            self.rejected_login = None;
        }
        if auth == self.cfg.auth {
            return;
        }
        let lan_changed = auth.lan_psk != self.cfg.auth.lan_psk;
        let coordinator_changed = auth.coordinator_psk != self.cfg.auth.coordinator_psk
            || auth.login != self.cfg.auth.login;
        self.cfg.auth = auth;
        let tier = self.remote.as_ref().map(|r| r.tier);
        let leave = match tier {
            Some(ConnectionTier::Coordinator) => coordinator_changed,
            Some(ConnectionTier::Lan) => lan_changed,
            _ => false,
        };
        if leave {
            if let Some(p) = self.upstream_peer() {
                self.out.push(Output::Disconnect { peer: p });
            }
            self.drop_remote(Some("this device's keys changed".into()));
        }
        if coordinator_changed {
            self.coordinator_failures = 0;
        }
        if lan_changed {
            self.room.set_auth(self.cfg.room_auth());
            let inbound: Vec<PeerId> = std::mem::take(&mut self.inbound);
            for p in inbound {
                let bye = self.room.seal_for(
                    &p,
                    WireMessage::new(Msg::Bye {
                        reason: "this room's key changed".into(),
                    }),
                );
                self.out.push(Output::WireOut {
                    peer: p.clone(),
                    msg: bye,
                });
                self.out.push(Output::Disconnect { peer: p.clone() });
                let outs = self.room.handle(RoomInput::Disconnected(p));
                self.process_room_outputs(outs);
            }
            // Devices turned away under the old key get another chance.
            self.lan_blocklist.clear();
            self.lan_strikes.clear();
            self.maybe_advertise(true);
        }
        self.reevaluate();
        self.emit_connection();
    }

    fn on_disconnected(&mut self, peer: PeerId) {
        if self.inbound.contains(&peer) {
            let was_serving = self.is_serving();
            self.inbound.retain(|p| p != &peer);
            let outs = self.room.handle(RoomInput::Disconnected(peer));
            self.process_room_outputs(outs);
            if was_serving && !self.is_serving() {
                self.lost_members_at = Some(self.now_local_ms());
            }
            self.maybe_advertise(false);
            self.emit_connection();
            return;
        }
        let is_upstream = matches!(&self.remote, Some(Remote { state: RemoteState::Attached { peer: p } | RemoteState::Handshaking { peer: p, .. }, .. }) if p == &peer);
        if is_upstream {
            self.on_upstream_lost(Some("connection closed".into()));
        }
    }

    fn on_peer_connected(&mut self, peer: PeerId) {
        if self.remote.is_some() {
            // We follow another room; don't fork the session.
            self.log(
                "debug",
                "refused an inbound peer: this device follows another room",
            );
            self.out.push(Output::WireOut {
                peer: peer.clone(),
                msg: WireMessage::new(Msg::Bye {
                    reason: "not serving".into(),
                }),
            });
            self.out.push(Output::Disconnect { peer });
            return;
        }
        let was_serving = self.is_serving();
        self.inbound.push(peer.clone());
        let outs = self.room.handle(RoomInput::Connected(peer));
        self.process_room_outputs(outs);
        if !was_serving && self.is_serving() {
            self.members_returned();
        }
    }

    /// Seal what goes to a LAN leader we have a channel with (everything
    /// but the handshake frames, which went out before it).
    fn seal_upstream(&mut self) {
        let Some((up, ch)) = &mut self.upstream_channel else {
            return;
        };
        for o in &mut self.out {
            if let Output::WireOut { peer, msg } = o {
                if peer == up
                    && !matches!(
                        msg.msg,
                        Msg::Sealed { .. } | Msg::Proof { .. } | Msg::Challenge { .. }
                    )
                {
                    *msg = ch.seal(msg);
                }
            }
        }
        // Its socket is gone (or going): what was queued for it is sealed,
        // and the channel goes with it.
        let still = matches!(
            &self.remote,
            Some(Remote { state: RemoteState::Attached { peer: p } | RemoteState::Handshaking { peer: p, .. }, .. }) if p == up
        );
        if !still {
            self.upstream_channel = None;
        }
    }

    fn on_wire_in(&mut self, peer: PeerId, msg: WireMessage) {
        if self.inbound.contains(&peer) {
            let was_serving = self.is_serving();
            let outs = self.room.handle(RoomInput::Message(peer, msg));
            self.process_room_outputs(outs);
            self.note_proven_members();
            let serving_now = self.is_serving();
            if serving_now && !was_serving {
                self.members_returned();
            }
            if self.last_advert.as_ref().map(|a| a.serving) != Some(serving_now) {
                self.maybe_advertise(true);
            }
            return;
        }
        let is_upstream = matches!(&self.remote, Some(Remote { state: RemoteState::Attached { peer: p } | RemoteState::Handshaking { peer: p, .. }, .. }) if p == &peer);
        if !is_upstream {
            return;
        }
        // From a sealed LAN leader, only its next sealed frame counts.
        let msg = match &mut self.upstream_channel {
            Some((p, ch)) if *p == peer => ch.open(&msg),
            _ => Some(msg),
        };
        let Some(msg) = msg.filter(|m| !matches!(m.msg, Msg::Sealed { .. })) else {
            self.log("warn", "the LAN leader sent a frame that didn't open");
            self.out.push(Output::Disconnect { peer });
            self.on_upstream_lost(Some("bad sealed frame".into()));
            return;
        };
        self.last_upstream_msg_at = self.now_local_ms();
        self.on_upstream_message(msg, false);
    }

    fn on_peer_discovered(&mut self, advert: PeerAdvert) {
        if advert.device_id == self.cfg.device.id
            || advert.scope_hash != scope_hash(&self.cfg.scope)
        {
            return;
        }
        // Kept even without a LAN key (used only once there is one): the
        // key may still be on its way (it is derived off the actor loop),
        // and adverts are only reported when they change.
        if advert.protocol < PROTOCOL_MIN {
            return;
        }
        match self
            .lan_peers
            .iter_mut()
            .find(|p| p.device_id == advert.device_id)
        {
            Some(p) => *p = advert,
            None => self.lan_peers.push(advert),
        }
        self.reevaluate();
    }

    fn maybe_advertise(&mut self, force: bool) {
        if !self.cfg.lan_enabled {
            if self.last_advert.take().is_some() {
                self.out.push(Output::Advertise(None));
            }
            return;
        }
        let now = self.now_local_ms();
        let advert = self.advert();
        if advert == self.last_advert {
            return;
        }
        let only_revision = match (&advert, &self.last_advert) {
            (Some(a), Some(b)) => {
                let mut b2 = b.clone();
                b2.session_revision = a.session_revision;
                &b2 == a
            }
            _ => false,
        };
        if only_revision && !force && now - self.last_advert_at < ADVERT_MIN_INTERVAL_MS {
            return;
        }
        self.last_advert = advert.clone();
        self.last_advert_at = now;
        self.out.push(Output::Advertise(advert));
    }

    // -- upstream messages ----------------------------------------------------

    fn on_upstream_message(&mut self, msg: WireMessage, from_loopback: bool) {
        if !from_loopback && self.on_lan_handshake_frame(&msg.msg) {
            return;
        }
        match msg.msg {
            Msg::Welcome {
                session_clock_ms,
                replica,
                members,
                analysis_store,
                extra,
                ..
            } => {
                self.on_welcome(session_clock_ms, replica, members, !from_loopback, &extra);
                if !from_loopback {
                    // Only a coordinator's word counts: a LAN leader never keeps records.
                    let hosted = matches!(
                        &self.remote,
                        Some(Remote {
                            tier: ConnectionTier::Coordinator,
                            state: RemoteState::Attached { .. },
                            ..
                        })
                    );
                    self.set_analysis_store(analysis_store && hosted);
                }
            }
            Msg::AnalysisRecords { records } if !from_loopback => {
                // Empty too: it answers the fetch (nothing found), which
                // the actor waits on before asking anything else.
                if self.analysis_store {
                    self.out.push(Output::AnalysisRecords(records));
                }
            }
            Msg::Refuse { .. } | Msg::Bye { .. } if from_loopback => {
                self.log("warn", "own room refused the loopback; re-attaching");
                self.attach_loopback();
            }
            Msg::Refuse { reason, message } => {
                self.log("warn", format!("refused: {reason:?}: {message}"));
                if reason == RefuseReason::Unauthorised
                    && matches!(
                        self.remote,
                        Some(Remote {
                            tier: ConnectionTier::Lan,
                            ..
                        })
                    )
                {
                    // Our keys differ (a password changed somewhere): don't
                    // hammer it, and let the election look elsewhere.
                    self.reject_lan_leader("it rejected our proof");
                    return;
                }
                let on_coordinator = matches!(
                    self.remote,
                    Some(Remote {
                        tier: ConnectionTier::Coordinator,
                        ..
                    })
                );
                if reason == RefuseReason::LoginRejected
                    && on_coordinator
                    && self.cfg.auth.coordinator_psk.is_none()
                {
                    self.on_login_rejected(&message);
                }
                let attempt_bump = if matches!(
                    reason,
                    RefuseReason::Unauthorised | RefuseReason::LoginRejected
                ) {
                    4
                } else {
                    0
                };
                if let Some(r) = &mut self.remote {
                    if let RemoteState::Handshaking { attempt, .. } = &mut r.state {
                        *attempt += attempt_bump;
                    }
                }
                if let Some(peer) = self.remote.as_ref().and_then(|r| match &r.state {
                    RemoteState::Handshaking { peer, .. } | RemoteState::Attached { peer } => {
                        Some(peer.clone())
                    }
                    _ => None,
                }) {
                    self.out.push(Output::Disconnect { peer });
                }
                self.on_upstream_lost(Some(format!("{reason:?}: {message}")));
            }
            Msg::Bye { reason } => {
                self.log("info", format!("upstream said bye: {reason}"));
                if let Some(peer) = self.upstream_peer() {
                    self.out.push(Output::Disconnect { peer });
                }
                self.on_upstream_lost(Some(format!("bye: {reason}")));
            }
            Msg::OpAck { op_id, revision } => self.on_op_ack(op_id, revision),
            Msg::OpReject {
                op_id,
                current_revision,
                reason,
                document,
            } => self.on_op_reject(op_id, current_revision, reason, document, from_loopback),
            Msg::OpCommitted {
                op,
                revision,
                device_id,
                op_id,
                at,
                position_ms,
            } => self.on_op_committed(op, revision, device_id, op_id, at, position_ms),
            Msg::Document { document } => self.adopt(document, DocChange::Sync),
            Msg::TransportStamp {
                device_id,
                key,
                position,
                played_ms,
                started_at,
                scrobbled,
                volume,
                renderer,
                ..
            } => {
                if device_id == self.cfg.device.id {
                    return;
                }
                self.remote_transport.renderer = renderer;
                if let Some(v) = volume {
                    self.remote_transport.volume = v.volume;
                    self.remote_transport.muted = v.muted;
                    self.remote_transport.volume_device = Some(device_id.clone());
                }
                // Another device holds this play: should it ever come to us
                // (handoff, resume, a takeover of a loaded play) it is shared.
                self.mark_shared(started_at);
                self.remote_transport.position = position.clone();
                self.remote_transport.played_ms = played_ms;
                let device_name = self
                    .devices
                    .iter()
                    .find(|d| d.id == device_id)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| device_id.clone());
                self.last_remote_stamp = Some(LastStamp {
                    device_id: device_id.clone(),
                    device_name,
                    key: key.clone(),
                    position: position.clone(),
                    played_ms,
                    started_at,
                    scrobbled,
                });
                if scrobbled {
                    if let Some(item) = self
                        .doc
                        .current
                        .clone()
                        .filter(|c| Some(c.key.as_str()) == key.as_deref())
                    {
                        self.learn_scrobbled_from_peer(&item.track, started_at, &device_id);
                    }
                }
                if let Some(r) = &mut self.resume {
                    if r.device_id == device_id {
                        // The device that was playing is back: no longer dormant.
                        self.resume = None;
                        self.out.push(Output::ResumeOffer(None));
                    }
                }
                let t = self.transport();
                self.out.push(Output::TransportChanged { transport: t });
            }
            Msg::TransportRequest { command, from } => {
                if self.held.is_some() {
                    let name = self
                        .devices
                        .iter()
                        .find(|d| d.id == from)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| from.clone());
                    self.log(
                        "debug",
                        format!("transport request {command:?} from {name}"),
                    );
                    self.out.push(Output::TransportCommand(command));
                } else {
                    self.log("debug", "transport request for a lease we do not hold");
                }
            }
            Msg::PrimeRequest { track_id, .. } => {
                if self.held.is_some() {
                    self.out.push(Output::Prime { track_id });
                }
            }
            Msg::HandoffRequest { target, .. } => {
                if self.held.is_some() {
                    self.handoff_to(target);
                }
            }
            Msg::HeartbeatAck { lease, t0, t1 } => {
                let now = self.now_local_ms();
                self.last_ping_at = now;
                self.pings_in_burst = self.pings_in_burst.saturating_add(1);
                if !from_loopback {
                    self.offset.record(ClockSample {
                        t0,
                        t1,
                        t2: t1,
                        t3: now,
                    });
                    self.provisional_offset = None;
                }
                if from_loopback && lease.owner.is_none() && self.held.is_some() {
                    self.claim(None, true);
                } else if lease.owner.is_none() && self.held.is_some() && self.playing_here() {
                    self.reclaim(from_loopback);
                } else {
                    self.on_lease_granted(lease, Some(t0), from_loopback);
                }
            }
            Msg::Heartbeat { .. } => {}
            Msg::LeaseGranted { lease, ack_of } => {
                if from_loopback && lease.owner.is_none() && self.held.is_some() {
                    // Our own room lapsed us (a long suspend); it holds nothing
                    // authoritative, so just take it back.
                    self.claim(None, true);
                } else if lease.owner.is_none() && self.held.is_some() && self.playing_here() {
                    // The room lapsed us while we kept playing (a link that
                    // stalled without closing) and nobody took over.
                    self.reclaim(from_loopback);
                } else {
                    self.on_lease_granted(lease, ack_of, from_loopback)
                }
            }
            Msg::LeaseFenced { lease, .. } => {
                if from_loopback && self.remote.is_some() && self.held.is_some() {
                    // Detached: our own room only stands in for the remote one;
                    // it cannot fence a lease it never granted.
                    self.claim(None, true);
                } else {
                    self.on_lease_fenced(lease, from_loopback)
                }
            }
            Msg::Presence { devices } => {
                self.devices = devices;
                if !from_loopback {
                    // Someone joined (or the last other device left): change
                    // pace now, not at the next beat.
                    self.sync_cadence();
                }
                if let Some(p) = &mut self.picker {
                    let present: Vec<DeviceId> =
                        self.devices.iter().map(|d| d.id.clone()).collect();
                    p.targets.retain(|(id, _)| present.contains(id));
                }
                self.emit_devices();
                if self.picker.is_some() {
                    self.emit_picker();
                }
            }
            Msg::CadenceAck { interval_ms } => {
                // Only the answer to our latest announcement counts: an
                // older one is overtaken by what is still in flight.
                if !from_loopback && self.is_connected() && interval_ms == self.cadence_announced {
                    self.cadence_acked = interval_ms;
                }
            }
            Msg::ClockPong { t0, t1, t2 } => {
                let t3 = self.now_local_ms();
                self.offset.record(ClockSample { t0, t1, t2, t3 });
                let now = (
                    self.offset.offset_ms().round(),
                    self.offset.round_trip_ms().map(|r| r.round()),
                );
                if self.last_reported_offset != Some(now) {
                    self.last_reported_offset = Some(now);
                    self.emit_connection();
                }
            }
            Msg::HandoffPickerOpen { .. } => {}
            Msg::HandoffPickerClose { from } => {
                if self.prebuffer.as_ref().map(|p| &p.from) == Some(&from) {
                    self.prebuffer = None;
                    self.out.push(Output::DiscardPreBuffer);
                }
            }
            Msg::HandoffPrepare {
                from,
                key,
                track_id,
                position_ms,
                ..
            } => {
                if self.held.is_some() {
                    return; // we're the one playing; nothing to pre-buffer
                }
                let now = self.now_local_ms();
                self.prebuffer = Some(PreBuffer {
                    from,
                    key: key.clone(),
                    since: now,
                });
                self.out.push(Output::PreBuffer {
                    key,
                    track_id,
                    position_ms,
                });
            }
            Msg::HandoffReady {
                target, key, ready, ..
            } => {
                if let Some(p) = &mut self.picker {
                    if p.key == key {
                        if let Some(t) = p.targets.iter_mut().find(|(id, _)| id == &target) {
                            t.1 = ready;
                        }
                    }
                }
                if self.picker.is_some() {
                    self.emit_picker();
                }
            }
            Msg::HandoffTakeover {
                from,
                target,
                key,
                track_id,
                position_ms,
                played_ms,
                started_at,
                scrobbled,
                lease,
                ..
            } => {
                if target != self.cfg.device.id {
                    return;
                }
                let Some(lease) = lease else { return };
                // The owner answered a pull: its position wins over the
                // fallback's.
                self.pull_since = None;
                self.pending_take = None;
                // Taken over mid-play: the play started on `from`.
                self.mark_shared(started_at);
                if scrobbled {
                    self.learn_scrobbled_from_peer(&track_id, started_at, &from);
                }
                self.prebuffer = None;
                self.lease = lease.clone();
                let now = self.now_local_ms();
                self.held = Some(HeldLease::new(lease.epoch, now));
                self.held_from_remote = !from_loopback;
                self.detached = false;
                self.stamp = Some(CurrentStamp {
                    key: Some(key.clone()),
                    track_id: Some(track_id.clone()),
                    position: PositionStamp {
                        position_ms,
                        taken_at: self.now_session_ms(),
                        rate: 1.0,
                        is_playing: true,
                    },
                    played_ms,
                    started_at,
                    scrobbled,
                    volume: None,
                    renderer: None,
                    offset: self.offset_ms(),
                });
                self.note_play_start(false);
                self.out.push(Output::TakeTransport {
                    key,
                    track_id,
                    position_ms,
                    played_ms,
                    started_at,
                    scrobbled,
                    play: true,
                });
                self.emit_lease();
                if self.resume.take().is_some() {
                    self.out.push(Output::ResumeOffer(None));
                }
            }
            Msg::ScrobbleDedupeAnswer {
                query_id,
                duplicate,
            } => {
                if let Some(ScrobbleQuery {
                    track_id,
                    started_at,
                    ..
                }) = self.scrobble_queries.remove(&query_id)
                {
                    let me = self.cfg.device.id.clone();
                    self.learn_scrobbled(&track_id, started_at, &me);
                    self.out.push(Output::Scrobble {
                        track_id,
                        started_at,
                        allowed: !duplicate,
                    });
                }
            }
            Msg::SavedQueuesSync { queues, deletions } => {
                if self.merge_saved_in(&queues, &deletions) {
                    let out = self.saved_merged_output();
                    self.out.push(out);
                }
            }
            Msg::SettingsSync { settings } => {
                let (merged, changed) = merge_settings(&self.settings, &settings);
                if changed {
                    self.settings = merged.clone();
                    self.out.push(Output::SettingsMerged(merged));
                }
            }
            Msg::StashSync { entries } => {
                let (mut merged, _) = crate::stash::merge(&self.stash, &entries);
                crate::stash::prune(&mut merged, self.clock.now_ms());
                if merged != self.stash {
                    self.stash = merged.clone();
                    self.out.push(Output::StashMerged(merged));
                }
            }
            Msg::UndoEntryShared {
                entry,
                before_revision,
                before,
            } => {
                if entry.device_id != self.cfg.device.id {
                    let sid = &self.doc.session_id;
                    let resolved_before = before.or_else(|| {
                        self.doc_history
                            .iter()
                            .rev()
                            .find(|(s, rev, _)| s == sid && *rev == before_revision)
                            .map(|(_, _, d)| (**d).clone())
                    });
                    if resolved_before.is_some() {
                        self.out.push(Output::UndoEntryReceived {
                            entry,
                            before_revision,
                            before: resolved_before,
                        });
                    }
                }
            }
            Msg::LibraryEdited {
                device_id,
                items,
                playlists,
            } => {
                if device_id != self.cfg.device.id {
                    self.out.push(Output::LibraryEditReceived {
                        from: device_id,
                        items,
                        playlists,
                    });
                }
            }
            Msg::PlaysPushed {
                batch,
                log_id,
                prev_seq,
                last_seq,
            } => self.out.push(Output::PlaysPushed {
                batch,
                log_id,
                prev_seq,
                last_seq,
            }),
            Msg::PlaysLog {
                log_id,
                after,
                plays,
            } => self.out.push(Output::PlaysReceived {
                log_id,
                after,
                plays,
            }),
            Msg::DiagnosticsRequest { request_id, from } => {
                if from != self.cfg.device.id {
                    self.out
                        .push(Output::DiagnosticsRequested { request_id, from });
                }
            }
            Msg::DiagnosticsReply {
                request_id,
                from,
                from_name,
                to,
                part,
                parts,
                text,
                declined,
                asked,
                report_grant,
            } => {
                if to == self.cfg.device.id {
                    self.out.push(Output::DiagnosticsReply(ReplyPart {
                        request_id,
                        from,
                        from_name,
                        part,
                        parts,
                        text,
                        declined,
                        asked,
                        report_grant,
                    }));
                }
            }
            Msg::Hello { .. }
            | Msg::Challenge { .. }
            | Msg::Sealed { .. }
            | Msg::Proof { .. }
            | Msg::Op { .. }
            | Msg::SyncRequest
            | Msg::LeaseHeartbeat { .. }
            | Msg::LeaseClaim { .. }
            | Msg::LeaseRelease { .. }
            | Msg::ClockPing { .. }
            | Msg::Cadence { .. }
            | Msg::HandoffRelease { .. }
            | Msg::ScrobbleDedupeQuery { .. }
            | Msg::PlaysPush { .. }
            | Msg::PlaysRequest { .. }
            | Msg::AnalysisFetch { .. }
            | Msg::AnalysisRecords { .. }
            | Msg::AnalysisUpload { .. }
            | Msg::Unknown => {}
            Msg::ScrobbleSubmitted { .. } if from_loopback => {}
            Msg::ScrobbleSubmitted {
                track_id,
                started_at,
                device_id,
            } => self.on_leader_claimed_scrobble(track_id, started_at, device_id),
        }
    }

    /// A LAN leader claimed a scrobble of its own play and waits for a
    /// member to know about it before it submits (see the room's
    /// `UnconfirmedScrobble`). Remember it and echo it back. The claim came
    /// first in the leader's room, so if we reached the same play ourselves
    /// our own verdict is "duplicate" whatever happens next: the leader
    /// submits it once it hears an echo, or asks again later and finds
    /// its own claim in whatever we announce, or judges it alone after the
    /// grace.
    fn on_leader_claimed_scrobble(
        &mut self,
        track_id: TrackRef,
        started_at: EpochMs,
        device_id: DeviceId,
    ) {
        let same = |t: &TrackRef, s: EpochMs| t == &track_id && (s - started_at).abs() < 1000.0;
        self.learn_scrobbled(&track_id, started_at, &device_id);
        let mut ours: Vec<(TrackRef, EpochMs)> = vec![];
        self.deferred_scrobbles.retain(|d| {
            let hit = same(&d.track_id, d.started_at);
            if hit {
                ours.push((d.track_id.clone(), d.started_at));
            }
            !hit
        });
        self.scrobble_queries.retain(|_, q| {
            let hit = same(&q.track_id, q.started_at);
            if hit {
                ours.push((q.track_id.clone(), q.started_at));
            }
            !hit
        });
        for (track_id, started_at) in ours {
            self.out.push(Output::Scrobble {
                track_id,
                started_at,
                allowed: false,
            });
        }
        self.upstream_send(Msg::ScrobbleSubmitted {
            track_id,
            started_at,
            device_id,
        });
    }

    fn on_welcome(
        &mut self,
        session_clock_ms: EpochMs,
        replica: Option<ReplicaState>,
        members: Vec<DeviceInfo>,
        remote: bool,
        extra: &Extra,
    ) {
        let now = self.now_local_ms();
        if remote {
            match &mut self.remote {
                Some(Remote { state, .. }) if matches!(state, RemoteState::Handshaking { .. }) => {
                    if let RemoteState::Handshaking { peer, .. } = state {
                        let peer = peer.clone();
                        *state = RemoteState::Attached { peer };
                    }
                }
                _ => return, // a stray welcome from a socket we no longer follow
            }
        }
        let via_coordinator = remote
            && matches!(
                &self.remote,
                Some(Remote {
                    tier: ConnectionTier::Coordinator,
                    ..
                })
            );
        // Followed a LAN leader while a coordinator is configured: it carries
        // the LAN session back; we adopt the coordinator's word when we get
        // there, filing and replaying nothing.
        let deferred = remote && via_coordinator && self.lan_deferred;
        if remote && !via_coordinator {
            if let Some(l) = self.remote.as_ref().and_then(|r| r.leader.clone()) {
                self.lan_strikes.remove(&l);
                // It proved the key, and so did everyone it admitted.
                self.lan_proven.insert(l);
            }
            let me = self.cfg.device.id.clone();
            self.lan_proven
                .extend(members.iter().map(|m| m.id.clone()).filter(|id| id != &me));
            if self.coordinator_target().is_some() {
                self.lan_deferred = true;
            }
        }
        if via_coordinator {
            self.lan_deferred = false;
        }
        self.upstream_ready = true;
        self.last_error = None;
        if via_coordinator {
            // Only the coordinator itself clears its failure count: a LAN
            // welcome must not make the next election try it again at once
            // (that flaps between the LAN room and a dead coordinator).
            self.coordinator_failures = 0;
        }
        let uc = extra
            .get(WELCOME_UNCHANGED_KEY)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let accepted_cadence = extra
            .get(HELLO_CADENCE_KEY)
            .and_then(|v| v.as_f64())
            .unwrap_or(PING_INTERVAL_MS);
        let alone_after_join = !members.iter().any(|d| d.id != self.cfg.device.id);
        if remote {
            // Provisional offset from the welcome; real pings/heartbeats replace it.
            self.offset.reset();
            self.provisional_offset = Some(session_clock_ms - now);
            self.pings_in_burst = if alone_after_join || self.held.is_some() {
                PING_BURST
            } else {
                0
            };
            self.last_ping_at = now;
            self.cadence_announced = accepted_cadence;
            self.cadence_acked = accepted_cadence;
            if let Some(h) = &mut self.held {
                h.reset_window();
            }
            if !alone_after_join {
                self.send_ping();
            }
            self.rebase_stamp();
            self.restamp_on_grant = self.held.is_some().then_some(false);
            // While cut off our own room granted us its own epoch. This room
            // only knows the one we held here: speak it again, or every stamp
            // and op sent before the claim is answered gets us fenced, and we
            // stop playing under a lease that still names us.
            if let (Some(h), Some(epoch)) = (&mut self.held, self.held_remote_epoch) {
                h.epoch = epoch;
            }
            // Say goodbye to anyone we were serving: they'll re-elect.
            let inbound: Vec<PeerId> = std::mem::take(&mut self.inbound);
            for p in inbound {
                let bye = self.room.seal_for(
                    &p,
                    WireMessage::new(Msg::Bye {
                        reason: "joined a coordinator".into(),
                    }),
                );
                self.out.push(Output::WireOut {
                    peer: p.clone(),
                    msg: bye,
                });
                self.out.push(Output::Disconnect { peer: p.clone() });
                let outs = self.room.handle(RoomInput::Disconnected(p));
                self.process_room_outputs(outs);
            }
        }
        self.devices = members;

        // -- reconcile --------------------------------------------------------
        let previous = self.doc.clone();
        let hello_doc = if remote { self.hello_doc.take() } else { None };
        let hello_hashes = if remote {
            self.hello_hashes.take()
        } else {
            None
        };
        let doc_unchanged = (uc & UC_DOCUMENT) != 0;
        let sq_unchanged = (uc & UC_SAVED_QUEUES) != 0;
        let set_unchanged = (uc & UC_SETTINGS) != 0;
        let st_unchanged = (uc & UC_STASH) != 0;
        let sc_unchanged = (uc & UC_SCROBBLES) != 0;
        let room_doc = if doc_unchanged {
            let mut d = hello_doc.unwrap_or_else(|| self.doc.clone());
            if let Some(rep) = &replica {
                d.transport = rep.document.transport.clone();
                d.revision = rep.document.revision;
            }
            Some(d)
        } else {
            replica.as_ref().map(|r| r.document.clone())
        };
        let room_trivial = !doc_unchanged
            && room_doc
                .as_ref()
                .map(|d| doc_is_trivial(d) && d.revision == 0)
                .unwrap_or(true);
        let room_rev = room_doc.as_ref().map(|d| d.revision).unwrap_or(0);
        self.pending.clear();
        if let Some(f) = self.fenced.take() {
            // Still in our document but never in a room: offline changes.
            self.unsynced.extend(f.ops);
        }
        if room_trivial {
            if !doc_is_trivial(&self.doc) {
                let doc = self.doc.clone();
                self.confirmed = self.doc.clone();
                let base = room_rev;
                self.submit_at(
                    SessionOp::Replace {
                        document: doc,
                        start_position_ms: 0,
                    },
                    base,
                );
            } else if let Some(rd) = &room_doc {
                self.adopt(rd.clone(), DocChange::Sync);
            }
            self.unsynced.clear();
            self.unsynced_overflow = false;
        } else {
            let rd = room_doc.clone().expect("non-trivial room has a document");
            let fast_forward = remote
                && self
                    .sync_base
                    .as_ref()
                    .map(|b| b.session_id == rd.session_id && b.revision == rd.revision)
                    .unwrap_or(false);
            let behind = remote
                && self.unsynced.is_empty()
                && !self.unsynced_overflow
                && rd.session_id == self.doc.session_id
                && self.doc.revision <= rd.revision;
            if !remote {
                // Our own room mirrors us; nothing to reconcile.
                self.confirmed = self.doc.clone();
            } else if deferred {
                self.adopt(rd.clone(), DocChange::Sync);
                self.unsynced.clear();
                self.unsynced_overflow = false;
            } else if fast_forward {
                if self.unsynced_overflow {
                    let doc = self.doc.clone();
                    self.confirmed = rd.clone();
                    self.doc = rd.clone();
                    self.submit_at(
                        SessionOp::Replace {
                            document: doc,
                            start_position_ms: 0,
                        },
                        rd.revision,
                    );
                } else {
                    let ops: Vec<PendingOp> = std::mem::take(&mut self.unsynced);
                    self.confirmed = rd.clone();
                    self.doc = rd.clone();
                    for p in ops {
                        self.resubmit(p);
                    }
                }
                self.unsynced.clear();
                self.unsynced_overflow = false;
                if !same_session_state(&previous, &self.doc) {
                    let d = self.doc.clone();
                    self.out.push(Output::DocumentChanged {
                        document: d,
                        cause: DocChange::Sync,
                        start_position_ms: 0,
                    });
                }
            } else {
                let file =
                    !behind && !doc_is_trivial(&previous) && !same_session_state(&previous, &rd);
                self.adopt(rd.clone(), DocChange::Sync);
                if file {
                    self.out.push(Output::FilePreviousStateAsSavedQueue {
                        document: previous.clone(),
                        reason: "session moved on while this device was away".into(),
                    });
                }
                self.unsynced.clear();
                self.unsynced_overflow = false;
            }
        }
        if self.records_sync_base() {
            self.sync_base = Some(SyncPoint {
                session_id: self.doc.session_id.clone(),
                revision: self.confirmed.revision,
            });
        }

        // -- lease and resume -------------------------------------------------
        if let Some(rep) = &replica {
            self.lease = rep.transport_lease.clone();
            self.remote_transport = rep.document.transport.clone();
            self.remote_transport.lease = self.lease.clone();
            // The room's transport (the owner's position and volume) shows at
            // once, not only from the owner's next stamp.
            let t = self.transport();
            self.out.push(Output::TransportChanged { transport: t });
            if let Some(stamp) = &rep.last_stamp {
                if stamp.device_id != self.cfg.device.id {
                    self.last_remote_stamp = Some(stamp.clone());
                    self.mark_shared(stamp.started_at);
                }
            }
            let mut room_scrobbles: Vec<(TrackRef, u64)> = Vec::new();
            if !sc_unchanged {
                room_scrobbles.reserve(rep.scrobbles.len());
                for r in &rep.scrobbles {
                    self.learn_scrobbled(&r.track_id, r.started_at, &r.device_id);
                    room_scrobbles.push((r.track_id.clone(), r.started_at.round() as u64));
                }
            }
            let last_seen = rep
                .last_stamp
                .as_ref()
                .and_then(|s| rep.device_last_seen(&s.device_id));
            self.maybe_offer_resume(last_seen);
            if !sq_unchanged && self.merge_saved_in(&rep.saved_queues, &rep.saved_queue_deletions) {
                let out = self.saved_merged_output();
                self.out.push(out);
            }
            if !set_unchanged {
                let (merged, changed) = merge_settings(&self.settings, &rep.settings);
                if changed {
                    self.settings = merged.clone();
                    self.out.push(Output::SettingsMerged(merged));
                }
            }
            if !st_unchanged {
                let (mut merged, _) = crate::stash::merge(&self.stash, &rep.stash);
                crate::stash::prune(&mut merged, self.clock.now_ms());
                if merged != self.stash {
                    self.stash = merged.clone();
                    self.out.push(Output::StashMerged(merged));
                }
            }
            if remote {
                let now = self.now_session_ms();
                let sq_dirty_in_flight = hello_hashes.is_some_and(|h| {
                    hash_saved_queues(&self.saved_queues, &self.saved_queue_deletions) != h[1]
                });
                let set_dirty_in_flight =
                    hello_hashes.is_some_and(|h| hash_settings(&self.settings) != h[2]);
                let st_dirty_in_flight =
                    hello_hashes.is_some_and(|h| hash_stash(&self.stash) != h[3]);
                if sq_unchanged && sq_dirty_in_flight {
                    let msg = self.saved_sync_msg();
                    self.upstream_send(msg);
                } else if !sq_unchanged {
                    let (_, _, ours_has_more) = merge_saved_sets(
                        SavedSet::new(&rep.saved_queues, &rep.saved_queue_deletions),
                        SavedSet::new(&self.saved_queues, &self.saved_queue_deletions),
                        now,
                    );
                    if ours_has_more {
                        let msg = self.saved_sync_msg();
                        self.upstream_send(msg);
                    }
                }
                if set_unchanged && set_dirty_in_flight {
                    if !self.settings.is_empty() {
                        self.upstream_send(Msg::SettingsSync {
                            settings: self.settings.clone(),
                        });
                    }
                } else if !set_unchanged {
                    let (_, ours_has_more) = merge_settings(&rep.settings, &self.settings);
                    if ours_has_more {
                        let delta: Vec<Setting> = self
                            .settings
                            .iter()
                            .filter(|s| rep.settings.iter().find(|r| r.key == s.key) != Some(*s))
                            .cloned()
                            .collect();
                        if !delta.is_empty() {
                            self.upstream_send(Msg::SettingsSync { settings: delta });
                        }
                    }
                }
                if st_unchanged && st_dirty_in_flight {
                    if !self.stash.is_empty() {
                        self.upstream_send(Msg::StashSync {
                            entries: self.stash.clone(),
                        });
                    }
                } else if !st_unchanged {
                    let (_, ours_has_more) = crate::stash::merge(&rep.stash, &self.stash);
                    if ours_has_more {
                        let delta: Vec<StashEntry> = self
                            .stash
                            .iter()
                            .filter(|e| {
                                rep.stash.iter().find(|r| r.entry_id == e.entry_id) != Some(*e)
                            })
                            .cloned()
                            .collect();
                        if !delta.is_empty() {
                            self.upstream_send(Msg::StashSync { entries: delta });
                        }
                    }
                }
            }
            // A takeover from an earlier link is answered there or never.
            self.takeover_in_flight = false;
            if self.held.is_some() {
                let expected = if remote { self.held_remote_epoch } else { None };
                // Playing here under a lease taken while cut off (pressed
                // play before the room answered, or kept playing through an
                // outage) while the room's owner paused before our last
                // play: ours is the newer word, so take the transport over.
                // A plain claim would
                // be refused and stop the music here, leaving nothing playing
                // anywhere and later presses steering the paused device.
                let take_over = remote && self.playing_here() && self.owner_paused_before_us(rep);
                self.takeover_in_flight = take_over;
                self.claim(expected, !remote || take_over);
            }
            if remote {
                let unreported = std::mem::take(&mut self.unreported_scrobbles);
                for (track_id, started_at) in unreported {
                    let device_id = self.cfg.device.id.clone();
                    self.upstream_send(Msg::ScrobbleSubmitted {
                        track_id,
                        started_at,
                        device_id,
                    });
                }
                if !sc_unchanged {
                    self.announce_known_scrobbles(&room_scrobbles);
                }
                self.flush_deferred();
            }
        } else {
            if remote
                && (!self.saved_queues.is_empty()
                    || self.saved_queue_deletions != SavedQueueDeletions::default()
                    || !self.settings.is_empty()
                    || !self.stash.is_empty())
            {
                let msg = self.saved_sync_msg();
                self.upstream_send(msg);
                let s = self.settings.clone();
                self.upstream_send(Msg::SettingsSync { settings: s });
                if !self.stash.is_empty() {
                    let entries = self.stash.clone();
                    self.upstream_send(Msg::StashSync { entries });
                }
            }
            if self.held.is_some() {
                let expected = if remote { self.held_remote_epoch } else { None };
                self.claim(expected, !remote);
            }
            if remote {
                let unreported = std::mem::take(&mut self.unreported_scrobbles);
                for (track_id, started_at) in unreported {
                    let device_id = self.cfg.device.id.clone();
                    self.upstream_send(Msg::ScrobbleSubmitted {
                        track_id,
                        started_at,
                        device_id,
                    });
                }
                self.announce_known_scrobbles(&[]);
                self.flush_deferred();
            }
        }
        self.emit_devices();
        self.emit_connection();
        self.maybe_advertise(true);
    }

    // -- ops -----------------------------------------------------------------

    fn next_op_id(&mut self) -> String {
        self.op_counter += 1;
        format!(
            "{}-{}-{}",
            self.cfg.device.id, self.op_nonce, self.op_counter
        )
    }

    fn on_local_op(&mut self, op: SessionOp) {
        let op = op.within_caps(&self.doc);
        let base = self.doc.revision;
        let op_id = self.next_op_id();
        let at = self.now_session_ms();
        let position_ms = self.local_position();
        let ctx = op_context(&op_id, at, position_ms);
        self.last_local_effects = None;
        match apply_op_with_effects(
            self.reducer.as_ref(),
            &self.doc,
            &op,
            &ctx,
            base.saturating_add(1),
        ) {
            Ok((next, effects)) => {
                self.last_local_effects = Some(effects);
                self.doc = next;
                let d = self.doc.clone();
                self.out.push(Output::DocumentChanged {
                    document: d,
                    cause: DocChange::Local,
                    start_position_ms: op.start_position_ms(),
                });
                if let SessionOp::MoveQueueItem { key, .. } = &op {
                    if self.moved.len() >= 256 {
                        self.moved.clear();
                    }
                    self.moved.insert(key.clone(), self.op_counter);
                }
                self.last_clean_op_base = if self.pending.is_empty()
                    && self.fenced.is_none()
                    && base == self.confirmed.revision
                {
                    Some((self.confirmed.session_id.clone(), base))
                } else {
                    None
                };
                self.send_op(
                    PendingOp {
                        op_id,
                        op,
                        at,
                        position_ms,
                    },
                    base,
                );
            }
            Err(e) => self.log("debug", format!("local op not applicable: {e}")),
        }
    }

    fn local_position(&self) -> Ms {
        match &self.stamp {
            Some(s) if self.held.is_some() => extrapolate(&s.position, self.now_session_ms()),
            _ => 0,
        }
    }

    /// Apply `op` to the live document at the next revision and send it.
    fn submit_at(&mut self, op: SessionOp, base: u32) {
        let op_id = self.next_op_id();
        let at = self.now_session_ms();
        let position_ms = self.local_position();
        self.resubmit_at(
            PendingOp {
                op_id,
                op,
                at,
                position_ms,
            },
            base,
        );
    }

    /// Re-send a pending op with its original id, time and position (keys
    /// and timestamps stay stable) against the current revision.
    fn resubmit(&mut self, p: PendingOp) {
        let base = self.doc.revision;
        self.resubmit_at(p, base);
    }

    fn resubmit_at(&mut self, p: PendingOp, base: u32) {
        let ctx = op_context(&p.op_id, p.at, p.position_ms);
        match apply_op(
            self.reducer.as_ref(),
            &self.doc,
            &p.op,
            &ctx,
            base.saturating_add(1),
        ) {
            Ok(next) => self.doc = next,
            Err(e) => {
                self.log("debug", format!("op not applicable: {e}"));
                return;
            }
        }
        self.send_op(p, base);
    }

    fn send_op(&mut self, p: PendingOp, base: u32) {
        if let Some(f) = &mut self.fenced {
            // Until the lease is settled: it goes with the held ones, in order.
            f.ops.push(p);
            return;
        }
        let epoch = if p.op.is_owner_op() {
            self.held.as_ref().map(|h| h.epoch)
        } else {
            None
        };
        let device_id = self.cfg.device.id.clone();
        let msg = Msg::Op {
            base_revision: base,
            op: p.op.clone(),
            device_id,
            op_id: p.op_id.clone(),
            epoch,
            at: p.at,
            position_ms: p.position_ms,
        };
        self.pending.push_back(p);
        self.upstream_send(msg);
    }

    /// Forget the optimistic ops but keep them around for a late ack.
    fn abandon_pending(&mut self) {
        for p in self.pending.drain(..) {
            self.abandoned.push_back(p);
        }
        while self.abandoned.len() > 64 {
            self.abandoned.pop_front();
        }
    }

    fn on_op_ack(&mut self, op_id: String, revision: u32) {
        self.replays.remove(&op_id);
        if let Some(f) = &mut self.fenced {
            if let Some(pos) = f.ops.iter().position(|p| p.op_id == op_id) {
                // Chained after the fenced one, yet its base matched (someone
                // else's op moved the room): it is in the session now, and
                // already in our document. Never replay it.
                let p = f.ops.remove(pos);
                if pos < f.sent {
                    f.sent -= 1;
                }
                let ctx = op_context(&p.op_id, p.at, p.position_ms);
                match apply_op(
                    self.reducer.as_ref(),
                    &self.confirmed,
                    &p.op,
                    &ctx,
                    revision,
                ) {
                    Ok(next) => {
                        self.confirmed = next;
                        if self.records_sync_base() {
                            self.sync_base = Some(SyncPoint {
                                session_id: self.confirmed.session_id.clone(),
                                revision,
                            });
                        }
                    }
                    Err(_) => self.upstream_send(Msg::SyncRequest),
                }
                return;
            }
        }
        let Some(pos) = self.pending.iter().position(|p| p.op_id == op_id) else {
            // A rolled-back op the room accepted anyway: it is now part of the
            // session, so apply it exactly like anyone else's commit.
            if let Some(pos) = self.abandoned.iter().position(|p| p.op_id == op_id) {
                let p = self.abandoned.remove(pos).expect("position exists");
                let me = self.cfg.device.id.clone();
                self.on_op_committed(p.op, revision, me, p.op_id, p.at, p.position_ms);
            }
            return;
        };
        let p = self.pending.remove(pos).expect("position exists");
        let ctx = op_context(&p.op_id, p.at, p.position_ms);
        match apply_op(
            self.reducer.as_ref(),
            &self.confirmed,
            &p.op,
            &ctx,
            revision,
        ) {
            Ok(next) => self.confirmed = next,
            Err(_) => {
                // Should not happen (same op, same base); resync to be safe.
                self.upstream_send(Msg::SyncRequest);
            }
        }
        if self.pending.is_empty() && self.doc.revision != self.confirmed.revision {
            self.doc.revision = self.confirmed.revision;
            self.doc.updated_at = self.confirmed.updated_at;
        }
        if self.records_sync_base() {
            self.sync_base = Some(SyncPoint {
                session_id: self.doc.session_id.clone(),
                revision,
            });
        } else if self.sync_base.is_some() && !self.lan_follower_of_stopgap() {
            if self.unsynced.len() >= UNSYNCED_CAP {
                self.unsynced_overflow = true;
                self.unsynced.clear();
            } else if !self.unsynced_overflow {
                self.unsynced.push(p);
            }
        }
        self.maybe_advertise(false);
    }

    fn on_op_reject(
        &mut self,
        op_id: String,
        current_revision: u32,
        reason: RejectReason,
        document: SessionDocument,
        from_loopback: bool,
    ) {
        let Some(rejected) = self.pending.iter().find(|p| p.op_id == op_id).cloned() else {
            // One we rolled back already: the room's refusal is final, so a
            // keyed queue edit goes again on the document as it now stands.
            if reason == RejectReason::Stale {
                if let Some(pos) = self.abandoned.iter().position(|p| p.op_id == op_id) {
                    let p = self.abandoned.remove(pos).expect("position exists");
                    self.replay(p);
                }
            }
            self.replays.remove(&op_id);
            return;
        };
        let previous = self.doc.clone();
        self.log(
            "info",
            format!(
                "op {op_id} rejected: {reason:?} at room revision {current_revision} (ours {}): {}",
                previous.revision,
                rejected.op.summary()
            ),
        );
        let had_unsynced = !self.unsynced.is_empty() || self.unsynced_overflow;
        if reason == RejectReason::Fenced && self.held.is_some() {
            // The room's `LeaseFenced` comes next and decides: a lease that
            // only lapsed is reclaimed and these go again under it. Until
            // then the queue stays as we have it, so the music does not jump
            // back to the room's track. The rejected op leads `pending`
            // (answers come in order), and every op chained after it is
            // refused too: the room's revision did not move.
            let ops: Vec<PendingOp> = self.pending.drain(..).collect();
            let had_unsynced = had_unsynced || self.fenced.as_ref().is_some_and(|f| f.had_unsynced);
            let mut all = self.fenced.take().map(|f| f.ops).unwrap_or_default();
            all.extend(ops);
            self.fenced = Some(FencedOps {
                sent: all.len(),
                ops: all,
                from_loopback,
                had_unsynced,
            });
            self.confirmed = document;
            self.confirmed.revision = current_revision;
            if self.records_sync_base() {
                self.sync_base = Some(SyncPoint {
                    session_id: self.confirmed.session_id.clone(),
                    revision: current_revision,
                });
            }
            // `unsynced` stays until the lease is settled: a replay adds to
            // it, a rollback ends it.
            self.replays.remove(&op_id);
            return;
        }
        // Ops after the rejected one were chained on a base the room never
        // saw; the room may still accept them if the revisions line up (each
        // is answered on its own, and replayed then if refused).
        self.abandon_pending();
        self.confirmed = document.clone();
        self.doc = document;
        self.doc.revision = current_revision;
        let d = self.doc.clone();
        self.out.push(Output::DocumentChanged {
            document: d,
            cause: DocChange::Rollback,
            start_position_ms: 0,
        });
        if self.records_sync_base() {
            self.sync_base = Some(SyncPoint {
                session_id: self.doc.session_id.clone(),
                revision: current_revision,
            });
        }
        if had_unsynced && !doc_is_trivial(&previous) && !same_session_state(&previous, &self.doc) {
            self.out.push(Output::FilePreviousStateAsSavedQueue {
                document: previous,
                reason: "offline changes could not be replayed".into(),
            });
        }
        self.unsynced.clear();
        self.unsynced_overflow = false;
        if reason == RejectReason::Fenced {
            self.lose_lease();
        }
        if reason == RejectReason::Stale {
            self.abandoned.retain(|p| p.op_id != op_id);
            self.replay(rejected);
        }
        self.replays.remove(&op_id);
    }

    /// The lease came back to us: replay the fenced ops on the room's
    /// document under the new epoch. Nothing changes here when they land
    /// where we already are.
    fn replay_fenced(&mut self) {
        let Some(f) = self.fenced.take() else {
            return;
        };
        let previous = self.doc.clone();
        self.doc = self.confirmed.clone();
        for p in f.ops {
            self.resubmit(p);
        }
        if !same_session_state(&previous, &self.doc) {
            let d = self.doc.clone();
            self.out.push(Output::DocumentChanged {
                document: d,
                cause: DocChange::Sync,
                start_position_ms: 0,
            });
        }
    }

    /// The lease is gone (another device holds it, or we let it go): the
    /// fenced ops are final, so fall back to the room's document as a plain
    /// fenced op would have at once.
    fn roll_back_fenced(&mut self) {
        let Some(f) = self.fenced.take() else {
            return;
        };
        let previous = self.doc.clone();
        self.doc = self.confirmed.clone();
        let d = self.doc.clone();
        self.out.push(Output::DocumentChanged {
            document: d,
            cause: DocChange::Rollback,
            start_position_ms: 0,
        });
        if f.had_unsynced && !doc_is_trivial(&previous) && !same_session_state(&previous, &self.doc)
        {
            self.out.push(Output::FilePreviousStateAsSavedQueue {
                document: previous,
                reason: "offline changes could not be replayed".into(),
            });
        }
        self.unsynced.clear();
        self.unsynced_overflow = false;
        // Queue edits the room refused go again on its document, as after a
        // stale refusal; ops made since it never saw go as made.
        let mut ops = f.ops;
        let unsent = ops.split_off(f.sent.min(ops.len()));
        for p in ops {
            self.replay(p);
        }
        for p in unsent {
            self.resubmit(p);
        }
    }

    /// Submit a keyed queue edit the room refused (see
    /// [`SessionOp::replays_after_conflict`]) again, on the document as it now
    /// stands, under a fresh id. Only edits still meaning what they did go: a
    /// removal keeps the keys that are still to come (one that became current
    /// meanwhile is not skipped), and an edit goes at most [`MAX_REPLAYS`]
    /// times.
    fn replay(&mut self, p: PendingOp) {
        if !p.op.replays_after_conflict() {
            return;
        }
        let attempt = self.replays.remove(&p.op_id).unwrap_or(0) + 1;
        if attempt > MAX_REPLAYS {
            self.log(
                "info",
                format!("op {} dropped after {MAX_REPLAYS} replays", p.op_id),
            );
            return;
        }
        let op = match p.op {
            SessionOp::MoveQueueItem { ref key, .. } => {
                // Dragged again since: the later drop is what the user wants.
                let counter = p
                    .op_id
                    .rsplit('-')
                    .next()
                    .and_then(|c| c.parse::<u32>().ok());
                if matches!((counter, self.moved.get(key)), (Some(c), Some(&last)) if last > c) {
                    return;
                }
                p.op
            }
            SessionOp::RemoveQueueItems { keys } => {
                let to_come: BTreeSet<&str> =
                    self.doc.upcoming.iter().map(|i| i.key.as_str()).collect();
                let keys: Vec<QueueKey> = keys
                    .into_iter()
                    .filter(|k| to_come.contains(k.as_str()))
                    .collect();
                if keys.is_empty() {
                    return;
                }
                SessionOp::RemoveQueueItems { keys }
            }
            op => op,
        };
        let before = self.pending.len();
        self.on_local_op(op);
        if self.pending.len() > before {
            if let Some(new) = self.pending.back() {
                if self.replays.len() >= 64 {
                    self.replays.clear();
                }
                self.replays.insert(new.op_id.clone(), attempt);
            }
        }
    }

    fn on_op_committed(
        &mut self,
        op: SessionOp,
        revision: u32,
        device_id: DeviceId,
        op_id: String,
        at: EpochMs,
        position_ms: Ms,
    ) {
        if device_id == self.cfg.device.id && self.pending.iter().any(|p| p.op_id == op_id) {
            return;
        }
        self.abandoned.retain(|p| p.op_id != op_id);
        if revision <= self.confirmed.revision {
            // Already incorporated (a full document arrived first). Revisions
            // are monotonic, so this can only be a duplicate or a late frame.
            return;
        }
        self.last_clean_op_base = None;
        if revision > self.confirmed.revision.saturating_add(1) {
            self.log(
                "warn",
                format!(
                    "commit gap: at {} got {revision}; resyncing",
                    self.confirmed.revision
                ),
            );
            self.upstream_send(Msg::SyncRequest);
            return;
        }
        if !self.pending.is_empty() {
            // Ours are probably stale now; roll back so one press = one skip.
            // The room may still accept a chained one, hence "abandoned"
            // (keyed queue edits it refuses are replayed then, on_op_reject).
            self.abandon_pending();
            self.doc = self.confirmed.clone();
        }
        let at = if at > 0.0 { at } else { self.now_session_ms() };
        let ctx = op_context(&op_id, at, position_ms);
        // A restored queue starts where it was saved; the entry is read before the op
        // replaces the set.
        let load_at = match &op {
            SessionOp::PlayContext { args, .. } => args.start_position_ms,
            SessionOp::RestoreSavedQueue { id, .. } => self
                .confirmed
                .saved_queues
                .iter()
                .find(|q| q.id == *id)
                .map(|q| q.position_ms),
            _ => None,
        };
        match apply_op(self.reducer.as_ref(), &self.confirmed, &op, &ctx, revision) {
            Ok(next) => {
                // Keep a short ring buffer of pre-op documents only when peers
                // are present, keyed by `(session_id, revision)`, so remote
                // `UndoEntryShared { before: None }` can reconstruct `before`
                // locally without cloning on solo skips or colliding across sessions.
                if !self.alone_in_room() {
                    if self.doc_history.len() >= 16 {
                        self.doc_history.pop_front();
                    }
                    self.doc_history.push_back((
                        self.confirmed.session_id.clone(),
                        self.confirmed.revision,
                        Arc::new(self.confirmed.clone()),
                    ));
                }
                self.confirmed = next;
                self.doc = self.confirmed.clone();
                self.resume_load_ms = load_at.filter(|position| *position > 0);
                let d = self.doc.clone();
                self.out.push(Output::DocumentChanged {
                    document: d,
                    cause: DocChange::Remote,
                    start_position_ms: op.start_position_ms(),
                });
                if self.records_sync_base() {
                    self.sync_base = Some(SyncPoint {
                        session_id: self.doc.session_id.clone(),
                        revision,
                    });
                } else if self.remote.is_none()
                    && self.sync_base.is_some()
                    && device_id != self.cfg.device.id
                {
                    // Someone else's op landed in our own room (we serve the
                    // LAN): our own op log no longer reproduces this state, so
                    // the next fast-forward pushes the whole document.
                    self.unsynced_overflow = true;
                    self.unsynced.clear();
                }
            }
            Err(e) => {
                self.log(
                    "warn",
                    format!("could not apply committed op {op_id}: {e}; resyncing"),
                );
                self.upstream_send(Msg::SyncRequest);
            }
        }
        if self.picker.is_some() && op.changes_current() {
            self.reprepare_picker();
        }
        self.maybe_advertise(false);
    }

    fn adopt(&mut self, document: SessionDocument, cause: DocChange) {
        if self.doc.session_id != document.session_id {
            self.doc_history.clear();
        }
        self.last_clean_op_base = None;
        self.pending.clear();
        self.abandoned.clear();
        self.confirmed = document.clone();
        self.doc = document;
        let d = self.doc.clone();
        self.out.push(Output::DocumentChanged {
            document: d,
            cause,
            start_position_ms: 0,
        });
        if self.records_sync_base() {
            self.sync_base = Some(SyncPoint {
                session_id: self.doc.session_id.clone(),
                revision: self.doc.revision,
            });
        }
        self.maybe_advertise(false);
    }

    // -- lease ----------------------------------------------------------------

    /// "X was playing Y · Resume here": dormant, only when nobody holds the
    /// lease and the last stamp came from someone else for what is current.
    fn maybe_offer_resume(&mut self, last_seen: Option<EpochMs>) {
        let live_owner = if self.lease.expires_at > self.now_session_ms() {
            self.lease.owner.clone()
        } else {
            None
        };
        if live_owner.is_some() || self.held.is_some() {
            return;
        }
        let (Some(take), Some(stamp)) = (self.take_from_last_stamp(), &self.last_remote_stamp)
        else {
            return;
        };
        let draft = ResumeOfferDraft {
            device_id: stamp.device_id.clone(),
            device_name: stamp.device_name.clone(),
            key: take.key,
            track_id: take.track_id,
            position_ms: take.position_ms,
            played_ms: take.played_ms,
            started_at: take.started_at,
            scrobbled: take.scrobbled,
            last_seen: last_seen.unwrap_or(stamp.position.taken_at),
        };
        if self.resume.as_ref() != Some(&draft) {
            self.resume = Some(draft.clone());
            self.out.push(Output::ResumeOffer(Some(draft)));
        }
    }

    /// Send a lease claim, stamping it so the answer can be credited.
    fn claim(&mut self, epoch_expected: Option<u32>, takeover: bool) {
        let now = self.now_local_ms();
        let window = self.heartbeat_window();
        if let Some(h) = &mut self.held {
            h.sent(now, window);
        }
        self.upstream_send(Msg::LeaseClaim {
            epoch_expected,
            takeover,
            sent_at: now,
        });
    }

    fn on_lease_granted(
        &mut self,
        lease: TransportLease,
        ack_of: Option<EpochMs>,
        from_loopback: bool,
    ) {
        let now = self.now_local_ms();
        let mine = lease.owner.as_deref() == Some(self.cfg.device.id.as_str());
        if !from_loopback {
            self.takeover_in_flight = false;
        }
        if mine && self.held.is_none() {
            // A claim still in flight when we let go (a reclaim the room
            // fenced us out of first, a stop): give the lease straight back
            // rather than hold it with nothing playing.
            let stale = matches!((ack_of, self.let_go_at), (Some(t), Some(g)) if t < g);
            if stale {
                self.given_back = Some(lease.epoch);
                self.upstream_send(Msg::LeaseRelease { epoch: lease.epoch });
                return;
            }
            if self.given_back == Some(lease.epoch) {
                if ack_of.is_some() {
                    // A claim made since (play after a stop), renewed under
                    // the epoch we are giving back: our release frees it
                    // next, so ask again for a fresh one.
                    self.claim(None, false);
                }
                return;
            }
        }
        if self.given_back.is_some_and(|e| e != lease.epoch) {
            self.given_back = None;
        }
        self.lease = lease.clone();
        self.remote_transport.lease = lease.clone();
        if mine {
            self.pull_since = None;
            self.held_from_remote = !from_loopback;
            match &mut self.held {
                Some(h) => {
                    if h.epoch != lease.epoch {
                        // A fresh grant (takeover, reclaim): the room vouched for us just now.
                        h.epoch = lease.epoch;
                        h.acked(ack_of.unwrap_or(now));
                    } else if let Some(t) = ack_of {
                        h.acked(t);
                    }
                }
                None => self.held = Some(HeldLease::new(lease.epoch, ack_of.unwrap_or(now))),
            }
            if self.is_connected() {
                // Only the remote room's word ends detachment; our own room
                // granting us the lease while cut off proves nothing.
                self.held_remote_epoch = Some(lease.epoch);
                self.detached = false;
            }
            if self
                .fenced
                .as_ref()
                .is_some_and(|f| f.from_loopback == from_loopback)
            {
                // Before the stamp: it names the track these ops lead to.
                self.replay_fenced();
            }
            if self.restamp_on_grant == Some(from_loopback) {
                self.restamp_on_grant = None;
                if self.pending_take.is_none() {
                    self.resend_stamp(lease.epoch);
                }
            }
            if let Some(t) = self.pending_take.take() {
                self.mark_shared(t.started_at);
                self.stamp = Some(CurrentStamp {
                    key: Some(t.key.clone()),
                    track_id: Some(t.track_id.clone()),
                    position: PositionStamp {
                        position_ms: t.position_ms,
                        taken_at: self.now_session_ms(),
                        rate: 1.0,
                        is_playing: true,
                    },
                    played_ms: t.played_ms,
                    started_at: t.started_at,
                    scrobbled: t.scrobbled,
                    volume: None,
                    renderer: None,
                    offset: self.offset_ms(),
                });
                self.note_play_start(false);
                self.out.push(Output::TakeTransport {
                    key: t.key,
                    track_id: t.track_id,
                    position_ms: t.position_ms,
                    played_ms: t.played_ms,
                    started_at: t.started_at,
                    scrobbled: t.scrobbled,
                    play: true,
                });
            }
            self.emit_lease();
        } else if self.held.is_some() {
            self.lose_lease();
        } else {
            self.emit_lease();
        }
        if lease.owner.is_some() && self.resume.take().is_some() {
            self.out.push(Output::ResumeOffer(None));
        }
        if lease.owner.is_none() && self.is_connected() {
            // The player went quiet and its lease lapsed: offer, never auto-resume.
            self.maybe_offer_resume(None);
        }
        self.emit_devices();
    }

    fn on_lease_fenced(&mut self, lease: TransportLease, from_loopback: bool) {
        // Still ours: what was fenced went out before we learned the epoch.
        // Free: it lapsed while our heartbeats were stuck on a stalled link,
        // and music still playing here is no reason to stop. A paused owner
        // lets it go, as does one whose lease went to another device.
        if self.takeover_in_flight && !from_loopback && self.held.is_some() {
            // Owner ops resubmitted on rejoin went out ahead of our takeover
            // claim, under the epoch we held while cut off: the grant that
            // follows settles the lease and replays them.
            return;
        }
        let keep = match lease.owner.as_deref() {
            Some(owner) => owner == self.cfg.device.id,
            None => self.playing_here(),
        };
        self.lease = lease.clone();
        self.remote_transport.lease = lease;
        self.pending_take = None;
        if self.held.is_some() {
            if keep {
                self.reclaim(from_loopback);
            } else {
                self.lose_lease();
            }
        }
    }

    /// Whether our last stamp says something is playing here.
    fn playing_here(&self) -> bool {
        self.stamp.as_ref().is_some_and(|s| s.position.is_playing)
    }

    /// Whether a room's transport is held by another device whose own last
    /// stamp says it paused before play started here (both on the room's
    /// clock: the welcome rebased ours). Without a stamp from the owner we
    /// can't tell, so it keeps the lease; so does an owner paused after our
    /// play began (the user took over there and stopped), however many
    /// tracks played on here since.
    fn owner_paused_before_us(&self, rep: &ReplicaState) -> bool {
        let Some((since, _)) = self.playing_since else {
            return false;
        };
        let Some(owner) = rep
            .transport_lease
            .owner
            .as_deref()
            .filter(|o| *o != self.cfg.device.id)
        else {
            return false;
        };
        rep.last_stamp.as_ref().is_some_and(|s| {
            s.device_id == owner && !s.position.is_playing && s.position.taken_at < since
        })
    }

    /// Claim back a lease the room no longer credits us with while we still
    /// play under it. Never a takeover: if another device claimed it
    /// meanwhile, the room refuses and we release then. The room heard none
    /// of our stamps under the old epoch, so the grant brings ours again.
    fn reclaim(&mut self, from_loopback: bool) {
        self.restamp_on_grant = Some(from_loopback);
        self.claim(None, false);
    }

    /// Move our stamp onto the clock we follow now, so it keeps meaning the
    /// same moment after a room switch.
    fn rebase_stamp(&mut self) {
        let offset = self.offset_ms();
        if let Some(s) = &mut self.stamp {
            s.position.taken_at += offset - s.offset;
            s.offset = offset;
        }
        if let Some((t, o)) = &mut self.playing_since {
            *t += offset - *o;
            *o = offset;
        }
    }

    /// After `self.stamp` changed: note when play started here.
    /// `continuing` is whether the stamp before was this same play.
    fn note_play_start(&mut self, continuing: bool) {
        self.playing_since = match &self.stamp {
            Some(s) if s.position.is_playing => match self.playing_since {
                Some(since) if continuing => Some(since),
                _ => Some((s.position.taken_at, s.offset)),
            },
            _ => None,
        };
    }

    /// Tell the room where our play is now. Stamps only go out on change,
    /// so a room we (re)joined while playing would otherwise keep the one
    /// from before we left until the next play/pause/seek/track change.
    fn resend_stamp(&mut self, epoch: u32) {
        let Some(s) = self.stamp.clone() else {
            return;
        };
        let device_id = self.cfg.device.id.clone();
        self.upstream_send(Msg::TransportStamp {
            device_id,
            key: s.key,
            position: s.position,
            played_ms: s.played_ms,
            started_at: s.started_at,
            scrobbled: s.scrobbled,
            epoch,
            volume: s.volume,
            renderer: s.renderer,
        });
    }

    /// On letting go of the lease: ours was the room's last word on the
    /// play, so what was shown while we held it carries on, not a stamp from
    /// before we did.
    fn keep_own_stamp(&mut self) {
        if let Some(s) = &self.stamp {
            self.remote_transport.position = s.position.clone();
            self.remote_transport.played_ms = s.played_ms;
        }
    }

    fn lose_lease(&mut self) {
        self.takeover_in_flight = false;
        self.roll_back_fenced();
        self.restamp_on_grant = None;
        if self.held.take().is_some() {
            self.keep_own_stamp();
            self.let_go_at = Some(self.now_local_ms());
            self.detached = false;
            self.held_remote_epoch = None;
            self.out.push(Output::ReleaseTransport);
            if self.picker.is_some() {
                self.close_picker(true);
            }
        }
        self.emit_lease();
    }

    /// `stamp.position.taken_at` is local time here.
    fn on_local_stamp(&mut self, stamp: CurrentStamp) {
        let CurrentStamp {
            key,
            track_id,
            position,
            played_ms,
            started_at,
            scrobbled,
            volume,
            renderer,
            offset: _,
        } = stamp;
        let mut p = position;
        p.taken_at += self.offset_ms();
        let key_changed = self.stamp.as_ref().map(|s| s.key != key).unwrap_or(true);
        let continuing = self.playing_here();
        self.stamp = Some(CurrentStamp {
            key: key.clone(),
            track_id,
            position: p.clone(),
            played_ms,
            started_at,
            scrobbled,
            volume,
            renderer: renderer.clone(),
            offset: self.offset_ms(),
        });
        self.note_play_start(continuing);
        let Some(h) = &self.held else {
            self.log(
                "debug",
                "stamp from a device that does not own transport ignored",
            );
            return;
        };
        let epoch = h.epoch;
        let device_id = self.cfg.device.id.clone();
        self.upstream_send(Msg::TransportStamp {
            device_id,
            key,
            position: p,
            played_ms,
            started_at,
            scrobbled,
            epoch,
            volume,
            renderer,
        });
        if key_changed && self.picker.is_some() {
            self.reprepare_picker();
        }
    }

    // -- handoff ----------------------------------------------------------------

    fn emit_picker(&mut self) {
        let (open, targets) = match &self.picker {
            Some(p) => {
                let list: Vec<DeviceInfo> = p
                    .targets
                    .iter()
                    .filter_map(|(id, ready)| {
                        self.devices.iter().find(|d| &d.id == id).map(|d| {
                            let mut d = d.clone();
                            d.ready = *ready;
                            d
                        })
                    })
                    .collect();
                (true, list)
            }
            None => (false, vec![]),
        };
        self.out.push(Output::PickerChanged { open, targets });
    }

    fn open_picker(&mut self) {
        if self.held.is_none() {
            self.log("debug", "picker needs transport ownership");
            self.out.push(Output::PickerChanged {
                open: false,
                targets: vec![],
            });
            return;
        }
        let Some(stamp) = self.stamp.clone() else {
            self.out.push(Output::PickerChanged {
                open: false,
                targets: vec![],
            });
            return;
        };
        let (Some(key), Some(track_id)) = (stamp.key.clone(), stamp.track_id.clone()) else {
            self.out.push(Output::PickerChanged {
                open: false,
                targets: vec![],
            });
            return;
        };
        let targets: Vec<(DeviceId, bool)> = self
            .devices
            .iter()
            .filter(|d| d.id != self.cfg.device.id)
            .take(self.cfg.prebuffer_fanout)
            .map(|d| (d.id.clone(), false))
            .collect();
        self.picker = Some(Picker {
            key,
            track_id,
            targets,
        });
        let from = self.cfg.device.id.clone();
        self.upstream_send(Msg::HandoffPickerOpen { from });
        self.reprepare_picker();
    }

    fn reprepare_picker(&mut self) {
        let Some(stamp) = self.stamp.clone() else {
            return;
        };
        let (Some(key), Some(track_id)) = (stamp.key.clone(), stamp.track_id.clone()) else {
            self.close_picker(true);
            return;
        };
        let position_ms = extrapolate(&stamp.position, self.now_session_ms());
        let targets: Vec<DeviceId> = match &mut self.picker {
            Some(p) => {
                p.key = key.clone();
                p.track_id = track_id.clone();
                for t in &mut p.targets {
                    t.1 = false;
                }
                p.targets.iter().map(|(id, _)| id.clone()).collect()
            }
            None => return,
        };
        let from = self.cfg.device.id.clone();
        for target in targets {
            self.upstream_send(Msg::HandoffPrepare {
                from: from.clone(),
                target,
                key: key.clone(),
                track_id: track_id.clone(),
                position_ms,
            });
        }
        self.emit_picker();
    }

    fn close_picker(&mut self, notify: bool) {
        if self.picker.take().is_some() {
            if notify {
                let from = self.cfg.device.id.clone();
                self.upstream_send(Msg::HandoffPickerClose { from });
            }
            self.out.push(Output::PickerChanged {
                open: false,
                targets: vec![],
            });
        }
    }

    fn handoff_to(&mut self, device_id: DeviceId) {
        let me = self.cfg.device.id.clone();
        let Some(h) = self.held.clone() else {
            // Not ours to hand off: ask whoever plays to hand off to the
            // pick (this device, to pull playback here, or a third one).
            match self.remote_owner() {
                Some(owner) if owner == device_id => {
                    // Picking the owner while a pull is pending (Undo on the
                    // headphone toast) cancels the pull.
                    if self.pull_since.take().is_some() {
                        self.pending_take = None;
                        self.log("debug", "pull cancelled: the owner keeps playing");
                    } else {
                        self.log("debug", "handoff target already plays");
                    }
                }
                Some(_) => {
                    self.upstream_send(Msg::HandoffRequest {
                        target: device_id.clone(),
                        from: me.clone(),
                    });
                    if device_id == me {
                        self.pull_since = Some(self.now_local_ms());
                    }
                }
                // Nobody plays: playing here needs nobody's leave.
                None if device_id == me => self.pull_by_takeover(),
                None => self.log("debug", "handoff needs a device that plays"),
            }
            return;
        };
        if device_id == me {
            // Already playing here.
            return;
        }
        let Some(stamp) = self.stamp.clone() else {
            self.log("debug", "handoff needs something playing");
            return;
        };
        // The picker's prepared item, or (a request from another device,
        // with no picker open here) whatever plays now.
        let (key, track_id) = match self.picker.clone() {
            Some(p) => (p.key, p.track_id),
            None => match (stamp.key.clone(), stamp.track_id.clone()) {
                (Some(k), Some(t)) => (k, t),
                _ => {
                    self.log("debug", "handoff needs something playing");
                    return;
                }
            },
        };
        let picked = self
            .picker
            .as_ref()
            .is_some_and(|p| p.targets.iter().any(|(id, _)| id == &device_id));
        if !picked && !self.devices.iter().any(|d| d.id == device_id) {
            self.log("debug", "handoff target is not present");
            return;
        }
        let position_ms = extrapolate(&stamp.position, self.now_session_ms());
        let from = self.cfg.device.id.clone();
        // The play moves away: if it ever comes back here it is shared.
        self.mark_shared(stamp.started_at);
        self.upstream_send(Msg::HandoffTakeover {
            from,
            target: device_id,
            key,
            track_id,
            position_ms,
            played_ms: stamp.played_ms + position_ms.saturating_sub(stamp.position.position_ms),
            started_at: stamp.started_at,
            scrobbled: stamp.scrobbled,
            epoch: h.epoch,
            lease: None,
        });
        // Release locally right away: the room moves the lease atomically.
        self.roll_back_fenced();
        self.held = None;
        self.keep_own_stamp();
        self.let_go_at = Some(self.now_local_ms());
        self.restamp_on_grant = None;
        self.detached = false;
        self.held_remote_epoch = None;
        self.out.push(Output::ReleaseTransport);
        if self.picker.take().is_some() {
            self.out.push(Output::PickerChanged {
                open: false,
                targets: vec![],
            });
        }
        self.emit_lease();
    }

    fn on_headphones_connected(&mut self, name: Option<String>) {
        let name = name.unwrap_or_else(|| "headphones".into());
        if self.held.is_some() {
            self.log("debug", format!("{name} connected: already playing here"));
            return;
        }
        if self.pull_since.is_some() || self.pending_take.is_some() {
            // One connect often arrives as several events (A2DP, LE audio).
            self.log("debug", format!("{name} connected: a pull is under way"));
            return;
        }
        let Some(owner) = self.remote_owner() else {
            self.log(
                "debug",
                format!("{name} connected: nothing plays elsewhere"),
            );
            return;
        };
        let Some(stamp) = self
            .last_remote_stamp
            .as_ref()
            .filter(|s| s.device_id == owner)
            // A stamp for another item (the queue moved on since) is no play
            // to pull: the fallback takeover would find nothing either.
            .filter(|s| {
                s.key.is_some()
                    && s.key.as_deref() == self.doc.current.as_ref().map(|c| c.key.as_str())
            })
        else {
            self.log(
                "debug",
                format!("{name} connected: no stamp from the owner"),
            );
            return;
        };
        let since = self.now_session_ms() - stamp.position.taken_at;
        if !stamp.position.is_playing && since > HEADPHONE_PULL_WINDOW_MS {
            self.log(
                "debug",
                format!(
                    "{name} connected: the owner paused {:.0} s ago",
                    since / 1000.0
                ),
            );
            return;
        }
        let was_playing = stamp.position.is_playing;
        let from_name = self
            .devices
            .iter()
            .find(|d| d.id == owner)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| stamp.device_name.clone());
        self.log(
            "info",
            format!("{name} connected: pulling playback from {from_name}"),
        );
        let me = self.cfg.device.id.clone();
        self.handoff_to(me);
        self.out.push(Output::HeadphonePull {
            from: owner,
            from_name,
            was_playing,
        });
    }

    /// The device the room last named as transport owner, when that is not
    /// this one. Rooms send the lease to everyone only when it changes
    /// (renewals go to the owner alone), so `expires_at` here is stale for
    /// every other device and is no test of liveness: a lapse arrives as its
    /// own grant with no owner.
    ///
    /// `None` also covers a lease still naming *this* device while
    /// [`Engine::owns_transport`] is false (a handoff the room never heard, a
    /// restart inside the lease window): there is nobody to ask, because a
    /// request would be routed straight back here and dropped for want of the
    /// lease. Whoever wants the transport then claims it.
    pub(crate) fn remote_owner(&self) -> Option<DeviceId> {
        self.lease
            .owner
            .clone()
            .filter(|o| *o != self.cfg.device.id)
    }

    /// Where another device has the current item now: its last stamp for that
    /// item, extrapolated. `None` when the last stamp was for another item
    /// (the player moved on and hasn't reported yet).
    pub(crate) fn remote_position_for_current(&self) -> Option<Ms> {
        let stamp = self.last_remote_stamp.as_ref()?;
        let current = self.doc.current.as_ref()?;
        (stamp.device_id != self.cfg.device.id
            && stamp.key.as_deref() == Some(current.key.as_str()))
        .then(|| resume_position(&stamp.position, self.now_session_ms()))
    }

    /// What taking over the play another device last reported would start
    /// from: its last stamp for the current item, extrapolated to now.
    fn take_from_last_stamp(&self) -> Option<TakeInfo> {
        let stamp = self.last_remote_stamp.as_ref()?;
        let current = self.doc.current.as_ref()?;
        if stamp.device_id == self.cfg.device.id
            || stamp.key.as_deref() != Some(current.key.as_str())
        {
            return None;
        }
        let position_ms = resume_position(&stamp.position, self.now_session_ms());
        // Whatever played on since the stamp counts towards the scrobble too
        // (unless the gap was so long we snapped to the start).
        let played_ms = if position_ms >= stamp.position.position_ms {
            stamp
                .played_ms
                .saturating_add(position_ms - stamp.position.position_ms)
        } else {
            stamp.played_ms
        };
        Some(TakeInfo {
            key: current.key.clone(),
            track_id: current.track.clone(),
            position_ms,
            played_ms,
            started_at: stamp.started_at,
            scrobbled: stamp.scrobbled,
        })
    }

    /// Pull playback here without the owner's help: a deliberate takeover
    /// of the lease (which always works at once), playing from the owner's
    /// last stamp. The owner stops when the room tells it the lease moved.
    fn pull_by_takeover(&mut self) {
        self.pull_since = None;
        let Some(take) = self.take_from_last_stamp() else {
            // Nothing played elsewhere to pick up: Play does the rest.
            self.log("debug", "nothing playing elsewhere to pull here");
            return;
        };
        // Taking another device's play over: it is shared.
        self.mark_shared(take.started_at);
        self.pending_take = Some(take);
        self.claim(None, true);
    }

    fn on_prebuffer_result(&mut self, key: QueueKey, ready: bool) {
        let Some(p) = self.prebuffer.clone() else {
            return;
        };
        if p.key != key {
            return;
        }
        let target = self.cfg.device.id.clone();
        self.upstream_send(Msg::HandoffReady {
            from: p.from,
            target,
            key,
            ready,
        });
        if !ready {
            self.prebuffer = None;
        }
    }

    // -- scrobbling -------------------------------------------------------------

    fn on_scrobble_reached(&mut self, track_id: TrackRef, started_at: EpochMs) {
        let same = |t: &TrackRef, s: EpochMs| t == &track_id && (s - started_at).abs() < 1000.0;
        let me = self.cfg.device.id.clone();
        // What we know, and what our own room judged for other devices (a
        // LAN leader that has since moved on to the coordinator still knows
        // its members' scrobbles).
        if self.known_scrobbled.iter().any(|(t, s, _)| same(t, *s))
            || self
                .room
                .replica()
                .scrobbles
                .iter()
                .any(|r| r.device_id != me && same(&r.track_id, r.started_at))
        {
            // This play was already scrobbled (by us or by whoever handed it
            // over); nobody needs to be asked.
            self.out.push(Output::Scrobble {
                track_id,
                started_at,
                allowed: false,
            });
            return;
        }
        let shared = self.is_shared(started_at);
        // Already waiting for this play's verdict: a play that left this
        // device and came back can reach its threshold here again. A second
        // wait would be asked as a second query, and the room answers each
        // of our own queries "not a duplicate" (a retry after a lost answer
        // must be allowed), so the play would be submitted twice. The one
        // verdict settles every reach of it: it carries the first reach's
        // `startedAt`, which a play taken back keeps (the stamp's, unchanged).
        if let Some(d) = self
            .deferred_scrobbles
            .iter_mut()
            .find(|d| same(&d.track_id, d.started_at))
        {
            d.shared |= shared;
            return;
        }
        if let Some(q) = self
            .scrobble_queries
            .values_mut()
            .find(|q| same(&q.track_id, q.started_at))
        {
            q.shared |= shared;
            return;
        }
        let now = self.now_local_ms();
        // A play that ORIGINATED here and never moved is ours alone to judge
        // (today's rules). A play another device held too is *shared*: it
        // may be reaching its threshold over there as well, so it is only
        // judged by a room both can reach (or after the long grace).
        let mut since = now;
        if let Some(i) = self.restored_waits.iter().position(|(t, s, _)| same(t, *s)) {
            // Asked again after a restart: the wait goes on where it was.
            since = self.restored_waits.remove(i).2;
        }
        if self.may_ask(shared) {
            self.query_scrobble(track_id, started_at, since, shared);
        } else {
            self.deferred_scrobbles.push(DeferredScrobble {
                track_id,
                started_at,
                since,
                shared,
            });
        }
    }

    fn query_scrobble(
        &mut self,
        track_id: TrackRef,
        started_at: EpochMs,
        since: EpochMs,
        shared: bool,
    ) {
        let query_id = self.next_op_id();
        let now = self.now_local_ms();
        self.scrobble_queries.insert(
            query_id.clone(),
            ScrobbleQuery {
                track_id: track_id.clone(),
                started_at,
                sent_at: now,
                since,
                shared,
            },
        );
        let device_id = self.cfg.device.id.clone();
        self.upstream_send(Msg::ScrobbleDedupeQuery {
            query_id,
            track_id,
            started_at,
            device_id,
        });
    }

    /// Re-ask queries a lossy link swallowed. Same id: a late first answer
    /// settles it and the second is ignored.
    fn retry_scrobble_queries(&mut self, now: EpochMs) {
        let due: Vec<(String, TrackRef, EpochMs)> = self
            .scrobble_queries
            .iter()
            .filter(|(_, q)| now - q.sent_at >= SCROBBLE_QUERY_RETRY_MS)
            .map(|(id, q)| (id.clone(), q.track_id.clone(), q.started_at))
            .collect();
        for (query_id, track_id, started_at) in due {
            if let Some(q) = self.scrobble_queries.get_mut(&query_id) {
                q.sent_at = now;
            }
            let device_id = self.cfg.device.id.clone();
            self.upstream_send(Msg::ScrobbleDedupeQuery {
                query_id,
                track_id,
                started_at,
                device_id,
            });
        }
    }

    /// Our own room's verdicts stopped counting (its members went quiet, or
    /// we left for another room): claims on our own plays that no member
    /// acknowledged are withdrawn from its log, and while our own room is
    /// still the upstream the queries behind them wait as deferred
    /// scrobbles (the grace still counting from the first wait), to be
    /// judged against whatever the rest of the session did meanwhile.
    fn withdraw_own_room_claims(&mut self) {
        if self.room.has_unconfirmed_scrobbles() {
            let outs = self.room.withdraw_unconfirmed_scrobbles();
            self.process_room_outputs(outs);
            self.drain_loops();
        }
        if self.remote.is_none() {
            for (_, q) in std::mem::take(&mut self.scrobble_queries) {
                self.deferred_scrobbles.push(DeferredScrobble {
                    track_id: q.track_id,
                    started_at: q.started_at,
                    since: q.since,
                    shared: q.shared,
                });
            }
        }
    }

    /// Whether anyone else is in the room we are attached to.
    fn alone_in_room(&self) -> bool {
        !self.devices.iter().any(|d| d.id != self.cfg.device.id)
    }

    /// The keepalive cadence this device wants right now.
    fn wanted_cadence(&self) -> f64 {
        if !self.is_connected() {
            PING_INTERVAL_MS
        } else if self.alone_in_room() || (self.background && !self.playing_here()) {
            SOLO_CADENCE_MS
        } else if self.cfg.slow_sync
            || self.background
            || (self.held.is_some() && !self.playing_here())
        {
            SLOW_SYNC_CADENCE_MS
        } else {
            PING_INTERVAL_MS
        }
    }

    /// The cadence pings and heartbeats actually run at: faster at once,
    /// slower only once the room acknowledged it (and so stretched our
    /// member timeout and lease window to match).
    fn cadence(&self) -> f64 {
        if !self.is_connected() {
            return PING_INTERVAL_MS;
        }
        self.wanted_cadence().min(self.cadence_acked)
    }

    /// The shortest lease window the room can grant a heartbeat sent now:
    /// what it knows of our cadence is the last one we announced, and only
    /// if it understood the announcement (acknowledged one).
    fn heartbeat_window(&self) -> f64 {
        if !self.is_connected() {
            return LEASE_DURATION_MS;
        }
        lease_window_ms(self.cadence_announced.min(self.cadence_acked))
    }

    /// Tell the attached room when the cadence we want changed. Speeding up
    /// also restarts the ping burst: another device just appeared, and the
    /// offset it will be compared against should be fresh.
    fn sync_cadence(&mut self) {
        if !self.is_connected() {
            return;
        }
        let wanted = self.wanted_cadence();
        if wanted == self.cadence_announced {
            return;
        }
        if wanted < self.cadence_announced {
            self.pings_in_burst = 0;
        }
        self.cadence_announced = wanted;
        // Faster holds at once (the room is being told); slower waits for
        // the room's answer.
        self.cadence_acked = self.cadence_acked.min(wanted);
        self.upstream_send(Msg::Cadence {
            interval_ms: wanted,
        });
    }

    fn send_heartbeat(&mut self, now: EpochMs) {
        let window = self.heartbeat_window();
        let Some(h) = &mut self.held else { return };
        h.sent(now, window);
        let epoch = h.epoch;
        self.last_ping_at = now;
        self.upstream_send(Msg::Heartbeat { epoch, t0: now });
    }

    fn send_ping(&mut self) {
        let t0 = self.now_local_ms();
        self.last_ping_at = t0;
        self.pings_in_burst += 1;
        self.upstream_send(Msg::ClockPing { t0 });
    }

    // -- tick -------------------------------------------------------------------

    fn on_tick(&mut self) {
        let now = self.now_local_ms();
        if !self.started {
            // First tick: pick a tier (start the listener, connect the coordinator).
            self.started = true;
            self.reevaluate();
        }
        if let Some(m) = self.diagnostics_out.pop_front() {
            self.upstream_send(m);
        }

        // Own room timers (lease lapse for inbound peers, member timeouts).
        let outs = self.room.handle(RoomInput::Tick);
        self.process_room_outputs(outs);

        // A LAN block ran out: the election (and with it who is authoritative
        // for scrobbles) changes, so act on it now rather than at the next
        // advert.
        let before = self.lan_blocklist.len();
        self.lan_blocklist.retain(|_, until| now < *until);
        if self.lan_blocklist.len() != before {
            self.reevaluate();
        }

        // Remote connection lifecycle.
        let mut pinged = false;
        if let Some(r) = self.remote.clone() {
            match r.state {
                RemoteState::Connecting { since, .. } if now - since > CONNECT_TIMEOUT_MS => {
                    self.on_upstream_lost(Some("connect timed out".into()));
                }
                RemoteState::Handshaking { peer, since, .. }
                    if now - since > CONNECT_TIMEOUT_MS =>
                {
                    self.out.push(Output::Disconnect { peer });
                    self.on_upstream_lost(Some("handshake timed out".into()));
                }
                RemoteState::Backoff { until, attempt } if now >= until => {
                    self.connect_seq += 1;
                    let attempt_id = self.connect_seq;
                    if let Some(r) = &mut self.remote {
                        r.state = RemoteState::Connecting {
                            since: now,
                            attempt,
                            id: attempt_id,
                        };
                        let candidates = r.candidates.clone();
                        self.out.push(Output::Connect {
                            attempt_id,
                            candidates,
                        });
                    }
                }
                RemoteState::Attached { peer } => {
                    // The room only answers our pings: a slower cadence it
                    // accepted means longer silences that are not death.
                    let idle_limit =
                        self.cfg.upstream_idle_ms + cadence_slack_ms(self.cadence_acked);
                    if now - self.last_upstream_msg_at > idle_limit {
                        self.out.push(Output::Disconnect { peer });
                        self.on_upstream_lost(Some("upstream silent".into()));
                    } else {
                        self.sync_cadence();
                        let cadence = self.cadence();
                        // While holding the transport lease, `Msg::Heartbeat` already
                        // carries `t0` and `Msg::HeartbeatAck` returns `t1` — no
                        // separate `ClockPing`/`ClockPong` round-trip is needed.
                        if self.held.is_none() {
                            let interval =
                                if !self.alone_in_room() && self.pings_in_burst < PING_BURST {
                                    PING_BURST_INTERVAL_MS
                                } else {
                                    cadence
                                };
                            if now - self.last_ping_at >= interval {
                                self.send_ping();
                                pinged = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        } else if self.coordinator_target().is_some() && now >= self.coordinator_retry_at {
            self.reevaluate();
        }
        if matches!(
            self.remote,
            Some(Remote {
                tier: ConnectionTier::Lan,
                ..
            })
        ) && self.coordinator_target().is_some()
            && now >= self.coordinator_retry_at
        {
            self.coordinator_failures = 0;
            self.reevaluate();
        }

        // Heartbeat while owning transport.
        if let Some(h) = self.held.clone() {
            let cadence = self.cadence();
            if h.heartbeat_due(now, cadence) || (pinged && h.heartbeat_due(now, cadence / 2.0)) {
                self.send_heartbeat(now);
            }
            if h.lapsed(now) && !self.detached && self.remote.is_some() {
                self.detached = true;
                self.held_remote_epoch = Some(h.epoch);
                self.emit_lease();
            }
        }

        // A pull the owner never answered.
        if let Some(since) = self.pull_since {
            if self.held.is_some() {
                self.pull_since = None;
            } else if now - since >= PULL_FALLBACK_MS {
                self.log("info", "owner did not hand off: taking playback over");
                self.pull_by_takeover();
            }
        }

        // Pre-buffer nobody picked.
        if let Some(p) = self.prebuffer.clone() {
            if now - p.since >= self.cfg.prebuffer_timeout_ms {
                self.prebuffer = None;
                self.out.push(Output::DiscardPreBuffer);
                let target = self.cfg.device.id.clone();
                self.upstream_send(Msg::HandoffReady {
                    from: p.from,
                    target,
                    key: p.key,
                    ready: false,
                });
            }
        }

        let authoritative = self.upstream_authoritative();
        if self.remote.is_some() || !authoritative {
            self.withdraw_own_room_claims();
        }
        if authoritative {
            self.retry_scrobble_queries(now);
            // Deferred verdicts go to our own room a beat after it became
            // authoritative again, so returning members' announcements land first.
            let flushable = self
                .deferred_scrobbles
                .iter()
                .any(|d| self.may_ask(d.shared));
            if flushable && self.flush_deferred_at.is_none() {
                self.flush_deferred_at = Some(now + 2_000.0);
            }
            if self.flush_deferred_at.map(|t| now >= t).unwrap_or(false) {
                self.flush_deferred_at = None;
                self.flush_deferred();
            }
        } else {
            self.flush_deferred_at = None;
        }

        // Deferred scrobbles past the grace period: local judgement, so
        // nothing is lost (shared plays wait longer: another holder may
        // still bring the verdict).
        let grace = self.cfg.scrobble_grace_ms;
        let shared_grace = self.cfg.shared_scrobble_grace_ms;
        // A restored wait nobody asked about again within its grace (the
        // outbox lost the play): nothing is left to decide.
        self.restored_waits
            .retain(|(_, _, since)| now - since < shared_grace);
        let (mut expired, keep): (Vec<DeferredScrobble>, Vec<DeferredScrobble>) = self
            .deferred_scrobbles
            .drain(..)
            .partition(|d| now - d.since >= if d.shared { shared_grace } else { grace });
        self.deferred_scrobbles = keep;
        // So are claims our own room kept unconfirmed that long (members
        // that never echo, say): the claim stands without them.
        if self.remote.is_none() {
            let stale: Vec<String> = self
                .scrobble_queries
                .iter()
                .filter(|(_, q)| now - q.since >= if q.shared { shared_grace } else { grace })
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                if let Some(q) = self.scrobble_queries.remove(&id) {
                    let outs = self.room.confirm_scrobble(&q.track_id, q.started_at);
                    self.process_room_outputs(outs);
                    expired.push(DeferredScrobble {
                        track_id: q.track_id,
                        started_at: q.started_at,
                        since: q.since,
                        shared: q.shared,
                    });
                }
            }
        }
        for d in expired {
            let me = self.cfg.device.id.clone();
            self.learn_scrobbled(&d.track_id, d.started_at, &me);
            self.unreported_scrobbles
                .push((d.track_id.clone(), d.started_at));
            self.out.push(Output::Scrobble {
                track_id: d.track_id,
                started_at: d.started_at,
                allowed: true,
            });
        }

        self.maybe_advertise(false);
    }
}

/// Persisted alongside the document by the actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedConnectState {
    pub sync_base: Option<SyncBase>,
    /// Plays this device knows are scrobbled (its own and, when it led a LAN
    /// room, its members'), so a restarted leader still answers dedupe
    /// queries. Restore with [`Engine::restore_known_scrobbled`].
    #[serde(default)]
    pub known_scrobbled: Vec<KnownScrobble>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_connect_state_reads_old_rows_and_round_trips_known_scrobbles() {
        let old: PersistedConnectState = serde_json::from_str(r#"{"syncBase":null}"#).unwrap();
        assert!(
            old.known_scrobbled.is_empty(),
            "rows written before the field existed still load"
        );
        let state = PersistedConnectState {
            sync_base: None,
            known_scrobbled: vec![KnownScrobble {
                track_id: "t1".into(),
                started_at: 1_000.0,
                device_id: "d1".into(),
                awaiting_since: None,
            }],
        };
        let back: PersistedConnectState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back, state);
    }
    use crate::api::Platform;
    use crate::connect::session_adapter::RealReducer;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestClock(AtomicU64);
    impl Clock for TestClock {
        fn now_ms(&self) -> f64 {
            self.0.load(Ordering::SeqCst) as f64
        }
    }

    fn dev(id: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: id.into(),
            platform: Platform::Linux,
            app_version: "1".into(),
            playing: false,
            ready: false,
            last_seen: 0.0,
            is_self: true,
        }
    }

    fn test_key() -> crate::connect::wire::AnalysisKey {
        crate::connect::wire::AnalysisKey::navidrome("https://nd", "t1", None, None)
    }

    /// The test scope's LAN key.
    pub(crate) fn lan_key() -> Psk {
        Psk::test("scope-lan")
    }

    /// The test coordinator's key for the scope (from its join key).
    pub(crate) fn coordinator_key() -> Psk {
        Psk::test("scope-coordinator")
    }

    pub(crate) fn test_auth() -> ConnectAuth {
        ConnectAuth {
            lan_psk: Some(lan_key()),
            coordinator_psk: Some(coordinator_key()),
            login: None,
        }
    }

    /// The connect attempt the engine waits on (0, which it never hands out,
    /// when there is none).
    fn in_flight(e: &Engine) -> u64 {
        match e.remote.as_ref().map(|r| &r.state) {
            Some(RemoteState::Connecting { id, .. }) => *id,
            _ => 0,
        }
    }

    /// Play the coordinator's side of the handshake for an engine that just
    /// connected upstream on `peer`; returns the engine's outputs once its
    /// proof and Hello went out.
    fn coordinator_proves(e: &mut Engine, peer: &str) -> Vec<Output> {
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(&e),
            peer: peer.into(),
            url: "wss://c/".into(),
        });
        let Some(nonce) = wire_outs(&outs).into_iter().find_map(|(_, m)| match m {
            Msg::Challenge { nonce, .. } => Some(nonce),
            _ => None,
        }) else {
            // Not a connection the engine wanted (stale, or the coordinator
            // is off): it dropped it.
            return outs;
        };
        let mac = auth::prove(
            &coordinator_key(),
            Role::Leader,
            "scope",
            &nonce,
            auth::COORDINATOR_ID,
        );
        lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(Msg::Proof {
                    device_id: auth::COORDINATOR_ID.into(),
                    mac: Some(mac),
                    credential: None,
                    eph: None,
                }),
            },
        );
        lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(Msg::Challenge {
                    nonce: auth::new_nonce(),
                    scope: None,
                    eph: None,
                }),
            },
        )
    }

    /// A joiner's proof for our room's challenge `nonce`, as device `id`.
    fn member_proof(id: &str, nonce: &str) -> WireMessage {
        WireMessage::new(Msg::Proof {
            device_id: id.into(),
            mac: Some(auth::prove(&lan_key(), Role::Joiner, "scope", nonce, id)),
            credential: None,
            eph: None,
        })
    }

    fn engine(id: &str) -> (Engine, Arc<TestClock>) {
        let clock = Arc::new(TestClock(AtomicU64::new(10_000)));
        let mut cfg = EngineConfig::new(dev(id), "scope");
        cfg.lan_enabled = false;
        cfg.auth = test_auth();
        let doc = crate::session::new_document("scope", format!("sid-{id}"), 0.0);
        let e = Engine::new(cfg, clock.clone(), RealReducer::shared(), doc, None);
        (e, clock)
    }

    fn advert(id: &str, rev: u32) -> PeerAdvert {
        PeerAdvert {
            device_id: id.into(),
            device_name: id.into(),
            platform: Platform::Android,
            scope_hash: scope_hash("scope"),
            port: 5,
            protocol: PROTOCOL,
            session_revision: rev,
            serving: false,
            addresses: vec!["10.0.0.2".into()],
        }
    }

    /// Play the leader side of the LAN handshake for an engine that just
    /// connected upstream on `peer`; returns the engine's outputs after its
    /// Hello went out.
    fn lan_leader_proves(e: &mut Engine, peer: &str, leader: &str) -> Vec<Output> {
        LAN.with(|l| l.borrow_mut().remove(peer));
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(&e),
            peer: peer.into(),
            url: "ws://10.0.0.2:5/".into(),
        });
        let w = wire_outs(&outs);
        assert_eq!(w.len(), 1, "only a challenge goes out first: {w:?}");
        let (nonce, joiner_eph) = match &w[0].1 {
            Msg::Challenge {
                nonce,
                eph: Some(k),
                ..
            } => (nonce.clone(), k.clone()),
            other => panic!("expected a challenge with a channel key, got {other:?}"),
        };
        let ours = Ephemeral::new();
        let mac = auth::prove(
            &lan_key(),
            Role::Leader,
            "scope",
            &auth::bind_nonce(
                &nonce,
                &channel::leader_binding(&joiner_eph, &ours.public, &nonce, leader),
            ),
            leader,
        );
        let outs = lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(Msg::Proof {
                    device_id: leader.into(),
                    mac: Some(mac),
                    credential: None,
                    eph: Some(ours.public.clone()),
                }),
            },
        );
        assert!(wire_outs(&outs).is_empty(), "{outs:?}");
        let leader_nonce = auth::new_nonce();
        let me = e.cfg.device.id.clone();
        let t = channel::joiner_binding(
            &joiner_eph,
            &ours.public,
            &nonce,
            &leader_nonce,
            leader,
            &me,
        );
        let ch = Channel::new(End::Leader, &ours, &joiner_eph, &t).unwrap();
        lan_channel(peer, ch.clone(), ch);
        let outs = e.handle(Input::WireIn {
            peer: peer.into(),
            msg: WireMessage::new(Msg::Challenge {
                nonce: leader_nonce.clone(),
                scope: None,
                eph: None,
            }),
        });
        // Its proof binds the transcript; everything after it is sealed.
        let w = wire_outs(&outs);
        match &w[0].1 {
            Msg::Proof { device_id, mac, .. } => assert!(auth::verify(
                &lan_key(),
                Role::Joiner,
                "scope",
                &auth::bind_nonce(&leader_nonce, &t),
                device_id,
                mac.as_deref().unwrap(),
            )),
            other => panic!("expected a proof, got {other:?}"),
        }
        assert!(outs.iter().any(
            |o| matches!(o, Output::WireOut { msg, .. } if matches!(msg.msg, Msg::Sealed { .. }))
        ));
        outs
    }

    fn play_op() -> SessionOp {
        SessionOp::PlayTracks {
            outgoing_finished: false,
            track_ids: vec!["t1".into(), "t2".into(), "t3".into()],
            start_index: 0,
            label: "sel".into(),
            shuffle: false,
            save_outgoing: false,
            start_position_ms: 0,
        }
    }

    thread_local! {
        /// The test's end of each sealed LAN channel, by peer.
        static LAN: std::cell::RefCell<HashMap<String, (Channel, Channel)>> =
            Default::default();
    }

    /// Remember the test's end of the channel with `peer` (`recv` opens
    /// what the engine sends; `send` seals what the test sends).
    fn lan_channel(peer: &str, send: Channel, recv: Channel) {
        LAN.with(|l| {
            l.borrow_mut().insert(peer.into(), (send, recv));
        });
    }

    /// `e.handle`, sealing a frame to a peer the test has a channel with.
    fn lan_in(e: &mut Engine, input: Input) -> Vec<Output> {
        let input = match input {
            Input::WireIn { peer, msg } => {
                let msg = LAN.with(|l| match l.borrow_mut().get_mut(&peer) {
                    Some((ch, _)) => ch.seal(&msg),
                    None => msg,
                });
                Input::WireIn { peer, msg }
            }
            other => other,
        };
        e.handle(input)
    }

    /// Every frame `outs` sends, opened when sealed to a peer the test has
    /// a channel with.
    fn wire_outs(outs: &[Output]) -> Vec<(PeerId, Msg)> {
        outs.iter()
            .filter_map(|o| match o {
                Output::WireOut { peer, msg } => Some((peer.clone(), open_out(peer, msg))),
                _ => None,
            })
            .collect()
    }

    fn open_out(peer: &str, msg: &WireMessage) -> Msg {
        LAN.with(|l| {
            l.borrow()
                .get(peer)
                .and_then(|(_, recv)| recv.peek(msg))
                .map_or_else(|| msg.msg.clone(), |m| m.msg)
        })
    }

    #[test]
    fn alone_ops_confirm_immediately_through_own_room() {
        let (mut e, _) = engine("a");
        let outs = e.handle(Input::LocalOp { op: play_op() });
        assert!(matches!(
            outs[0],
            Output::DocumentChanged {
                cause: DocChange::Local,
                ..
            }
        ));
        assert_eq!(e.document().revision, 1);
        assert_eq!(e.document().current.as_ref().unwrap().track, "t1");
        assert_eq!(e.room().revision(), 1);
        assert!(e.pending.is_empty());
        assert!(wire_outs(&outs).is_empty());
        assert_eq!(e.connection_state().tier, ConnectionTier::Local);
        let outs = e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        assert!(outs.iter().any(|o| matches!(o, Output::ReplicaChanged(_))));
        assert_eq!(e.document().current.as_ref().unwrap().track, "t2");
    }

    #[test]
    fn play_tracks_reports_its_start_position_locally_and_from_a_peer() {
        let (mut e, _) = engine("a");
        let mut op = play_op();
        if let SessionOp::PlayTracks {
            start_position_ms, ..
        } = &mut op
        {
            *start_position_ms = 12_000;
        }
        let outs = e.handle(Input::LocalOp { op: op.clone() });
        assert!(matches!(
            outs[0],
            Output::DocumentChanged {
                cause: DocChange::Local,
                start_position_ms: 12_000,
                ..
            }
        ));

        let (mut owner, _) = engine("owner");
        attach(
            &mut owner,
            Some(replica_with(crate::session::new_document(
                "scope",
                "room".into(),
                0.0,
            ))),
            vec![dev("phone")],
        );
        let outs = lan_in(
            &mut owner,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op,
                    revision: 1,
                    device_id: "phone".into(),
                    op_id: "phone-1".into(),
                    at: 1.0,
                    position_ms: 0,
                }),
            },
        );
        assert!(
            outs.iter().any(|o| matches!(
                o,
                Output::DocumentChanged {
                    cause: DocChange::Remote,
                    start_position_ms: 12_000,
                    ..
                }
            )),
            "the device that owns playback hears where the lyric starts"
        );
    }

    #[test]
    fn claim_and_release_transport_alone() {
        let (mut e, _) = engine("a");
        e.handle(Input::LocalOp { op: play_op() });
        let outs = e.handle(Input::ClaimTransport { takeover: false });
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::LeaseChanged {
                owns: true,
                detached: false,
                ..
            }
        )));
        assert!(e.owns_transport());
        assert!(e.devices()[0].playing);
        let outs = e.handle(Input::ReleaseTransport);
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::LeaseChanged { owns: false, .. })));
        assert!(!e.owns_transport());
    }

    #[test]
    fn prime_requests_go_to_whoever_owns_transport() {
        let (mut e, _) = engine("a");
        // Nobody owns: prime here.
        let outs = e.handle(Input::PrimeRequest {
            track_id: "t1".into(),
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Prime { track_id } if track_id == "t1")));
        // b holds a live lease in the room: the request goes to it.
        attach(&mut e, None, vec![]);
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 3,
                        expires_at: 1_000_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        let outs = e.handle(Input::PrimeRequest {
            track_id: "t2".into(),
        });
        assert!(!outs.iter().any(|o| matches!(o, Output::Prime { .. })));
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "up"
            && matches!(m, Msg::PrimeRequest { track_id, from } if track_id == "t2" && from == "a")));
        // Not the owner: a relayed request is ignored.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::PrimeRequest {
                    track_id: "t3".into(),
                    from: "c".into(),
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::Prime { .. })));
        // The lease lapsed: prime here again.
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 3,
                        expires_at: 1.0,
                    },
                    ack_of: None,
                }),
            },
        );
        let outs = e.handle(Input::PrimeRequest {
            track_id: "t4".into(),
        });
        assert!(outs.iter().any(|o| matches!(o, Output::Prime { .. })));
    }

    #[test]
    fn coordinator_handshake_and_fresh_room_push() {
        let (mut e, _) = engine("a");
        e.handle(Input::LocalOp { op: play_op() });
        let outs = e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "wss://c/")
        ));
        let outs = coordinator_proves(&mut e, "up");
        let w = wire_outs(&outs);
        assert!(
            matches!(&w[0], (p, Msg::Proof { device_id, .. }) if p == "up" && device_id == "a")
        );
        assert!(matches!(&w[1], (p, Msg::Hello { session_revision: 1, .. }) if p == "up"));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 500_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        let w = wire_outs(&outs);
        // Alone in a fresh room skips the unnecessary initial ClockPing.
        assert!(!w.iter().any(|(_, m)| matches!(m, Msg::ClockPing { .. })));
        assert!(w.iter().any(|(_, m)| matches!(
            m,
            Msg::Op {
                base_revision: 0,
                op: SessionOp::Replace { .. },
                ..
            }
        )));
        assert!(e.is_connected());
        assert_eq!(e.connection_state().tier, ConnectionTier::Coordinator);
        // provisional offset until the first pong
        assert_eq!(e.offset_ms(), 490_000.0);
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::ClockPong {
                    t0: 10_000.0,
                    t1: 500_040.0,
                    t2: 500_040.0,
                }),
            },
        );
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::ConnectionChanged(s) if s.round_trip_ms.is_some())));
        let op_id = e.pending.back().unwrap().op_id.clone();
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck { op_id, revision: 1 }),
            },
        );
        assert!(
            outs.is_empty()
                || !outs
                    .iter()
                    .any(|o| matches!(o, Output::DocumentChanged { .. }))
        );
        assert_eq!(e.sync_base().unwrap().revision, 1);
        assert!(e.pending.is_empty());
    }

    /// A handoff releases the lease locally the moment the takeover goes out,
    /// trusting the room to move it. When the room never answers (cut off, the
    /// target gone) the room's record still names this device while it holds
    /// nothing. A transport request then has nowhere to go: the room would
    /// route it straight back here, to be dropped for want of the lease. So
    /// there is no owner to ask, and the UI claims instead (see
    /// `transport_command`).
    #[test]
    fn a_lease_still_naming_us_that_we_do_not_hold_is_no_owner() {
        let (mut src, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(
            &mut src,
            Some(replica_with(room_doc)),
            vec![dev("b"), dev("c")],
        );
        src.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut src,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        src.handle(Input::LocalStamp {
            key: Some("k".into()),
            track_id: Some("t".into()),
            position: PositionStamp {
                position_ms: 1000,
                taken_at: 10_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 1000,
            started_at: 5.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        assert!(src.owns_transport());
        src.handle(Input::OpenPicker);
        src.handle(Input::HandoffTo {
            device_id: "b".into(),
        });

        // The room never applied the takeover, so its record is still us.
        assert!(!src.owns_transport(), "handed off locally");
        assert_eq!(src.lease().owner.as_deref(), Some("a"));
        assert_eq!(
            src.remote_owner(),
            None,
            "a lease naming us that we do not hold is nobody to ask"
        );

        // Nothing is wired into that void, and nothing is applied locally.
        let outs = src.handle(Input::TransportRequest(TransportCommand::TogglePlay));
        assert!(
            !wire_outs(&outs)
                .iter()
                .any(|(_, m)| matches!(m, Msg::TransportRequest { .. })),
            "a request addressed to ourselves would only come back and be dropped"
        );
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::TransportCommand(_))));
    }

    /// The same mismatch arriving from the room rather than made locally: a
    /// device that attaches to a room whose replica still names it as
    /// transport owner (its lease outlived a restart) adopts that record while
    /// holding nothing.
    #[test]
    fn an_adopted_lease_naming_us_leaves_nobody_to_ask() {
        let (mut e, _) = engine("a");
        let doc = crate::session::new_document("scope", "s".into(), 0.0);
        let mut rep = replica_with(doc);
        rep.transport_lease = TransportLease {
            owner: Some("a".into()),
            epoch: 9,
            expires_at: 999_999.0,
        };
        attach(&mut e, Some(rep), vec![]);
        assert_eq!(e.lease().owner.as_deref(), Some("a"), "adopted as given");
        assert!(!e.owns_transport(), "but this engine holds nothing");
        assert_eq!(e.remote_owner(), None);
        let outs = e.handle(Input::TransportRequest(TransportCommand::TogglePlay));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::TransportRequest { .. })));
    }

    /// The same mismatch as seen by a device that really is a bystander: there
    /// the owner is someone else, so the request goes to them.
    #[test]
    fn a_request_still_goes_to_another_device_that_owns_the_lease() {
        let (mut e, _) = engine("a");
        let doc = crate::session::new_document("scope", "s".into(), 0.0);
        let mut rep = replica_with(doc);
        rep.transport_lease = TransportLease {
            owner: Some("b".into()),
            epoch: 4,
            expires_at: 99_999.0,
        };
        attach(&mut e, Some(rep), vec![dev("b")]);
        assert_eq!(e.remote_owner().as_deref(), Some("b"));
        let outs = e.handle(Input::TransportRequest(TransportCommand::TogglePlay));
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::TransportRequest { .. })));
    }

    /// A coordinator that keeps analysis records says so in its Welcome; only
    /// then do fetches and uploads go out, and answers come back as outputs.
    /// Losing the connection withdraws it.
    #[test]
    fn analysis_messages_flow_only_to_a_coordinator_with_a_store() {
        use crate::connect::wire::AnalysisEntry;
        let (mut e, _) = engine("a");
        let fetch = || Input::FetchAnalysis {
            wants: vec![crate::connect::wire::AnalysisWant {
                track_id: "t1".into(),
                key: test_key(),
            }],
        };
        // Nothing is attached: dropped.
        assert!(wire_outs(&e.handle(fetch())).is_empty());
        e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        coordinator_proves(&mut e, "up");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 10_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: true,
                    extra: Default::default(),
                }),
            },
        );
        assert!(outs.contains(&Output::AnalysisStore(true)));
        let w = wire_outs(&e.handle(fetch()));
        assert!(
            matches!(&w[..], [(p, Msg::AnalysisFetch { wants })] if p == "up" && wants[0].track_id.id == "t1")
        );
        let record = crate::api::AnalysisRecord {
            version: crate::automix::ANALYSIS_VERSION,
            analyser: "loudness".into(),
            produced_by: crate::api::AnalysisProducer::Device,
            source: crate::api::SourceFingerprint {
                duration_ms: 1_000,
                size_bytes: None,
                suffix: None,
                transcoded: false,
            },
            duration_ms: 1_000,
            integrated_lufs: None,
            audible_start_ms: 0,
            audible_end_ms: 1_000,
            head: Default::default(),
            tail: Default::default(),
            head_vocals: Default::default(),
            tail_vocals: Default::default(),
            key: None,
            head_key: None,
            tail_key: None,
            bpm: None,
            beats_ms: vec![],
            downbeats_ms: vec![],
            beat_confidence: 0.0,
            created_at: 0.0,
            ..Default::default()
        };
        let entry = AnalysisEntry {
            track_id: "t1".into(),
            key: test_key(),
            record,
        };
        let w = wire_outs(&e.handle(Input::UploadAnalysis {
            records: vec![entry.clone()],
        }));
        assert!(matches!(&w[..], [(_, Msg::AnalysisUpload { records })] if records.len() == 1));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::AnalysisRecords {
                    records: vec![entry.clone()],
                }),
            },
        );
        assert!(outs.contains(&Output::AnalysisRecords(vec![entry])));
        // Nothing found answers the fetch too.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::AnalysisRecords { records: vec![] }),
            },
        );
        assert!(outs.contains(&Output::AnalysisRecords(vec![])));
        // The connection drops: withdrawn, and fetches stop.
        let outs = e.handle(Input::Disconnected { peer: "up".into() });
        assert!(outs.contains(&Output::AnalysisStore(false)));
        assert!(wire_outs(&e.handle(fetch())).is_empty());
    }

    /// A coordinator without a store (or an older one) leaves it off.
    #[test]
    fn a_coordinator_without_a_store_gets_no_analysis_messages() {
        let (mut e, _) = engine("a");
        let outs = attach(&mut e, None, vec![]);
        assert!(!outs.iter().any(|o| matches!(o, Output::AnalysisStore(_))));
        let outs = e.handle(Input::FetchAnalysis {
            wants: vec![crate::connect::wire::AnalysisWant {
                track_id: "t1".into(),
                key: test_key(),
            }],
        });
        assert!(wire_outs(&outs).is_empty());
    }

    fn attach(
        e: &mut Engine,
        replica: Option<ReplicaState>,
        members: Vec<DeviceInfo>,
    ) -> Vec<Output> {
        e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        coordinator_proves(e, "up");
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 10_000.0,
                    accepted_protocol: PROTOCOL,
                    replica,
                    members,
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        )
    }

    fn replica_with(doc: SessionDocument) -> ReplicaState {
        crate::connect::replica::new_replica(doc, 0.0)
    }

    #[test]
    fn joining_shows_the_owners_volume_before_its_next_stamp() {
        let (mut e, _) = engine("a");
        let mut doc = crate::session::new_document("scope", "s".into(), 0.0);
        doc.transport.volume = 0.36;
        doc.transport.volume_device = Some("phone".into());
        let mut rep = replica_with(doc);
        rep.transport_lease.owner = Some("phone".into());
        rep.transport_lease.epoch = 7;
        let outs = attach(&mut e, Some(rep), vec![]);
        let t = outs
            .iter()
            .find_map(|o| match o {
                Output::TransportChanged { transport } => Some(transport.clone()),
                _ => None,
            })
            .expect("the room's transport is emitted on welcome");
        assert_eq!(t.volume, 0.36);
        assert_eq!(t.volume_device.as_deref(), Some("phone"));
        assert_eq!(t.lease.owner.as_deref(), Some("phone"));
    }

    #[test]
    fn behind_device_adopts_without_filing() {
        let (mut e, _) = engine("a");
        // pretend we synced at revision 1 of session "s"
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        e.doc = room_doc.clone();
        e.confirmed = room_doc.clone();
        let mut newer = room_doc.clone();
        newer.revision = 5;
        newer.autoplay = true;
        let outs = attach(&mut e, Some(replica_with(newer)), vec![]);
        assert!(outs.iter().any(|o| matches!(o, Output::DocumentChanged { cause: DocChange::Sync, document, .. } if document.revision == 5 && document.autoplay)));
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })));
        assert_eq!(e.sync_base().unwrap().revision, 5);
    }

    #[test]
    fn diverged_device_files_saved_queue_and_adopts() {
        let (mut e, _) = engine("a");
        e.handle(Input::LocalOp { op: play_op() }); // local state, never synced
        let mut room_doc = crate::session::new_document("scope", "other".into(), 0.0);
        room_doc.revision = 3;
        room_doc.autoplay = true;
        let outs = attach(&mut e, Some(replica_with(room_doc)), vec![dev("b")]);
        assert!(outs.iter().any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { document, .. } if document.current.is_some())));
        assert!(outs.iter().any(|o| matches!(o, Output::DocumentChanged { cause: DocChange::Sync, document, .. } if document.session_id == "other")));
        assert_eq!(e.document().session_id, "other");
        assert!(e.document().current.is_none());
    }

    #[test]
    fn a_member_of_an_empty_room_takes_the_session_id_of_the_first_replace() {
        // Another device's real queue, under its own session id.
        let (mut c, _) = engine("c");
        c.handle(Input::LocalOp { op: play_op() });
        let theirs = c.document().clone();
        assert_eq!(theirs.session_id, "sid-c");

        // b joins an empty coordinator room and adopts its (trivial) identity.
        let (mut e, _) = engine("b");
        let empty = crate::session::new_document("scope", "coordinator-session".into(), 0.0);
        attach(&mut e, Some(replica_with(empty)), vec![dev("c")]);
        assert_eq!(e.document().session_id, "coordinator-session");

        // c pushes its queue into the room: every replica, b included, now
        // carries c's session id, exactly as the room does.
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op: SessionOp::Replace {
                        document: theirs.clone(),
                        start_position_ms: 0,
                    },
                    revision: 1,
                    device_id: "c".into(),
                    op_id: "c-9".into(),
                    at: 10_000.0,
                    position_ms: 0,
                }),
            },
        );
        assert_eq!(e.document().session_id, "sid-c");
        assert_eq!(e.document().revision, 1);
        assert_eq!(e.sync_base().unwrap().session_id, "sid-c");

        // A reconnect to the unchanged room is a no-op, not "session moved on".
        e.handle(Input::Disconnected { peer: "up".into() });
        let mut room_doc = theirs;
        room_doc.revision = 1;
        coordinator_proves(&mut e, "up2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 10_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(replica_with(room_doc)),
                    members: vec![dev("c")],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(
            !outs
                .iter()
                .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })),
            "an identical queue must not be filed: {outs:?}"
        );
        assert_eq!(e.document().session_id, "sid-c");
        assert_eq!(e.document().current.as_ref().unwrap().track, "t1");
    }

    #[test]
    fn offline_ops_fast_forward_when_nobody_moved() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 2;
        room_doc.context = Some(crate::api::QueueContext {
            source: "srv".into(),
            kind: crate::api::ContextKind::AdHoc { label: "x".into() },
            label: "x".into(),
            sort: Default::default(),
            tracks: vec!["t1".into(), "t2".into(), "t3".into()],
        });
        room_doc.current = Some(crate::api::QueueItem {
            settled: false,
            key: "k1".into(),
            track: "t1".into(),
            source: crate::api::QueueSource::Context { index: 0 },
            unavailable: false,
            added: false,
            queued: false,
            ordinal: 0,
        });
        room_doc.upcoming = vec![
            crate::api::QueueItem {
                settled: false,
                key: "k2".into(),
                track: "t2".into(),
                source: crate::api::QueueSource::Context { index: 1 },
                unavailable: false,
                added: false,
                queued: false,
                ordinal: 1,
            },
            crate::api::QueueItem {
                settled: false,
                key: "k3".into(),
                track: "t3".into(),
                source: crate::api::QueueSource::Context { index: 2 },
                unavailable: false,
                added: false,
                queued: false,
                ordinal: 2,
            },
        ];
        // attached and synced at revision 2
        attach(&mut e, Some(replica_with(room_doc.clone())), vec![]);
        assert_eq!(e.sync_base().unwrap().revision, 2);
        // connection drops; user presses next twice offline
        let outs = e.handle(Input::Disconnected { peer: "up".into() });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::ConnectionChanged(s) if !s.connected)));
        e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        assert_eq!(e.unsynced.len(), 2);
        assert_eq!(e.document().current.as_ref().unwrap().track, "t3");
        // reconnect: room still at revision 2 → replay
        clock.0.store(100_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 100_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(replica_with(room_doc)),
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        let ops: Vec<&Msg> = outs
            .iter()
            .filter_map(|o| match o {
                Output::WireOut { msg, .. } if matches!(msg.msg, Msg::Op { .. }) => Some(&msg.msg),
                _ => None,
            })
            .collect();
        assert_eq!(ops.len(), 2);
        assert!(matches!(
            ops[0],
            Msg::Op {
                base_revision: 2,
                op: SessionOp::Next,
                ..
            }
        ));
        assert!(matches!(
            ops[1],
            Msg::Op {
                base_revision: 3,
                op: SessionOp::Next,
                ..
            }
        ));
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })));
        assert_eq!(e.document().current.as_ref().unwrap().track, "t3");
    }

    #[test]
    fn optimistic_op_rolls_back_when_someone_else_commits_first() {
        let (mut e, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![dev("b")]);
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op: play_op(),
                    revision: 2,
                    device_id: "b".into(),
                    op_id: "b-1".into(),
                    at: 1.0,
                    position_ms: 0,
                }),
            },
        );
        assert_eq!(e.document().current.as_ref().unwrap().track, "t1");
        e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        assert_eq!(e.document().current.as_ref().unwrap().track, "t2");
        assert_eq!(e.pending.len(), 1);
        // b's next commits at revision 3 before ours is answered
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op: SessionOp::Next,
                    revision: 3,
                    device_id: "b".into(),
                    op_id: "b-2".into(),
                    at: 2.0,
                    position_ms: 0,
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::DocumentChanged {
                cause: DocChange::Remote,
                ..
            }
        )));
        assert!(e.pending.is_empty());
        // one skip, not two
        assert_eq!(e.document().current.as_ref().unwrap().track, "t2");
        assert_eq!(e.document().revision, 3);
        // the late reject for ours is a no-op
        let document = e.document().clone();
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpReject {
                    op_id: "a-2".into(),
                    current_revision: 3,
                    reason: RejectReason::Stale,
                    document,
                }),
            },
        );
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::DocumentChanged { .. })));
    }

    /// Five tracks from `b` at revision 2, joined from `a`: t1 plays, t2..t5 follow.
    fn joined_with_five(e: &mut Engine) {
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(e, Some(replica_with(room_doc)), vec![dev("b")]);
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op: SessionOp::PlayTracks {
                        outgoing_finished: false,
                        track_ids: (1..=5)
                            .map(|i| format!("t{i}"))
                            .map(crate::api::TrackRef::from)
                            .collect(),
                        start_index: 0,
                        label: "sel".into(),
                        shuffle: false,
                        save_outgoing: false,
                        start_position_ms: 0,
                    },
                    revision: 2,
                    device_id: "b".into(),
                    op_id: "b-1".into(),
                    at: 1.0,
                    position_ms: 0,
                }),
            },
        );
    }

    fn upcoming_tracks(e: &Engine) -> Vec<String> {
        e.document()
            .upcoming
            .iter()
            .map(|i| i.track.clone())
            .map(|t| t.id)
            .collect()
    }

    fn sent_moves(outs: &[Output]) -> Vec<(u32, String)> {
        wire_outs(outs)
            .into_iter()
            .filter_map(|(_, m)| match m {
                Msg::Op {
                    base_revision,
                    op: SessionOp::MoveQueueItem { .. },
                    op_id,
                    ..
                } => Some((base_revision, op_id)),
                _ => None,
            })
            .collect()
    }

    fn commit_from_b(e: &mut Engine, op: SessionOp, revision: u32) -> Vec<Output> {
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op,
                    revision,
                    device_id: "b".into(),
                    op_id: format!("b-{revision}"),
                    at: 2.0,
                    position_ms: 0,
                }),
            },
        )
    }

    fn reject(e: &mut Engine, op_id: &str, revision: u32) -> Vec<Output> {
        let mut document = e.confirmed.clone();
        document.revision = revision;
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpReject {
                    op_id: op_id.into(),
                    current_revision: revision,
                    reason: RejectReason::Stale,
                    document,
                }),
            },
        )
    }

    fn ack(e: &mut Engine, op_id: &str, revision: u32) -> Vec<Output> {
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: op_id.into(),
                    revision,
                }),
            },
        )
    }

    fn move_op(e: &Engine, upcoming: usize, to_index: u32) -> SessionOp {
        let key = e.document().upcoming[upcoming].key.clone();
        move_to(e, key, to_index)
    }

    /// Move `key` to index `to_index` of the upcoming entries (out of any group).
    fn move_to(e: &Engine, key: String, to_index: u32) -> SessionOp {
        let doc = e.document();
        let rest: Vec<&String> = doc
            .upcoming
            .iter()
            .map(|i| &i.key)
            .filter(|k| **k != key)
            .collect();
        let after = match to_index {
            0 => doc.current.as_ref().unwrap().key.clone(),
            i => rest[(i as usize - 1).min(rest.len() - 1)].clone(),
        };
        SessionOp::MoveQueueItem {
            key,
            after,
            in_group: false,
        }
    }

    #[test]
    fn a_reorder_survives_someone_elses_commit_landing_first() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let op = move_op(&e, 2, 0);
        let first = sent_moves(&e.handle(Input::LocalOp { op }));
        assert_eq!(first.len(), 1);
        assert_eq!(upcoming_tracks(&e), ["t4", "t2", "t3", "t5"]);
        // b changes repeat at revision 3 before ours is answered: ours is
        // rolled back (the room will refuse it as stale) ...
        let outs = commit_from_b(
            &mut e,
            SessionOp::SetRepeat {
                mode: crate::api::RepeatMode::All,
            },
            3,
        );
        assert!(sent_moves(&outs).is_empty());
        // ... and once it has, the move goes again on top of b's.
        let again = sent_moves(&reject(&mut e, &first[0].1, 3));
        assert_eq!(again.len(), 1, "the move is sent again");
        assert_eq!(again[0].0, 3, "on the room's new revision");
        assert_ne!(again[0].1, first[0].1, "under a fresh id");
        assert_eq!(upcoming_tracks(&e), ["t4", "t2", "t3", "t5"]);
        assert_eq!(e.document().repeat, crate::api::RepeatMode::All);
        ack(&mut e, &again[0].1, 4);
        assert!(e.pending.is_empty());
        assert_eq!(e.confirmed.revision, 4);
        assert_eq!(upcoming_tracks(&e), ["t4", "t2", "t3", "t5"]);
    }

    #[test]
    fn a_reorder_refused_as_stale_is_replayed_on_the_rooms_document() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let mut room_doc = e.confirmed.clone();
        let op = move_op(&e, 2, 0);
        let first = sent_moves(&e.handle(Input::LocalOp { op }));
        // The room took someone's op we have not heard of yet.
        room_doc.repeat = crate::api::RepeatMode::One;
        room_doc.revision = 3;
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpReject {
                    op_id: first[0].1.clone(),
                    current_revision: 3,
                    reason: RejectReason::Stale,
                    document: room_doc,
                }),
            },
        );
        let again = sent_moves(&outs);
        assert_eq!(again.len(), 1, "the move is sent again");
        assert_eq!(again[0].0, 3);
        assert_eq!(upcoming_tracks(&e), ["t4", "t2", "t3", "t5"]);
        assert_eq!(e.document().repeat, crate::api::RepeatMode::One);
    }

    /// Two quick drags in flight when someone else commits: the room refuses
    /// the first and takes the chained second. Each refusal replays once and
    /// the session settles with both moves (no replay storm).
    #[test]
    fn chained_reorders_settle_after_a_conflict() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let a = sent_moves(&e.handle(Input::LocalOp {
            op: move_op(&e, 3, 0),
        }));
        let b = sent_moves(&e.handle(Input::LocalOp {
            op: move_op(&e, 3, 1),
        }));
        assert_eq!((a[0].0, b[0].0), (2, 3), "chained");
        commit_from_b(
            &mut e,
            SessionOp::SetRepeat {
                mode: crate::api::RepeatMode::All,
            },
            3,
        );
        // The room refuses A (base 2) and, its revision now 3, takes B (base 3).
        let a2 = sent_moves(&reject(&mut e, &a[0].1, 3));
        assert_eq!(a2.len(), 1);
        let outs = ack(&mut e, &b[0].1, 4);
        assert!(sent_moves(&outs).is_empty(), "B landing replays nothing");
        // A' (base 3) is now stale too: refused once more, replayed once more.
        let a3 = sent_moves(&reject(&mut e, &a2[0].1, 4));
        assert_eq!(a3.len(), 1);
        assert_eq!(a3[0].0, 4);
        ack(&mut e, &a3[0].1, 5);
        assert!(e.pending.is_empty());
        assert_eq!(e.confirmed.revision, 5);
        let ups = upcoming_tracks(&e);
        assert_eq!(ups[0], "t5", "the first drag landed");
        assert_eq!(ups.len(), 4);
    }

    /// The same row dragged twice while someone else commits: the room
    /// refuses the first drop and takes the second. The first is not replayed
    /// over it, so the row ends where it was dropped last.
    #[test]
    fn a_drag_superseded_by_a_later_one_is_not_replayed() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let key = e.document().upcoming[3].key.clone();
        let a = sent_moves(&e.handle(Input::LocalOp {
            op: move_to(&e, key.clone(), 0),
        }));
        let b = sent_moves(&e.handle(Input::LocalOp {
            op: move_to(&e, key, 2),
        }));
        assert_eq!(upcoming_tracks(&e), ["t2", "t3", "t5", "t4"]);
        commit_from_b(
            &mut e,
            SessionOp::SetRepeat {
                mode: crate::api::RepeatMode::All,
            },
            3,
        );
        assert!(
            sent_moves(&reject(&mut e, &a[0].1, 3)).is_empty(),
            "superseded"
        );
        ack(&mut e, &b[0].1, 4);
        assert!(e.pending.is_empty());
        assert_eq!(upcoming_tracks(&e), ["t2", "t3", "t5", "t4"]);
    }

    #[test]
    fn a_replayed_edit_gives_up_after_a_few_refusals() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let mut id = sent_moves(&e.handle(Input::LocalOp {
            op: move_op(&e, 2, 0),
        }))[0]
            .1
            .clone();
        let mut sends = 0;
        for rev in 3..20 {
            let again = sent_moves(&reject(&mut e, &id, rev));
            if again.is_empty() {
                break;
            }
            sends += 1;
            id = again[0].1.clone();
        }
        assert_eq!(sends, MAX_REPLAYS as usize);
    }

    #[test]
    fn a_replayed_removal_never_skips_what_became_current() {
        let (mut e, _) = engine("a");
        joined_with_five(&mut e);
        let next = e.document().upcoming[0].key.clone();
        let first = wire_outs(&e.handle(Input::LocalOp {
            op: SessionOp::RemoveQueueItems { keys: vec![next] },
        }));
        let Msg::Op { op_id, .. } = &first[0].1 else {
            panic!("an op")
        };
        // The playing device's track ends first: what we removed is now current.
        commit_from_b(&mut e, SessionOp::Next, 3);
        assert_eq!(e.document().current.as_ref().unwrap().track, "t2");
        let outs = reject(&mut e, op_id, 3);
        assert!(
            wire_outs(&outs)
                .iter()
                .all(|(_, m)| !matches!(m, Msg::Op { .. })),
            "not replayed"
        );
        assert_eq!(e.document().current.as_ref().unwrap().track, "t2");
    }

    #[test]
    fn fenced_owner_releases_and_files_diverged_state() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc.clone())), vec![]);
        e.handle(Input::LocalOp { op: play_op() });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: "a-2".into(),
                    revision: 2,
                }),
            },
        );
        e.handle(Input::ClaimTransport { takeover: false });
        let lease = TransportLease {
            owner: Some("a".into()),
            epoch: 1,
            expires_at: 30_000.0,
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease,
                    ack_of: None,
                }),
            },
        );
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::LeaseChanged { owns: true, .. })));
        // network dies; we keep playing detached and make an offline change
        e.handle(Input::Disconnected { peer: "up".into() });
        assert!(e.owns_transport() && e.is_detached());
        e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        // meanwhile the session moved on: room at revision 5, someone else owns
        clock.0.store(200_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let mut moved = e.confirmed.clone();
        moved.revision = 5;
        moved.session_id = "s".into();
        moved.autoplay = true;
        let mut rep = replica_with(moved);
        rep.transport_lease = TransportLease {
            owner: Some("b".into()),
            epoch: 3,
            expires_at: 999_999.0,
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 200_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(rep),
                    members: vec![dev("b")],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })));
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::LeaseClaim {
                epoch_expected: Some(1),
                takeover: false,
                ..
            }
        )));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 3,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 3,
                        expires_at: 999_999.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::LeaseChanged { owns: false, .. })));
        assert!(!e.owns_transport());
    }

    /// The owner drops off the coordinator for a second and comes back. While
    /// cut off its own room granted it a lease under that room's epoch; what
    /// it sends the coordinator after rejoining must carry the coordinator's
    /// epoch again, or the coordinator fences it and the music stops while
    /// the lease still names this device.
    #[test]
    fn owner_rejoining_speaks_the_coordinators_epoch() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        e.handle(Input::LocalOp { op: play_op() });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: "a-2".into(),
                    revision: 2,
                }),
            },
        );
        e.handle(Input::ClaimTransport { takeover: false });
        let lease = TransportLease {
            owner: Some("a".into()),
            epoch: 305,
            expires_at: 999_999.0,
        };
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: lease.clone(),
                    ack_of: None,
                }),
            },
        );
        assert_eq!(e.held_epoch(), Some(305));
        let synced = e.confirmed.clone();

        e.handle(Input::Disconnected { peer: "up".into() });
        assert!(e.owns_transport() && e.is_detached());
        // Cut off, a track ends: only our own room hears of it.
        e.handle(Input::LocalOp {
            op: SessionOp::TrackEnded,
        });
        assert_ne!(
            e.held_epoch(),
            Some(305),
            "our own room granted its own epoch"
        );

        clock.0.store(11_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let mut rep = replica_with(synced);
        rep.transport_lease = lease.clone();
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 11_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(rep),
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        let w = wire_outs(&outs);
        assert!(w.iter().any(|(_, m)| matches!(
            m,
            Msg::LeaseClaim {
                epoch_expected: Some(305),
                ..
            }
        )));
        assert!(
            w.iter().any(|(_, m)| matches!(
                m,
                Msg::Op {
                    op: SessionOp::TrackEnded,
                    epoch: Some(305),
                    ..
                }
            )),
            "the offline track end is replayed under the coordinator's epoch: {w:?}"
        );
        assert_eq!(e.held_epoch(), Some(305), "back on the coordinator's epoch");

        // Before the coordinator answers the claim, the next track ends and
        // a heartbeat falls due.
        let mut outs = e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 11_100.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 11_100.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        outs.extend(e.handle(Input::LocalOp {
            op: SessionOp::TrackEnded,
        }));
        clock.0.store(30_000, Ordering::SeqCst);
        outs.extend(e.handle(Input::Tick));
        let w = wire_outs(&outs);
        let stamps: Vec<_> = w
            .iter()
            .filter_map(|(_, m)| match m {
                Msg::TransportStamp { epoch, .. } => Some(*epoch),
                _ => None,
            })
            .collect();
        let ops: Vec<_> = w
            .iter()
            .filter_map(|(_, m)| match m {
                Msg::Op { epoch, .. } => Some(*epoch),
                _ => None,
            })
            .collect();
        let beats: Vec<_> = w
            .iter()
            .filter_map(|(_, m)| match m {
                Msg::Heartbeat { epoch, .. } | Msg::LeaseHeartbeat { epoch, .. } => Some(*epoch),
                _ => None,
            })
            .collect();
        assert_eq!(stamps, vec![305], "{w:?}");
        assert_eq!(ops, vec![Some(305)], "{w:?}");
        assert_eq!(beats, vec![305], "{w:?}");
        assert!(e.owns_transport());
    }

    /// The owner's link to the coordinator stalls without closing: its
    /// heartbeats go unanswered, the coordinator lapses the lease, and when
    /// the link comes back the lapse and the fences for what was stuck
    /// arrive. Nobody took over, so the owner claims the lease back and
    /// keeps playing instead of stopping.
    #[test]
    fn owner_reclaims_a_lease_lapsed_over_a_stalled_link() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 316,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        assert_eq!(e.held_epoch(), Some(316));

        // The link stalls: heartbeats and a stamp go out, nothing comes back.
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 12_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        for t in (11_000..=30_000).step_by(1_000) {
            clock.0.store(t, Ordering::SeqCst);
            e.handle(Input::Tick);
        }
        assert!(e.owns_transport() && e.is_detached());

        // It comes back: first the coordinator's lapse.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: None,
                        epoch: 317,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(e.owns_transport());
        let sent_at = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim {
                    epoch_expected: None,
                    takeover: false,
                    sent_at,
                } => Some(*sent_at),
                _ => None,
            })
            .expect("claims the lease back");

        // A fence for a stuck heartbeat, answered before the claim.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 317,
                    lease: TransportLease {
                        owner: None,
                        epoch: 317,
                        expires_at: 30_000.0,
                    },
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(e.owns_transport());

        // The claim is granted: our stamp goes out again under the new epoch.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 318,
                        expires_at: 50_000.0,
                    },
                    ack_of: Some(sent_at),
                }),
            },
        );
        assert_eq!(e.held_epoch(), Some(318));
        assert!(!e.is_detached());
        let stamps: Vec<_> = wire_outs(&outs)
            .into_iter()
            .filter_map(|(_, m)| match m {
                Msg::TransportStamp { key, epoch, .. } => Some((key, epoch)),
                _ => None,
            })
            .collect();
        assert_eq!(stamps, vec![(Some("k2".to_string()), 318)]);

        // A fence for something sent before the grant arrived names us at
        // the epoch we now hold: no reason to stop.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 318,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 318,
                        expires_at: 50_000.0,
                    },
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(e.owns_transport());

        // Had another device taken the lease meanwhile, we would stop.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 319,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 319,
                        expires_at: 70_000.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(!e.owns_transport());
    }

    /// `a` was cut off and holds the transport (playing here or paused, last
    /// stamped at 12 s), optionally ending a track meanwhile (an owner op);
    /// `b` holds the coordinator's lease and last stamped playing or paused
    /// at `owner_stamped_at`. Rejoins the coordinator, whose document did not
    /// move; returns the engine and what the welcome sent.
    fn rejoin(
        playing_here: bool,
        owner_playing: bool,
        owner_stamped_at: EpochMs,
        track_ended: bool,
        next_track_at: Option<EpochMs>,
    ) -> (Engine, Vec<Output>) {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc.clone())), vec![]);
        e.handle(Input::Disconnected { peer: "up".into() });
        e.handle(Input::ClaimTransport { takeover: false });
        e.handle(Input::LocalStamp {
            key: Some("k1".into()),
            track_id: Some("t1".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: playing_here,
            },
            played_ms: 0,
            started_at: 12_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        assert!(e.owns_transport());
        if let Some(at) = next_track_at {
            // The same play moving on to the next track.
            e.handle(Input::LocalStamp {
                key: Some("k2".into()),
                track_id: Some("t2".into()),
                position: PositionStamp {
                    position_ms: 0,
                    taken_at: at,
                    rate: 1.0,
                    is_playing: playing_here,
                },
                played_ms: 0,
                started_at: at,
                scrobbled: false,
                volume: None,
                renderer: None,
            });
        }
        if track_ended {
            e.handle(Input::LocalOp {
                op: SessionOp::TrackEnded,
            });
        }
        clock.0.store(200_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let mut rep = replica_with(room_doc);
        rep.transport_lease = TransportLease {
            owner: Some("b".into()),
            epoch: 162,
            expires_at: 999_999.0,
        };
        rep.last_stamp = Some(LastStamp {
            device_id: "b".into(),
            device_name: "b".into(),
            key: Some("k0".into()),
            position: PositionStamp {
                position_ms: 25_000,
                taken_at: owner_stamped_at,
                rate: 1.0,
                is_playing: owner_playing,
            },
            played_ms: 0,
            started_at: 0.0,
            scrobbled: false,
        });
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 200_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(rep),
                    members: vec![dev("b")],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        (e, outs)
    }

    fn rejoin_claim(playing_here: bool, owner_playing: bool, owner_stamped_at: EpochMs) -> Msg {
        rejoin_claim_after(playing_here, owner_playing, owner_stamped_at, None)
    }

    fn rejoin_claim_after(
        playing_here: bool,
        owner_playing: bool,
        owner_stamped_at: EpochMs,
        next_track_at: Option<EpochMs>,
    ) -> Msg {
        let (_, outs) = rejoin(
            playing_here,
            owner_playing,
            owner_stamped_at,
            false,
            next_track_at,
        );
        wire_outs(&outs)
            .into_iter()
            .map(|(_, m)| m)
            .find(|m| matches!(m, Msg::LeaseClaim { .. }))
            .expect("a lease claim on rejoining")
    }

    /// R-20261209-xydg: the phone pressed play while still connecting (its
    /// own room granted the transport) as the Mac sat paused holding the
    /// coordinator's lease. Rejoining, a plain claim was refused and the
    /// phone stopped: nothing played, and the earbuds' play button then
    /// started the Mac. The newer play here takes the transport over.
    #[test]
    fn playing_while_cut_off_takes_over_from_a_paused_owner() {
        assert!(matches!(
            rejoin_claim(true, false, 10_000.0),
            Msg::LeaseClaim { takeover: true, .. }
        ));
    }

    /// The owner keeps the lease when it plays, when it paused after our
    /// last play (the user took over there, then stopped), and when nothing
    /// plays here either.
    #[test]
    fn rejoining_leaves_the_lease_with_an_owner_that_has_the_last_word() {
        for (playing_here, owner_playing, owner_stamped_at) in [
            (true, true, 10_000.0),
            (true, false, 150_000.0),
            (false, false, 10_000.0),
        ] {
            assert!(
                matches!(
                    rejoin_claim(playing_here, owner_playing, owner_stamped_at),
                    Msg::LeaseClaim {
                        takeover: false,
                        ..
                    }
                ),
                "{playing_here} {owner_playing} {owner_stamped_at}"
            );
        }
        // Played on here through an outage; the user took over on `b` and
        // paused it there. A track change here since is still the old play.
        assert!(matches!(
            rejoin_claim_after(true, false, 150_000.0, Some(180_000.0)),
            Msg::LeaseClaim {
                takeover: false,
                ..
            }
        ));
    }

    /// As in the report, an owner op made while cut off goes to the room
    /// ahead of the takeover claim, under the epoch our own room granted: the
    /// room fences it (naming the old owner) before granting the takeover.
    /// That must not make us let go; the grant replays the op.
    #[test]
    fn a_takeover_on_rejoining_survives_its_own_fenced_ops() {
        let (mut e, outs) = rejoin(true, false, 10_000.0, true, None);
        let wire = wire_outs(&outs);
        let op_id = wire
            .iter()
            .find_map(|(_, m)| match m {
                Msg::Op {
                    op: SessionOp::TrackEnded,
                    op_id,
                    ..
                } => Some(op_id.clone()),
                _ => None,
            })
            .expect("the offline track end goes to the room");
        let sent_at = wire
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim {
                    takeover: true,
                    sent_at,
                    ..
                } => Some(*sent_at),
                _ => None,
            })
            .expect("a takeover claim");
        let mac = TransportLease {
            owner: Some("b".into()),
            epoch: 162,
            expires_at: 999_999.0,
        };
        let mut outs = Vec::new();
        let doc = e.confirmed.clone();
        for msg in [
            Msg::OpReject {
                op_id,
                current_revision: 1,
                reason: RejectReason::Fenced,
                document: doc,
            },
            Msg::LeaseFenced {
                current_epoch: 162,
                lease: mac,
            },
            Msg::LeaseGranted {
                lease: TransportLease {
                    owner: Some("a".into()),
                    epoch: 163,
                    expires_at: 999_999.0,
                },
                ack_of: Some(sent_at),
            },
        ] {
            outs.extend(lan_in(
                &mut e,
                Input::WireIn {
                    peer: "up2".into(),
                    msg: WireMessage::new(msg),
                },
            ));
        }
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(e.owns_transport());
        assert_eq!(e.held_epoch(), Some(163));
        let wire = wire_outs(&outs);
        assert!(wire.iter().any(|(_, m)| matches!(
            m,
            Msg::Op {
                op: SessionOp::TrackEnded,
                epoch: Some(163),
                ..
            }
        )));
        assert!(!wire
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseRelease { .. })));
    }

    /// `a` holds the lease at epoch 316 with a stamp playing or paused, and
    /// its link has stalled long enough for both it and the room to lapse it.
    fn owner_after_a_stall(playing: bool) -> (Engine, Arc<TestClock>) {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 316,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: playing,
            },
            played_ms: 0,
            started_at: 12_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        for t in (11_000..=30_000).step_by(1_000) {
            clock.0.store(t, Ordering::SeqCst);
            e.handle(Input::Tick);
        }
        assert!(e.owns_transport() && e.is_detached());
        (e, clock)
    }

    fn lapse(epoch: u32) -> WireMessage {
        WireMessage::new(Msg::LeaseGranted {
            lease: TransportLease {
                owner: None,
                epoch,
                expires_at: 30_000.0,
            },
            ack_of: None,
        })
    }

    /// The owner plays t1 at room revision 2 under epoch 316, then its link
    /// stalls: it ends t1 (an owner op) and skips t2 into the void, playing
    /// t3. The link comes back after the room lapsed the lease and the room
    /// fences the owner op. Returns the engine, the room's document and the
    /// two op ids.
    fn owner_with_ops_stuck_in_a_stall() -> (Engine, SessionDocument, Vec<String>) {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        let outs = e.handle(Input::LocalOp { op: play_op() });
        let play_id = wire_outs(&outs)
            .into_iter()
            .find_map(|(_, m)| match m {
                Msg::Op { op_id, .. } => Some(op_id),
                _ => None,
            })
            .expect("op sent");
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: play_id,
                    revision: 2,
                }),
            },
        );
        let room_doc = e.confirmed.clone();
        assert_eq!(room_doc.current.as_ref().unwrap().track, "t1");
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 316,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        e.handle(Input::LocalStamp {
            key: Some("k3".into()),
            track_id: Some("t3".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 12_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        let mut ids = vec![];
        for op in [SessionOp::TrackEnded, SessionOp::Next] {
            let outs = e.handle(Input::LocalOp { op });
            ids.extend(wire_outs(&outs).into_iter().filter_map(|(_, m)| match m {
                Msg::Op { op_id, .. } => Some(op_id),
                _ => None,
            }));
        }
        assert_eq!(ids.len(), 2);
        assert_eq!(e.document().current.as_ref().unwrap().track, "t3");
        for t in (11_000..=30_000).step_by(1_000) {
            clock.0.store(t, Ordering::SeqCst);
            e.handle(Input::Tick);
        }
        assert!(e.owns_transport() && e.is_detached());
        (e, room_doc, ids)
    }

    fn op_reject(op_id: &str, reason: RejectReason, document: &SessionDocument) -> Input {
        Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::OpReject {
                op_id: op_id.into(),
                current_revision: document.revision,
                reason,
                document: document.clone(),
            }),
        }
    }

    fn rolled_back(outs: &[Output]) -> bool {
        outs.iter().any(|o| {
            matches!(
                o,
                Output::DocumentChanged {
                    cause: DocChange::Rollback,
                    ..
                }
            )
        })
    }

    /// R-20261129-cc4e: switching from Wi-Fi to mobile data stalled the
    /// owner's link; the room lapsed its lease and fenced the auto-advance
    /// stuck on it. The owner rolled the queue back to the room's copy (the
    /// previous song) and stopped. Nobody took over, so it claims the lease
    /// back and replays its ops instead, and the music never moves.
    #[test]
    fn owner_replays_ops_fenced_by_a_lapsed_lease() {
        let (mut e, room_doc, ids) = owner_with_ops_stuck_in_a_stall();
        let outs = lan_in(&mut e, op_reject(&ids[0], RejectReason::Fenced, &room_doc));
        assert!(
            !rolled_back(&outs),
            "waits for the room's word on the lease"
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        // The Next was chained on the refused op: stale.
        let outs = lan_in(&mut e, op_reject(&ids[1], RejectReason::Stale, &room_doc));
        assert!(!rolled_back(&outs));
        assert_eq!(e.document().current.as_ref().unwrap().track, "t3");

        // The fence that follows: the lease lapsed, nobody holds it.
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 317,
                    lease: TransportLease {
                        owner: None,
                        epoch: 317,
                        expires_at: 30_000.0,
                    },
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                ..
            }
        )));

        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 318,
                        expires_at: 60_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::DocumentChanged { .. })));
        assert!(!outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        let resent: Vec<(String, u32, Option<u32>)> = wire_outs(&outs)
            .into_iter()
            .filter_map(|(_, m)| match m {
                Msg::Op {
                    op_id,
                    base_revision,
                    epoch,
                    ..
                } => Some((op_id, base_revision, epoch)),
                _ => None,
            })
            .collect();
        assert_eq!(
            resent,
            vec![(ids[0].clone(), 2, Some(318)), (ids[1].clone(), 3, None)]
        );
        assert!(e.owns_transport() && !e.is_detached());
        assert_eq!(e.document().current.as_ref().unwrap().track, "t3");
    }

    fn lapsed_fence_then_grant(e: &mut Engine) -> Vec<Output> {
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 317,
                    lease: TransportLease {
                        owner: None,
                        epoch: 317,
                        expires_at: 30_000.0,
                    },
                }),
            },
        );
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 318,
                        expires_at: 60_000.0,
                    },
                    ack_of: None,
                }),
            },
        )
    }

    fn sent_ops(outs: &[Output]) -> Vec<(String, u32)> {
        wire_outs(outs)
            .into_iter()
            .filter_map(|(_, m)| match m {
                Msg::Op {
                    op_id,
                    base_revision,
                    ..
                } => Some((op_id, base_revision)),
                _ => None,
            })
            .collect()
    }

    /// An op chained after the fenced one that the room took anyway (its
    /// base matched) is in the session: replaying it would skip twice.
    #[test]
    fn a_held_op_the_room_accepted_is_not_replayed() {
        let (mut e, room_doc, ids) = owner_with_ops_stuck_in_a_stall();
        lan_in(&mut e, op_reject(&ids[0], RejectReason::Fenced, &room_doc));
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: ids[1].clone(),
                    revision: 3,
                }),
            },
        );
        assert_eq!(e.pending_count(), 1);
        let outs = lapsed_fence_then_grant(&mut e);
        assert_eq!(sent_ops(&outs), vec![(ids[0].clone(), 3)]);
    }

    /// A local op made while the fence is unsettled waits behind the held
    /// ones instead of going out on a base the room never saw.
    #[test]
    fn a_local_op_during_the_fence_goes_after_the_held_ones() {
        let (mut e, room_doc, ids) = owner_with_ops_stuck_in_a_stall();
        lan_in(&mut e, op_reject(&ids[0], RejectReason::Fenced, &room_doc));
        let outs = e.handle(Input::LocalOp {
            op: SessionOp::Previous,
        });
        assert!(sent_ops(&outs).is_empty());
        lan_in(&mut e, op_reject(&ids[1], RejectReason::Stale, &room_doc));
        let shown = e.document().current.clone();
        let outs = lapsed_fence_then_grant(&mut e);
        let sent = sent_ops(&outs);
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0], (ids[0].clone(), 2));
        assert_eq!(sent[1], (ids[1].clone(), 3));
        assert_eq!(sent[2].1, 4);
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::DocumentChanged { .. })));
        assert_eq!(e.document().current, shown);
    }

    /// A local op made while the fence was unsettled never reached the room:
    /// when the lease turns out lost it still goes, on the room's document.
    #[test]
    fn a_local_op_during_a_lost_fence_still_goes() {
        let (mut e, room_doc, ids) = owner_with_ops_stuck_in_a_stall();
        lan_in(&mut e, op_reject(&ids[0], RejectReason::Fenced, &room_doc));
        let outs = e.handle(Input::LocalOp {
            op: SessionOp::Previous,
        });
        let later = e.pending.back().map(|p| p.op_id.clone());
        assert!(sent_ops(&outs).is_empty() && later.is_none());
        lan_in(&mut e, op_reject(&ids[1], RejectReason::Stale, &room_doc));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 317,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 317,
                        expires_at: 60_000.0,
                    },
                }),
            },
        );
        assert!(rolled_back(&outs));
        let sent = sent_ops(&outs);
        assert_eq!(sent.len(), 1);
        assert!(!ids.contains(&sent[0].0));
        assert_eq!(sent[0].1, 2);
    }

    /// The same fence when another device took the lease meanwhile: the ops
    /// are final, so the queue goes back to the room's and we let go.
    #[test]
    fn owner_rolls_back_ops_fenced_by_another_owner() {
        let (mut e, room_doc, ids) = owner_with_ops_stuck_in_a_stall();
        lan_in(&mut e, op_reject(&ids[0], RejectReason::Fenced, &room_doc));
        lan_in(&mut e, op_reject(&ids[1], RejectReason::Stale, &room_doc));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseFenced {
                    current_epoch: 317,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 317,
                        expires_at: 60_000.0,
                    },
                }),
            },
        );
        assert!(rolled_back(&outs));
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(!e.owns_transport());
        assert_eq!(e.document().current.as_ref().unwrap().track, "t1");
    }

    /// A paused owner has no music to keep going: it lets a lapsed lease go,
    /// so other devices see nobody playing and play there.
    #[test]
    fn paused_owner_lets_a_lapsed_lease_go() {
        let (mut e, _) = owner_after_a_stall(false);
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: lapse(317),
            },
        );
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { .. })));
        assert!(!e.owns_transport());
    }

    /// Letting a paused play's lease go leaves it paused where it was, not
    /// the room's stamp from before we held it (another device, playing)
    /// running on to the end of the track.
    #[test]
    fn a_released_paused_play_stays_paused() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.transport.position = PositionStamp {
            position_ms: 100_000,
            taken_at: 1_000.0,
            rate: 1.0,
            is_playing: true,
        };
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 316,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 209_375,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: false,
            },
            played_ms: 0,
            started_at: 2_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: lapse(317),
            },
        );
        assert!(!e.owns_transport());
        clock.0.store(600_000, Ordering::SeqCst);
        let t = e.transport();
        assert!(!t.position.is_playing, "{t:?}");
        assert_eq!(e.position_ms(), 209_375);
    }

    /// Stopped here, before the room hears of it: the lease still names us
    /// but nothing plays, and what shows is our own stamp, not the room's
    /// from before we held the lease.
    #[test]
    fn a_stopped_play_shows_our_stamp_before_the_room_hears() {
        let (mut e, clock) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.transport.position = PositionStamp {
            position_ms: 100_000,
            taken_at: 1_000.0,
            rate: 1.0,
            is_playing: true,
        };
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 316,
                        expires_at: 30_000.0,
                    },
                    ack_of: None,
                }),
            },
        );
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 5_000,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 2_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        e.handle(Input::ReleaseTransport);
        assert!(!e.owns_transport());
        assert_eq!(e.transport().lease.owner.as_deref(), Some("a"));
        clock.0.store(60_000, Ordering::SeqCst);
        let t = e.transport();
        assert!(!t.position.is_playing, "{t:?}");
        assert_eq!(e.position_ms(), 5_000);
    }

    /// Nobody holds the lease: nothing plays, even if the owner's last stamp
    /// (it went quiet mid-track) said it did.
    #[test]
    fn nothing_plays_while_nobody_holds_the_lease() {
        let (mut e, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.transport.position = PositionStamp {
            position_ms: 100_000,
            taken_at: 1_000.0,
            rate: 1.0,
            is_playing: true,
        };
        attach(&mut e, Some(replica_with(room_doc)), vec![]);
        assert!(e.transport().lease.owner.is_none());
        assert!(!e.transport().position.is_playing);
    }

    /// Stopped while the reclaim is in flight: the grant that answers it
    /// comes back for a lease we no longer want, so it is given straight back
    /// (and the room's broadcast of it is no grant either).
    #[test]
    fn a_reclaim_granted_after_letting_go_is_given_back() {
        let (mut e, clock) = owner_after_a_stall(true);
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: lapse(317),
            },
        );
        let sent_at = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim { sent_at, .. } => Some(*sent_at),
                _ => None,
            })
            .expect("claims the lease back");
        clock.0.store(30_500, Ordering::SeqCst);
        e.handle(Input::ReleaseTransport);
        assert!(!e.owns_transport());
        let granted = TransportLease {
            owner: Some("a".into()),
            epoch: 318,
            expires_at: 50_000.0,
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: granted.clone(),
                    ack_of: Some(sent_at),
                }),
            },
        );
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseRelease { epoch: 318 })));
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::LeaseChanged { owns: true, .. })));
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: granted,
                    ack_of: None,
                }),
            },
        );
        assert!(!e.owns_transport());

        // A later claim of ours is granted as usual.
        clock.0.store(31_000, Ordering::SeqCst);
        let outs = e.handle(Input::ClaimTransport { takeover: false });
        let sent_at = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim { sent_at, .. } => Some(*sent_at),
                _ => None,
            })
            .expect("claims");
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 320,
                        expires_at: 51_000.0,
                    },
                    ack_of: Some(sent_at),
                }),
            },
        );
        assert!(e.owns_transport());
    }

    /// Stop, then Play, both while the reclaim is in flight. The room grants
    /// the reclaim, then renews the same epoch for the new claim. The first
    /// is given back; the second must not be lost with it, so it asks again
    /// and holds the fresh epoch the room grants after the release.
    #[test]
    fn play_after_a_stop_survives_the_reclaim_being_given_back() {
        fn claim_sent_at(outs: &[Output]) -> f64 {
            wire_outs(outs)
                .iter()
                .find_map(|(_, m)| match m {
                    Msg::LeaseClaim { sent_at, .. } => Some(*sent_at),
                    _ => None,
                })
                .expect("claims")
        }
        let (mut e, clock) = owner_after_a_stall(true);
        let reclaim = claim_sent_at(&lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: lapse(317),
            },
        ));
        clock.0.store(30_500, Ordering::SeqCst);
        e.handle(Input::ReleaseTransport);
        clock.0.store(31_000, Ordering::SeqCst);
        let play = claim_sent_at(&e.handle(Input::ClaimTransport { takeover: false }));
        let granted = |ack: f64| {
            WireMessage::new(Msg::LeaseGranted {
                lease: TransportLease {
                    owner: Some("a".into()),
                    epoch: 318,
                    expires_at: 50_000.0,
                },
                ack_of: Some(ack),
            })
        };
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: granted(reclaim),
            },
        );
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: granted(play),
            },
        );
        assert!(!e.owns_transport(), "318 is on its way back");
        let again = claim_sent_at(&outs);
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: lapse(319),
            },
        );
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 320,
                        expires_at: 51_000.0,
                    },
                    ack_of: Some(again),
                }),
            },
        );
        assert!(e.owns_transport());
        assert_eq!(e.held_epoch(), Some(320));
    }

    /// A device that does not play picks itself (or another device): it asks
    /// the owner through the room, and the owner hands off without a picker.
    #[test]
    fn non_owner_pulls_playback_through_the_owner() {
        let lease_a = TransportLease {
            owner: Some("a".into()),
            epoch: 1,
            expires_at: 99_999.0,
        };
        // the puller
        let (mut b, _) = engine("b");
        attach(&mut b, None, vec![dev("a")]);
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: lease_a.clone(),
                }),
            },
        );
        assert!(!b.owns_transport());
        let outs = b.handle(Input::HandoffTo {
            device_id: "b".into(),
        });
        assert!(wire_outs(&outs).iter().any(
            |(_, m)| matches!(m, Msg::HandoffRequest { target, from } if target == "b" && from == "b")
        ));
        // naming the device that already plays asks nobody
        let outs = b.handle(Input::HandoffTo {
            device_id: "a".into(),
        });
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffRequest { .. })));

        // the owner, with no picker open
        let (mut a, _) = engine("a");
        attach(&mut a, None, vec![dev("b")]);
        a.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut a,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: lease_a,
                }),
            },
        );
        a.handle(Input::LocalStamp {
            key: Some("k".into()),
            track_id: Some("t".into()),
            position: PositionStamp {
                position_ms: 1000,
                taken_at: 10_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 1000,
            started_at: 5.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        let outs = lan_in(
            &mut a,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::HandoffRequest {
                    target: "b".into(),
                    from: "b".into(),
                }),
            },
        );
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::HandoffTakeover { target, key, track_id, epoch: 1, .. }
                if target == "b" && key == "k" && track_id == "t"
        )));
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(!a.owns_transport());
    }

    /// Other devices only hear the lease when it changes, so the owner's
    /// `expiresAt` is long past for them while it plays on. A pull still
    /// asks the owner, and takes the lease over from the owner's last stamp
    /// when no handoff comes (a room too old to relay the request).
    #[test]
    fn pull_works_on_a_stale_lease_and_falls_back_to_a_takeover() {
        let (mut b, clock) = engine("b");
        b.cfg.upstream_idle_ms = 1e12;
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.current = Some(crate::api::QueueItem {
            settled: false,
            key: "k".into(),
            track: "t".into(),
            source: crate::api::QueueSource::Inserted,
            unavailable: false,
            added: false,
            queued: false,
            ordinal: 0,
        });
        attach(&mut b, Some(replica_with(room_doc)), vec![dev("a")]);
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 30_000.0,
                    },
                }),
            },
        );
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::TransportStamp {
                    device_id: "a".into(),
                    key: Some("k".into()),
                    position: PositionStamp {
                        position_ms: 50_000,
                        taken_at: 60_000.0,
                        rate: 1.0,
                        is_playing: true,
                    },
                    played_ms: 50_000,
                    started_at: 7.0,
                    scrobbled: false,
                    epoch: 1,
                    volume: None,
                    renderer: None,
                }),
            },
        );
        // a minute on: the lease b knows "expired" 40 s ago
        clock.0.store(70_000, Ordering::SeqCst);
        let outs = b.handle(Input::HandoffTo {
            device_id: "b".into(),
        });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffRequest { target, .. } if target == "b")));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { .. })));
        // no takeover arrives: b claims the lease itself
        clock
            .0
            .store(70_000 + PULL_FALLBACK_MS as u64, Ordering::SeqCst);
        let outs = b.handle(Input::Tick);
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { takeover: true, .. })));
        let outs = lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 2,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::TakeTransport { key, track_id, position_ms, played_ms, started_at, play: true, .. }
                if key == "k" && track_id == "t" && (62_000..=64_000).contains(position_ms)
                    && *played_ms == *position_ms && *started_at == 7.0
        )));
        assert!(b.owns_transport());
        // and no second claim later
        clock.0.store(90_000, Ordering::SeqCst);
        let outs = b.handle(Input::Tick);
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { .. })));
    }

    /// With nobody playing, picking this device takes the last play over at
    /// once.
    #[test]
    fn pull_with_no_owner_claims_at_once() {
        let (mut b, _) = engine("b");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.current = Some(crate::api::QueueItem {
            settled: false,
            key: "k".into(),
            track: "t".into(),
            source: crate::api::QueueSource::Inserted,
            unavailable: false,
            added: false,
            queued: false,
            ordinal: 0,
        });
        let mut rep = replica_with(room_doc);
        rep.last_stamp = Some(crate::connect::wire::LastStamp {
            device_id: "a".into(),
            device_name: "A".into(),
            key: Some("k".into()),
            position: PositionStamp {
                position_ms: 5_000,
                taken_at: 9_000.0,
                rate: 1.0,
                is_playing: false,
            },
            played_ms: 5_000,
            started_at: 3.0,
            scrobbled: false,
        });
        attach(&mut b, Some(rep), vec![dev("a")]);
        let outs = b.handle(Input::HandoffTo {
            device_id: "b".into(),
        });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { takeover: true, .. })));
        let outs = lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("b".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::TakeTransport {
                position_ms: 5_000,
                play: true,
                ..
            }
        )));
    }

    #[test]
    fn handoff_source_and_target_sequence() {
        let (mut src, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(
            &mut src,
            Some(replica_with(room_doc.clone())),
            vec![dev("b"), dev("c")],
        );
        src.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut src,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        src.handle(Input::LocalStamp {
            key: Some("k".into()),
            track_id: Some("t".into()),
            position: PositionStamp {
                position_ms: 1000,
                taken_at: 10_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 1000,
            started_at: 5.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        let outs = src.handle(Input::OpenPicker);
        let w = wire_outs(&outs);
        assert!(w
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffPickerOpen { .. })));
        assert_eq!(
            w.iter()
                .filter(|(_, m)| matches!(m, Msg::HandoffPrepare { .. }))
                .count(),
            2
        );
        assert!(outs.iter().any(
            |o| matches!(o, Output::PickerChanged { open: true, targets } if targets.len() == 2)
        ));
        let outs = lan_in(
            &mut src,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::HandoffReady {
                    from: "a".into(),
                    target: "b".into(),
                    key: "k".into(),
                    ready: true,
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(o, Output::PickerChanged { targets, .. } if targets.iter().any(|d| d.id == "b" && d.ready))));
        let outs = src.handle(Input::HandoffTo {
            device_id: "b".into(),
        });
        let w = wire_outs(&outs);
        assert!(w.iter().any(|(_, m)| matches!(m, Msg::HandoffTakeover { target, epoch: 1, played_ms, .. } if target == "b" && *played_ms >= 1000)));
        assert!(outs.iter().any(|o| matches!(o, Output::ReleaseTransport)));
        assert!(!src.owns_transport());

        // target side
        let (mut tgt, _) = engine("b");
        attach(&mut tgt, Some(replica_with(room_doc)), vec![dev("a")]);
        let outs = lan_in(
            &mut tgt,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::HandoffPrepare {
                    from: "a".into(),
                    target: "b".into(),
                    key: "k".into(),
                    track_id: "t".into(),
                    position_ms: 1000,
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::PreBuffer {
                position_ms: 1000,
                ..
            }
        )));
        let outs = tgt.handle(Input::PreBufferReady { key: "k".into() });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffReady { ready: true, .. })));
        let outs = lan_in(
            &mut tgt,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::HandoffTakeover {
                    from: "a".into(),
                    target: "b".into(),
                    key: "k".into(),
                    track_id: "t".into(),
                    position_ms: 1500,
                    played_ms: 1500,
                    started_at: 5.0,
                    scrobbled: false,
                    epoch: 1,
                    lease: Some(TransportLease {
                        owner: Some("b".into()),
                        epoch: 2,
                        expires_at: 99_999.0,
                    }),
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::TakeTransport {
                position_ms: 1500,
                played_ms: 1500,
                play: true,
                ..
            }
        )));
        assert!(tgt.owns_transport());
        assert_eq!(tgt.held_epoch(), Some(2));
    }

    #[test]
    fn prebuffer_times_out_and_is_discarded() {
        let (mut e, clock) = engine("b");
        e.cfg.upstream_idle_ms = 1e12;
        attach(&mut e, None, vec![dev("a")]);
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::HandoffPrepare {
                    from: "a".into(),
                    target: "b".into(),
                    key: "k".into(),
                    track_id: "t".into(),
                    position_ms: 0,
                }),
            },
        );
        clock.0.store(10_000 + 61_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(outs.iter().any(|o| matches!(o, Output::DiscardPreBuffer)));
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffReady { ready: false, .. })));
    }

    #[test]
    fn resume_offer_is_dormant_and_explicit() {
        let (mut e, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.current = Some(crate::api::QueueItem {
            settled: false,
            key: "k".into(),
            track: "t".into(),
            source: crate::api::QueueSource::Inserted,
            unavailable: false,
            added: false,
            queued: false,
            ordinal: 0,
        });
        let mut rep = replica_with(room_doc);
        rep.last_stamp = Some(crate::connect::wire::LastStamp {
            device_id: "pixel".into(),
            device_name: "Pixel".into(),
            key: Some("k".into()),
            position: PositionStamp {
                position_ms: 30_000,
                taken_at: 9_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 30_000,
            started_at: 1.0,
            scrobbled: false,
        });
        let outs = attach(&mut e, Some(rep), vec![]);
        let draft = outs.iter().find_map(|o| match o {
            Output::ResumeOffer(Some(d)) => Some(d.clone()),
            _ => None,
        });
        let draft = draft.expect("offer");
        assert_eq!(draft.device_name, "Pixel");
        assert_eq!(draft.position_ms, 31_000);
        assert!(!outs.iter().any(|o| matches!(
            o,
            Output::TakeTransport { .. } | Output::LeaseChanged { owns: true, .. }
        )));
        let outs = e.handle(Input::ResumeHere);
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { takeover: true, .. })));
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 4,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::TakeTransport {
                position_ms: 31_000,
                played_ms: 31_000,
                ..
            }
        )));
        assert!(outs.iter().any(|o| matches!(o, Output::ResumeOffer(None))));
        assert!(e.resume_offer().is_none());
    }

    #[test]
    fn scrobble_verdicts_follow_the_room_and_defer_when_cut_off() {
        let (mut e, clock) = engine("a");
        // alone: own room answers immediately
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: true, .. })));
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: false, .. }))); // already scrobbled here
        attach(&mut e, None, vec![]);
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t2".into(),
            started_at: 2.0,
        });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::ScrobbleDedupeQuery { .. })));
        let qid = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::ScrobbleDedupeQuery { query_id, .. } => Some(query_id.clone()),
                _ => None,
            })
            .unwrap();
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::ScrobbleDedupeAnswer {
                    query_id: qid,
                    duplicate: true,
                }),
            },
        );
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: false, .. })));
        // cut off: defer, then local judgement after the grace period
        e.handle(Input::Disconnected { peer: "up".into() });
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t3".into(),
            started_at: 3.0,
        });
        assert!(!outs.iter().any(|o| matches!(o, Output::Scrobble { .. })));
        clock.0.store(10_000 + 700_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: true, .. })));
    }

    /// A play that left this device and came back reaches its threshold
    /// here again while its first verdict is still pending. The room answers
    /// each of our own queries "not a duplicate", so a second wait would be
    /// submitted twice (sim seed 860326).
    #[test]
    fn reaching_a_pending_play_again_waits_for_the_one_verdict() {
        let (mut e, clock) = engine("a");
        let queries = |outs: &[Output]| {
            wire_outs(outs)
                .iter()
                .filter(|(_, m)| matches!(m, Msg::ScrobbleDedupeQuery { .. }))
                .count()
        };
        let reach = |e: &mut Engine| {
            e.handle(Input::ScrobbleReached {
                track_id: "t".into(),
                started_at: 1.0,
            })
        };
        attach(&mut e, None, vec![]);
        assert_eq!(queries(&reach(&mut e)), 1);
        // again while the query is out
        let outs = reach(&mut e);
        assert_eq!(queries(&outs), 0);
        assert!(scrobble_verdicts(&outs).is_empty());
        // again while cut off, the query now deferred
        e.handle(Input::Disconnected { peer: "up".into() });
        let outs = reach(&mut e);
        assert!(scrobble_verdicts(&outs).is_empty());
        // judged alone after the grace: once
        clock.0.store(10_000 + 700_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert_eq!(scrobble_verdicts(&outs), vec![true]);
        let outs = reach(&mut e);
        assert_eq!(scrobble_verdicts(&outs), vec![false]);
    }

    /// The second reach finds the play shared (it came back from another
    /// device): the wait it joins becomes a shared one, with the longer
    /// grace, counted from the first wait.
    #[test]
    fn reaching_a_pending_play_again_once_shared_makes_its_wait_shared() {
        let (mut e, clock) = engine("a");
        attach(&mut e, None, vec![]);
        e.handle(Input::Disconnected { peer: "up".into() });
        let reach = |e: &mut Engine| {
            e.handle(Input::ScrobbleReached {
                track_id: "t".into(),
                started_at: 5_000.0,
            })
        };
        assert!(scrobble_verdicts(&reach(&mut e)).is_empty());
        e.mark_shared(5_000.0);
        assert!(scrobble_verdicts(&reach(&mut e)).is_empty());
        let awaiting: Vec<Option<EpochMs>> = e
            .known_scrobbled()
            .iter()
            .map(|k| k.awaiting_since)
            .collect();
        assert_eq!(awaiting, vec![Some(10_000.0)]);
        // the plain grace no longer settles it
        clock.0.store(10_000 + 700_000, Ordering::SeqCst);
        assert!(scrobble_verdicts(&e.handle(Input::Tick)).is_empty());
    }

    fn connect_id(outs: &[Output]) -> Option<u64> {
        outs.iter().find_map(|o| match o {
            Output::Connect { attempt_id, .. } => Some(*attempt_id),
            _ => None,
        })
    }

    /// A new engine (the session reopened) continues the old one's attempt
    /// ids, so a report of the old engine's attempt can't pass for its own.
    #[test]
    fn a_new_engine_continues_the_connect_ids() {
        let (mut old, _) = engine("a");
        let first = connect_id(&old.handle(Input::SetCoordinatorUrl(Some("wss://c/".into()))))
            .expect("connects");
        let (mut e, _) = engine("a");
        e.continue_connect_ids(old.connect_seq());
        let next = connect_id(&e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into()))))
            .expect("connects");
        assert!(next > first);
        e.handle(Input::ConnectFailed {
            attempt_id: first,
            error: "old".into(),
        });
        assert_eq!(in_flight(&e), next, "the old engine's report is ignored");
    }

    /// An attempt the engine timed out that reports much later (a socket
    /// stuck in the OS connect timeout) knocks out neither the attempt after
    /// it nor the room that attempt joined.
    #[test]
    fn a_late_report_from_an_old_connect_attempt_is_ignored() {
        let (mut e, clock) = engine("a");
        let first = connect_id(&e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into()))))
            .expect("connects");
        // It hangs: the engine gives up and, after the backoff, tries again.
        clock.0.store(10_000 + 16_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        clock.0.store(10_000 + 17_100, Ordering::SeqCst);
        let second = connect_id(&e.handle(Input::Tick)).expect("retries");
        assert_ne!(first, second);
        assert_eq!(e.coordinator_failures, 1);

        // The old attempt fails, or succeeds, while the new one is in flight.
        e.handle(Input::ConnectFailed {
            attempt_id: first,
            error: "timed out".into(),
        });
        let outs = e.handle(Input::Connected {
            attempt_id: first,
            peer: "old".into(),
            url: "wss://c/".into(),
        });
        assert!(outs.contains(&Output::Disconnect { peer: "old".into() }));
        assert_eq!(in_flight(&e), second);
        assert_eq!(e.coordinator_failures, 1);

        // The new attempt joins; reports for either attempt change nothing.
        coordinator_proves(&mut e, "up");
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 10_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        let attached = |e: &Engine| {
            matches!(
                e.remote.as_ref().map(|r| &r.state),
                Some(RemoteState::Attached { peer }) if peer == "up"
            )
        };
        assert!(attached(&e));
        for attempt_id in [first, second] {
            let outs = e.handle(Input::ConnectFailed {
                attempt_id,
                error: "timed out".into(),
            });
            assert!(!outs.iter().any(|o| matches!(o, Output::Disconnect { .. })));
            assert!(attached(&e));
        }
    }

    #[test]
    fn reconnect_backs_off_and_retries() {
        let (mut e, clock) = engine("a");
        e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        let outs = e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "refused".into(),
        });
        assert!(outs.iter().any(
            |o| matches!(o, Output::ConnectionChanged(s) if s.error.as_deref() == Some("refused"))
        ));
        let outs = e.handle(Input::Tick);
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        clock.0.store(10_000 + 1_100, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "refused".into(),
        });
        clock.0.store(10_000 + 1_100 + 1_500, Ordering::SeqCst);
        assert!(!e
            .handle(Input::Tick)
            .iter()
            .any(|o| matches!(o, Output::Connect { .. })));
        clock.0.store(10_000 + 1_100 + 2_100, Ordering::SeqCst);
        assert!(e
            .handle(Input::Tick)
            .iter()
            .any(|o| matches!(o, Output::Connect { .. })));
    }

    /// The owner plays on while cut off, then rejoins: the room still holds
    /// the stamp from before the drop, so the owner re-sends where it is now
    /// (on the room's clock) as soon as the room grants it the lease again.
    #[test]
    fn owner_resends_its_stamp_when_it_rejoins_a_room() {
        let (mut e, clock) = engine("a");
        attach(&mut e, None, vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        let granted = |epoch| Input::WireIn {
            peer: "up2".into(),
            msg: WireMessage::new(Msg::LeaseGranted {
                ack_of: None,
                lease: TransportLease {
                    owner: Some("a".into()),
                    epoch,
                    expires_at: 999_999.0,
                },
            }),
        };
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        e.handle(Input::Disconnected { peer: "up".into() });
        // Offline, the next track starts: only our own room hears of it.
        clock.0.store(15_000, Ordering::SeqCst);
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 15_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 15_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        // Back on a room whose clock runs 500 s ahead of ours.
        clock.0.store(20_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 520_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::LeaseClaim { .. })));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::TransportStamp { .. })));
        let outs = e.handle(granted(2));
        let stamps: Vec<_> = wire_outs(&outs)
            .into_iter()
            .filter_map(|(p, m)| match m {
                Msg::TransportStamp {
                    key,
                    position,
                    epoch,
                    ..
                } => Some((p, key, position, epoch)),
                _ => None,
            })
            .collect();
        assert_eq!(stamps.len(), 1, "{outs:?}");
        let (peer, key, position, epoch) = &stamps[0];
        assert_eq!(peer, "up2");
        assert_eq!(key.as_deref(), Some("k2"));
        assert_eq!(*epoch, 2);
        assert!(position.is_playing);
        assert_eq!(position.position_ms, 0);
        assert_eq!(position.taken_at, 515_000.0, "moved onto the room's clock");
        assert_eq!(extrapolate(position, e.now_session_ms()), 5_000);
        // Only once per join: heartbeat acks don't re-send it.
        let outs = e.handle(granted(2));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::TransportStamp { .. })));

        // A pause while on the remote: only the remote room hears of it.
        clock.0.store(20_500, Ordering::SeqCst);
        e.handle(Input::LocalStamp {
            key: Some("k2".into()),
            track_id: Some("t2".into()),
            position: PositionStamp {
                position_ms: 5_500,
                taken_at: 20_500.0,
                rate: 1.0,
                is_playing: false,
            },
            played_ms: 5_500,
            started_at: 15_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        let last = e.room.replica().last_stamp.clone().unwrap();
        assert!(last.position.is_playing, "the own room kept the play");

        // Dropping back to our own room: the stamp returns to our clock and
        // our room (silent while we followed the remote) hears it again.
        clock.0.store(21_000, Ordering::SeqCst);
        e.handle(Input::Disconnected { peer: "up2".into() });
        assert_eq!(e.transport().position.taken_at, 20_500.0);
        let last = e.room.replica().last_stamp.clone().unwrap();
        assert_eq!(last.key.as_deref(), Some("k2"));
        assert!(!last.position.is_playing, "{last:?}");
        assert_eq!(last.position.position_ms, 5_500);
        assert_eq!(last.position.taken_at, 20_500.0);
    }

    #[test]
    fn heartbeats_and_detachment() {
        let (mut e, clock) = engine("a");
        attach(&mut e, None, vec![]);
        e.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        clock.0.store(15_100, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::Heartbeat { epoch: 1, .. } | Msg::LeaseHeartbeat { epoch: 1, .. }
        )));
        // no acks: after 20 s we're detached but still playing
        clock.0.store(29_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(outs.iter().any(|o| matches!(
            o,
            Output::LeaseChanged {
                owns: true,
                detached: true,
                ..
            }
        )));
        assert!(e.owns_transport());
    }

    #[test]
    fn lan_election_picks_leader_and_connects_or_serves() {
        let (mut e, _) = engine("m");
        e.handle(Input::SetLanDiscovery(true));
        // a peer with a higher revision wins: we connect to it
        let outs = e.handle(Input::PeerDiscovered(advert("z", 9)));
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "ws://10.0.0.2:5/")
        ));
        assert_eq!(e.connection_state().tier, ConnectionTier::Lan);
        // it disappears: we're alone again
        let outs = e.handle(Input::PeerLost {
            device_id: "z".into(),
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::ConnectionChanged(s) if s.tier == ConnectionTier::Local)));
        // a lower-id peer with the same revision (0) wins over us ("m")
        e.handle(Input::PeerDiscovered(advert("a", 0)));
        assert!(matches!(
            e.remote,
            Some(Remote {
                tier: ConnectionTier::Lan,
                ..
            })
        ));
        // a higher-id peer with the same revision: we win and serve
        e.handle(Input::PeerLost {
            device_id: "a".into(),
        });
        let outs = e.handle(Input::PeerDiscovered(advert("q", 0)));
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        assert!(e.remote.is_none());
        // other-scope peers are ignored
        let mut foreign = advert("b", 99);
        foreign.scope_hash = "nope".into();
        e.handle(Input::PeerDiscovered(foreign));
        assert!(e.remote.is_none());
        // inbound peer joins our room: challenge, proof, then Hello
        e.handle(Input::ListenerStarted { port: 7 });
        e.handle(Input::PeerConnected { peer: "in1".into() });
        let outs = lan_handshake(&mut e, "in1", "q");
        assert!(wire_outs(&outs)
            .iter()
            .any(|(p, m)| p == "in1" && matches!(m, Msg::Welcome { .. })));
        assert!(e.is_serving());
        assert_eq!(e.connection_state().tier, ConnectionTier::Lan);
        // the record went out as soon as the socket made us a server
        assert!(matches!(e.advert(), Some(a) if a.serving && a.port == 7));
        assert_eq!(e.last_advert.as_ref().map(|a| a.serving), Some(true));
        // a peer that skips the proof is refused
        e.handle(Input::PeerConnected { peer: "in2".into() });
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "in2".into(),
                msg: WireMessage::new(Msg::Hello {
                    device: dev("r"),
                    protocol_min: PROTOCOL_MIN,
                    protocol_max: PROTOCOL,
                    scope: "scope".into(),
                    session_id: None,
                    session_revision: 0,
                    held_epoch: None,
                    extra: Default::default(),
                }),
            },
        );
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "in2"
            && matches!(
                m,
                Msg::Refuse {
                    reason: RefuseReason::Unauthorised,
                    ..
                }
            )));
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Disconnect { peer } if peer == "in2")));
    }

    #[test]
    fn lan_hello_waits_for_the_leaders_proof() {
        let (mut e, _) = engine("m");
        e.handle(Input::LocalOp { op: play_op() });
        e.handle(Input::SetLanDiscovery(true));
        e.handle(Input::PeerDiscovered(advert("z", 9)));
        let outs = lan_leader_proves(&mut e, "up", "z");
        let w = wire_outs(&outs);
        assert!(matches!(&w[0], (_, Msg::Proof { device_id, .. }) if device_id == "m"));
        assert!(matches!(
            &w[1],
            (
                _,
                Msg::Hello {
                    session_revision: 1,
                    ..
                }
            )
        ));
        assert_eq!(w.len(), 2);
        // and the welcome attaches us as usual
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 10_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(e.is_connected());
        assert_eq!(e.lan_leader().map(String::as_str), Some("z"));
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::Op {
                op: SessionOp::Replace { .. },
                ..
            }
        )));
    }

    #[test]
    fn rogue_lan_leader_is_blocklisted_and_learns_nothing() {
        let (mut e, _) = engine("m");
        e.handle(Input::LocalOp { op: play_op() });
        e.handle(Input::SetLanDiscovery(true));
        // two peers: the rogue wins the election with a huge revision
        e.handle(Input::PeerDiscovered(advert("honest", 3)));
        let outs = e.handle(Input::PeerDiscovered(advert("rogue", u32::MAX)));
        assert!(outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("rogue"));
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(&e),
            peer: "up".into(),
            url: "ws://10.0.0.2:5/".into(),
        });
        let nonce = match &wire_outs(&outs)[0].1 {
            // In clear, before any channel: the account stays unnamed.
            Msg::Challenge {
                nonce, scope: None, ..
            } => nonce.clone(),
            other => panic!("{other:?}"),
        };
        // the rogue skips the proof and sends a Welcome to fish for the document
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 0.0,
                    accepted_protocol: PROTOCOL,
                    replica: None,
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(p, m)| p == "up" && !matches!(m, Msg::Bye { .. })));
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Disconnect { peer } if peer == "up")));
        assert!(!e.is_connected());
        // the election moved on to the honest peer
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("honest"));
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "ws://10.0.0.2:5/")
        ));
        // a rogue with the wrong key is rejected at the proof, likewise
        e.handle(Input::PeerLost {
            device_id: "rogue".into(),
        });
        e.handle(Input::PeerDiscovered(advert("rogue2", u32::MAX)));
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(&e),
            peer: "up2".into(),
            url: "ws://10.0.0.2:5/".into(),
        });
        let nonce2 = match &wire_outs(&outs)[0].1 {
            Msg::Challenge { nonce, .. } => nonce.clone(),
            other => panic!("{other:?}"),
        };
        let wrong = Psk::test("rogue2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Proof {
                    device_id: "rogue2".into(),
                    mac: Some(auth::prove(
                        &wrong,
                        Role::Leader,
                        "scope",
                        &nonce2,
                        "rogue2",
                    )),
                    credential: None,
                    eph: None,
                }),
            },
        );
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::Hello { .. } | Msg::Proof { .. })));
        assert!(e.lan_blocklist.contains_key("rogue2"));
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("honest"));
        let _ = nonce;
        // a proof with the right key but another device's id (a relayed
        // honest device's) is no better: it must name the leader we elected
        e.handle(Input::PeerLost {
            device_id: "rogue2".into(),
        });
        e.handle(Input::PeerDiscovered(advert("rogue3", u32::MAX)));
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("rogue3"));
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(&e),
            peer: "up3".into(),
            url: "ws://10.0.0.2:5/".into(),
        });
        let nonce3 = match &wire_outs(&outs)[0].1 {
            Msg::Challenge { nonce, .. } => nonce.clone(),
            other => panic!("{other:?}"),
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up3".into(),
                msg: WireMessage::new(Msg::Proof {
                    device_id: "honest".into(),
                    mac: Some(auth::prove(
                        &lan_key(),
                        Role::Leader,
                        "scope",
                        &nonce3,
                        "honest",
                    )),
                    credential: None,
                    eph: None,
                }),
            },
        );
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::Hello { .. } | Msg::Proof { .. })));
        assert!(e.lan_blocklist.contains_key("rogue3"));
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("honest"));
    }

    /// Knock on the elected LAN leader `n` times and get a `Bye` each time
    /// before any proof; returns the last outputs.
    fn turned_away(e: &mut Engine, clock: &TestClock, n: usize) -> Vec<Output> {
        let mut outs = vec![];
        for i in 0..n {
            let peer = format!("knock-{i}-{}", clock.0.load(Ordering::SeqCst));
            let o = e.handle(Input::Connected {
                attempt_id: in_flight(&e),
                peer: peer.clone(),
                url: "ws://10.0.0.2:5/".into(),
            });
            assert!(matches!(&wire_outs(&o)[0].1, Msg::Challenge { .. }));
            outs = lan_in(
                e,
                Input::WireIn {
                    peer,
                    msg: WireMessage::new(Msg::Bye {
                        reason: "not serving".into(),
                    }),
                },
            );
            if i + 1 < n {
                // wait out the backoff: the engine knocks again
                clock.0.fetch_add(40_000, Ordering::SeqCst);
                let o = e.handle(Input::Tick);
                assert!(o.iter().any(|o| matches!(o, Output::Connect { .. })));
            }
        }
        outs
    }

    #[test]
    fn lan_turn_aways_block_only_a_peer_that_claims_to_serve() {
        // an honest peer that says it is not serving (it follows someone
        // else) and turns us away is retried with backoff, never blocked
        let (mut e, clock) = engine("m");
        e.handle(Input::SetLanDiscovery(true));
        e.handle(Input::PeerDiscovered(advert("z", 9)));
        turned_away(&mut e, &clock, LAN_STRIKES as usize + 2);
        assert!(e.lan_blocklist.is_empty());
        assert_eq!(e.remote.as_ref().unwrap().leader.as_deref(), Some("z"));

        // one that claims to serve and still turns us away is blocked after
        // a few tries, and tried again (once) when the block runs out
        let (mut e, clock) = engine("m");
        e.handle(Input::SetLanDiscovery(true));
        let mut liar = advert("s", 9);
        liar.serving = true;
        e.handle(Input::PeerDiscovered(liar));
        let outs = turned_away(&mut e, &clock, LAN_STRIKES as usize);
        assert!(e.lan_blocklist.contains_key("s"));
        assert!(e.remote.is_none(), "alone again: we are our own room");
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        clock
            .0
            .fetch_add(LAN_STRIKE_BLOCK_MS as u64 - 1_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        clock.0.fetch_add(2_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(e.lan_blocklist.is_empty());
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "ws://10.0.0.2:5/")
        ));
        // the next block is longer
        turned_away(&mut e, &clock, LAN_STRIKES as usize);
        let until = e.lan_blocklist["s"];
        assert!(until - e.now_local_ms() > LAN_STRIKE_BLOCK_MS * 1.5);
    }

    #[test]
    fn without_a_lan_key_the_lan_is_closed() {
        let clock = Arc::new(TestClock(AtomicU64::new(10_000)));
        let cfg = EngineConfig::new(dev("m"), "scope");
        let doc = crate::session::new_document("scope", "sid-m".into(), 0.0);
        let mut e = Engine::new(cfg, clock, RealReducer::shared(), doc, None);
        e.handle(Input::SetLanDiscovery(true));
        let outs = e.handle(Input::PeerDiscovered(advert("z", 9)));
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        assert!(e.remote.is_none());
        e.handle(Input::ListenerStarted { port: 7 });
        assert!(e.advert().is_none());
        e.handle(Input::PeerConnected { peer: "in1".into() });
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "in1".into(),
                msg: WireMessage::new(Msg::Challenge {
                    nonce: auth::new_nonce(),
                    scope: Some("scope".into()),
                    eph: None,
                }),
            },
        );
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::Refuse { .. })));
    }

    #[test]
    fn a_coordinator_is_used_only_over_tls_or_loopback() {
        let challenges = |url: &str, allow: bool| -> Option<bool> {
            let (mut e, _) = engine("a");
            e.cfg.allow_insecure_coordinator = allow;
            let outs = e.handle(Input::SetCoordinatorUrl(Some(url.into())));
            if !outs.iter().any(|o| matches!(o, Output::Connect { .. })) {
                return None;
            }
            let outs = e.handle(Input::Connected {
                attempt_id: in_flight(&e),
                peer: "up".into(),
                url: url.into(),
            });
            Some(
                wire_outs(&outs)
                    .iter()
                    .any(|(_, m)| matches!(m, Msg::Challenge { .. })),
            )
        };
        assert_eq!(challenges("wss://c/", false), Some(true));
        assert_eq!(challenges("ws://127.0.0.1:7373/", false), Some(true));
        // a plaintext coordinator on a private host needs the explicit override
        assert!(challenges("ws://192.168.1.2:7373/", false).is_none());
        assert_eq!(challenges("ws://192.168.1.2:7373/", true), Some(true));
        // and a plaintext coordinator on the internet is never used
        assert!(challenges("ws://c.example/", true).is_none());
        let (mut e, _) = engine("a");
        let outs = e.handle(Input::SetCoordinatorUrl(Some("ws://c.example/".into())));
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Log { level: "warn", .. })));
        assert!(e.connection_state().error.is_some());
    }

    #[test]
    fn lan_follower_keeps_its_coordinator_sync_point_and_files_nothing() {
        let (mut e, clock) = engine("b");
        e.cfg.lan_enabled = true;
        e.cfg.upstream_idle_ms = 1e12;
        // synced with the coordinator at revision 2 of session "s"
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 2;
        attach(&mut e, Some(replica_with(room_doc.clone())), vec![]);
        assert_eq!(e.sync_base().unwrap().revision, 2);
        // the coordinator goes away for good (two failed attempts) and a LAN leader appears
        e.handle(Input::Disconnected { peer: "up".into() });
        clock.0.store(20_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "down".into(),
        });
        clock.0.store(40_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "down".into(),
        });
        let outs = e.handle(Input::PeerDiscovered(advert("a", 2)));
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "ws://10.0.0.2:5/")
        ));
        lan_leader_proves(&mut e, "lan", "a");
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "lan".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 40_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(replica_with(room_doc.clone())),
                    members: vec![dev("a")],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(e.is_connected());
        assert_eq!(e.lan_leader().map(String::as_str), Some("a"));
        // the LAN session moves on: the leader's op, and one of ours
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "lan".into(),
                msg: WireMessage::new(Msg::OpCommitted {
                    op: play_op(),
                    revision: 3,
                    device_id: "a".into(),
                    op_id: "a-1".into(),
                    at: 1.0,
                    position_ms: 0,
                }),
            },
        );
        e.handle(Input::LocalOp {
            op: SessionOp::Next,
        });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "lan".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: "b-2".into(),
                    revision: 4,
                }),
            },
        );
        assert_eq!(e.document().revision, 4);
        // the coordinator point is untouched and nothing is queued for replay
        assert_eq!(e.sync_base().unwrap().revision, 2);
        assert!(!e.has_unsynced());
        // the coordinator is back, still at revision 2: adopt it, file nothing;
        // the leader brings the LAN state
        clock.0.store(200_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(outs.iter().any(
            |o| matches!(o, Output::Connect { candidates, .. } if candidates[0] == "wss://c/")
        ));
        coordinator_proves(&mut e, "up2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 200_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(replica_with(room_doc)),
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::Op { .. })));
        assert_eq!(e.document().revision, 2);
        assert_eq!(e.connection_state().tier, ConnectionTier::Coordinator);
    }

    #[test]
    fn lan_leader_pushes_the_whole_document_when_members_contributed() {
        let (mut e, clock) = engine("a");
        e.cfg.lan_enabled = true;
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 2;
        attach(&mut e, Some(replica_with(room_doc.clone())), vec![]);
        // the coordinator goes away for good (two failed attempts); a peer
        // behind us appears, so the election makes us the LAN room
        e.handle(Input::Disconnected { peer: "up".into() });
        clock.0.store(20_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "down".into(),
        });
        clock.0.store(40_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        e.handle(Input::ConnectFailed {
            attempt_id: in_flight(&e),
            error: "down".into(),
        });
        e.handle(Input::PeerDiscovered(advert("q", 0)));
        assert!(e.remote.is_none(), "we lead the LAN");
        // we serve the LAN: a member's op lands in our room
        admit_inbound(&mut e, "in1", "q");
        assert!(e.is_serving());
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "in1".into(),
                msg: WireMessage::new(Msg::Op {
                    base_revision: 2,
                    op: play_op(),
                    device_id: "q".into(),
                    op_id: "q-1".into(),
                    epoch: None,
                    at: 1.0,
                    position_ms: 0,
                }),
            },
        );
        assert_eq!(e.document().revision, 3);
        assert!(e.unsynced_overflow);
        // back on the coordinator, still at 2: one Replace carries the LAN state
        clock.0.store(100_000, Ordering::SeqCst);
        e.handle(Input::Tick);
        coordinator_proves(&mut e, "up2");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up2".into(),
                msg: WireMessage::new(Msg::Welcome {
                    session_clock_ms: 100_000.0,
                    accepted_protocol: PROTOCOL,
                    replica: Some(replica_with(room_doc)),
                    members: vec![],
                    analysis_store: false,
                    extra: Default::default(),
                }),
            },
        );
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::FilePreviousStateAsSavedQueue { .. })));
        assert!(wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::Op {
                base_revision: 2,
                op: SessionOp::Replace { document, start_position_ms: 0 },
                ..
            } if document.current.is_some()
        )));
    }

    /// Admit `id` on inbound socket `peer` into `e`'s own room (the full
    /// LAN handshake).
    fn admit_inbound(e: &mut Engine, peer: &str, id: &str) {
        e.handle(Input::ListenerStarted { port: 7 });
        e.handle(Input::PeerConnected { peer: peer.into() });
        let outs = lan_handshake(e, peer, id);
        assert!(wire_outs(&outs)
            .iter()
            .any(|(p, m)| p == peer && matches!(m, Msg::Welcome { .. })));
    }

    /// Run a LAN joiner's side of the handshake as `id` on inbound socket
    /// `peer` (connected already) against `e`'s room: the sealed channel,
    /// the proof and a Hello. Returns the outputs of the Hello.
    fn lan_handshake(e: &mut Engine, peer: &str, id: &str) -> Vec<Output> {
        LAN.with(|l| l.borrow_mut().remove(peer));
        let ours = Ephemeral::new();
        let nonce = auth::new_nonce();
        let outs = lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(Msg::Challenge {
                    nonce: nonce.clone(),
                    scope: Some("scope".into()),
                    eph: Some(ours.public.clone()),
                }),
            },
        );
        let w = wire_outs(&outs);
        let leader = e.cfg.device.id.clone();
        let leader_eph = match &w[0].1 {
            Msg::Proof {
                device_id,
                mac,
                eph: Some(k),
                ..
            } => {
                assert!(auth::verify(
                    &lan_key(),
                    Role::Leader,
                    "scope",
                    &auth::bind_nonce(
                        &nonce,
                        &channel::leader_binding(&ours.public, k, &nonce, &leader)
                    ),
                    device_id,
                    mac.as_deref().unwrap(),
                ));
                k.clone()
            }
            other => panic!("expected a proof with a channel key, got {other:?}"),
        };
        let theirs = match &w[1].1 {
            Msg::Challenge { nonce, .. } => nonce.clone(),
            other => panic!("{other:?}"),
        };
        let t = channel::joiner_binding(&ours.public, &leader_eph, &nonce, &theirs, &leader, id);
        lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: member_proof(id, &auth::bind_nonce(&theirs, &t)),
            },
        );
        let ch = Channel::new(End::Joiner, &ours, &leader_eph, &t).unwrap();
        lan_channel(peer, ch.clone(), ch);
        lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(Msg::Hello {
                    device: dev(id),
                    protocol_min: PROTOCOL_MIN,
                    protocol_max: PROTOCOL,
                    scope: "scope".into(),
                    session_id: None,
                    session_revision: 0,
                    held_epoch: None,
                    extra: Default::default(),
                }),
            },
        )
    }

    /// Our LAN room talks only over the sealed channel: a challenge without
    /// a channel key (a relay stripping it) is refused, and once sealed, a
    /// plain frame or one sealed under other keys ends the connection.
    #[test]
    fn the_lan_room_requires_and_enforces_the_sealed_channel() {
        let (mut e, _) = engine("m");
        e.handle(Input::ListenerStarted { port: 7 });
        e.handle(Input::PeerConnected { peer: "in0".into() });
        let outs = e.handle(Input::WireIn {
            peer: "in0".into(),
            msg: WireMessage::new(Msg::Challenge {
                nonce: auth::new_nonce(),
                scope: Some("scope".into()),
                eph: None,
            }),
        });
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "in0"
            && matches!(
                m,
                Msg::Refuse {
                    reason: RefuseReason::Unauthorised,
                    ..
                }
            )));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::Proof { .. })));
        // A sealed member sends a plain frame: dropped.
        admit_inbound(&mut e, "in1", "q");
        let outs = e.handle(Input::WireIn {
            peer: "in1".into(),
            msg: WireMessage::new(Msg::ClockPing { t0: 0.0 }),
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Disconnect { peer } if peer == "in1")));
        assert!(!wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::ClockPong { .. })));
        // One sealed under keys the room doesn't share (a relay's): dropped.
        admit_inbound(&mut e, "in2", "r");
        let (a, b) = (Ephemeral::new(), Ephemeral::new());
        let mut other = Channel::new(End::Joiner, &a, &b.public, "t").unwrap();
        let outs = e.handle(Input::WireIn {
            peer: "in2".into(),
            msg: other.seal(&WireMessage::new(Msg::ClockPing { t0: 0.0 })),
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Disconnect { peer } if peer == "in2")));
        // Everything the room sends a sealed member is sealed.
        admit_inbound(&mut e, "in3", "s");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "in3".into(),
                msg: WireMessage::new(Msg::ClockPing { t0: 0.0 }),
            },
        );
        let to_in3: Vec<&WireMessage> = outs
            .iter()
            .filter_map(|o| match o {
                Output::WireOut { peer, msg } if peer == "in3" => Some(msg),
                _ => None,
            })
            .collect();
        assert!(!to_in3.is_empty());
        assert!(to_in3.iter().all(|m| matches!(m.msg, Msg::Sealed { .. })));
        assert!(wire_outs(&outs)
            .iter()
            .any(|(p, m)| p == "in3" && matches!(m, Msg::ClockPong { .. })));
    }

    /// As a LAN joiner: a leader that doesn't answer our channel key, or a
    /// relay that swaps it for its own, fails the proof.
    #[test]
    fn a_lan_leader_must_bind_our_channel_key() {
        for swap in [false, true] {
            let (mut e, _) = engine("m");
            e.handle(Input::SetLanDiscovery(true));
            e.handle(Input::PeerDiscovered(advert("z", 9)));
            let outs = e.handle(Input::Connected {
                attempt_id: in_flight(&e),
                peer: "up".into(),
                url: "ws://10.0.0.2:5/".into(),
            });
            let (nonce, ej) = match &wire_outs(&outs)[0].1 {
                Msg::Challenge {
                    nonce,
                    eph: Some(k),
                    ..
                } => (nonce.clone(), k.clone()),
                other => panic!("{other:?}"),
            };
            let relay = Ephemeral::new();
            let leader = Ephemeral::new();
            // The leader signs what it saw: the relay's key in place of ours.
            let seen = if swap { relay.public.clone() } else { ej };
            let mac = auth::prove(
                &lan_key(),
                Role::Leader,
                "scope",
                &auth::bind_nonce(
                    &nonce,
                    &channel::leader_binding(&seen, &leader.public, &nonce, "z"),
                ),
                "z",
            );
            let outs = e.handle(Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Proof {
                    device_id: "z".into(),
                    mac: Some(mac),
                    credential: None,
                    eph: if swap {
                        Some(leader.public.clone())
                    } else {
                        None
                    },
                }),
            });
            assert!(!wire_outs(&outs)
                .iter()
                .any(|(_, m)| matches!(m, Msg::Hello { .. } | Msg::Proof { .. })));
            assert!(e.lan_blocklist.contains_key("z"), "swap={swap}");
        }
    }

    #[test]
    fn restored_leader_room_answers_dedupe_for_its_members_plays() {
        // a LAN leader's room judges a member's scrobble
        let (mut e, _) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "in1".into(),
                msg: WireMessage::new(Msg::ScrobbleDedupeQuery {
                    query_id: "q-1".into(),
                    track_id: "t".into(),
                    started_at: 5_000.0,
                    device_id: "q".into(),
                }),
            },
        );
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "in1"
            && matches!(
                m,
                Msg::ScrobbleDedupeAnswer {
                    duplicate: false,
                    ..
                }
            )));
        // what the leader persists includes its room's log
        let known = e.known_scrobbled();
        assert!(known
            .iter()
            .any(|k| k.track_id == "t" && k.device_id == "q"));
        // killed and restarted: the new room still knows, so another member
        // asking about the same play is told it is taken
        let (mut fresh, _) = engine("m");
        fresh.restore_known_scrobbled(known);
        admit_inbound(&mut fresh, "in2", "r");
        let outs = lan_in(
            &mut fresh,
            Input::WireIn {
                peer: "in2".into(),
                msg: WireMessage::new(Msg::ScrobbleDedupeQuery {
                    query_id: "r-1".into(),
                    track_id: "t".into(),
                    started_at: 5_000.0,
                    device_id: "r".into(),
                }),
            },
        );
        let duplicate = wire_outs(&outs)
            .into_iter()
            .find_map(|(p, m)| match m {
                Msg::ScrobbleDedupeAnswer { duplicate, .. } if p == "in2" => Some(duplicate),
                _ => None,
            })
            .expect("an answer");
        assert!(duplicate, "the restored room remembers q's claim");
        // and the leader itself would not scrobble it either
        let outs = fresh.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: false, .. })));
    }

    fn scrobble_verdicts(outs: &[Output]) -> Vec<bool> {
        outs.iter()
            .filter_map(|o| match o {
                Output::Scrobble { allowed, .. } => Some(*allowed),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_fresh_lan_device_is_no_scrobble_authority_until_discovery_settles() {
        let (mut e, clock) = engine("m");
        e.handle(Input::SetLanDiscovery(true));
        // nobody in view yet: that may only mean nobody heard yet
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert!(scrobble_verdicts(&outs).is_empty(), "deferred");
        let mut verdicts = vec![];
        for _ in 0..10 {
            clock.0.fetch_add(1_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&e.handle(Input::Tick)));
        }
        // settled and still alone: our own room judges it
        assert_eq!(verdicts, vec![true]);
    }

    #[test]
    fn a_lone_leader_waits_for_a_proven_peer_in_view() {
        let (mut e, clock) = engine("m");
        e.handle(Input::LocalOp { op: play_op() });
        e.handle(Input::SetLanDiscovery(true));
        clock
            .0
            .fetch_add(LAN_SETTLE_MS as u64 + 1, Ordering::SeqCst);
        // an advert we never shared a room with (a rogue's, say) earns no
        // patience: we lead (higher revision) and judge at once
        e.handle(Input::PeerDiscovered(advert("y", 0)));
        assert!(e.remote.is_none());
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert_eq!(scrobble_verdicts(&outs), vec![true]);
        // a device that was in a room with us is in view but not with us:
        // what it knows reaches us only when it joins, so we wait for it
        e.lan_proven.insert("z".into());
        e.handle(Input::PeerDiscovered(advert("z", 0)));
        assert!(e.remote.is_none(), "we still lead");
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "u".into(),
            started_at: 2.0,
        });
        assert!(scrobble_verdicts(&outs).is_empty(), "deferred");
        clock.0.fetch_add(5_000, Ordering::SeqCst);
        assert!(scrobble_verdicts(&e.handle(Input::Tick)).is_empty());
        // it went away (or joined and left): our room decides after a beat
        e.handle(Input::PeerLost {
            device_id: "z".into(),
        });
        let mut verdicts = vec![];
        for _ in 0..4 {
            clock.0.fetch_add(1_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&e.handle(Input::Tick)));
        }
        assert_eq!(verdicts, vec![true]);
    }

    #[test]
    fn a_peers_scrobbled_flag_is_not_credited_to_it_while_our_own_verdict_is_pending() {
        let (mut e, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut e, Some(replica_with(room_doc)), vec![dev("b")]);
        e.handle(Input::LocalOp { op: play_op() });
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: "a-1".into(),
                    revision: 2,
                }),
            },
        );
        let current = e.document().current.clone().expect("playing");
        let started_at = 5_000.0;
        // we reached the play; our query is out, the verdict not back yet
        let outs = e.handle(Input::ScrobbleReached {
            track_id: current.track.clone(),
            started_at,
        });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::ScrobbleDedupeQuery { .. })));
        // b (which took the play over from us) stamps it "scrobbled": that
        // is our own reach coming back, not b's scrobble
        let stamp = |device: &str, key: &QueueKey| {
            WireMessage::new(Msg::TransportStamp {
                device_id: device.into(),
                key: Some(key.clone()),
                position: PositionStamp {
                    position_ms: 60_000,
                    taken_at: 10_000.0,
                    rate: 1.0,
                    is_playing: true,
                },
                played_ms: 60_000,
                started_at,
                scrobbled: true,
                epoch: 1,
                volume: None,
                renderer: None,
            })
        };
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: stamp("b", &current.key),
            },
        );
        assert!(
            !e.known_scrobbled()
                .iter()
                .any(|k| k.track_id == current.track && k.device_id == "b"),
            "not credited to b"
        );
        // with nothing of ours pending, the flag is knowledge as before
        let (mut other, _) = engine("c");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        attach(&mut other, Some(replica_with(room_doc)), vec![dev("b")]);
        other.handle(Input::LocalOp { op: play_op() });
        lan_in(
            &mut other,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::OpAck {
                    op_id: "c-1".into(),
                    revision: 2,
                }),
            },
        );
        let key = other.document().current.clone().unwrap().key;
        lan_in(
            &mut other,
            Input::WireIn {
                peer: "up".into(),
                msg: stamp("b", &key),
            },
        );
        assert!(other
            .known_scrobbled()
            .iter()
            .any(|k| k.track_id == current.track && k.device_id == "b"));
    }

    #[test]
    fn a_lan_leader_carries_its_members_scrobbles_to_the_coordinator() {
        let (mut e, _) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "in1".into(),
                msg: WireMessage::new(Msg::ScrobbleDedupeQuery {
                    query_id: "q-1".into(),
                    track_id: "t".into(),
                    started_at: 5_000.0,
                    device_id: "q".into(),
                }),
            },
        );
        // the leader takes the play over and reaches it itself: q has it
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        assert_eq!(scrobble_verdicts(&outs), vec![false]);
        // joining the coordinator, it announces q's scrobble there
        let outs = attach(&mut e, None, vec![]);
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "up"
            && matches!(
                m,
                Msg::ScrobbleSubmitted { track_id, device_id, .. } if track_id == "t" && device_id == "q"
            )));
    }

    fn claim_announcements(outs: &[Output], peer: &str) -> usize {
        wire_outs(outs)
            .iter()
            .filter(|(p, m)| {
                p == peer
                    && matches!(m, Msg::ScrobbleSubmitted { device_id, .. } if device_id == "m")
            })
            .count()
    }

    fn member_says(e: &mut Engine, peer: &str, msg: Msg) -> Vec<Output> {
        lan_in(
            e,
            Input::WireIn {
                peer: peer.into(),
                msg: WireMessage::new(msg),
            },
        )
    }

    #[test]
    fn a_lan_leaders_own_scrobble_waits_for_a_member_echo() {
        let (mut e, _) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        assert!(
            scrobble_verdicts(&outs).is_empty(),
            "no verdict before an echo"
        );
        assert_eq!(claim_announcements(&outs, "in1"), 1);
        assert!(
            e.known_scrobbled().is_empty(),
            "an unconfirmed claim is not persisted as known"
        );
        let outs = member_says(
            &mut e,
            "in1",
            Msg::ScrobbleSubmitted {
                track_id: "t".into(),
                started_at: 5_000.0,
                device_id: "m".into(),
            },
        );
        assert_eq!(scrobble_verdicts(&outs), vec![true]);
        assert_eq!(e.known_scrobbled().len(), 1);
    }

    #[test]
    fn an_unacknowledged_leader_claim_is_withdrawn_when_members_go_quiet() {
        let (mut e, clock) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        // the member falls silent (we are the one cut off, say)
        clock
            .0
            .store(10_000 + MEMBER_QUIET_MS as u64 + 1_000, Ordering::SeqCst);
        let outs = e.handle(Input::Tick);
        assert!(scrobble_verdicts(&outs).is_empty());
        assert!(e.room().replica().scrobbles.is_empty(), "claim withdrawn");
        // meanwhile the member's side scrobbled the play; it comes back and
        // says so; our deferred query then finds its scrobble
        let t = 10_000 + MEMBER_QUIET_MS as u64 + 2_000;
        clock.0.store(t, Ordering::SeqCst);
        member_says(
            &mut e,
            "in1",
            Msg::ScrobbleSubmitted {
                track_id: "t".into(),
                started_at: 5_000.0,
                device_id: "q".into(),
            },
        );
        let mut verdicts = vec![];
        for i in 1..=5 {
            clock.0.store(t + i * 1_000, Ordering::SeqCst);
            member_says(&mut e, "in1", Msg::ClockPing { t0: 0.0 });
            verdicts.extend(scrobble_verdicts(&e.handle(Input::Tick)));
        }
        assert_eq!(verdicts, vec![false], "the other side's scrobble wins");
    }

    #[test]
    fn a_claim_no_member_ever_echoes_is_judged_alone_after_the_grace() {
        let (mut e, clock) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        // a member that talks but never echoes (an older build): the claim
        // is re-announced on every retry and finally stands on its own
        let mut verdicts = vec![];
        let mut announced = 0;
        let mut t = 10_000;
        while t <= 10_000 + DEFAULT_SCROBBLE_GRACE_MS as u64 + 5_000 {
            t += 5_000;
            clock.0.store(t, Ordering::SeqCst);
            member_says(&mut e, "in1", Msg::ClockPing { t0: 0.0 });
            let outs = e.handle(Input::Tick);
            announced += claim_announcements(&outs, "in1");
            verdicts.extend(scrobble_verdicts(&outs));
        }
        assert!(
            announced >= 10,
            "retries re-announce the claim: {announced}"
        );
        assert_eq!(verdicts, vec![true]);
        assert_eq!(e.room().replica().scrobbles[0].device_id, "m");
    }

    #[test]
    fn a_member_echoes_its_leaders_claim_and_drops_its_own_pending_reach() {
        let (mut e, _) = engine("a");
        attach(&mut e, None, vec![]);
        // we reached the same play ourselves; our query is out
        e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::ScrobbleSubmitted {
                    track_id: "t".into(),
                    started_at: 5_000.3,
                    device_id: "m".into(),
                }),
            },
        );
        assert!(wire_outs(&outs).iter().any(|(p, m)| p == "up"
            && matches!(m, Msg::ScrobbleSubmitted { device_id, started_at, .. } if device_id == "m" && *started_at == 5_000.3)));
        assert_eq!(
            scrobble_verdicts(&outs),
            vec![false],
            "the leader's claim came first"
        );
        // and a later reach of it (a takeover) is a duplicate at once
        let outs = e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 5_000.0,
        });
        assert_eq!(scrobble_verdicts(&outs), vec![false]);
    }

    #[test]
    fn known_scrobbles_round_trip_through_restore() {
        let (mut e, _) = engine("a");
        e.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        let known = e.known_scrobbled();
        assert_eq!(known.len(), 1);
        let json = serde_json::to_string(&known).unwrap();
        let back: Vec<KnownScrobble> = serde_json::from_str(&json).unwrap();
        // another device restores it: both it and its room know the pair
        let (mut other, _) = engine("b");
        other.restore_known_scrobbled(back.clone());
        let outs = other.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: false, .. })));
        assert_eq!(other.room().replica().scrobbles.len(), 1);
        // the device itself, restarted with the pair still in its outbox (it
        // may never have submitted): its room says "yours", so it submits
        let (mut fresh, _) = engine("a");
        fresh.restore_known_scrobbled(back);
        assert_eq!(fresh.room().replica().scrobbles.len(), 1);
        let outs = fresh.handle(Input::ScrobbleReached {
            track_id: "t".into(),
            started_at: 1.0,
        });
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Scrobble { allowed: true, .. })));
    }

    #[test]
    fn unknown_wire_messages_are_ignored() {
        let (mut e, _) = engine("a");
        attach(&mut e, None, vec![]);
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::Unknown),
            },
        );
        assert!(outs.is_empty());
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "stranger".into(),
                msg: WireMessage::new(Msg::SyncRequest),
            },
        );
        assert!(outs.is_empty());
    }

    #[test]
    fn saved_queues_and_settings_sync_out_and_merge_in() {
        use crate::api::{Setting, SettingScope};
        let (mut e, _) = engine("a");
        attach(&mut e, None, vec![]);
        let s = Setting {
            key: "k".into(),
            value: "1".into(),
            scope: SettingScope::AccountSynced,
            updated_at: 5.0,
        };
        let outs = e.handle(Input::SettingChanged(s.clone()));
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::SettingsSync { settings } if settings.len() == 1)));
        let newer = Setting {
            value: "2".into(),
            updated_at: 9.0,
            ..s.clone()
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::SettingsSync {
                    settings: vec![newer],
                }),
            },
        );
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::SettingsMerged(m) if m[0].value == "2")));
        let older = Setting {
            value: "0".into(),
            updated_at: 1.0,
            ..s
        };
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::SettingsSync {
                    settings: vec![older],
                }),
            },
        );
        assert!(!outs.iter().any(|o| matches!(o, Output::SettingsMerged(_))));
        assert_eq!(e.settings()[0].value, "2");
    }

    // -- shared plays: defer only resumed plays ---------------------------------

    fn reach(e: &mut Engine, track: &str, started_at: EpochMs) -> Vec<bool> {
        scrobble_verdicts(&e.handle(Input::ScrobbleReached {
            track_id: track.into(),
            started_at,
        }))
    }

    fn takeover_msg(started_at: EpochMs) -> WireMessage {
        WireMessage::new(Msg::HandoffTakeover {
            from: "a".into(),
            target: "b".into(),
            key: "k".into(),
            track_id: "t".into(),
            position_ms: 50_000,
            played_ms: 50_000,
            started_at,
            scrobbled: false,
            epoch: 1,
            lease: Some(TransportLease {
                owner: Some("b".into()),
                epoch: 2,
                expires_at: 99_999.0,
            }),
        })
    }

    /// Leave the coordinator and play on alone (no LAN): our own room is the
    /// only one left. A play that originated here is judged there at once
    /// (today's rule); `shared` must wait.
    fn alone_defers_shared_but_not_origin(e: &mut Engine, shared: EpochMs) {
        e.handle(Input::DisconnectCoordinator);
        assert!(!e.is_connected());
        assert_eq!(
            reach(e, "t", shared),
            Vec::<bool>::new(),
            "shared: deferred"
        );
        assert_eq!(
            reach(e, "origin", 900_000.0),
            vec![true],
            "origin: judged alone"
        );
    }

    #[test]
    fn a_play_taken_over_by_handoff_is_shared() {
        let (mut b, _) = engine("b");
        attach(&mut b, None, vec![dev("a")]);
        let outs = lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: takeover_msg(5_000.0),
            },
        );
        assert!(outs.iter().any(
            |o| matches!(o, Output::TakeTransport { started_at, .. } if *started_at == 5_000.0)
        ));
        alone_defers_shared_but_not_origin(&mut b, 5_000.0);
    }

    #[test]
    fn a_play_resumed_here_is_shared() {
        let (mut e, _) = engine("a");
        let mut room_doc = crate::session::new_document("scope", "s".into(), 0.0);
        room_doc.revision = 1;
        room_doc.current = Some(crate::api::QueueItem {
            settled: false,
            key: "k".into(),
            track: "t".into(),
            source: crate::api::QueueSource::Inserted,
            unavailable: false,
            added: false,
            queued: false,
            ordinal: 0,
        });
        let mut rep = replica_with(room_doc);
        rep.last_stamp = Some(crate::connect::wire::LastStamp {
            device_id: "pixel".into(),
            device_name: "Pixel".into(),
            key: Some("k".into()),
            position: PositionStamp {
                position_ms: 30_000,
                taken_at: 9_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 30_000,
            started_at: 7_000.0,
            scrobbled: false,
        });
        attach(&mut e, Some(rep), vec![]);
        assert!(e.resume_offer().is_some());
        e.handle(Input::ResumeHere);
        let outs = lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 4,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        assert!(outs.iter().any(
            |o| matches!(o, Output::TakeTransport { started_at, .. } if *started_at == 7_000.0)
        ));
        alone_defers_shared_but_not_origin(&mut e, 7_000.0);
    }

    #[test]
    fn a_play_this_device_handed_away_is_shared_when_it_comes_back() {
        let (mut src, _) = engine("a");
        attach(&mut src, None, vec![dev("b")]);
        src.handle(Input::ClaimTransport { takeover: false });
        lan_in(
            &mut src,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::LeaseGranted {
                    ack_of: None,
                    lease: TransportLease {
                        owner: Some("a".into()),
                        epoch: 1,
                        expires_at: 99_999.0,
                    },
                }),
            },
        );
        src.handle(Input::LocalStamp {
            key: Some("k".into()),
            track_id: Some("t".into()),
            position: PositionStamp {
                position_ms: 1000,
                taken_at: 10_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 1000,
            started_at: 6_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        src.handle(Input::OpenPicker);
        let outs = src.handle(Input::HandoffTo {
            device_id: "b".into(),
        });
        assert!(wire_outs(&outs)
            .iter()
            .any(|(_, m)| matches!(m, Msg::HandoffTakeover { .. })));
        // Cut off later, it takes its loaded play back (a takeover after a
        // partition): b may be holding the same play in a room of its own.
        alone_defers_shared_but_not_origin(&mut src, 6_000.0);
    }

    #[test]
    fn a_play_another_device_stamped_is_shared_when_claimed_here() {
        // A lease claim on another device's play (the actor resumes what it
        // has loaded, or what the other device was playing).
        let (mut e, _) = engine("a");
        attach(&mut e, None, vec![dev("b")]);
        lan_in(
            &mut e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::TransportStamp {
                    device_id: "b".into(),
                    key: Some("k".into()),
                    position: PositionStamp {
                        position_ms: 1000,
                        taken_at: 10_000.0,
                        rate: 1.0,
                        is_playing: true,
                    },
                    played_ms: 1000,
                    started_at: 8_000.0,
                    scrobbled: false,
                    epoch: 1,
                    volume: None,
                    renderer: None,
                }),
            },
        );
        alone_defers_shared_but_not_origin(&mut e, 8_000.0);
        e.handle(Input::ClaimTransport { takeover: true });
        assert!(e.owns_transport());
        assert!(reach(&mut e, "t", 8_000.0).is_empty());
    }

    #[test]
    fn a_play_that_originated_here_is_never_shared() {
        let (mut e, _) = engine("a");
        // Our own stamps (relayed back, or just ours) prove nothing.
        e.handle(Input::ClaimTransport { takeover: false });
        e.handle(Input::LocalStamp {
            key: Some("k".into()),
            track_id: Some("t".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 10_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 10_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        assert_eq!(reach(&mut e, "t", 10_000.0), vec![true]);
    }

    #[test]
    fn a_shared_play_waits_alone_and_the_regained_room_finds_the_duplicate() {
        let (mut b, clock) = engine("b");
        attach(&mut b, None, vec![dev("a")]);
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: takeover_msg(5_000.0),
            },
        );
        b.handle(Input::DisconnectCoordinator);
        assert!(reach(&mut b, "t", 5_000.0).is_empty());
        // Well past the ordinary grace: still waiting.
        let mut verdicts = vec![];
        for _ in 0..30 {
            clock.0.fetch_add(60_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&b.handle(Input::Tick)));
        }
        assert!(verdicts.is_empty(), "no local judgement within the hour");
        // Contact again: asked as usual, with no extra delay.
        b.handle(Input::ConnectCoordinator);
        let outs = attach(&mut b, None, vec![dev("a")]);
        let qid = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::ScrobbleDedupeQuery {
                    query_id,
                    started_at,
                    ..
                } if *started_at == 5_000.0 => Some(query_id.clone()),
                _ => None,
            })
            .expect("the deferred shared play is asked for on the welcome");
        // a scrobbled it while we were apart
        let outs = lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(Msg::ScrobbleDedupeAnswer {
                    query_id: qid,
                    duplicate: true,
                }),
            },
        );
        assert_eq!(scrobble_verdicts(&outs), vec![false], "not sent");
        for _ in 0..70 {
            clock.0.fetch_add(60_000, Ordering::SeqCst);
            assert!(scrobble_verdicts(&b.handle(Input::Tick)).is_empty());
        }
    }

    #[test]
    fn a_shared_play_nobody_can_judge_is_sent_once_after_the_long_grace() {
        let (mut b, clock) = engine("b");
        attach(&mut b, None, vec![dev("a")]);
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: takeover_msg(5_000.0),
            },
        );
        b.handle(Input::DisconnectCoordinator);
        assert!(reach(&mut b, "t", 5_000.0).is_empty());
        let mut verdicts = vec![];
        for _ in 0..(DEFAULT_SHARED_SCROBBLE_GRACE_MS / 60_000.0) as usize - 1 {
            clock.0.fetch_add(60_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&b.handle(Input::Tick)));
        }
        assert!(verdicts.is_empty());
        for _ in 0..5 {
            clock.0.fetch_add(60_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&b.handle(Input::Tick)));
        }
        assert_eq!(verdicts, vec![true], "judged locally once, nothing lost");
        assert_eq!(reach(&mut b, "t", 5_000.0), vec![false], "and only once");
    }

    #[test]
    fn a_deferred_shared_play_keeps_waiting_across_a_restart() {
        let (mut b, clock) = engine("b");
        attach(&mut b, None, vec![dev("a")]);
        lan_in(
            &mut b,
            Input::WireIn {
                peer: "up".into(),
                msg: takeover_msg(5_000.0),
            },
        );
        b.handle(Input::DisconnectCoordinator);
        assert!(reach(&mut b, "t", 5_000.0).is_empty());
        clock.0.fetch_add(1_800_000, Ordering::SeqCst);
        b.handle(Input::Tick);
        // What the actor persists (and a JSON round trip of it).
        let state = PersistedConnectState {
            sync_base: b.sync_base().cloned(),
            known_scrobbled: b.known_scrobbled(),
        };
        let state: PersistedConnectState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        let pending: Vec<&KnownScrobble> = state
            .known_scrobbled
            .iter()
            .filter(|k| k.awaiting_since.is_some())
            .collect();
        assert_eq!(pending.len(), 1, "{:?}", state.known_scrobbled);
        assert_eq!(pending[0].awaiting_since, Some(10_000.0));

        // Restart, alone: the outbox asks again.
        let mut cfg = b.config().clone();
        cfg.coordinator_enabled = false;
        let doc = b.document().clone();
        let mut b2 = Engine::new(cfg, clock.clone(), RealReducer::shared(), doc, None);
        b2.restore_known_scrobbled(state.known_scrobbled);
        assert!(
            reach(&mut b2, "t", 5_000.0).is_empty(),
            "not judged at once"
        );
        // A pending entry is no scrobble: it is never announced.
        let outs = attach(&mut b2, None, vec![]);
        assert!(!wire_outs(&outs).iter().any(|(_, m)| matches!(
            m,
            Msg::ScrobbleSubmitted { started_at, .. } if *started_at == 5_000.0
        )));
        b2.handle(Input::DisconnectCoordinator);
        // The hour counts from the first wait, not from the restart.
        let mut verdicts = vec![];
        for _ in 0..35 {
            clock.0.fetch_add(60_000, Ordering::SeqCst);
            verdicts.extend(scrobble_verdicts(&b2.handle(Input::Tick)));
        }
        assert_eq!(verdicts, vec![true]);
    }

    // -- keepalive cadence ------------------------------------------------------

    fn tick_at(e: &mut Engine, clock: &TestClock, t: u64) -> Vec<Output> {
        clock.0.store(t, Ordering::SeqCst);
        e.handle(Input::Tick)
    }

    fn from_up(e: &mut Engine, msg: Msg) -> Vec<Output> {
        lan_in(
            e,
            Input::WireIn {
                peer: "up".into(),
                msg: WireMessage::new(msg),
            },
        )
    }

    fn pings(outs: &[Output]) -> usize {
        wire_outs(outs)
            .iter()
            .filter(|(_, m)| matches!(m, Msg::ClockPing { .. }))
            .count()
    }

    fn heartbeats(outs: &[Output]) -> Vec<EpochMs> {
        wire_outs(outs)
            .iter()
            .filter_map(|(_, m)| match m {
                Msg::Heartbeat { t0, .. } | Msg::LeaseHeartbeat { sent_at: t0, .. } => Some(*t0),
                _ => None,
            })
            .collect()
    }

    fn cadences(outs: &[Output]) -> Vec<f64> {
        wire_outs(outs)
            .iter()
            .filter_map(|(_, m)| match m {
                Msg::Cadence { interval_ms } => Some(*interval_ms),
                _ => None,
            })
            .collect()
    }

    fn disconnects(outs: &[Output]) -> bool {
        outs.iter().any(|o| matches!(o, Output::Disconnect { .. }))
    }

    /// Attached alone at 10 s (no solo join ping burst), with the room's ack
    /// of the solo cadence in at 15.0 s.
    fn solo_and_slowed(e: &mut Engine, clock: &TestClock) {
        attach(e, None, vec![]);
        let outs = tick_at(e, clock, 10_300);
        assert_eq!(cadences(&outs), vec![SOLO_CADENCE_MS]);
        assert_eq!(pings(&outs), 0, "alone skips the 3-ping join burst");
        // Not acknowledged yet: still the normal 5 s cadence (first ping at 15 s).
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
        assert_eq!(pings(&tick_at(e, clock, 14_900)), 0);
        assert_eq!(pings(&tick_at(e, clock, 15_000)), 1);
        from_up(
            e,
            Msg::CadenceAck {
                interval_ms: SOLO_CADENCE_MS,
            },
        );
        assert_eq!(e.keepalive_cadence_ms(), SOLO_CADENCE_MS);
    }

    #[test]
    fn alone_in_the_room_keeps_in_touch_every_45_s_once_the_room_agrees() {
        let (mut e, clock) = engine("a");
        solo_and_slowed(&mut e, &clock);
        for t in (16_000..60_000).step_by(1_000) {
            let outs = tick_at(&mut e, &clock, t);
            assert_eq!(pings(&outs), 0, "{t}");
            assert!(cadences(&outs).is_empty());
        }
        assert_eq!(pings(&tick_at(&mut e, &clock, 60_000)), 1);
        // A room that only answers our pings is quiet for longer than the
        // usual 30 s without being dead: 30 s + 2 × 40 s since its last word.
        let outs = tick_at(&mut e, &clock, 15_000 + 110_000);
        assert!(!disconnects(&outs) && e.is_connected());
        let outs = tick_at(&mut e, &clock, 15_000 + 110_001);
        assert!(disconnects(&outs));
        assert!(!e.is_connected());
    }

    #[test]
    fn another_device_appearing_snaps_back_with_a_fresh_burst() {
        let (mut e, clock) = engine("a");
        solo_and_slowed(&mut e, &clock);
        tick_at(&mut e, &clock, 30_000);
        let outs = from_up(
            &mut e,
            Msg::Presence {
                devices: vec![dev("a"), dev("b")],
            },
        );
        assert_eq!(cadences(&outs), vec![PING_INTERVAL_MS]);
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
        // A fresh burst for the clock offset the other device will compare.
        assert_eq!(pings(&tick_at(&mut e, &clock, 30_000)), 1);
        assert_eq!(pings(&tick_at(&mut e, &clock, 30_300)), 1);
        assert_eq!(pings(&tick_at(&mut e, &clock, 30_600)), 1);
        assert_eq!(pings(&tick_at(&mut e, &clock, 31_000)), 0);
        assert_eq!(pings(&tick_at(&mut e, &clock, 35_600)), 1);
        // Alone again: slow again (once acknowledged).
        let outs = from_up(
            &mut e,
            Msg::Presence {
                devices: vec![dev("a")],
            },
        );
        assert_eq!(cadences(&outs), vec![SOLO_CADENCE_MS]);
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
        // A late answer to an older announcement changes nothing.
        from_up(
            &mut e,
            Msg::CadenceAck {
                interval_ms: PING_INTERVAL_MS,
            },
        );
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
        from_up(
            &mut e,
            Msg::CadenceAck {
                interval_ms: SOLO_CADENCE_MS,
            },
        );
        assert_eq!(e.keepalive_cadence_ms(), SOLO_CADENCE_MS);
    }

    #[test]
    fn slow_sync_keeps_in_touch_every_15_s_with_others_around() {
        let (mut e, clock) = engine("a");
        attach(&mut e, None, vec![dev("a"), dev("b")]);
        let outs = tick_at(&mut e, &clock, 10_300);
        assert!(
            cadences(&outs).is_empty(),
            "with company the normal cadence"
        );
        let outs = e.handle(Input::SetSlowSync(true));
        assert_eq!(cadences(&outs), vec![SLOW_SYNC_CADENCE_MS]);
        from_up(
            &mut e,
            Msg::CadenceAck {
                interval_ms: SLOW_SYNC_CADENCE_MS,
            },
        );
        assert_eq!(e.keepalive_cadence_ms(), SLOW_SYNC_CADENCE_MS);
        tick_at(&mut e, &clock, 10_600);
        assert_eq!(pings(&tick_at(&mut e, &clock, 25_000)), 0);
        assert_eq!(pings(&tick_at(&mut e, &clock, 25_600)), 1);
        // Off again: back to normal at once.
        let outs = e.handle(Input::SetSlowSync(false));
        assert_eq!(cadences(&outs), vec![PING_INTERVAL_MS]);
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
    }

    #[test]
    fn slow_sync_from_the_start_is_announced_on_attach() {
        let clock = Arc::new(TestClock(AtomicU64::new(10_000)));
        let mut cfg = EngineConfig::new(dev("a"), "scope");
        cfg.lan_enabled = false;
        cfg.auth = test_auth();
        cfg.slow_sync = true;
        let doc = crate::session::new_document("scope", "sid-a".into(), 0.0);
        let mut e = Engine::new(cfg, clock.clone(), RealReducer::shared(), doc, None);
        attach(&mut e, None, vec![dev("a"), dev("b")]);
        let outs = tick_at(&mut e, &clock, 10_300);
        assert_eq!(cadences(&outs), vec![SLOW_SYNC_CADENCE_MS]);
    }

    #[test]
    fn a_room_that_never_acknowledges_keeps_the_normal_cadence() {
        let (mut e, clock) = engine("a");
        e.cfg.upstream_idle_ms = 1e12;
        attach(&mut e, None, vec![]);
        let mut n = 0;
        for t in (10_100..40_000).step_by(100) {
            let outs = tick_at(&mut e, &clock, t);
            n += pings(&outs);
            assert!(cadences(&outs).len() <= 1);
        }
        assert_eq!(e.keepalive_cadence_ms(), PING_INTERVAL_MS);
        assert!(n >= 5, "{n} pings in 30 s (5 s cadence, no solo burst)");
        // A heartbeat it answers is credited the plain 20 s window.
        e.handle(Input::ClaimTransport { takeover: false });
        let lease = TransportLease {
            owner: Some("a".into()),
            epoch: 4,
            expires_at: 0.0,
        };
        from_up(
            &mut e,
            Msg::LeaseGranted {
                lease,
                ack_of: Some(39_900.0),
            },
        );
        assert_eq!(e.held_window_ms(), Some(LEASE_DURATION_MS));
    }

    #[test]
    fn a_solo_owner_heartbeats_with_its_ping_and_holds_the_longer_window() {
        let (mut e, clock) = engine("a");
        solo_and_slowed(&mut e, &clock);
        clock.0.store(16_000, Ordering::SeqCst);
        let outs = e.handle(Input::ClaimTransport { takeover: false });
        let sent_at = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim { sent_at, .. } => Some(*sent_at),
                _ => None,
            })
            .expect("claim");
        let lease = TransportLease {
            owner: Some("a".into()),
            epoch: 4,
            expires_at: 0.0,
        };
        from_up(
            &mut e,
            Msg::LeaseGranted {
                lease: lease.clone(),
                ack_of: Some(sent_at),
            },
        );
        // Granted before the room renewed us at the slow cadence: only the
        // short window counts, so the first heartbeat comes early.
        assert_eq!(e.held_window_ms(), Some(LEASE_DURATION_MS));
        for t in (17_000..25_000).step_by(1_000) {
            assert!(heartbeats(&tick_at(&mut e, &clock, t)).is_empty(), "{t}");
        }
        let outs = tick_at(&mut e, &clock, 25_000);
        assert_eq!(heartbeats(&outs), vec![25_000.0]);
        assert_eq!(pings(&outs), 0, "the last ping is too recent to ride along");
        from_up(
            &mut e,
            Msg::LeaseGranted {
                lease: lease.clone(),
                ack_of: Some(25_000.0),
            },
        );
        assert_eq!(e.held_window_ms(), Some(100_000.0));
        for t in (26_000..70_000).step_by(1_000) {
            assert!(heartbeats(&tick_at(&mut e, &clock, t)).is_empty(), "{t}");
            assert_eq!(
                pings(&tick_at(&mut e, &clock, t)),
                0,
                "heartbeat replaces ClockPing while owning transport"
            );
        }
        assert!(!e.is_detached());
        // Combined Heartbeat fires at 25_000 + 45_000 = 70_000 (carrying clock t0 too, no separate ClockPing).
        let outs = tick_at(&mut e, &clock, 70_000);
        assert_eq!(pings(&outs), 0);
        assert_eq!(heartbeats(&outs), vec![70_000.0]);
        assert!(heartbeats(&tick_at(&mut e, &clock, 71_000)).is_empty());
        from_up(
            &mut e,
            Msg::HeartbeatAck {
                lease,
                t0: 70_000.0,
                t1: 70_000.0,
            },
        );
        assert_eq!(e.held_window_ms(), Some(100_000.0));
        // Unanswered from here on: detached only once that window (less the
        // margin) is over, not after the usual 18 s.
        tick_at(&mut e, &clock, 70_000 + 97_000);
        assert!(!e.is_detached());
        tick_at(&mut e, &clock, 70_000 + 98_000);
        assert!(e.is_detached());
    }

    #[test]
    fn an_owner_with_company_heartbeats_and_pings_in_one_wake() {
        let (mut e, clock) = engine("a");
        e.cfg.upstream_idle_ms = 1e12;
        attach(&mut e, None, vec![dev("a"), dev("b")]);
        for t in [10_300, 10_600, 10_900] {
            tick_at(&mut e, &clock, t);
        }
        // Active playing owner with company: combined Heartbeat handles both lease renewal and clock sync in one frame.
        clock.0.store(12_000, Ordering::SeqCst);
        let outs = e.handle(Input::ClaimTransport { takeover: false });
        let sent_at = wire_outs(&outs)
            .iter()
            .find_map(|(_, m)| match m {
                Msg::LeaseClaim { sent_at, .. } => Some(*sent_at),
                _ => None,
            })
            .expect("claim");
        let lease = TransportLease {
            owner: Some("a".into()),
            epoch: 4,
            expires_at: 0.0,
        };
        from_up(
            &mut e,
            Msg::LeaseGranted {
                lease,
                ack_of: Some(sent_at),
            },
        );
        e.handle(Input::LocalStamp {
            key: Some("k1".into()),
            track_id: Some("t1".into()),
            position: PositionStamp {
                position_ms: 0,
                taken_at: 12_000.0,
                rate: 1.0,
                is_playing: true,
            },
            played_ms: 0,
            started_at: 12_000.0,
            scrobbled: false,
            volume: None,
            renderer: None,
        });
        let mut last_heartbeat = 12_000.0;
        let mut wakes = Vec::new();
        for t in (12_100..60_000).step_by(100) {
            let outs = tick_at(&mut e, &clock, t);
            let hb = heartbeats(&outs);
            let ping = pings(&outs) > 0;
            if let Some(&at) = hb.first() {
                assert!(at - last_heartbeat <= PING_INTERVAL_MS, "{t}: renewed late");
                last_heartbeat = at;
            }
            if !hb.is_empty() || ping {
                wakes.push((t, !hb.is_empty(), ping));
            }
        }
        // Every wake is a single combined Heartbeat frame (no separate ClockPing).
        let late: Vec<_> = wakes.iter().filter(|(t, ..)| *t >= 20_000).collect();
        assert!(late.len() >= 8, "{wakes:?}");
        assert!(late.iter().all(|(_, hb, ping)| *hb && !*ping), "{wakes:?}");
    }

    /// Connect `e` to the coordinator at `wss://c/` and hand it the
    /// coordinator's proof (`mac`) and challenge; the engine's answer.
    fn answer_coordinator(e: &mut Engine, mac: Option<String>) -> Vec<Output> {
        let outs = e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        assert!(
            outs.iter().any(|o| matches!(o, Output::Connect { .. })),
            "dials the coordinator: {outs:?}"
        );
        let outs = e.handle(Input::Connected {
            attempt_id: in_flight(e),
            peer: "up".into(),
            url: "wss://c/".into(),
        });
        let nonce = wire_outs(&outs)
            .into_iter()
            .find_map(|(_, m)| match m {
                Msg::Challenge { nonce, scope, .. } => {
                    assert_eq!(scope.as_deref(), Some("scope"));
                    Some(nonce)
                }
                _ => None,
            })
            .expect("a challenge first");
        let mac = mac.map(|m| {
            if m.is_empty() {
                auth::prove(
                    &coordinator_key(),
                    Role::Leader,
                    "scope",
                    &nonce,
                    auth::COORDINATOR_ID,
                )
            } else {
                m
            }
        });
        e.handle(Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::Proof {
                device_id: auth::COORDINATOR_ID.into(),
                mac,
                credential: None,
                eph: None,
            }),
        });
        e.handle(Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::Challenge {
                nonce: auth::new_nonce(),
                scope: None,
                eph: None,
            }),
        })
    }

    fn login() -> CoordinatorLogin {
        CoordinatorLogin {
            username: "ann".into(),
            password: crate::api::Secret("pw".into()),
        }
    }

    #[test]
    fn with_only_a_login_the_coordinator_gets_a_credential() {
        let (mut e, _) = engine("a");
        e.cfg.auth = ConnectAuth {
            lan_psk: None,
            coordinator_psk: None,
            login: Some(login()),
        };
        // It can't check the coordinator's proof without the key: TLS vouches.
        let outs = answer_coordinator(&mut e, None);
        let w = wire_outs(&outs);
        let Some(Msg::Proof {
            device_id,
            mac: None,
            credential: Some(c),
            ..
        }) = w.first().map(|(_, m)| m)
        else {
            panic!("a credential: {w:?}")
        };
        assert_eq!(device_id, "a");
        assert_eq!(c.username, "ann");
        assert_eq!(c.token, crate::subsonic::auth::token("pw", &c.salt));
        assert!(matches!(w.get(1).map(|(_, m)| m), Some(Msg::Hello { .. })));
        assert!(!e.connection_state().join_key);
    }

    #[test]
    fn a_login_the_coordinator_rejected_is_not_sent_again_until_it_changes() {
        let (mut e, clock) = engine("a");
        let only_login = |login: CoordinatorLogin| ConnectAuth {
            lan_psk: None,
            coordinator_psk: None,
            login: Some(login),
        };
        e.cfg.auth = only_login(login());
        answer_coordinator(&mut e, None);
        let outs = e.handle(Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::Refuse {
                reason: RefuseReason::LoginRejected,
                message: "wrong password".into(),
            }),
        });
        assert!(
            outs.iter().any(
                |o| matches!(o, Output::LoginRejected { message } if message == "wrong password")
            ),
            "{outs:?}"
        );
        let dials = |outs: &[Output]| outs.iter().any(|o| matches!(o, Output::Connect { .. }));
        // Not on a reconnect, later, or when the same login is set again.
        let mut outs = e.handle(Input::ConnectCoordinator);
        clock.0.fetch_add(10 * 60_000, Ordering::SeqCst);
        outs.extend(e.handle(Input::Tick));
        outs.extend(e.handle(Input::SetAuth(only_login(login()))));
        outs.extend(e.handle(Input::Tick));
        assert!(!dials(&outs), "{outs:?}");
        // A new password is tried...
        let other = CoordinatorLogin {
            username: "ann".into(),
            password: crate::api::Secret("new".into()),
        };
        let outs = e.handle(Input::SetAuth(only_login(other)));
        assert!(dials(&outs), "{outs:?}");
        // ...and so is the old one once signed in again.
        let (mut e, _) = engine("a");
        e.cfg.auth = only_login(login());
        answer_coordinator(&mut e, None);
        e.handle(Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::Refuse {
                reason: RefuseReason::LoginRejected,
                message: "no".into(),
            }),
        });
        let outs = e.handle(Input::RetryLogin);
        assert!(dials(&outs), "{outs:?}");
        // Other refusals (the server didn't answer, a lockout) keep the
        // login, with the usual retry.
        let (mut e, _) = engine("a");
        e.cfg.auth = only_login(login());
        answer_coordinator(&mut e, None);
        let outs = e.handle(Input::WireIn {
            peer: "up".into(),
            msg: WireMessage::new(Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                message: "couldn't check this login".into(),
            }),
        });
        assert!(!outs
            .iter()
            .any(|o| matches!(o, Output::LoginRejected { .. })));
        assert_eq!(e.cfg.auth.login, Some(login()));
    }

    #[test]
    fn with_a_join_key_the_coordinator_must_prove_it_too() {
        // The right key: a MAC, never the login.
        let (mut e, _) = engine("a");
        e.cfg.auth.login = Some(login());
        let outs = answer_coordinator(&mut e, Some(String::new()));
        let w = wire_outs(&outs);
        assert!(
            matches!(
                w.first().map(|(_, m)| m),
                Some(Msg::Proof {
                    mac: Some(_),
                    credential: None,
                    ..
                })
            ),
            "{w:?}"
        );
        assert!(e.connection_state().join_key);
        // A coordinator without our key (or that sends no proof): we stop.
        for mac in [
            Some(auth::prove(
                &Psk::test("other"),
                Role::Leader,
                "scope",
                &auth::new_nonce(),
                auth::COORDINATOR_ID,
            )),
            None,
        ] {
            let (mut e, _) = engine("a");
            let outs = answer_coordinator(&mut e, mac);
            assert!(
                !wire_outs(&outs)
                    .iter()
                    .any(|(_, m)| matches!(m, Msg::Proof { .. } | Msg::Hello { .. })),
                "{outs:?}"
            );
            assert!(e.connection_state().error.is_some());
        }
    }

    #[test]
    fn a_login_never_goes_to_a_plain_ws_coordinator_off_loopback() {
        let (mut e, _) = engine("a");
        e.cfg.auth = ConnectAuth {
            lan_psk: None,
            coordinator_psk: None,
            login: Some(login()),
        };
        e.handle(Input::SetAllowInsecureCoordinator(true));
        let outs = e.handle(Input::SetCoordinatorUrl(Some(
            "ws://192.168.1.10:7373/ws".into(),
        )));
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        let error = e.connection_state().error.unwrap_or_default();
        assert!(error.contains("wss://"), "{error}");
        // On loopback it does (the traffic never leaves the machine).
        let outs = e.handle(Input::SetCoordinatorUrl(Some(
            "ws://127.0.0.1:7373/ws".into(),
        )));
        assert!(
            outs.iter().any(|o| matches!(o, Output::Connect { .. })),
            "{outs:?}"
        );
        // With the join key the private host is fine: its MAC reveals nothing.
        let (mut e, _) = engine("a");
        e.handle(Input::SetAllowInsecureCoordinator(true));
        let outs = e.handle(Input::SetCoordinatorUrl(Some(
            "ws://192.168.1.10:7373/ws".into(),
        )));
        assert!(
            outs.iter().any(|o| matches!(o, Output::Connect { .. })),
            "{outs:?}"
        );
    }

    #[test]
    fn without_a_key_or_login_the_coordinator_is_never_dialled() {
        let (mut e, _) = engine("a");
        e.cfg.auth = ConnectAuth::default();
        let outs = e.handle(Input::SetCoordinatorUrl(Some("wss://c/".into())));
        assert!(!outs.iter().any(|o| matches!(o, Output::Connect { .. })));
        // A join key arriving later dials it.
        let outs = e.handle(Input::SetAuth(ConnectAuth {
            coordinator_psk: Some(coordinator_key()),
            ..ConnectAuth::default()
        }));
        assert!(
            outs.iter().any(|o| matches!(o, Output::Connect { .. })),
            "{outs:?}"
        );
    }

    /// A new LAN key closes the room to everyone who proved the old one.
    #[test]
    fn a_new_lan_key_drops_the_peers_that_proved_the_old_one() {
        let (mut e, _) = engine("m");
        admit_inbound(&mut e, "in1", "q");
        assert!(e.inbound.contains(&"in1".to_string()));
        let outs = e.handle(Input::SetAuth(ConnectAuth {
            lan_psk: Some(Psk::test("new")),
            ..test_auth()
        }));
        assert!(outs
            .iter()
            .any(|o| matches!(o, Output::Disconnect { peer } if peer == "in1")));
        assert!(e.inbound.is_empty());
    }
}
