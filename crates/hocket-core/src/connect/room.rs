//! The coordinator role: one room per scope.
//!
//! A room is *transport and replica, never authority*: it orders ops against
//! the document revision, relays what it accepted, arbitrates the transport
//! lease, keeps presence, answers clock pings, holds the resume replica and
//! the scrobble dedupe log. It never plays audio. It admits only devices
//! that prove they know the room's key (a mutual HMAC handshake, [`auth`]),
//! or, on the hosted coordinator, whose credential its host verified
//! ([`RoomOutput::Verify`]).
//!
//! The same struct runs inside every app (embedded in the engine, driven over
//! a loopback when the device is alone or is the elected LAN coordinator) and
//! inside the hosted coordinator binary. Pure and clock-injected: the host
//! feeds [`RoomInput`]s and performs every [`RoomOutput`].

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::api::{
    DeviceId, DeviceInfo, EpochMs, QueueKey, SavedQueue, SessionId, Setting, StashEntry, TrackRef,
    TransportLease,
};
use crate::connect::auth::{self, Psk, Role};
use crate::connect::channel::{self, Channel, End, Ephemeral};
use crate::connect::diagnostics;
use crate::connect::lease::{
    cadence_slack_ms, clamp_cadence, lease_window_ms, LeaseError, LeaseEvent, LeaseMachine,
    HEARTBEAT_INTERVAL_MS, LEASE_DURATION_MS,
};
use crate::connect::replica::{
    new_replica, same_start, ReplicaExt, ScrobbleClaim, PLAY_FUTURE_SLACK_MS, PLAY_LOG_CAP,
    PLAY_PAGE,
};
use crate::connect::wire::Credential;
use crate::connect::wire::{
    hash_saved_queues, hash_scrobbles, hash_session_doc, hash_settings, hash_stash, negotiate,
    Extra, LastStamp, Msg, PlayRecord, RefuseReason, RejectReason, ReplicaState, WireMessage,
    HELLO_CADENCE_KEY, HELLO_HASHES_KEY, UC_DOCUMENT, UC_SAVED_QUEUES, UC_SCROBBLES, UC_SETTINGS,
    UC_STASH, WELCOME_UNCHANGED_KEY,
};
use crate::connect::{apply_op, op_context, PeerId, ReducerHandle, LOOPBACK};
use crate::util::Clock;

/// A member that has sent nothing for this long is dropped. Clients ping
/// every 5 s, so this is six missed pings. A member that announced a slower
/// [`Msg::Cadence`] gets [`cadence_slack_ms`] on top
/// ([`Room::member_timeout_ms`]).
pub const MEMBER_TIMEOUT_MS: f64 = 30_000.0;
/// How often the replica's expiring parts are swept.
const SWEEP_INTERVAL_MS: f64 = 60_000.0;
/// Sockets connected but not admitted are capped at this many per room
/// (beyond it they are closed at once).
pub const UNKNOWN_CAP: usize = 64;
/// A socket must be admitted within this long of connecting, or it is
/// closed (and its [`UNKNOWN_CAP`] slot freed). The handshake is a few
/// round trips, plus at most one `ping` for a login (10 s at worst).
pub const UNADMITTED_TIMEOUT_MS: f64 = 15_000.0;
/// Room events kept for diagnostics ([`Room::diagnostics_text`]).
const EVENTS_CAP: usize = 200;

/// How a room authenticates inbound peers (anything but the loopback).
#[derive(Clone, Debug, PartialEq)]
pub enum RoomAuth {
    /// Admit on `Hello` alone. Unit tests only.
    Open,
    /// The mutual HMAC handshake ([`crate::connect::auth`]): our proofs
    /// name `device_id`, and joiners must prove they know `psk` (or, with
    /// [`RoomConfig::accept_credentials`], have their host verify a
    /// credential).
    Psk { device_id: DeviceId, psk: Psk },
    /// No key: refuse every inbound peer.
    Closed,
}

#[derive(Debug, Clone)]
pub struct RoomConfig {
    /// The account this room serves. `Hello.scope` must match.
    pub scope: String,
    /// Refuse joins past this many members.
    pub max_members: usize,
    /// Session id for a fresh document (tests pass a fixed one).
    pub session_id: Option<String>,
    /// Peer authentication.
    pub auth: RoomAuth,
    /// The host keeps AutoMix analysis records (the hosted coordinator with
    /// its store): `Welcome.analysis_store`.
    pub analysis_store: bool,
    /// Joiners must set up the sealed LAN channel
    /// ([`crate::connect::channel`]): a device's own LAN room. The hosted
    /// coordinator is reached over TLS and doesn't.
    pub require_channel: bool,
    /// A joiner may answer with a [`Credential`] instead of a MAC: the host
    /// checks it ([`RoomOutput::Verify`]). The hosted coordinator only.
    pub accept_credentials: bool,
}

impl RoomConfig {
    pub fn new(scope: impl Into<String>) -> Self {
        RoomConfig {
            scope: scope.into(),
            max_members: 32,
            session_id: None,
            auth: RoomAuth::Open,
            analysis_store: false,
            require_channel: false,
            accept_credentials: false,
        }
    }
}

/// Variants carry whole frames/documents on purpose: boxing would only move the
/// allocation, and these are handled once each.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum RoomInput {
    /// A socket was accepted. Nothing is known until its `Hello`.
    Connected(PeerId),
    Message(PeerId, WireMessage),
    Disconnected(PeerId),
    /// The host's verdict on a [`RoomOutput::Verify`]: `Err` carries the
    /// refusal the joiner is sent.
    Verified {
        peer: PeerId,
        device_id: DeviceId,
        verdict: Result<(), (RefuseReason, String)>,
    },
    Tick,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum RoomOutput {
    Send(PeerId, WireMessage),
    /// Close the socket (after any preceding `Send`s were flushed).
    Close(PeerId),
    /// A joiner answered our challenge with a credential
    /// ([`RoomConfig::accept_credentials`]): check it and answer with
    /// [`RoomInput::Verified`]. Never logged with the credential.
    Verify {
        peer: PeerId,
        device_id: DeviceId,
        credential: Credential,
    },
    /// The replica changed in a way worth persisting soon (op, lease change,
    /// play/pause, track change, join). Read it with [`Room::replica`].
    ReplicaChanged,
    /// Only a lease heartbeat moved `expiresAt`: worth persisting eventually
    /// (every ~30 s is plenty), never on its own.
    ReplicaTouched,
}

#[derive(Debug, Default)]
struct HelloHint {
    session_id: Option<SessionId>,
    session_revision: u32,
    hashes: Option<[u64; 5]>,
    cadence_ms: Option<f64>,
}

#[derive(Debug, Clone)]
struct Member {
    peer: PeerId,
    device: DeviceInfo,
    protocol: u32,
    last_seen: EpochMs,
    /// Its accepted keepalive period ([`Msg::Cadence`], clamped).
    cadence_ms: f64,
    /// Pre-buffered and ready for this key.
    ready_key: Option<QueueKey>,
    picker_open: bool,
    /// Said in its `Hello` that it answers diagnostics requests ([`diagnostics::HELLO_FLAG`]).
    answers_diagnostics: bool,
}

/// A socket that has not been admitted yet, and how far its LAN
/// authentication got.
#[derive(Debug, Clone)]
struct Unknown {
    peer: PeerId,
    since: EpochMs,
    /// The nonce we challenged it with.
    nonce: Option<String>,
    /// The device it proved to be.
    proven: Option<DeviceId>,
    /// Its credential is with the host ([`RoomOutput::Verify`]).
    verifying: Option<DeviceId>,
    /// The LAN channel being set up: our ephemeral key, the joiner's, and
    /// the nonce it challenged us with.
    lan: Option<(Ephemeral, String, String)>,
}

/// A scrobble the room's own device (the loopback, so this is a LAN
/// leader's room) claimed while it had members. Its verdict waits until a
/// member echoes the claim back: until then only the leader knows the play
/// is taken, and a leader cut off a moment before it judged would have the
/// other side take the play over and scrobble it again. A claim nobody
/// echoes is withdrawn by the engine once it stops trusting its own room
/// ([`Room::withdraw_unconfirmed_scrobbles`]) and judged again later, or
/// on local judgement after the grace ([`Room::confirm_scrobble`]).
#[derive(Debug, Clone)]
struct UnconfirmedScrobble {
    track_id: TrackRef,
    started_at: EpochMs,
    device_id: DeviceId,
    /// Loopback queries waiting for the verdict.
    queries: Vec<String>,
    /// Member queries for the same pair: answered once the claim settles,
    /// so nobody is told "duplicate" on the strength of a claim that may
    /// still be withdrawn.
    held: Vec<(PeerId, String)>,
}

/// The coordinator role for one scope.
pub struct Room {
    cfg: RoomConfig,
    clock: Arc<dyn Clock>,
    reducer: ReducerHandle,
    replica: ReplicaState,
    lease: LeaseMachine,
    members: Vec<Member>,
    /// Sockets connected but not yet admitted.
    unknown: Vec<Unknown>,
    /// Sealed LAN channels by peer: everything to and from them is sealed.
    channels: HashMap<PeerId, Channel>,
    dirty: bool,
    touched: bool,
    /// Some peer was admitted since this room was opened (or restored).
    admitted_any: bool,
    unconfirmed: Vec<UnconfirmedScrobble>,
    last_sweep: EpochMs,
    /// Recent joins, leaves, refusals and lease changes, for diagnostics.
    events: VecDeque<(EpochMs, String)>,
    /// When each device last asked for diagnostics (kept across reconnects; see
    /// [`diagnostics::REQUEST_INTERVAL_MS`]).
    diagnostics_requests: HashMap<DeviceId, EpochMs>,
    out: Vec<RoomOutput>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room")
            .field("scope", &self.cfg.scope)
            .field("revision", &self.replica.document.revision)
            .field("members", &self.members.len())
            .field("lease", &self.lease.lease())
            .finish()
    }
}

impl Room {
    /// A room around a persisted replica, or a fresh one.
    pub fn new(
        cfg: RoomConfig,
        clock: Arc<dyn Clock>,
        reducer: ReducerHandle,
        replica: Option<ReplicaState>,
    ) -> Self {
        let now = clock.now_ms();
        let replica = replica.unwrap_or_else(|| {
            let sid = cfg.session_id.clone().unwrap_or_else(crate::util::new_id);
            new_replica(
                crate::session::new_document(cfg.scope.clone(), sid, now),
                now,
            )
        });
        let lease = LeaseMachine::from_lease(replica.transport_lease.clone());
        Room {
            cfg,
            clock,
            reducer,
            replica,
            lease,
            members: vec![],
            unknown: vec![],
            channels: HashMap::new(),
            dirty: false,
            touched: false,
            admitted_any: false,
            unconfirmed: vec![],
            last_sweep: now,
            events: VecDeque::new(),
            diagnostics_requests: HashMap::new(),
            out: vec![],
        }
    }

    /// The replica minus its play log (which can be large and is read
    /// with `PlaysRequest`), without copying the log.
    pub fn replica_without_plays(&mut self) -> ReplicaState {
        let plays = std::mem::take(&mut self.replica.play_log);
        let out = self.replica.clone();
        self.replica.play_log = plays;
        out
    }

    fn mint_play_log_id(&mut self) -> String {
        if self.replica.play_log_id.is_empty() {
            self.dirty = true;
        }
        self.replica.play_log_id()
    }

    pub fn scope(&self) -> &str {
        &self.cfg.scope
    }

    /// Change how inbound peers authenticate. Members already admitted
    /// stay; the caller decides whether to drop them.
    pub fn set_auth(&mut self, auth: RoomAuth) {
        self.cfg.auth = auth;
        for u in &mut self.unknown {
            u.nonce = None;
            u.proven = None;
        }
    }

    pub fn replica(&self) -> &ReplicaState {
        &self.replica
    }

    pub fn lease(&self) -> &TransportLease {
        self.lease.lease()
    }

    pub fn revision(&self) -> u32 {
        self.replica.document.revision
    }

    /// Whether any peer was ever admitted to this room instance. A room
    /// that only ever refused sockets holds nothing worth persisting.
    pub fn ever_admitted(&self) -> bool {
        self.admitted_any
    }

    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    pub fn member_device_ids(&self) -> Vec<DeviceId> {
        self.members.iter().map(|m| m.device.id.clone()).collect()
    }

    pub fn has_member(&self, device_id: &str) -> bool {
        self.members.iter().any(|m| m.device.id == device_id)
    }

    /// The device a socket was admitted as (`None`: not a member).
    pub fn member_device(&self, peer: &str) -> Option<&str> {
        self.members
            .iter()
            .find(|m| m.peer == peer)
            .map(|m| m.device.id.as_str())
    }

    /// Replace the replica document wholesale (the host adopting a local
    /// document when it becomes the LAN coordinator). Keeps the lease.
    pub fn adopt_document(&mut self, doc: crate::api::SessionDocument) {
        let now = self.now();
        let mut doc = doc;
        doc.transport.lease = self.lease.lease().clone();
        if doc.revision < self.replica.document.revision {
            doc.revision = self.replica.document.revision;
        }
        self.replica.set_document(doc, now);
        self.dirty = true;
    }

    /// Pre-load the dedupe log with pairs the host already knows were
    /// scrobbled (the log follows the session when the LAN role moves).
    pub fn seed_scrobbles(&mut self, pairs: &[(crate::api::TrackRef, EpochMs, DeviceId)]) {
        let now = self.now();
        for (track_id, started_at, device_id) in pairs {
            self.replica
                .claim_scrobble(track_id, *started_at, device_id, now);
        }
    }

    /// Whether our own device's claim on this pair still waits for a member
    /// to acknowledge it (see [`UnconfirmedScrobble`]).
    pub fn is_unconfirmed_scrobble(&self, track_id: &TrackRef, started_at: EpochMs) -> bool {
        self.unconfirmed_index(track_id, started_at).is_some()
    }

    pub fn has_unconfirmed_scrobbles(&self) -> bool {
        !self.unconfirmed.is_empty()
    }

    /// The host stopped trusting this room's verdicts (its members went
    /// quiet, or it left for another room): every claim no member
    /// acknowledged is taken out of the log, unanswered, so that whatever
    /// the rest of the session did with the play meanwhile decides when the
    /// host asks again. Member queries held behind a claim are dropped
    /// unanswered too: a member still waiting asks again and is judged
    /// then, one that gave up (it learned of the claim) must not leave a
    /// claim of its own behind.
    pub fn withdraw_unconfirmed_scrobbles(&mut self) -> Vec<RoomOutput> {
        let now = self.now();
        for c in std::mem::take(&mut self.unconfirmed) {
            self.replica.forget_scrobble(&c.track_id, c.started_at, now);
            self.dirty = true;
        }
        self.flush()
    }

    /// The host judged a pair on its own after the grace: the claim stands
    /// without an acknowledgement. Loopback queries are not answered (the
    /// host already has its verdict); held member queries are.
    pub fn confirm_scrobble(
        &mut self,
        track_id: &TrackRef,
        started_at: EpochMs,
    ) -> Vec<RoomOutput> {
        let now = self.now();
        if let Some(i) = self.unconfirmed_index(track_id, started_at) {
            let c = self.unconfirmed.remove(i);
            self.judge_held(&c, now);
        }
        self.flush()
    }

    fn unconfirmed_index(&self, track_id: &TrackRef, started_at: EpochMs) -> Option<usize> {
        self.unconfirmed
            .iter()
            .position(|c| &c.track_id == track_id && same_start(c.started_at, started_at))
    }

    /// Members other than the loopback.
    fn has_remote_members(&self) -> bool {
        self.members.iter().any(|m| m.peer != LOOPBACK)
    }

    /// Tell the members about an unconfirmed claim; they echo it back.
    fn announce_unconfirmed(&mut self, i: usize) {
        let c = &self.unconfirmed[i];
        let msg = Msg::ScrobbleSubmitted {
            track_id: c.track_id.clone(),
            started_at: c.started_at,
            device_id: c.device_id.clone(),
        };
        self.broadcast(msg, Some(LOOPBACK));
    }

    /// Settle a claim: answer the loopback and the held member queries.
    fn settle_unconfirmed(&mut self, i: usize, duplicate: bool, now: EpochMs) {
        let c = self.unconfirmed.remove(i);
        for query_id in &c.queries {
            self.send(
                LOOPBACK,
                Msg::ScrobbleDedupeAnswer {
                    query_id: query_id.clone(),
                    duplicate,
                },
            );
        }
        self.judge_held(&c, now);
    }

    fn judge_held(&mut self, c: &UnconfirmedScrobble, now: EpochMs) {
        for (peer, query_id) in &c.held {
            let Some(device_id) = self.member_by_peer(peer).map(|m| m.device.id.clone()) else {
                continue; // gone: it asks again wherever it went
            };
            self.on_scrobble_query(
                peer,
                &device_id,
                query_id.clone(),
                c.track_id.clone(),
                c.started_at,
                now,
            );
        }
    }

    fn on_scrobble_query(
        &mut self,
        peer: &str,
        device_id: &str,
        query_id: String,
        track_id: TrackRef,
        started_at: EpochMs,
        now: EpochMs,
    ) {
        if let Some(i) = self.unconfirmed_index(&track_id, started_at) {
            let c = &mut self.unconfirmed[i];
            if peer == LOOPBACK {
                if !c.queries.contains(&query_id) {
                    c.queries.push(query_id);
                }
                // A retry: a lossy link may have eaten the claim.
                self.announce_unconfirmed(i);
            } else if !c.held.iter().any(|(p, q)| p == peer && *q == query_id) {
                c.held.push((peer.to_string(), query_id));
            }
            return;
        }
        let claim = self
            .replica
            .claim_scrobble(&track_id, started_at, device_id, now);
        self.dirty = true;
        if peer == LOOPBACK && claim == ScrobbleClaim::New && self.has_remote_members() {
            self.unconfirmed.push(UnconfirmedScrobble {
                track_id,
                started_at,
                device_id: device_id.to_string(),
                queries: vec![query_id],
                held: vec![],
            });
            self.announce_unconfirmed(self.unconfirmed.len() - 1);
            return;
        }
        self.send(
            peer,
            Msg::ScrobbleDedupeAnswer {
                query_id,
                duplicate: claim == ScrobbleClaim::Duplicate,
            },
        );
    }

    /// Outputs of a direct call (as [`Room::handle`] returns them).
    fn flush(&mut self) -> Vec<RoomOutput> {
        for o in &self.out {
            if let RoomOutput::Close(p) = o {
                self.channels.remove(p);
            }
        }
        if self.dirty {
            self.dirty = false;
            self.touched = false;
            self.out.push(RoomOutput::ReplicaChanged);
        }
        std::mem::take(&mut self.out)
    }

    /// Whether a member other than the loopback was heard from within
    /// `quiet_ms` (its 5 s-cadence limit), each member's limit stretched by
    /// its announced cadence ([`cadence_slack_ms`]).
    pub fn member_heard_within(&self, quiet_ms: f64) -> bool {
        let now = self.now();
        self.members
            .iter()
            .filter(|m| m.peer != LOOPBACK)
            .any(|m| now - m.last_seen <= quiet_ms + cadence_slack_ms(m.cadence_ms))
    }

    /// How long a member may stay silent before it is dropped.
    fn member_timeout_ms(m: &Member) -> f64 {
        MEMBER_TIMEOUT_MS + cadence_slack_ms(m.cadence_ms)
    }

    /// The lease window for `device_id` at its announced cadence.
    fn lease_window_for(&self, device_id: &str) -> f64 {
        let cadence = self
            .members
            .iter()
            .find(|m| m.device.id == device_id)
            .map_or(HEARTBEAT_INTERVAL_MS, |m| m.cadence_ms);
        lease_window_ms(cadence)
    }

    /// Live transport owner, if any.
    pub fn live_owner(&self) -> Option<DeviceId> {
        self.lease.live_owner(self.now()).cloned()
    }

    fn now(&self) -> EpochMs {
        self.clock.now_ms()
    }

    /// Remember a room event for [`Room::diagnostics_text`].
    fn note(&mut self, event: String) {
        let now = self.now();
        if self.events.len() >= EVENTS_CAP {
            self.events.pop_front();
        }
        self.events.push_back((now, event));
    }

    /// The room's state and recent events, for a developer diagnostics bundle (the room's
    /// answer to a [`Msg::DiagnosticsRequest`]). Only this scope's own state: a hosted
    /// coordinator sends it to any member.
    pub fn diagnostics_text(&self) -> String {
        let now = self.now();
        let ts = |ms: EpochMs| crate::devlog::format_timestamp(ms.max(0.0) as u64);
        let ago = |ms: EpochMs| format!("{:.0} s ago", ((now - ms) / 1000.0).max(0.0));
        let r = &self.replica;
        let mut out = String::new();
        out.push_str(&format!("scope: {}\n", self.cfg.scope));
        out.push_str(&format!(
            "built with core {} (protocol {}..={}), auth={:?} max_members={}\n",
            env!("CARGO_PKG_VERSION"),
            crate::connect::wire::PROTOCOL_MIN,
            crate::connect::wire::PROTOCOL,
            self.cfg.auth,
            self.cfg.max_members
        ));
        out.push_str(&format!(
            "session: {} revision {}, replica updated {}\n",
            r.document.session_id,
            r.document.revision,
            ago(r.updated_at)
        ));
        let lease = self.lease.lease();
        match &lease.owner {
            Some(owner) => out.push_str(&format!(
                "lease: owner {owner} epoch {} expires {} (live owner {:?})\n",
                lease.epoch,
                ts(lease.expires_at),
                self.lease.live_owner(now)
            )),
            None => out.push_str(&format!("lease: nobody (epoch {})\n", lease.epoch)),
        }
        match &r.last_stamp {
            Some(s) => out.push_str(&format!(
                "last stamp: {} ({}) key={:?} playing={} position={} ms taken {}\n",
                s.device_name,
                s.device_id,
                s.key,
                s.position.is_playing,
                s.position.position_ms,
                ago(s.position.taken_at)
            )),
            None => out.push_str("last stamp: none\n"),
        }
        out.push_str(&format!(
            "replica: {} saved queues (deletions: cleared at {}, {} single), {} settings, {} stash entries, {} scrobbles in the dedupe log, {} known devices\n",
            r.saved_queues.len(),
            r.saved_queue_deletions.cleared_at,
            r.saved_queue_deletions.tombstones.len(),
            r.settings.len(),
            r.stash.len(),
            r.scrobbles.len(),
            r.devices.len()
        ));
        out.push_str(&format!(
            "sockets: {} not admitted yet; {} unconfirmed scrobble claims\n",
            self.unknown.len(),
            self.unconfirmed.len()
        ));
        out.push_str(&format!("members ({}):\n", self.members.len()));
        for m in &self.members {
            let d = &m.device;
            out.push_str(&format!(
                "  - {} ({}) {:?} app {} protocol {} peer {} last heard {}{}{}\n",
                d.name,
                d.id,
                d.platform,
                d.app_version,
                m.protocol,
                m.peer,
                ago(m.last_seen),
                if m.picker_open { ", picker open" } else { "" },
                if m.ready_key.is_some() {
                    ", pre-buffered"
                } else {
                    ""
                },
            ));
        }
        out.push_str(&format!("\nrecent room events ({}):\n", self.events.len()));
        for (at, e) in &self.events {
            out.push_str(&format!("{} {e}\n", ts(*at)));
        }
        out
    }

    /// Drive the room. Perform every output in order.
    pub fn handle(&mut self, input: RoomInput) -> Vec<RoomOutput> {
        match input {
            RoomInput::Connected(peer) => {
                let now = self.now();
                if peer != LOOPBACK && self.unknown.len() >= UNKNOWN_CAP {
                    tracing::debug!(scope = %self.cfg.scope, peer, "too many unadmitted sockets");
                    self.out.push(RoomOutput::Close(peer));
                } else {
                    self.unknown.retain(|u| u.peer != peer);
                    self.unknown.push(Unknown {
                        peer,
                        since: now,
                        nonce: None,
                        proven: None,
                        verifying: None,
                        lan: None,
                    });
                }
            }
            RoomInput::Message(peer, msg) => {
                // A sealed peer sends only the next sealed frame; anything
                // else (plain, replayed, forged) ends the connection.
                let msg = match self.channels.get_mut(&peer) {
                    None => Some(msg),
                    Some(ch) => ch.open(&msg),
                };
                match msg {
                    Some(m) if !matches!(m.msg, Msg::Sealed { .. }) => self.on_message(peer, m),
                    _ => {
                        tracing::info!(scope = %self.cfg.scope, peer, "bad sealed frame");
                        self.on_disconnected(&peer);
                        self.out.push(RoomOutput::Close(peer));
                    }
                }
            }
            RoomInput::Disconnected(peer) => self.on_disconnected(&peer),
            RoomInput::Verified {
                peer,
                device_id,
                verdict,
            } => self.on_verified(&peer, device_id, verdict),
            RoomInput::Tick => self.on_tick(),
        }
        if self.dirty {
            self.dirty = false;
            self.touched = false;
            self.out.push(RoomOutput::ReplicaChanged);
        } else if self.touched {
            self.touched = false;
            self.out.push(RoomOutput::ReplicaTouched);
        }
        std::mem::take(&mut self.out)
    }

    // -- helpers ------------------------------------------------------------

    /// `msg` as it must go to `peer`: sealed when the peer has a LAN
    /// channel (for frames the host sends a room peer itself, a goodbye).
    pub fn seal_for(&mut self, peer: &str, msg: WireMessage) -> WireMessage {
        match self.channels.get_mut(peer) {
            Some(ch) => ch.seal(&msg),
            None => msg,
        }
    }

    fn send(&mut self, peer: &str, msg: Msg) {
        let mut wire = WireMessage::new(msg);
        if let Some(ch) = self.channels.get_mut(peer) {
            wire = ch.seal(&wire);
        }
        self.out.push(RoomOutput::Send(peer.to_string(), wire));
    }

    fn broadcast(&mut self, msg: Msg, except: Option<&str>) {
        let peers: Vec<PeerId> = self
            .members
            .iter()
            .filter(|m| Some(m.peer.as_str()) != except)
            .map(|m| m.peer.clone())
            .collect();
        for p in peers {
            self.send(&p, msg.clone());
        }
    }

    /// Negotiated protocol of a member (for diagnostics).
    pub fn member_protocol(&self, device_id: &str) -> Option<u32> {
        self.members
            .iter()
            .find(|m| m.device.id == device_id)
            .map(|m| m.protocol)
    }

    fn member_by_peer(&self, peer: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.peer == peer)
    }

    fn member_mut_by_peer(&mut self, peer: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.peer == peer)
    }

    fn peer_of_device(&self, device_id: &str) -> Option<PeerId> {
        self.members
            .iter()
            .find(|m| m.device.id == device_id)
            .map(|m| m.peer.clone())
    }

    fn presence_list(&self) -> Vec<DeviceInfo> {
        let now = self.now();
        let owner = self.lease.live_owner(now).cloned();
        self.members
            .iter()
            .map(|m| {
                let mut d = m.device.clone();
                d.playing = owner.as_deref() == Some(d.id.as_str());
                d.ready = m.ready_key.is_some();
                d.last_seen = m.last_seen;
                d.is_self = false;
                d
            })
            .collect()
    }

    fn broadcast_presence(&mut self) {
        let list = self.presence_list();
        self.broadcast(Msg::Presence { devices: list }, None);
    }

    fn broadcast_lease(&mut self) {
        self.broadcast_lease_except(None);
    }

    fn broadcast_lease_except(&mut self, except: Option<&str>) {
        let lease = self.lease.lease().clone();
        self.note(format!(
            "lease: owner {:?} epoch {}",
            lease.owner, lease.epoch
        ));
        let now = self.now();
        self.replica.set_lease(lease.clone(), now);
        self.dirty = true;
        self.broadcast(
            Msg::LeaseGranted {
                lease,
                ack_of: None,
            },
            except,
        );
        self.broadcast_presence();
    }

    fn fenced(&mut self, peer: &str, current: TransportLease) {
        self.send(
            peer,
            Msg::LeaseFenced {
                current_epoch: current.epoch,
                lease: current,
            },
        );
    }

    fn refuse(&mut self, peer: &str, reason: RefuseReason, message: &str) {
        self.note(format!("refused {peer}: {reason:?}: {message}"));
        self.send(
            peer,
            Msg::Refuse {
                reason,
                message: message.to_string(),
            },
        );
        self.out.push(RoomOutput::Close(peer.to_string()));
        self.unknown.retain(|u| u.peer != peer);
    }

    // -- handshake ----------------------------------------------------------

    fn on_message(&mut self, peer: PeerId, msg: WireMessage) {
        let now = self.clock.now_ms();
        if let Some(m) = self.member_mut_by_peer(&peer) {
            m.last_seen = now;
        }
        match msg.msg {
            Msg::Hello {
                device,
                protocol_min,
                protocol_max,
                scope,
                session_id,
                session_revision,
                extra,
                ..
            } => {
                let answers_diagnostics = extra
                    .get(diagnostics::HELLO_FLAG)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let hashes = extra
                    .get(HELLO_HASHES_KEY)
                    .and_then(|v| v.as_array())
                    .filter(|a| a.len() == 5)
                    .and_then(|a| {
                        Some([
                            a[0].as_u64()?,
                            a[1].as_u64()?,
                            a[2].as_u64()?,
                            a[3].as_u64()?,
                            a[4].as_u64()?,
                        ])
                    });
                let desired_cadence = extra.get(HELLO_CADENCE_KEY).and_then(|v| v.as_f64());
                self.on_hello(
                    &peer,
                    device,
                    protocol_min,
                    protocol_max,
                    scope,
                    answers_diagnostics,
                    HelloHint {
                        session_id,
                        session_revision,
                        hashes,
                        cadence_ms: desired_cadence,
                    },
                )
            }
            Msg::Challenge { nonce, scope, eph } if self.member_by_peer(&peer).is_none() => {
                self.on_challenge(&peer, nonce, scope, eph)
            }
            Msg::Proof {
                device_id,
                mac,
                credential,
                ..
            } if self.member_by_peer(&peer).is_none() => {
                self.on_proof(&peer, device_id, mac, credential)
            }
            other => {
                if self.member_by_peer(&peer).is_none() {
                    tracing::debug!(peer, msg = other.name(), "message before hello ignored");
                    return;
                }
                self.on_member_message(&peer, other)
            }
        }
    }

    /// An inbound peer wants us to prove we know the room's key: answer
    /// with our proof and challenge it back.
    fn on_challenge(
        &mut self,
        peer: &str,
        nonce: String,
        scope: Option<String>,
        eph: Option<String>,
    ) {
        let RoomAuth::Psk { device_id, psk } = self.cfg.auth.clone() else {
            if self.cfg.auth == RoomAuth::Closed {
                self.refuse(
                    peer,
                    RefuseReason::Unauthorised,
                    "no account on this device",
                );
            }
            return;
        };
        if peer == LOOPBACK {
            return;
        }
        let Some(u) = self.unknown.iter().find(|u| u.peer == peer) else {
            return;
        };
        if !auth::nonce_valid(&nonce) || u.nonce.is_some() {
            self.refuse(peer, RefuseReason::Unauthorised, "bad challenge");
            return;
        }
        // A LAN room only talks over the sealed channel: a challenge without
        // a key (or with a bad one) may be a relay stripping it.
        let lan = match eph {
            Some(k) if channel::valid_key(&k) => Some((Ephemeral::new(), k, nonce.clone())),
            Some(_) => {
                self.refuse(peer, RefuseReason::Unauthorised, "bad channel key");
                return;
            }
            None if self.cfg.require_channel => {
                self.refuse(
                    peer,
                    RefuseReason::Unauthorised,
                    "this room needs a sealed channel",
                );
                return;
            }
            None => None,
        };
        if scope.as_deref().is_some_and(|s| s != self.cfg.scope) {
            self.refuse(peer, RefuseReason::ScopeMismatch, "another account");
            return;
        }
        let ours = auth::new_nonce();
        let signed_nonce = match &lan {
            Some((e, theirs, _)) => auth::bind_nonce(
                &nonce,
                &channel::leader_binding(theirs, &e.public, &nonce, &device_id),
            ),
            None => nonce.clone(),
        };
        let mac = auth::prove(
            &psk,
            Role::Leader,
            &self.cfg.scope,
            &signed_nonce,
            &device_id,
        );
        let our_eph = lan.as_ref().map(|(e, _, _)| e.public.clone());
        if let Some(u) = self.unknown.iter_mut().find(|u| u.peer == peer) {
            u.nonce = Some(ours.clone());
            u.lan = lan;
        }
        self.send(
            peer,
            Msg::Proof {
                device_id,
                mac: Some(mac),
                credential: None,
                eph: our_eph,
            },
        );
        self.send(
            peer,
            Msg::Challenge {
                nonce: ours,
                scope: None,
                eph: None,
            },
        );
    }

    /// The peer's answer to our challenge: a MAC we check, or (on the
    /// hosted coordinator) a credential the host checks.
    fn on_proof(
        &mut self,
        peer: &str,
        device_id: DeviceId,
        mac: Option<String>,
        credential: Option<Credential>,
    ) {
        let RoomAuth::Psk {
            device_id: ours,
            psk,
        } = self.cfg.auth.clone()
        else {
            if self.cfg.auth == RoomAuth::Closed {
                self.refuse(
                    peer,
                    RefuseReason::Unauthorised,
                    "no account on this device",
                );
            }
            return;
        };
        let Some(u) = self.unknown.iter().find(|u| u.peer == peer) else {
            return;
        };
        let (nonce, already, lan) = (
            u.nonce.clone(),
            u.proven.is_some() || u.verifying.is_some(),
            u.lan.clone(),
        );
        let fresh = !already && nonce.is_some() && device_id != ours && !device_id.is_empty();
        if let (Some(credential), None, true) = (credential, &mac, self.cfg.accept_credentials) {
            if !fresh || lan.is_some() {
                self.refuse(peer, RefuseReason::Unauthorised, "bad proof");
                return;
            }
            if let Some(u) = self.unknown.iter_mut().find(|u| u.peer == peer) {
                u.verifying = Some(device_id.clone());
            }
            self.out.push(RoomOutput::Verify {
                peer: peer.to_string(),
                device_id,
                credential,
            });
            return;
        }
        let scope = self.cfg.scope.clone();
        // With a LAN channel, the proof binds the whole transcript, and the
        // keys come from it.
        let transcript = match (&lan, &nonce) {
            (Some((e, theirs, their_nonce)), Some(n)) => Some(channel::joiner_binding(
                theirs,
                &e.public,
                their_nonce,
                n,
                &ours,
                &device_id,
            )),
            _ => None,
        };
        let signed_nonce = match (&transcript, &nonce) {
            (Some(t), Some(n)) => Some(auth::bind_nonce(n, t)),
            (None, n) => n.clone(),
            (Some(_), None) => None,
        };
        let ok = fresh
            && match (&signed_nonce, &mac) {
                (Some(n), Some(mac)) => {
                    auth::verify(&psk, Role::Joiner, &scope, n, &device_id, mac)
                }
                _ => false,
            };
        let channel = match (&lan, &transcript) {
            (Some((e, theirs, _)), Some(t)) => Channel::new(End::Leader, e, theirs, t),
            _ => None,
        };
        let ok = ok && (lan.is_none() || channel.is_some());
        if ok {
            if let Some(ch) = channel {
                self.channels.insert(peer.to_string(), ch);
            }
            if let Some(u) = self.unknown.iter_mut().find(|u| u.peer == peer) {
                u.proven = Some(device_id);
            }
        } else {
            tracing::info!(scope = %self.cfg.scope, peer, "proof rejected");
            self.refuse(peer, RefuseReason::Unauthorised, "wrong key for this room");
        }
    }

    /// The host checked a joiner's credential.
    fn on_verified(
        &mut self,
        peer: &str,
        device_id: DeviceId,
        verdict: Result<(), (RefuseReason, String)>,
    ) {
        let Some(u) = self
            .unknown
            .iter_mut()
            .find(|u| u.peer == peer && u.verifying.as_deref() == Some(device_id.as_str()))
        else {
            return;
        };
        u.verifying = None;
        match verdict {
            Ok(()) => u.proven = Some(device_id),
            Err((reason, why)) => {
                tracing::info!(scope = %self.cfg.scope, peer, ?reason, "credential rejected");
                self.refuse(peer, reason, &why);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_hello(
        &mut self,
        peer: &str,
        device: DeviceInfo,
        protocol_min: u32,
        protocol_max: u32,
        scope: String,
        answers_diagnostics: bool,
        hint: HelloHint,
    ) {
        let protocol = match negotiate(protocol_min, protocol_max) {
            Ok(p) => p,
            Err(e) => {
                let reason = if protocol_max < crate::connect::wire::PROTOCOL_MIN {
                    RefuseReason::ProtocolTooOld
                } else {
                    RefuseReason::ProtocolTooNew
                };
                self.refuse(peer, reason, &e.to_string());
                return;
            }
        };
        if scope != self.cfg.scope {
            self.refuse(
                peer,
                RefuseReason::ScopeMismatch,
                "scope does not match this room",
            );
            return;
        }
        if self.members.len() >= self.cfg.max_members {
            self.refuse(peer, RefuseReason::Full, "room is full");
            return;
        }
        if peer != LOOPBACK {
            match &self.cfg.auth {
                RoomAuth::Open => {}
                RoomAuth::Closed => {
                    self.refuse(
                        peer,
                        RefuseReason::Unauthorised,
                        "no account on this device",
                    );
                    return;
                }
                RoomAuth::Psk { .. } => {
                    let proven = self
                        .unknown
                        .iter()
                        .find(|u| u.peer == peer)
                        .and_then(|u| u.proven.as_deref())
                        == Some(device.id.as_str());
                    if !proven {
                        self.refuse(peer, RefuseReason::Unauthorised, "proof required");
                        return;
                    }
                }
            }
        }
        self.admit(peer, device, protocol, answers_diagnostics, hint);
    }

    fn admit(
        &mut self,
        peer: &str,
        mut device: DeviceInfo,
        protocol: u32,
        answers_diagnostics: bool,
        hint: HelloHint,
    ) {
        let now = self.now();
        self.unknown.retain(|u| u.peer != peer);
        // A device reconnecting on a new socket replaces its old one.
        let stale: Vec<PeerId> = self
            .members
            .iter()
            .filter(|m| m.device.id == device.id && m.peer != peer)
            .map(|m| m.peer.clone())
            .collect();
        for p in stale {
            self.send(
                &p,
                Msg::Bye {
                    reason: "replaced by a newer connection".into(),
                },
            );
            self.out.push(RoomOutput::Close(p.clone()));
            self.members.retain(|m| m.peer != p);
        }
        device.is_self = false;
        device.last_seen = now;
        // An owner alone until now renewed for its long solo window. It hears
        // of this join through the presence below, drops to the normal
        // cadence and renews within a beat, so the normal window is enough
        // from here; one that died alone lapses 20 s after the join instead
        // of up to 100 s, and the joiner can play.
        if self
            .lease
            .live_owner(now)
            .is_some_and(|owner| owner != &device.id)
            && self.lease.cap_expiry(now + LEASE_DURATION_MS)
        {
            self.replica.set_lease(self.lease.lease().clone(), now);
        }
        self.admitted_any = true;
        self.replica.touch_device(&device, now);
        // A second Hello on the same socket re-admits rather than duplicates.
        self.members.retain(|m| m.peer != peer);
        let members_before = self.presence_list();
        let initial_cadence = hint
            .cadence_ms
            .map(clamp_cadence)
            .unwrap_or(HEARTBEAT_INTERVAL_MS);
        self.members.push(Member {
            peer: peer.to_string(),
            device,
            protocol,
            last_seen: now,
            cadence_ms: initial_cadence,
            ready_key: None,
            picker_open: false,
            answers_diagnostics,
        });
        // Build a conditional Welcome when the joiner sent state hashes: any
        // section already matching the joiner's local state is omitted, and
        // saved_queues are never duplicated inside replica.document.
        let mut rep = self.replica_without_plays();
        let mut welcome_extra = Extra::new();
        if hint.cadence_ms.is_some() {
            welcome_extra.insert(
                HELLO_CADENCE_KEY.into(),
                serde_json::Value::from(initial_cadence),
            );
        }
        if let Some([doc_h, sq_h, set_h, st_h, sc_h]) = hint.hashes {
            let mut uc: u64 = 0;
            // Always strip duplicate saved_queues from replica.document for aware clients;
            // they restore them from replica.saved_queues (or their kept copy).
            rep.document.saved_queues.clear();
            rep.document.saved_queue_deletions = Default::default();
            if hint.session_id.as_deref() == Some(rep.document.session_id.as_str())
                && hint.session_revision == rep.document.revision
                && hash_session_doc(&rep.document) == doc_h
            {
                uc |= UC_DOCUMENT;
                rep.document.history.clear();
                rep.document.upcoming.clear();
                rep.document.context = None;
                rep.document.current = None;
            }
            if hash_saved_queues(&rep.saved_queues, &rep.saved_queue_deletions) == sq_h {
                uc |= UC_SAVED_QUEUES;
                rep.saved_queues.clear();
                rep.saved_queue_deletions = Default::default();
            }
            if hash_settings(&rep.settings) == set_h {
                uc |= UC_SETTINGS;
                rep.settings.clear();
            }
            if hash_stash(&rep.stash) == st_h {
                uc |= UC_STASH;
                rep.stash.clear();
            }
            let room_sc_h = hash_scrobbles(
                rep.scrobbles
                    .iter()
                    .map(|r| (&r.track_id, r.started_at, r.device_id.as_str())),
            );
            if room_sc_h == sc_h {
                uc |= UC_SCROBBLES;
                rep.scrobbles.clear();
            }
            if uc != 0 {
                welcome_extra.insert(WELCOME_UNCHANGED_KEY.into(), serde_json::Value::from(uc));
            }
        }
        self.send(
            peer,
            Msg::Welcome {
                session_clock_ms: now,
                accepted_protocol: protocol,
                replica: Some(rep),
                members: members_before,
                analysis_store: self.cfg.analysis_store,
                extra: welcome_extra,
            },
        );
        self.dirty = true;
        // Welcome.members already gave the joiner the member list; only notify
        // existing peers of the new joiner.
        if self.members.len() > 1 {
            let devices = self.presence_list();
            self.broadcast(Msg::Presence { devices }, Some(peer));
        }
        tracing::info!(scope = %self.cfg.scope, peer, protocol, members = self.members.len(), "member joined");
        let joined = self.members.last().map(|m| m.device.clone());
        if let Some(d) = joined {
            self.note(format!(
                "joined: {} ({}) {:?} app {} protocol {protocol} on {peer}",
                d.name, d.id, d.platform, d.app_version
            ));
        }
    }

    fn on_disconnected(&mut self, peer: &str) {
        self.unknown.retain(|u| u.peer != peer);
        self.channels.remove(peer);
        let Some(idx) = self.members.iter().position(|m| m.peer == peer) else {
            return;
        };
        let m = self.members.remove(idx);
        for c in &mut self.unconfirmed {
            c.held.retain(|(p, _)| p != peer);
        }
        tracing::info!(scope = %self.cfg.scope, peer, device = %m.device.id, "member left");
        self.note(format!(
            "left: {} ({}) on {peer}",
            m.device.name, m.device.id
        ));
        if m.picker_open {
            self.broadcast(
                Msg::HandoffPickerClose {
                    from: m.device.id.clone(),
                },
                None,
            );
            for other in &mut self.members {
                other.ready_key = None;
            }
        }
        self.broadcast_presence();
        // The lease is deliberately kept: reconnecting inside the window keeps ownership.
    }

    // -- members ------------------------------------------------------------

    fn on_member_message(&mut self, peer: &str, msg: Msg) {
        let now = self.now();
        let Some(me) = self.member_by_peer(peer).cloned() else {
            return;
        };
        let device_id = me.device.id.clone();
        match msg {
            Msg::Hello { .. }
            | Msg::Challenge { .. }
            | Msg::Sealed { .. }
            | Msg::Proof { .. }
            | Msg::Welcome { .. }
            | Msg::Refuse { .. }
            | Msg::AnalysisFetch { .. }
            | Msg::AnalysisRecords { .. }
            | Msg::AnalysisUpload { .. }
            | Msg::Unknown => {}
            Msg::Bye { .. } => {
                self.out.push(RoomOutput::Close(peer.to_string()));
                self.on_disconnected(peer);
            }
            Msg::Op {
                base_revision,
                op,
                op_id,
                epoch,
                at,
                position_ms,
                ..
            } => {
                // Owner-only ops (auto-advance) must carry the epoch they were
                // issued under; without one the fence could not do its job.
                let fence = match epoch {
                    Some(e) => match self.lease.check(&device_id, e, now) {
                        Ok(()) => None,
                        Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                            Some(current)
                        }
                    },
                    None if op.is_owner_op() => Some(self.lease.lease().clone()),
                    None => None,
                };
                if let Some(current) = fence {
                    self.send(
                        peer,
                        Msg::OpReject {
                            op_id,
                            current_revision: self.revision(),
                            reason: RejectReason::Fenced,
                            document: self.replica.document.clone(),
                        },
                    );
                    self.fenced(peer, current);
                    return;
                }
                if base_revision != self.revision() {
                    self.send(
                        peer,
                        Msg::OpReject {
                            op_id,
                            current_revision: self.revision(),
                            reason: RejectReason::Stale,
                            document: self.replica.document.clone(),
                        },
                    );
                    return;
                }
                // Apply with the originator's time and position, exactly as every replica will.
                let at = if at > 0.0 { at } else { now };
                let ctx = op_context(&op_id, at, position_ms);
                let target = base_revision.saturating_add(1);
                // A Replace onto an empty room adopts the submitter's
                // session id inside `apply_op`, identically on every replica.
                match apply_op(
                    self.reducer.as_ref(),
                    &self.replica.document,
                    &op,
                    &ctx,
                    target,
                ) {
                    Ok(doc) => {
                        self.replica.set_document(doc, now);
                        self.dirty = true;
                        self.send(
                            peer,
                            Msg::OpAck {
                                op_id: op_id.clone(),
                                revision: target,
                            },
                        );
                        // Relayed under the member's identity, never the
                        // id the frame claimed.
                        let committed = Msg::OpCommitted {
                            op,
                            revision: target,
                            device_id,
                            op_id,
                            at,
                            position_ms,
                        };
                        self.broadcast(committed, Some(peer));
                    }
                    Err(e) => {
                        tracing::debug!(op_id, error = %e, "op rejected as unapplicable");
                        self.send(
                            peer,
                            Msg::OpReject {
                                op_id,
                                current_revision: self.revision(),
                                reason: RejectReason::Unapplicable,
                                document: self.replica.document.clone(),
                            },
                        );
                    }
                }
            }
            Msg::SyncRequest => {
                let document = self.replica.document.clone();
                self.send(peer, Msg::Document { document });
            }
            Msg::OpAck { .. }
            | Msg::OpReject { .. }
            | Msg::OpCommitted { .. }
            | Msg::Document { .. } => {}

            Msg::TransportStamp {
                key,
                position,
                played_ms,
                started_at,
                scrobbled,
                epoch,
                volume,
                renderer,
                ..
            } => {
                if let Err(LeaseError::Fenced { current } | LeaseError::Held { current }) =
                    self.lease.check(&device_id, epoch, now)
                {
                    self.fenced(peer, current);
                    return;
                }
                let prev = self.replica.last_stamp.clone();
                let stamp = LastStamp {
                    device_id: device_id.clone(),
                    device_name: me.device.name.clone(),
                    key: key.clone(),
                    position: position.clone(),
                    played_ms,
                    started_at,
                    scrobbled,
                };
                // Write cadence: track change and play/pause persist; a seek only updates memory.
                let mut persist = match &prev {
                    Some(p) => {
                        p.key != key
                            || p.position.is_playing != position.is_playing
                            || p.device_id != device_id
                    }
                    None => true,
                };
                self.replica.set_stamp(stamp, now);
                // The owner's volume rides along so a device joining later
                // can show it; a change is persisted like a play/pause.
                if let Some(v) = volume {
                    let t = &mut self.replica.document.transport;
                    let changed = t.volume != v.volume
                        || t.muted != v.muted
                        || t.volume_device.as_deref() != Some(device_id.as_str());
                    if changed {
                        t.volume = v.volume;
                        t.muted = v.muted;
                        t.volume_device = Some(device_id.clone());
                        persist = true;
                    }
                }
                if self.replica.document.transport.renderer != renderer {
                    self.replica.document.transport.renderer = renderer.clone();
                    persist = true;
                }
                if persist {
                    self.dirty = true;
                }
                let relay = Msg::TransportStamp {
                    device_id,
                    key,
                    position,
                    played_ms,
                    started_at,
                    scrobbled,
                    epoch,
                    volume,
                    renderer,
                };
                self.broadcast(relay, Some(peer));
            }
            Msg::PrimeRequest { track_id, .. } => {
                if let Some(owner) = self.lease.live_owner(now).cloned() {
                    if let Some(p) = self.peer_of_device(&owner) {
                        self.send(
                            &p,
                            Msg::PrimeRequest {
                                track_id,
                                from: device_id,
                            },
                        );
                    }
                }
            }
            Msg::TransportRequest { command, .. } => {
                if let Some(owner) = self.lease.live_owner(now).cloned() {
                    if let Some(p) = self.peer_of_device(&owner) {
                        self.send(
                            &p,
                            Msg::TransportRequest {
                                command,
                                from: device_id,
                            },
                        );
                    }
                }
            }
            Msg::HandoffRequest { target, .. } => {
                if let Some(owner) = self.lease.live_owner(now).cloned() {
                    if owner != target {
                        if let Some(p) = self.peer_of_device(&owner) {
                            self.send(
                                &p,
                                Msg::HandoffRequest {
                                    target,
                                    from: device_id,
                                },
                            );
                        }
                    }
                }
            }
            Msg::Heartbeat { epoch, t0 } => {
                let window = lease_window_ms(me.cadence_ms);
                match self.lease.heartbeat(&device_id, epoch, now, window) {
                    Ok(LeaseEvent::Renewed { lease }) | Ok(LeaseEvent::Changed { lease, .. }) => {
                        let now = self.now();
                        self.replica.set_lease(lease.clone(), now);
                        self.touched = true;
                        self.send(
                            peer,
                            Msg::HeartbeatAck {
                                lease,
                                t0,
                                t1: now,
                            },
                        );
                    }
                    Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                        self.fenced(peer, current)
                    }
                }
            }
            Msg::HeartbeatAck { .. } => {}
            Msg::LeaseHeartbeat { epoch, sent_at } => {
                let window = lease_window_ms(me.cadence_ms);
                match self.lease.heartbeat(&device_id, epoch, now, window) {
                    Ok(LeaseEvent::Renewed { lease }) | Ok(LeaseEvent::Changed { lease, .. }) => {
                        let now = self.now();
                        self.replica.set_lease(lease.clone(), now);
                        // A renewal only moves `expiresAt`: not worth a write of its own.
                        self.touched = true;
                        self.send(
                            peer,
                            Msg::LeaseGranted {
                                lease,
                                ack_of: Some(sent_at),
                            },
                        );
                    }
                    Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                        self.fenced(peer, current)
                    }
                }
            }
            Msg::LeaseClaim {
                epoch_expected,
                takeover,
                sent_at,
            } => {
                let window = lease_window_ms(me.cadence_ms);
                match self
                    .lease
                    .claim(&device_id, epoch_expected, takeover, now, window)
                {
                    Ok(LeaseEvent::Changed { .. }) => {
                        // The claimant gets its ack; other peers hear the lease change.
                        let lease = self.lease.lease().clone();
                        self.send(
                            peer,
                            Msg::LeaseGranted {
                                lease,
                                ack_of: Some(sent_at),
                            },
                        );
                        self.broadcast_lease_except(Some(peer));
                    }
                    Ok(LeaseEvent::Renewed { lease }) => {
                        let now = self.now();
                        self.replica.set_lease(lease.clone(), now);
                        self.dirty = true;
                        self.send(
                            peer,
                            Msg::LeaseGranted {
                                lease,
                                ack_of: Some(sent_at),
                            },
                        );
                    }
                    Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                        self.fenced(peer, current)
                    }
                }
            }
            Msg::LeaseRelease { epoch } | Msg::HandoffRelease { epoch } => {
                match self.lease.release(&device_id, epoch, now) {
                    Ok(_) => self.broadcast_lease(),
                    Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                        // A release after a takeover already moved the lease is expected; only
                        // tell the sender when it still thinks it owns something.
                        if current.owner.as_deref() == Some(device_id.as_str()) {
                            self.fenced(peer, current);
                        }
                    }
                }
            }
            Msg::LeaseGranted { .. } | Msg::LeaseFenced { .. } | Msg::Presence { .. } => {}

            Msg::ClockPing { t0 } => {
                let t = self.now();
                self.send(peer, Msg::ClockPong { t0, t1: t, t2: t });
            }
            Msg::ClockPong { .. } => {}
            Msg::Cadence { interval_ms } => {
                let cadence = clamp_cadence(interval_ms);
                if let Some(m) = self.member_mut_by_peer(peer) {
                    m.cadence_ms = cadence;
                }
                self.send(
                    peer,
                    Msg::CadenceAck {
                        interval_ms: cadence,
                    },
                );
            }
            Msg::CadenceAck { .. } => {}

            Msg::HandoffPickerOpen { .. } => {
                if let Some(m) = self.member_mut_by_peer(peer) {
                    m.picker_open = true;
                }
                self.broadcast(Msg::HandoffPickerOpen { from: device_id }, Some(peer));
            }
            Msg::HandoffPickerClose { .. } => {
                if let Some(m) = self.member_mut_by_peer(peer) {
                    m.picker_open = false;
                }
                for m in &mut self.members {
                    m.ready_key = None;
                }
                self.broadcast(Msg::HandoffPickerClose { from: device_id }, Some(peer));
                self.broadcast_presence();
            }
            Msg::HandoffPrepare {
                target,
                key,
                track_id,
                position_ms,
                ..
            } => {
                if let Some(p) = self.peer_of_device(&target) {
                    self.send(
                        &p,
                        Msg::HandoffPrepare {
                            from: device_id,
                            target,
                            key,
                            track_id,
                            position_ms,
                        },
                    );
                }
            }
            Msg::HandoffReady {
                from, key, ready, ..
            } => {
                if let Some(m) = self.member_mut_by_peer(peer) {
                    m.ready_key = if ready { Some(key.clone()) } else { None };
                }
                if let Some(p) = self.peer_of_device(&from) {
                    self.send(
                        &p,
                        Msg::HandoffReady {
                            from,
                            target: device_id,
                            key,
                            ready,
                        },
                    );
                }
                self.broadcast_presence();
            }
            Msg::HandoffTakeover {
                target,
                key,
                track_id,
                position_ms,
                played_ms,
                started_at,
                scrobbled,
                epoch,
                ..
            } => {
                if !self.has_member(&target) {
                    // Target vanished: nothing to transfer to; the source keeps playing.
                    return;
                }
                let window = self.lease_window_for(&target);
                match self.lease.transfer(&device_id, epoch, &target, now, window) {
                    Ok(_) => {
                        let lease = self.lease.lease().clone();
                        if let Some(p) = self.peer_of_device(&target) {
                            self.send(
                                &p,
                                Msg::HandoffTakeover {
                                    from: device_id.clone(),
                                    target: target.clone(),
                                    key,
                                    track_id,
                                    position_ms,
                                    played_ms,
                                    started_at,
                                    scrobbled,
                                    epoch,
                                    lease: Some(lease),
                                },
                            );
                        }
                        for m in &mut self.members {
                            m.ready_key = None;
                            m.picker_open = false;
                        }
                        self.broadcast_lease();
                    }
                    Err(LeaseError::Fenced { current } | LeaseError::Held { current }) => {
                        self.fenced(peer, current)
                    }
                }
            }

            Msg::ScrobbleSubmitted {
                track_id,
                started_at,
                device_id: d,
            } => {
                if peer != LOOPBACK {
                    if let Some(i) = self.unconfirmed_index(&track_id, started_at) {
                        // A member echoing our own device's claim: it knows the
                        // play is taken, so the claim survives a partition
                        // on either side. Anyone else named means the play
                        // was scrobbled elsewhere first (the other side of a
                        // partition that took it over): the claim loses.
                        let echo = self.unconfirmed[i].device_id == d;
                        if !echo {
                            self.replica.forget_scrobble(&track_id, started_at, now);
                            self.replica.claim_scrobble(&track_id, started_at, &d, now);
                        }
                        self.dirty = true;
                        self.settle_unconfirmed(i, !echo, now);
                        return;
                    }
                }
                // Knowledge, not a claim: members relay what they know other
                // devices scrobbled (a LAN leader carrying its room's log to
                // the coordinator), so the announced device stands. A lie
                // here only lets the named device scrobble its own play.
                if matches!(
                    self.replica.claim_scrobble(&track_id, started_at, &d, now),
                    ScrobbleClaim::New
                ) {
                    self.dirty = true;
                }
            }
            Msg::ScrobbleDedupeQuery {
                query_id,
                track_id,
                started_at,
                ..
            } => {
                self.on_scrobble_query(peer, &device_id, query_id, track_id, started_at, now);
            }
            Msg::ScrobbleDedupeAnswer { .. } => {}

            Msg::SavedQueuesSync { queues, deletions } => {
                let is_pull = queues.is_empty() && deletions == Default::default();
                let before_queues = self.replica.saved_queues.clone();
                let before_del = self.replica.saved_queue_deletions.clone();
                let changed = self.replica.merge_saved_queues(&queues, &deletions, now);
                if changed {
                    self.dirty = true;
                    let delta_queues: Vec<SavedQueue> = self
                        .replica
                        .saved_queues
                        .iter()
                        .filter(|q| before_queues.iter().find(|b| b.id == q.id) != Some(*q))
                        .cloned()
                        .collect();
                    let delta_del = if self.replica.saved_queue_deletions != before_del {
                        self.replica.saved_queue_deletions.clone()
                    } else {
                        Default::default()
                    };
                    self.broadcast(
                        Msg::SavedQueuesSync {
                            queues: delta_queues,
                            deletions: delta_del,
                        },
                        Some(peer),
                    );
                } else if is_pull
                    && (!self.replica.saved_queues.is_empty()
                        || self.replica.saved_queue_deletions != Default::default())
                {
                    self.send(
                        peer,
                        Msg::SavedQueuesSync {
                            queues: self.replica.saved_queues.clone(),
                            deletions: self.replica.saved_queue_deletions.clone(),
                        },
                    );
                }
            }
            Msg::SettingsSync { settings } => {
                let is_pull = settings.is_empty();
                let before = self.replica.settings.clone();
                let changed = self.replica.merge_settings(&settings, now);
                if changed {
                    self.dirty = true;
                    let delta: Vec<Setting> = self
                        .replica
                        .settings
                        .iter()
                        .filter(|s| before.iter().find(|b| b.key == s.key) != Some(*s))
                        .cloned()
                        .collect();
                    self.broadcast(Msg::SettingsSync { settings: delta }, Some(peer));
                } else if is_pull && !self.replica.settings.is_empty() {
                    self.send(
                        peer,
                        Msg::SettingsSync {
                            settings: self.replica.settings.clone(),
                        },
                    );
                }
            }
            Msg::StashSync { entries } => {
                let is_pull = entries.is_empty();
                let before = self.replica.stash.clone();
                let changed = self.replica.merge_stash(&entries, now);
                if changed {
                    self.dirty = true;
                    let delta: Vec<StashEntry> = self
                        .replica
                        .stash
                        .iter()
                        .filter(|e| before.iter().find(|b| b.entry_id == e.entry_id) != Some(*e))
                        .cloned()
                        .collect();
                    self.broadcast(Msg::StashSync { entries: delta }, Some(peer));
                } else if is_pull && !self.replica.stash.is_empty() {
                    self.send(
                        peer,
                        Msg::StashSync {
                            entries: self.replica.stash.clone(),
                        },
                    );
                }
            }
            Msg::UndoEntryShared {
                entry,
                before_revision,
                before,
            } => {
                self.broadcast(
                    Msg::UndoEntryShared {
                        entry,
                        before_revision,
                        before,
                    },
                    Some(peer),
                );
            }
            Msg::PlaysPush { batch, plays } => {
                let mut plays = plays;
                if plays.len() > PLAY_LOG_CAP {
                    return;
                }
                plays.retain(|p| p.played_at <= now + PLAY_FUTURE_SLACK_MS);
                let added = self.replica.add_plays(&plays, now);
                let log_id = self.mint_play_log_id();
                let last_seq = self.replica.play_seq;
                self.send(
                    peer,
                    Msg::PlaysPushed {
                        batch,
                        log_id: log_id.clone(),
                        last_seq,
                    },
                );
                if !added.is_empty() {
                    self.dirty = true;
                    let mut after = added[0].seq - 1;
                    for page in added.chunks(PLAY_PAGE) {
                        self.broadcast(
                            Msg::PlaysLog {
                                log_id: log_id.clone(),
                                after,
                                plays: page.to_vec(),
                            },
                            Some(peer),
                        );
                        after = page[page.len() - 1].seq;
                    }
                }
            }
            Msg::PlaysRequest { marks } => {
                let mut log_id = self.mint_play_log_id();
                let mut after = marks
                    .iter()
                    .find(|m| m.log_id == log_id)
                    .map(|m| m.seq)
                    .unwrap_or(0);
                if after > self.replica.play_seq {
                    // A device has read further than this log goes: the log
                    // went back (restored from an older copy, or a crash
                    // before its last save) and would hand out those seqs
                    // again. Start a new log, so every device reads it from
                    // the start and pushes again what this one lost.
                    tracing::warn!(scope = %self.cfg.scope, mark = after, seq = self.replica.play_seq, "play log went back; starting a new one");
                    self.replica.play_log_id = crate::util::new_id();
                    self.dirty = true;
                    log_id = self.replica.play_log_id.clone();
                    after = 0;
                }
                let plays: Vec<PlayRecord> = self
                    .replica
                    .play_log
                    .iter()
                    .filter(|p| p.seq > after)
                    .cloned()
                    .collect();
                if plays.is_empty() {
                    // Still answered, so the device learns the log's id and
                    // that it is caught up.
                    self.send(
                        peer,
                        Msg::PlaysLog {
                            log_id: log_id.clone(),
                            after,
                            plays: vec![],
                        },
                    );
                }
                for page in plays.chunks(PLAY_PAGE) {
                    let last = page[page.len() - 1].seq;
                    self.send(
                        peer,
                        Msg::PlaysLog {
                            log_id: log_id.clone(),
                            after,
                            plays: page.to_vec(),
                        },
                    );
                    after = last;
                }
            }
            Msg::PlaysPushed { .. } | Msg::PlaysLog { .. } => {}
            Msg::LibraryEdited {
                items, playlists, ..
            } => {
                // Relayed, never stored: the server holds the library.
                self.broadcast(
                    Msg::LibraryEdited {
                        device_id,
                        items,
                        playlists,
                    },
                    Some(peer),
                );
            }
            Msg::DiagnosticsRequest { request_id, .. } => {
                self.on_diagnostics_request(peer, &me, request_id, now)
            }
            Msg::DiagnosticsReply {
                request_id,
                to,
                part,
                parts,
                text,
                declined,
                ..
            } => {
                // Routed under the member's identity, never the one the frame claimed;
                // a device named like the room or the coordinator could pass for them.
                if diagnostics::is_reserved(&device_id) {
                    return;
                }
                if let Some(p) = self.peer_of_device(&to) {
                    self.send(
                        &p,
                        Msg::DiagnosticsReply {
                            request_id,
                            from: device_id,
                            from_name: me.device.name.clone(),
                            to,
                            part,
                            parts,
                            text,
                            declined,
                            asked: vec![],
                            report_grant: None,
                        },
                    );
                }
            }
        }
    }

    /// Answer a diagnostics request with the room's own state and pass it on to every other
    /// member. At most one per member per [`diagnostics::REQUEST_INTERVAL_MS`]: every answer can
    /// be megabytes.
    fn on_diagnostics_request(
        &mut self,
        peer: &str,
        me: &Member,
        request_id: String,
        now: EpochMs,
    ) {
        let reply = |part: u32,
                     parts: u32,
                     text: String,
                     declined: Option<String>,
                     asked: Vec<DeviceInfo>| Msg::DiagnosticsReply {
            request_id: request_id.clone(),
            from: diagnostics::ROOM.into(),
            from_name: "Room".into(),
            to: me.device.id.clone(),
            part,
            parts,
            text,
            declined,
            asked,
            report_grant: None,
        };
        self.diagnostics_requests
            .retain(|_, t| now - *t < diagnostics::REQUEST_INTERVAL_MS);
        if self.diagnostics_requests.contains_key(&me.device.id) {
            let msg = reply(
                0,
                1,
                String::new(),
                Some("asked again too soon; try in a few seconds".into()),
                vec![],
            );
            self.send(peer, msg);
            return;
        }
        self.diagnostics_requests.insert(me.device.id.clone(), now);
        self.note(format!(
            "diagnostics requested by {} ({})",
            me.device.name, me.device.id
        ));
        let (asked, older): (Vec<DeviceInfo>, Vec<DeviceInfo>) = self
            .presence_list()
            .into_iter()
            .filter(|d| d.id != me.device.id)
            .partition(|d| {
                self.members
                    .iter()
                    .any(|m| m.device.id == d.id && m.answers_diagnostics)
            });
        let mut text = self.diagnostics_text();
        if !older.is_empty() {
            text.push_str("\nnot asked (a build that doesn't answer diagnostics requests):\n");
            for d in &older {
                text.push_str(&format!(
                    "  - {} ({}) app {}\n",
                    d.name, d.id, d.app_version
                ));
            }
        }
        // The asked list rides on the first part, so the asking device knows whom to wait for.
        let parts = diagnostics::parts(&text);
        let count = parts.len() as u32;
        let mut asked = Some(asked.clone());
        for (i, part) in parts.into_iter().enumerate() {
            let msg = reply(
                i as u32,
                count,
                part,
                None,
                asked.take().unwrap_or_default(),
            );
            self.send(peer, msg);
        }
        let targets: Vec<PeerId> = self
            .members
            .iter()
            .filter(|m| m.peer != peer && m.answers_diagnostics)
            .map(|m| m.peer.clone())
            .collect();
        for p in targets {
            self.send(
                &p,
                Msg::DiagnosticsRequest {
                    request_id: request_id.clone(),
                    from: me.device.id.clone(),
                },
            );
        }
    }

    fn on_tick(&mut self) {
        let now = self.now();
        if let Some(LeaseEvent::Changed { previous_owner, .. }) = self.lease.tick(now) {
            tracing::info!(scope = %self.cfg.scope, ?previous_owner, "transport lease lapsed");
            self.note(format!("transport lease of {previous_owner:?} lapsed"));
            self.broadcast_lease();
        }
        let idle: Vec<PeerId> = self
            .members
            .iter()
            .filter(|m| m.peer != LOOPBACK && now - m.last_seen >= Self::member_timeout_ms(m))
            .map(|m| m.peer.clone())
            .collect();
        for p in idle {
            tracing::info!(scope = %self.cfg.scope, peer = %p, "member timed out");
            self.note(format!("timed out: {p}"));
            self.send(
                &p,
                Msg::Bye {
                    reason: "timed out".into(),
                },
            );
            self.out.push(RoomOutput::Close(p.clone()));
            self.on_disconnected(&p);
        }
        let stale_unknown: Vec<PeerId> = self
            .unknown
            .iter()
            .filter(|u| u.peer != LOOPBACK && now - u.since >= UNADMITTED_TIMEOUT_MS)
            .map(|u| u.peer.clone())
            .collect();
        for p in stale_unknown {
            self.out.push(RoomOutput::Close(p.clone()));
            self.unknown.retain(|u| u.peer != p);
        }
        if now - self.last_sweep >= SWEEP_INTERVAL_MS {
            self.last_sweep = now;
            self.replica.expire(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Platform, PositionStamp};
    use crate::connect::session_adapter::RealReducer;
    use crate::connect::wire::Msg;
    use crate::connect::SessionOp;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct TestClock(pub AtomicU64);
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

    fn hello(id: &str) -> WireMessage {
        WireMessage::new(Msg::Hello {
            device: dev(id),
            protocol_min: crate::connect::wire::PROTOCOL_MIN,
            protocol_max: crate::connect::wire::PROTOCOL,
            scope: "scope".into(),
            session_id: None,
            session_revision: 0,
            held_epoch: None,
            extra: Default::default(),
        })
    }

    fn room() -> (Room, Arc<TestClock>) {
        let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
        let mut cfg = RoomConfig::new("scope");
        cfg.session_id = Some("sid".into());
        let r = Room::new(cfg, clock.clone(), RealReducer::shared(), None);
        (r, clock)
    }

    fn join(r: &mut Room, peer: &str, id: &str) -> Vec<RoomOutput> {
        r.handle(RoomInput::Connected(peer.into()));
        r.handle(RoomInput::Message(peer.into(), hello(id)))
    }

    fn sent<'a>(outs: &'a [RoomOutput], peer: &str) -> Vec<&'a Msg> {
        outs.iter()
            .filter_map(|o| match o {
                RoomOutput::Send(p, m) if p == peer => Some(&m.msg),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hello_is_welcomed_with_empty_replica_and_presence() {
        let (mut r, _) = room();
        let outs = join(&mut r, "p1", "a");
        let msgs = sent(&outs, "p1");
        assert!(
            matches!(msgs[0], Msg::Welcome { replica: Some(r), members, .. } if members.is_empty() && r.document.revision == 0)
        );
        // Solo joiner already knows the room is empty from Welcome.members; no redundant Presence echo.
        assert!(!msgs.iter().any(|m| matches!(m, Msg::Presence { .. })));
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        let outs = join(&mut r, "p2", "b");
        let msgs = sent(&outs, "p2");
        assert!(matches!(msgs[0], Msg::Welcome { members, .. } if members.len() == 1));
        assert!(sent(&outs, "p1")
            .iter()
            .any(|m| matches!(m, Msg::Presence { devices } if devices.len() == 2)));
    }

    #[test]
    fn protocol_and_scope_refusals_close() {
        let (mut r, _) = room();
        r.handle(RoomInput::Connected("p".into()));
        let mut h = hello("a");
        if let Msg::Hello {
            protocol_max,
            protocol_min,
            ..
        } = &mut h.msg
        {
            *protocol_max = 0;
            *protocol_min = 0;
        }
        let outs = r.handle(RoomInput::Message("p".into(), h));
        assert!(matches!(
            sent(&outs, "p")[0],
            Msg::Refuse {
                reason: RefuseReason::ProtocolTooOld,
                ..
            }
        ));
        assert!(outs.contains(&RoomOutput::Close("p".into())));
        let mut h = hello("a");
        if let Msg::Hello { scope, .. } = &mut h.msg {
            *scope = "other".into();
        }
        let outs = r.handle(RoomInput::Message("p".into(), h));
        assert!(matches!(
            sent(&outs, "p")[0],
            Msg::Refuse {
                reason: RefuseReason::ScopeMismatch,
                ..
            }
        ));
        assert_eq!(r.member_count(), 0);
    }

    #[test]
    fn ops_are_ordered_acked_and_relayed() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            op(0, play_op(), "a", "o1", None),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::OpAck { revision: 1, .. }
        ));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::OpCommitted { revision: 1, .. }
        ));
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        assert_eq!(r.revision(), 1);
        // two people press next against revision 1: one wins
        let outs_a = r.handle(RoomInput::Message(
            "p1".into(),
            op(1, SessionOp::Next, "a", "o2", None),
        ));
        let outs_b = r.handle(RoomInput::Message(
            "p2".into(),
            op(1, SessionOp::Next, "b", "o3", None),
        ));
        assert!(matches!(
            sent(&outs_a, "p1")[0],
            Msg::OpAck { revision: 2, .. }
        ));
        assert!(
            matches!(sent(&outs_b, "p2")[0], Msg::OpReject { reason: RejectReason::Stale, current_revision: 2, document, .. } if document.revision == 2)
        );
        assert_eq!(r.revision(), 2);
        assert_eq!(r.replica().document.current.as_ref().unwrap().track, "t2");
    }

    #[test]
    fn unapplicable_op_is_rejected() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            op(
                0,
                SessionOp::JumpToQueueItem { key: "nope".into() },
                "a",
                "o1",
                None,
            ),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::OpReject {
                reason: RejectReason::Unapplicable,
                ..
            }
        ));
        assert_eq!(r.revision(), 0);
    }

    #[test]
    fn replace_into_fresh_room_adopts_session_identity() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        let mut d = crate::session::new_document("scope", "mine".into(), 0.0);
        d.autoplay = true;
        d.revision = 17;
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            op(
                0,
                SessionOp::Replace {
                    document: d,
                    start_position_ms: 0,
                },
                "a",
                "o1",
                None,
            ),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::OpAck { revision: 1, .. }
        ));
        assert_eq!(r.replica().document.session_id, "mine");
        assert!(r.replica().document.autoplay);
        assert_eq!(r.revision(), 1);
        // a second joiner now gets the replica
        let outs = join(&mut r, "p2", "b");
        assert!(
            matches!(sent(&outs, "p2")[0], Msg::Welcome { replica: Some(rep), .. } if rep.document.session_id == "mine")
        );
    }

    #[test]
    fn lease_claim_heartbeat_lapse_and_fencing() {
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        assert!(sent(&outs, "p1").iter().any(|m| matches!(m, Msg::LeaseGranted { lease, .. } if lease.owner.as_deref() == Some("a") && lease.epoch == 1)));
        assert!(sent(&outs, "p2")
            .iter()
            .any(|m| matches!(m, Msg::LeaseGranted { .. })));
        assert!(sent(&outs, "p2").iter().any(|m| matches!(m, Msg::Presence { devices } if devices.iter().any(|d| d.id == "a" && d.playing))));
        // b cannot claim without takeover
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::LeaseFenced {
                current_epoch: 1,
                ..
            }
        ));
        // heartbeat renews
        clock.0.store(6_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseHeartbeat {
                epoch: 1,
                sent_at: 6000.0,
            }),
        ));
        assert!(
            matches!(sent(&outs, "p1")[0], Msg::LeaseGranted { lease, ack_of: Some(t) } if lease.expires_at == 26_000.0 && *t == 6000.0)
        );
        // silence: lapse at 26 s
        clock.0.store(26_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(sent(&outs, "p2").iter().any(|m| matches!(m, Msg::LeaseGranted { lease, .. } if lease.owner.is_none() && lease.epoch == 2)));
        // a's stamp with the old epoch is fenced and not relayed
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::TransportStamp {
                device_id: "a".into(),
                key: None,
                position: PositionStamp::default(),
                played_ms: 0,
                started_at: 0.0,
                scrobbled: false,
                epoch: 1,
                volume: None,
                renderer: None,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::LeaseFenced {
                current_epoch: 2,
                ..
            }
        ));
        assert!(sent(&outs, "p2").is_empty());
        assert!(r.replica().last_stamp.is_none());
        // owner-issued op with a stale epoch is fenced too
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            op(0, SessionOp::TrackEnded, "a", "o9", Some(1)),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::OpReject {
                reason: RejectReason::Fenced,
                ..
            }
        ));
    }

    #[test]
    fn stamps_relay_and_persist_only_on_play_pause_or_track_change() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        let stamp = |pos: u32, playing: bool| {
            WireMessage::new(Msg::TransportStamp {
                device_id: "a".into(),
                key: Some("k".into()),
                position: PositionStamp {
                    position_ms: pos,
                    taken_at: 1.0,
                    rate: 1.0,
                    is_playing: playing,
                },
                played_ms: 0,
                started_at: 0.0,
                scrobbled: false,
                epoch: 1,
                volume: None,
                renderer: None,
            })
        };
        let outs = r.handle(RoomInput::Message("p1".into(), stamp(0, true)));
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        assert!(matches!(sent(&outs, "p2")[0], Msg::TransportStamp { .. }));
        let outs = r.handle(RoomInput::Message("p1".into(), stamp(5000, true))); // seek
        assert!(!outs.contains(&RoomOutput::ReplicaChanged));
        assert!(matches!(sent(&outs, "p2")[0], Msg::TransportStamp { .. }));
        let outs = r.handle(RoomInput::Message("p1".into(), stamp(5000, false))); // pause
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        assert_eq!(
            r.replica()
                .last_stamp
                .as_ref()
                .unwrap()
                .position
                .position_ms,
            5000
        );
    }

    #[test]
    fn handoff_transfers_lease_atomically() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        join(&mut r, "p3", "c");
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffPickerOpen { from: "a".into() }),
        ));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::HandoffPickerOpen { .. }
        ));
        assert!(matches!(
            sent(&outs, "p3")[0],
            Msg::HandoffPickerOpen { .. }
        ));
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffPrepare {
                from: "a".into(),
                target: "b".into(),
                key: "k".into(),
                track_id: "t".into(),
                position_ms: 10,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::HandoffPrepare {
                position_ms: 10,
                ..
            }
        ));
        assert!(sent(&outs, "p3").is_empty());
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::HandoffReady {
                from: "a".into(),
                target: "b".into(),
                key: "k".into(),
                ready: true,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::HandoffReady { ready: true, .. }
        ));
        assert!(sent(&outs, "p3").iter().any(|m| matches!(m, Msg::Presence { devices } if devices.iter().any(|d| d.id == "b" && d.ready))));
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffTakeover {
                from: "a".into(),
                target: "b".into(),
                key: "k".into(),
                track_id: "t".into(),
                position_ms: 90_000,
                played_ms: 90_000,
                started_at: 5.0,
                scrobbled: false,
                epoch: 1,
                lease: None,
            }),
        ));
        assert!(
            matches!(sent(&outs, "p2")[0], Msg::HandoffTakeover { lease: Some(l), played_ms: 90_000, .. } if l.owner.as_deref() == Some("b") && l.epoch == 2)
        );
        assert!(sent(&outs, "p1").iter().any(
            |m| matches!(m, Msg::LeaseGranted { lease, .. } if lease.owner.as_deref() == Some("b"))
        ));
        assert_eq!(r.live_owner().as_deref(), Some("b"));
        // the source's late release is silently ignored
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffRelease { epoch: 1 }),
        ));
        assert!(sent(&outs, "p1").is_empty());
        // and a stale-epoch takeover from a is fenced
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffTakeover {
                from: "a".into(),
                target: "c".into(),
                key: "k".into(),
                track_id: "t".into(),
                position_ms: 0,
                played_ms: 0,
                started_at: 0.0,
                scrobbled: false,
                epoch: 1,
                lease: None,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::LeaseFenced {
                current_epoch: 2,
                ..
            }
        ));
    }

    #[test]
    fn scrobble_dedupe_across_devices() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let q = |peer: &str, dev: &str, id: &str| {
            RoomInput::Message(
                peer.into(),
                WireMessage::new(Msg::ScrobbleDedupeQuery {
                    query_id: id.into(),
                    track_id: "t".into(),
                    started_at: 100.0,
                    device_id: dev.into(),
                }),
            )
        };
        let outs = r.handle(q("p1", "a", "q1"));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::ScrobbleDedupeAnswer {
                duplicate: false,
                ..
            }
        ));
        let outs = r.handle(q("p2", "b", "q2"));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::ScrobbleDedupeAnswer {
                duplicate: true,
                ..
            }
        ));
        let outs = r.handle(q("p1", "a", "q3"));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::ScrobbleDedupeAnswer {
                duplicate: false,
                ..
            }
        ));
    }

    fn scrobble_query(peer: &str, dev: &str, id: &str) -> RoomInput {
        RoomInput::Message(
            peer.into(),
            WireMessage::new(Msg::ScrobbleDedupeQuery {
                query_id: id.into(),
                track_id: "t".into(),
                started_at: 100.0,
                device_id: dev.into(),
            }),
        )
    }

    fn scrobble_submitted(peer: &str, dev: &str) -> RoomInput {
        RoomInput::Message(
            peer.into(),
            WireMessage::new(Msg::ScrobbleSubmitted {
                track_id: "t".into(),
                started_at: 100.4,
                device_id: dev.into(),
            }),
        )
    }

    fn answers(outs: &[RoomOutput], peer: &str) -> Vec<(String, bool)> {
        sent(outs, peer)
            .into_iter()
            .filter_map(|m| match m {
                Msg::ScrobbleDedupeAnswer {
                    query_id,
                    duplicate,
                } => Some((query_id.clone(), *duplicate)),
                _ => None,
            })
            .collect()
    }

    /// A LAN leader's room with the leader (the loopback) and one member.
    fn leader_room() -> Room {
        let (mut r, _) = room();
        join(&mut r, LOOPBACK, "leader");
        join(&mut r, "p1", "a");
        r
    }

    #[test]
    fn leader_claim_waits_for_a_member_echo() {
        let mut r = leader_room();
        let outs = r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        assert!(answers(&outs, LOOPBACK).is_empty(), "no verdict yet");
        assert_eq!(
            sent(&outs, "p1"),
            vec![&Msg::ScrobbleSubmitted {
                track_id: "t".into(),
                started_at: 100.0,
                device_id: "leader".into(),
            }],
            "the member hears of the claim"
        );
        assert!(r.is_unconfirmed_scrobble(&crate::api::TrackRef::from("t"), 100.0));
        // the leader's retry re-announces it (a lossy link ate the first)
        let outs = r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        assert!(answers(&outs, LOOPBACK).is_empty());
        assert_eq!(sent(&outs, "p1").len(), 1);
        // a member that reached the same play waits behind the claim
        let outs = r.handle(scrobble_query("p1", "a", "m1"));
        assert!(answers(&outs, "p1").is_empty(), "held, not answered");
        // the echo settles both
        let outs = r.handle(scrobble_submitted("p1", "leader"));
        assert_eq!(answers(&outs, LOOPBACK), vec![("q1".to_string(), false)]);
        assert_eq!(answers(&outs, "p1"), vec![("m1".to_string(), true)]);
        assert!(!r.is_unconfirmed_scrobble(&crate::api::TrackRef::from("t"), 100.0));
        // settled: a later retry is answered at once
        let outs = r.handle(scrobble_query(LOOPBACK, "leader", "q2"));
        assert_eq!(answers(&outs, LOOPBACK), vec![("q2".to_string(), false)]);
    }

    #[test]
    fn leader_claim_loses_to_a_scrobble_from_elsewhere() {
        let mut r = leader_room();
        r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        // a member back from the other side of a partition, where "b"
        // took the play over and scrobbled it
        let outs = r.handle(scrobble_submitted("p1", "b"));
        assert_eq!(answers(&outs, LOOPBACK), vec![("q1".to_string(), true)]);
        assert_eq!(r.replica().scrobbles.len(), 1);
        assert_eq!(r.replica().scrobbles[0].device_id, "b");
    }

    #[test]
    fn lone_leader_and_member_claims_are_answered_at_once() {
        let (mut r, _) = room();
        join(&mut r, LOOPBACK, "leader");
        let outs = r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        assert_eq!(answers(&outs, LOOPBACK), vec![("q1".to_string(), false)]);
        let mut r = leader_room();
        let outs = r.handle(scrobble_query("p1", "a", "m1"));
        assert_eq!(answers(&outs, "p1"), vec![("m1".to_string(), false)]);
        assert!(!r.has_unconfirmed_scrobbles());
    }

    #[test]
    fn withdrawn_claim_frees_the_pair_and_confirmed_claim_stands() {
        let mut r = leader_room();
        r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        r.handle(scrobble_query("p1", "a", "m1"));
        let outs = r.withdraw_unconfirmed_scrobbles();
        assert!(answers(&outs, LOOPBACK).is_empty());
        assert!(answers(&outs, "p1").is_empty());
        assert!(r.replica().scrobbles.is_empty(), "the claim left the log");
        // the member asks again and gets the play; the leader then doesn't
        let outs = r.handle(scrobble_query("p1", "a", "m1"));
        assert_eq!(answers(&outs, "p1"), vec![("m1".to_string(), false)]);
        let outs = r.handle(scrobble_query(LOOPBACK, "leader", "q2"));
        assert_eq!(answers(&outs, LOOPBACK), vec![("q2".to_string(), true)]);

        // confirmed on the host's own judgement: held members hear "duplicate"
        let mut r = leader_room();
        r.handle(scrobble_query(LOOPBACK, "leader", "q1"));
        r.handle(scrobble_query("p1", "a", "m1"));
        let outs = r.confirm_scrobble(&crate::api::TrackRef::from("t"), 100.0);
        assert!(answers(&outs, LOOPBACK).is_empty());
        assert_eq!(answers(&outs, "p1"), vec![("m1".to_string(), true)]);
        assert_eq!(r.replica().scrobbles[0].device_id, "leader");
    }

    #[test]
    fn member_timeout_and_duplicate_device() {
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        clock.0.store(1_000 + 30_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(outs.contains(&RoomOutput::Close("p1".into())));
        assert_eq!(r.member_count(), 0);
        join(&mut r, "p2", "a");
        let outs = join(&mut r, "p3", "a");
        assert!(outs.contains(&RoomOutput::Close("p2".into())));
        assert_eq!(r.member_count(), 1);
        assert_eq!(r.member_device_ids(), vec!["a".to_string()]);
    }

    #[test]
    fn a_slower_cadence_is_acked_clamped_and_stretches_timeout_and_lease() {
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let cadence = |r: &mut Room, peer: &str, ms: f64| {
            r.handle(RoomInput::Message(
                peer.into(),
                WireMessage::new(Msg::Cadence { interval_ms: ms }),
            ))
        };
        // Clamped both ways, and never relayed.
        let outs = cadence(&mut r, "p2", 1_000.0);
        assert!(
            matches!(sent(&outs, "p2")[..], [Msg::CadenceAck { interval_ms }] if *interval_ms == 5_000.0)
        );
        let outs = cadence(&mut r, "p2", 600_000.0);
        assert!(
            matches!(sent(&outs, "p2")[..], [Msg::CadenceAck { interval_ms }] if *interval_ms == 60_000.0)
        );
        assert!(sent(&outs, "p1").is_empty());
        let outs = cadence(&mut r, "p1", 45_000.0);
        assert!(
            matches!(sent(&outs, "p1")[..], [Msg::CadenceAck { interval_ms }] if *interval_ms == 45_000.0)
        );

        // The lease lasts 20 s + 2 × 40 s at a 45 s cadence.
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 1_000.0,
            }),
        ));
        assert_eq!(r.lease().expires_at, 1_000.0 + 100_000.0);
        clock.0.store(46_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseHeartbeat {
                epoch: 1,
                sent_at: 46_000.0,
            }),
        ));
        assert!(
            matches!(sent(&outs, "p1")[0], Msg::LeaseGranted { lease, .. } if lease.expires_at == 146_000.0)
        );

        // a, silent since 46 s, outlasts the 30 s timeout (110 s at its
        // cadence); b, silent since 1 s at 60 s, is held to 140 s.
        clock.0.store(130_000, Ordering::SeqCst);
        assert!(r.member_heard_within(12_000.0), "a: 12 s + 80 s");
        clock.0.store(140_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(!outs.contains(&RoomOutput::Close("p1".into())));
        assert!(!outs.contains(&RoomOutput::Close("p2".into())));
        clock.0.store(141_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(!outs.contains(&RoomOutput::Close("p1".into())));
        assert!(outs.contains(&RoomOutput::Close("p2".into())));
        clock.0.store(156_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(outs.contains(&RoomOutput::Close("p1".into())));

        // Back to normal: the next renewal is the plain 20 s again.
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        cadence(&mut r, "p1", 45_000.0);
        cadence(&mut r, "p1", 5_000.0);
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 1_000.0,
            }),
        ));
        assert_eq!(r.lease().expires_at, 21_000.0);
        clock.0.store(31_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Tick);
        assert!(outs.contains(&RoomOutput::Close("p1".into())));
    }

    #[test]
    fn company_shortens_a_solo_owners_long_window() {
        let solo_owner = || {
            let (mut r, clock) = room();
            join(&mut r, "p1", "a");
            r.handle(RoomInput::Message(
                "p1".into(),
                WireMessage::new(Msg::Cadence {
                    interval_ms: 45_000.0,
                }),
            ));
            r.handle(RoomInput::Message(
                "p1".into(),
                WireMessage::new(Msg::LeaseClaim {
                    epoch_expected: None,
                    takeover: false,
                    sent_at: 1_000.0,
                }),
            ));
            assert_eq!(r.lease().expires_at, 101_000.0);
            clock.0.store(11_000, Ordering::SeqCst);
            (r, clock)
        };
        // The owner on a new socket is no company.
        let (mut r, _) = solo_owner();
        join(&mut r, "p3", "a");
        assert_eq!(r.lease().expires_at, 101_000.0);
        // Another device is: the window drops to the normal one from now,
        // and the joiner is welcomed with it.
        let (mut r, clock) = solo_owner();
        let outs = join(&mut r, "p2", "b");
        assert_eq!(r.lease().expires_at, 31_000.0);
        assert!(sent(&outs, "p2").iter().any(|m| matches!(m, Msg::Welcome { replica: Some(rep), .. } if rep.transport_lease.expires_at == 31_000.0)));
        // An owner that never answers lapses then, and b may play.
        clock.0.store(31_000, Ordering::SeqCst);
        r.handle(RoomInput::Tick);
        assert_eq!(r.live_owner(), None);
    }

    #[test]
    fn a_handoff_target_gets_the_window_of_its_own_cadence() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::Cadence {
                interval_ms: 15_000.0,
            }),
        ));
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 1_000.0,
            }),
        ));
        assert_eq!(r.lease().expires_at, 21_000.0);
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::HandoffTakeover {
                from: "a".into(),
                target: "b".into(),
                key: "k".into(),
                track_id: "t".into(),
                position_ms: 0,
                played_ms: 0,
                started_at: 5.0,
                scrobbled: false,
                epoch: 1,
                lease: None,
            }),
        ));
        assert_eq!(r.live_owner().as_deref(), Some("b"));
        assert_eq!(r.lease().expires_at, 1_000.0 + 40_000.0);
    }

    #[test]
    fn clock_pong_uses_room_clock() {
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        clock.0.store(4242, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::ClockPing { t0: 7.0 }),
        ));
        assert!(
            matches!(sent(&outs, "p1")[0], Msg::ClockPong { t0, t1, t2 } if *t0 == 7.0 && *t1 == 4242.0 && *t2 == 4242.0)
        );
    }

    #[test]
    fn saved_queues_and_settings_sync_merge_and_fan_out() {
        use crate::api::{Setting, SettingScope};
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let s = Setting {
            key: "k".into(),
            value: "v".into(),
            scope: SettingScope::AccountSynced,
            updated_at: 5.0,
        };
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::SettingsSync {
                settings: vec![s.clone()],
            }),
        ));
        assert!(
            matches!(sent(&outs, "p2")[0], Msg::SettingsSync { settings } if settings.len() == 1)
        );
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        // unchanged resend: nothing broadcast
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::SettingsSync { settings: vec![s] }),
        ));
        assert!(sent(&outs, "p2").is_empty());
        // a member with fewer entries gets the full set back
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::SettingsSync { settings: vec![] }),
        ));
        assert!(
            matches!(sent(&outs, "p2")[0], Msg::SettingsSync { settings } if settings.len() == 1)
        );
    }

    fn op(base: u32, op: SessionOp, dev: &str, id: &str, epoch: Option<u32>) -> WireMessage {
        WireMessage::new(Msg::Op {
            base_revision: base,
            op,
            device_id: dev.into(),
            op_id: id.into(),
            epoch,
            at: 5.0,
            position_ms: 0,
        })
    }

    fn play_op() -> SessionOp {
        SessionOp::PlayTracks {
            track_ids: vec!["t1".into(), "t2".into(), "t3".into()],
            start_index: 0,
            label: "sel".into(),
            shuffle: false,
            save_outgoing: false,
            start_position_ms: 0,
        }
    }

    fn key() -> Psk {
        Psk::test("scope")
    }

    fn psk_room() -> (Room, Arc<TestClock>) {
        let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
        let mut cfg = RoomConfig::new("scope");
        cfg.session_id = Some("sid".into());
        cfg.auth = RoomAuth::Psk {
            device_id: "leader".into(),
            psk: key(),
        };
        let r = Room::new(cfg, clock.clone(), RealReducer::shared(), None);
        (r, clock)
    }

    /// Run the joiner side of the handshake against `r`; checks the room's
    /// proof with `key()` and returns the room's nonce (so the caller can
    /// answer it however it likes).
    fn challenge(r: &mut Room, peer: &str) -> String {
        r.handle(RoomInput::Connected(peer.into()));
        let nonce = auth::new_nonce();
        let outs = r.handle(RoomInput::Message(
            peer.into(),
            WireMessage::new(Msg::Challenge {
                nonce: nonce.clone(),
                scope: Some("scope".into()),
                eph: None,
            }),
        ));
        let msgs = sent(&outs, peer);
        // the room proves itself first, then challenges
        match msgs[0] {
            Msg::Proof { device_id, mac, .. } => {
                assert_eq!(device_id, "leader");
                assert!(auth::verify(
                    &key(),
                    Role::Leader,
                    "scope",
                    &nonce,
                    device_id,
                    mac.as_deref().unwrap()
                ));
            }
            other => panic!("expected a proof, got {other:?}"),
        }
        match msgs[1] {
            Msg::Challenge { nonce, .. } => nonce.clone(),
            other => panic!("expected a challenge, got {other:?}"),
        }
    }

    fn proof(k: &Psk, as_id: &str, role: Role, nonce: &str) -> WireMessage {
        WireMessage::new(Msg::Proof {
            device_id: as_id.into(),
            mac: Some(auth::prove(k, role, "scope", nonce, as_id)),
            credential: None,
            eph: None,
        })
    }

    #[test]
    fn psk_auth_admits_a_key_holder_and_refuses_everything_else() {
        let (mut r, _) = psk_room();
        // no proof at all: refused
        r.handle(RoomInput::Connected("p0".into()));
        let outs = r.handle(RoomInput::Message("p0".into(), hello("a")));
        assert!(matches!(
            sent(&outs, "p0")[0],
            Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                ..
            }
        ));
        assert!(outs.contains(&RoomOutput::Close("p0".into())));
        // the wrong key: refused at the proof
        let nonce = challenge(&mut r, "p1");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            proof(&Psk::test("other"), "a", Role::Joiner, &nonce),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                ..
            }
        ));
        // reflecting the leader's own proof (role/id) is refused
        let nonce = challenge(&mut r, "p2");
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            proof(&key(), "leader", Role::Leader, &nonce),
        ));
        assert!(matches!(sent(&outs, "p2")[0], Msg::Refuse { .. }));
        // the right key for the wrong role
        let nonce = challenge(&mut r, "p2b");
        let outs = r.handle(RoomInput::Message(
            "p2b".into(),
            proof(&key(), "a", Role::Leader, &nonce),
        ));
        assert!(matches!(sent(&outs, "p2b")[0], Msg::Refuse { .. }));
        // a credential where the room takes none: refused
        let nonce = challenge(&mut r, "p2c");
        let _ = nonce;
        let outs = r.handle(RoomInput::Message(
            "p2c".into(),
            WireMessage::new(Msg::Proof {
                device_id: "a".into(),
                mac: None,
                credential: Some(auth::mint_credential("u", "p")),
                eph: None,
            }),
        ));
        assert!(matches!(sent(&outs, "p2c")[0], Msg::Refuse { .. }));
        assert!(!outs.iter().any(|o| matches!(o, RoomOutput::Verify { .. })));
        // a good proof for device "a", then a Hello claiming "b": refused
        let nonce = challenge(&mut r, "p3");
        let outs = r.handle(RoomInput::Message(
            "p3".into(),
            proof(&key(), "a", Role::Joiner, &nonce),
        ));
        assert!(sent(&outs, "p3").is_empty());
        let outs = r.handle(RoomInput::Message("p3".into(), hello("b")));
        assert!(matches!(sent(&outs, "p3")[0], Msg::Refuse { .. }));
        // another room's challenge: refused
        r.handle(RoomInput::Connected("p3b".into()));
        let outs = r.handle(RoomInput::Message(
            "p3b".into(),
            WireMessage::new(Msg::Challenge {
                nonce: auth::new_nonce(),
                scope: Some("elsewhere".into()),
                eph: None,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p3b")[0],
            Msg::Refuse {
                reason: RefuseReason::ScopeMismatch,
                ..
            }
        ));
        // the real thing
        let nonce = challenge(&mut r, "p4");
        r.handle(RoomInput::Message(
            "p4".into(),
            proof(&key(), "a", Role::Joiner, &nonce),
        ));
        let outs = r.handle(RoomInput::Message("p4".into(), hello("a")));
        assert!(matches!(sent(&outs, "p4")[0], Msg::Welcome { .. }));
        assert_eq!(r.member_count(), 1);
        // a malformed nonce is refused, and the loopback needs no proof
        r.handle(RoomInput::Connected("p5".into()));
        let outs = r.handle(RoomInput::Message(
            "p5".into(),
            WireMessage::new(Msg::Challenge {
                nonce: "short".into(),
                scope: None,
                eph: None,
            }),
        ));
        assert!(matches!(sent(&outs, "p5")[0], Msg::Refuse { .. }));
        r.handle(RoomInput::Connected(LOOPBACK.into()));
        let outs = r.handle(RoomInput::Message(LOOPBACK.into(), hello("leader")));
        assert!(matches!(sent(&outs, LOOPBACK)[0], Msg::Welcome { .. }));
    }

    /// The hosted coordinator's rooms hand a credential to their host and
    /// admit on its word.
    #[test]
    fn credentials_go_to_the_host_and_its_verdict_admits() {
        let (mut r, _) = psk_room();
        r.cfg.accept_credentials = true;
        let cred = |id: &str| {
            WireMessage::new(Msg::Proof {
                device_id: id.into(),
                mac: None,
                credential: Some(auth::mint_credential("ann", "pw")),
                eph: None,
            })
        };
        // a credential before our challenge: refused
        r.handle(RoomInput::Connected("p0".into()));
        let outs = r.handle(RoomInput::Message("p0".into(), cred("a")));
        assert!(matches!(sent(&outs, "p0")[0], Msg::Refuse { .. }));
        // refused by the host
        challenge(&mut r, "p1");
        let outs = r.handle(RoomInput::Message("p1".into(), cred("a")));
        let verify: Vec<_> = outs
            .iter()
            .filter_map(|o| match o {
                RoomOutput::Verify {
                    peer,
                    device_id,
                    credential,
                } => Some((peer.clone(), device_id.clone(), credential.username.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(verify, vec![("p1".into(), "a".into(), "ann".into())]);
        // a second answer while one is out is refused
        let outs = r.handle(RoomInput::Message("p1".into(), cred("a")));
        assert!(matches!(sent(&outs, "p1")[0], Msg::Refuse { .. }));
        challenge(&mut r, "p2");
        r.handle(RoomInput::Message("p2".into(), cred("b")));
        // a verdict for another device on that socket does nothing
        r.handle(RoomInput::Verified {
            peer: "p2".into(),
            device_id: "z".into(),
            verdict: Ok(()),
        });
        let outs = r.handle(RoomInput::Message("p2".into(), hello("b")));
        assert!(matches!(sent(&outs, "p2")[0], Msg::Refuse { .. }));
        challenge(&mut r, "p3");
        r.handle(RoomInput::Message("p3".into(), cred("c")));
        let outs = r.handle(RoomInput::Verified {
            peer: "p3".into(),
            device_id: "c".into(),
            verdict: Err((RefuseReason::LoginRejected, "no".into())),
        });
        assert!(matches!(
            sent(&outs, "p3")[0],
            Msg::Refuse {
                reason: RefuseReason::LoginRejected,
                ..
            }
        ));
        // admitted on the host's word
        challenge(&mut r, "p4");
        r.handle(RoomInput::Message("p4".into(), cred("d")));
        let outs = r.handle(RoomInput::Verified {
            peer: "p4".into(),
            device_id: "d".into(),
            verdict: Ok(()),
        });
        assert!(sent(&outs, "p4").is_empty());
        let outs = r.handle(RoomInput::Message("p4".into(), hello("d")));
        assert!(matches!(sent(&outs, "p4")[0], Msg::Welcome { .. }));
        // and a key holder still gets in with a MAC
        let nonce = challenge(&mut r, "p5");
        r.handle(RoomInput::Message(
            "p5".into(),
            proof(&key(), "e", Role::Joiner, &nonce),
        ));
        let outs = r.handle(RoomInput::Message("p5".into(), hello("e")));
        assert!(matches!(sent(&outs, "p5")[0], Msg::Welcome { .. }));
    }

    #[test]
    fn closed_room_refuses_every_inbound_peer() {
        let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
        let mut cfg = RoomConfig::new("scope");
        cfg.auth = RoomAuth::Closed;
        let mut r = Room::new(cfg, clock, RealReducer::shared(), None);
        r.handle(RoomInput::Connected("p".into()));
        let outs = r.handle(RoomInput::Message(
            "p".into(),
            WireMessage::new(Msg::Challenge {
                nonce: auth::new_nonce(),
                scope: None,
                eph: None,
            }),
        ));
        assert!(matches!(
            sent(&outs, "p")[0],
            Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                ..
            }
        ));
        r.handle(RoomInput::Connected("q".into()));
        let outs = r.handle(RoomInput::Message("q".into(), hello("a")));
        assert!(matches!(sent(&outs, "q")[0], Msg::Refuse { .. }));
        assert_eq!(r.member_count(), 0);
    }

    #[test]
    fn owner_only_ops_need_an_epoch() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        r.handle(RoomInput::Message(
            "p1".into(),
            op(0, play_op(), "a", "o1", None),
        ));
        // nobody owns transport: a TrackEnded without an epoch is fenced
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            op(1, SessionOp::TrackEnded, "b", "o2", None),
        ));
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::OpReject {
                reason: RejectReason::Fenced,
                ..
            }
        ));
        assert_eq!(r.revision(), 1);
        // the owner with its epoch is fine
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            op(1, SessionOp::TrackEnded, "a", "o3", Some(1)),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::OpAck { revision: 2, .. }
        ));
    }

    #[test]
    fn frames_are_relayed_under_the_members_identity() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        // b claims to be a in an op
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            op(0, play_op(), "a", "a-1", None),
        ));
        assert!(
            matches!(sent(&outs, "p1")[0], Msg::OpCommitted { device_id, .. } if device_id == "b")
        );
        // and in a dedupe query: the log records b, so a's own query is a duplicate
        r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::ScrobbleDedupeQuery {
                query_id: "q1".into(),
                track_id: "t".into(),
                started_at: 100.0,
                device_id: "a".into(),
            }),
        ));
        assert_eq!(r.replica().scrobbles[0].device_id, "b");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::ScrobbleDedupeQuery {
                query_id: "q2".into(),
                track_id: "t".into(),
                started_at: 100.0,
                device_id: "a".into(),
            }),
        ));
        assert!(matches!(
            sent(&outs, "p1")[0],
            Msg::ScrobbleDedupeAnswer {
                duplicate: true,
                ..
            }
        ));
        // transport requests name the real sender
        r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::TransportRequest {
                command: crate::connect::wire::TransportCommand::Pause,
                from: "a".into(),
            }),
        ));
        assert!(matches!(sent(&outs, "p1")[0], Msg::TransportRequest { from, .. } if from == "b"));
        // so do prime requests, routed to the owner only
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::PrimeRequest {
                track_id: "t9".into(),
                from: "a".into(),
            }),
        ));
        assert!(matches!(
            &sent(&outs, "p1")[..],
            [Msg::PrimeRequest { track_id, from }] if track_id == "t9" && from == "b"
        ));
        assert!(sent(&outs, "p2").is_empty());
        // and handoff requests (a non-owner pulling playback to itself)
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::HandoffRequest {
                target: "b".into(),
                from: "x".into(),
            }),
        ));
        assert!(matches!(
            &sent(&outs, "p1")[..],
            [Msg::HandoffRequest { target, from }] if target == "b" && from == "b"
        ));
        // one naming the owner itself goes nowhere
        let outs = r.handle(RoomInput::Message(
            "p2".into(),
            WireMessage::new(Msg::HandoffRequest {
                target: "a".into(),
                from: "b".into(),
            }),
        ));
        assert!(sent(&outs, "p1").is_empty());
    }

    #[test]
    fn unknown_sockets_are_capped() {
        // unadmitted sockets are capped
        let (mut r, _) = room();
        for i in 0..UNKNOWN_CAP {
            let outs = r.handle(RoomInput::Connected(format!("u{i}")));
            assert!(outs.is_empty());
        }
        let outs = r.handle(RoomInput::Connected("one-too-many".into()));
        assert!(outs.contains(&RoomOutput::Close("one-too-many".into())));
    }

    #[test]
    fn heartbeats_only_touch_the_replica() {
        let (mut r, clock) = room();
        join(&mut r, "p1", "a");
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseClaim {
                epoch_expected: None,
                takeover: false,
                sent_at: 0.0,
            }),
        ));
        assert!(outs.contains(&RoomOutput::ReplicaChanged));
        clock.0.store(6_000, Ordering::SeqCst);
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::LeaseHeartbeat {
                epoch: 1,
                sent_at: 6000.0,
            }),
        ));
        assert!(!outs.contains(&RoomOutput::ReplicaChanged));
        assert!(outs.contains(&RoomOutput::ReplicaTouched));
        assert_eq!(r.replica().transport_lease.expires_at, 26_000.0);
    }

    #[test]
    fn unknown_messages_and_pre_hello_traffic_are_ignored() {
        let (mut r, _) = room();
        r.handle(RoomInput::Connected("p".into()));
        let outs = r.handle(RoomInput::Message(
            "p".into(),
            WireMessage::new(Msg::SyncRequest),
        ));
        assert!(outs.is_empty());
        join(&mut r, "p", "a");
        let outs = r.handle(RoomInput::Message(
            "p".into(),
            WireMessage::new(Msg::Unknown),
        ));
        assert!(outs.is_empty());
    }

    fn play(track: &str, at: f64, device: &str) -> crate::connect::wire::PlayRecord {
        crate::connect::wire::PlayRecord {
            track_id: track.into(),
            played_at: at,
            played_ms: 120_000,
            device_id: device.into(),
            seq: 0,
        }
    }

    fn push(
        r: &mut Room,
        peer: &str,
        batch: u32,
        plays: Vec<crate::connect::wire::PlayRecord>,
    ) -> Vec<RoomOutput> {
        r.handle(RoomInput::Message(
            peer.into(),
            WireMessage::new(Msg::PlaysPush { batch, plays }),
        ))
    }

    /// A pushed play is acknowledged to its sender and relayed to every
    /// member (the sender too, so its read mark moves past it); a play the
    /// log already has is acknowledged and not relayed again.
    #[test]
    fn pushed_plays_are_acknowledged_kept_once_and_relayed_to_all() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let outs = push(
            &mut r,
            "p1",
            7,
            vec![play("t1", 500.0, "a"), play("t1", 500.0, "a")],
        );
        let to_a = sent(&outs, "p1");
        let log_id = match to_a[0] {
            Msg::PlaysPushed {
                batch: 7,
                log_id,
                last_seq: 1,
            } => log_id.clone(),
            other => panic!("{other:?}"),
        };
        assert!(!log_id.is_empty());
        // Pusher advances its mark from PlaysPushed.last_seq; only other peers receive PlaysLog.
        assert!(!to_a.iter().any(|m| matches!(m, Msg::PlaysLog { .. })));
        assert!(
            sent(&outs, "p2").iter().any(|m| matches!(m,
                Msg::PlaysLog { log_id: l, after: 0, plays } if *l == log_id && plays.len() == 1 && plays[0].seq == 1)),
            "p2 gets the new play once"
        );
        assert!(outs.contains(&RoomOutput::ReplicaChanged) || r.replica().play_log.len() == 1);

        // b pushes the same play (it learnt it here) and one of its own.
        let outs = push(
            &mut r,
            "p2",
            1,
            vec![play("t1", 500.0, "a"), play("t2", 600.0, "b")],
        );
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::PlaysPushed { batch: 1, .. }
        ));
        let relayed: Vec<_> = sent(&outs, "p1")
            .into_iter()
            .filter_map(|m| match m {
                Msg::PlaysLog { after, plays, .. } => Some((*after, plays.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(relayed.len(), 1);
        assert_eq!(relayed[0].0, 1, "continues after seq 1");
        assert_eq!(relayed[0].1.len(), 1);
        assert_eq!(relayed[0].1[0].track_id, "t2");
        assert_eq!(relayed[0].1[0].seq, 2);
        assert_eq!(r.replica().play_log.len(), 2);

        // Nothing new: acknowledged, nothing relayed.
        let outs = push(&mut r, "p2", 2, vec![play("t2", 600.0, "b")]);
        assert!(sent(&outs, "p1").is_empty());
        assert!(matches!(
            sent(&outs, "p2")[0],
            Msg::PlaysPushed { batch: 2, .. }
        ));
    }

    /// A joiner's welcome carries no play log; it asks for what it has not
    /// read and gets exactly that, from its mark or (for a log it does not
    /// know) from the start.
    #[test]
    fn a_play_request_answers_from_the_mark_and_the_welcome_leaves_the_log_out() {
        use crate::connect::wire::PlayLogMark;
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        let plays: Vec<_> = (0..3)
            .map(|i| play(&format!("t{i}"), 100.0 + f64::from(i), "a"))
            .collect();
        push(&mut r, "p1", 1, plays);
        let log_id = r.replica().play_log_id.clone();

        let outs = join(&mut r, "p2", "b");
        match sent(&outs, "p2")[0] {
            Msg::Welcome {
                replica: Some(rep), ..
            } => {
                assert!(rep.play_log.is_empty());
                assert_eq!(rep.play_seq, 3);
            }
            other => panic!("{other:?}"),
        }
        let ask = |r: &mut Room, marks: Vec<PlayLogMark>| {
            let outs = r.handle(RoomInput::Message(
                "p2".into(),
                WireMessage::new(Msg::PlaysRequest { marks }),
            ));
            sent(&outs, "p2")
                .into_iter()
                .filter_map(|m| match m {
                    Msg::PlaysLog {
                        log_id,
                        after,
                        plays,
                    } => Some((
                        log_id.clone(),
                        *after,
                        plays.iter().map(|p| p.seq).collect::<Vec<_>>(),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ask(&mut r, vec![]),
            vec![(log_id.clone(), 0, vec![1, 2, 3])]
        );
        let other = PlayLogMark {
            log_id: "elsewhere".into(),
            seq: 2,
        };
        assert_eq!(
            ask(&mut r, vec![other.clone()]),
            vec![(log_id.clone(), 0, vec![1, 2, 3])]
        );
        let mark = PlayLogMark {
            log_id: log_id.clone(),
            seq: 2,
        };
        assert_eq!(
            ask(&mut r, vec![other, mark]),
            vec![(log_id.clone(), 2, vec![3])]
        );
        // Caught up: an empty answer still names the log.
        let mark = PlayLogMark {
            log_id: log_id.clone(),
            seq: 3,
        };
        assert_eq!(ask(&mut r, vec![mark]), vec![(log_id.clone(), 3, vec![])]);
        // A mark past the log's end (the log went back): a new log, read
        // from the start.
        let mark = PlayLogMark {
            log_id: log_id.clone(),
            seq: 99,
        };
        let got = ask(&mut r, vec![mark]);
        assert_eq!(got.len(), 1);
        assert_ne!(got[0].0, log_id, "a new log id");
        assert_eq!((got[0].1, got[0].2.clone()), (0, vec![1, 2, 3]));
        assert_eq!(r.replica().play_log_id, got[0].0);
    }

    /// A long log is answered in pages, each continuing the last.
    #[test]
    fn a_long_play_log_is_paged() {
        let (mut r, _) = room();
        join(&mut r, "p1", "a");
        join(&mut r, "p2", "b");
        let n = PLAY_PAGE + 10;
        let mut plays: Vec<_> = (0..n).map(|i| play(&format!("t{i}"), 100.0, "a")).collect();
        // Dated a week ahead (a wrong clock): never kept, it would not expire.
        plays.push(play("future", 1_000.0 + 7.0 * 86_400_000.0, "a"));
        let outs = push(&mut r, "p1", 1, plays);
        let relayed: Vec<_> = sent(&outs, "p2")
            .into_iter()
            .filter_map(|m| match m {
                Msg::PlaysLog { after, plays, .. } => Some((*after, plays.len())),
                _ => None,
            })
            .collect();
        assert_eq!(
            relayed,
            vec![(0, PLAY_PAGE), (PLAY_PAGE as u32, 10)],
            "relayed in pages to peers"
        );
        assert!(r.replica().play_log.iter().all(|p| p.track_id != "future"));
        let outs = r.handle(RoomInput::Message(
            "p1".into(),
            WireMessage::new(Msg::PlaysRequest { marks: vec![] }),
        ));
        let pages: Vec<_> = sent(&outs, "p1")
            .into_iter()
            .filter_map(|m| match m {
                Msg::PlaysLog { after, plays, .. } => Some((*after, plays.len())),
                _ => None,
            })
            .collect();
        assert_eq!(pages, vec![(0, PLAY_PAGE), (PLAY_PAGE as u32, 10)]);
    }
}
