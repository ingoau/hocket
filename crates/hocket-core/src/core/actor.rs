//! The actor task: owns every subsystem and handles one message at a time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use tokio::sync::{mpsc, Notify};

use crate::actions::ActionRegistry;
use crate::api::*;
use crate::audio::backend::{NullBackend, PlaybackBackend};
use crate::audio::external::ExternalBackend;
use crate::audio::sleep::SleepTimerMachine;
use crate::autoplay::AutoplayEngine;
use crate::cache::Caches;
use crate::connect::discovery::Discovery;
use crate::connect::engine::{Engine, Input, PersistedConnectState};
use crate::connect::transport::PeerIds;
use crate::connect::wire::WireMessage;
use crate::connect::PeerId;
use crate::db::Db;
use crate::downloads::Downloads;
use crate::jobs::{JobQueue, QueueEvent};
use crate::outbox::{Outbox, Scrobbler};
use crate::session::{DeterministicEntropy, Entropy, SystemEntropy};
use crate::settings::{keys, Settings, SettingsError, SettingsStore};
use crate::undo::UndoStack;
use crate::util::Clock;

use super::io::ConnectIo;
use super::state::{AccountState, PendingCas, Playback, SavedPosition};
use super::{ActorMsg, BackendChoice, CoreError, Deps, EventSink, Internal, PollFn};

/// Session document persistence debounce (coalesces bursts of skips into one write).
pub(crate) const DOC_SAVE_DEBOUNCE_MS: f64 = 1_000.0;
/// Fast actor tick interval only while sub-second timers are active (buffering,
/// pending load, dirty persistence, AutoMix transition, adoption timeout,
/// sleep fade, preview).
pub(crate) const HOT_TICK_MS: u64 = 250;
/// Steady actor tick interval during normal playback / foreground idle.
pub(crate) const STEADY_TICK_MS: u64 = 1_000;
/// Deep idle tick interval on Android when backgrounded and paused.
pub(crate) const IDLE_BG_TICK_MS: u64 = 5_000;
/// Position heartbeat while playing.
pub(crate) const POSITION_HEARTBEAT_MS: f64 = 30_000.0;
/// Retry cadence for a non-empty outbox.
pub(crate) const OUTBOX_RETRY_MS: f64 = 30_000.0;
/// Engine tick cadence (the engine wants at least one per second).
pub(crate) const ENGINE_TICK_MS: f64 = 1_000.0;
/// Items fetched per autoplay top-up.
pub(crate) const AUTOPLAY_BATCH: u32 = 10;
/// Fatal load failures of one item before it is marked unavailable.
pub(crate) const LOAD_RETRIES: u32 = 1;
/// How long an item adopted at a gapless boundary waits for the backend's
/// `TransitionedToNext` before it is loaded explicitly.
pub(crate) const ADOPTION_TIMEOUT_MS: f64 = 2_000.0;
/// Skips this close together form a burst: the first loads at once, the
/// rest only update the session, and the item the burst lands on loads
/// once no skip came for this long.
pub(crate) const SKIP_SETTLE_MS: f64 = 150.0;
/// Consecutive unavailable items before playback stops trying.
pub(crate) const MAX_CONSECUTIVE_SKIPS: u32 = 3;
/// Artwork size for the media session (small in battery saver).
pub(crate) const MEDIA_SESSION_ART: u32 = 640;
pub(crate) const MEDIA_SESSION_ART_SMALL: u32 = 160;
/// Finished outbox entries are kept this long (housekeeping).
pub(crate) const OUTBOX_RETENTION: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);
/// Diagnostics ring buffer.
const LOG_RING: usize = 200;

pub fn default_audio_settings() -> AudioSettings {
    AudioSettings {
        replay_gain: ReplayGainMode::Auto,
        replay_gain_preamp_db: 0.0,
        normalisation: false,
        eq: EqSettings {
            enabled: false,
            preamp_db: 0.0,
            bands: vec![],
            preset: None,
        },
        gapless: true,
        output_device: None,
        exclusive: false,
    }
}

/// Posts `TaskDone` when dropped: on completion, cancellation or a panic.
struct TaskDoneGuard(mpsc::UnboundedSender<ActorMsg>);

impl Drop for TaskDoneGuard {
    fn drop(&mut self) {
        let _ = self.0.send(ActorMsg::Internal(Internal::TaskDone));
    }
}

/// Settings persistence over `saved_state("settings")`.
struct DbSettingsStore {
    db: Db,
    clock: Arc<dyn Clock>,
}

impl SettingsStore for DbSettingsStore {
    fn load(&self) -> Result<Option<String>, SettingsError> {
        self.db
            .saved_state_get_raw("settings")
            .map_err(|e| SettingsError::Store(e.to_string()))
    }
    fn save(&self, json: &str) -> Result<(), SettingsError> {
        self.db
            .saved_state_set_raw("settings", json, self.clock.as_ref())
            .map_err(|e| SettingsError::Store(e.to_string()))
    }
}

/// Live home shelves by account, with when they were fetched.
pub(crate) type LiveHome = Arc<Mutex<HashMap<String, (f64, Vec<crate::api::HomeShelf>)>>>;

/// One running lyrics fetch (`Actor::lyrics_inflight`).
pub(crate) struct LyricsInflight {
    pub announce: bool,
    pub generation: u64,
    /// True when the task skips the music server and only checks LRCLIB.
    pub external_only: bool,
    pub task: tokio::task::AbortHandle,
}

pub(crate) struct Actor {
    pub cfg: CoreConfig,
    pub clock: Arc<dyn Clock>,
    pub rt: tokio::runtime::Handle,
    pub tx: mpsc::UnboundedSender<ActorMsg>,
    sinks: Arc<Mutex<Vec<Arc<dyn EventSink>>>>,
    processed: Arc<AtomicU64>,
    /// Ticker reads this: 250 ms while a sub-second timer is active, 1 s during
    /// steady playback / foreground, 5 s when paused & backgrounded on Android.
    tick_interval_ms: Arc<AtomicU64>,
    tick_wake: Arc<Notify>,

    pub db: Db,
    /// Offline mode's cut-off for every server-facing client; follows
    /// `network.offlineMode` ([`Self::apply_network`]).
    pub offline_gate: crate::subsonic::transport::OfflineGate,
    /// Read-only handle onto the WAL read pool so hot-path lookups (skips,
    /// queue summaries) never contend on the single SQLite writer mutex.
    pub reader: Db,
    pub settings: Settings,
    settings_store: DbSettingsStore,
    /// Why the stored settings document could not be used (defaults are in
    /// effect and synced settings are not broadcast).
    pub settings_corrupt: Option<String>,
    /// Download jobs last seen Done/Failed, so only a newly finished one
    /// refreshes pins and storage (the queue keeps finished jobs for a day).
    pub finished_downloads: HashSet<JobId>,
    /// Running download jobs' last seen `done`, so the pins' counts follow a
    /// download as each track lands.
    pub download_progress: HashMap<JobId, u32>,
    pub registry: ActionRegistry,
    pub undo: UndoStack,
    pub jobs: JobQueue,
    pub outbox: Outbox,
    pub downloads: Downloads,
    /// In-process reader players inside the process stream through
    /// (`hocket-stream://`; `None` on the coordinator).
    pub stream_reader: Option<super::stream_reader::StreamReader>,
    /// Whether the playback backend reads `hocket-stream://` sources (the
    /// native backend always; an external one once it says so with
    /// `Command::SetBackendCapabilities`). Otherwise media sources carry
    /// the server URL directly.
    pub core_stream: bool,
    /// The remote renderer (a Cast device) the external backend plays
    /// through (`Command::SetRenderer`); `None` plays here.
    pub renderer: Option<crate::api::Renderer>,
    /// Formats particular receivers turned out not to play
    /// (`Command::RendererFailed`), as saved.
    pub renderer_formats: crate::downloads::receivers::Learned,
    /// Stream URLs the renderer waits for (live providers on a Cast device).
    pub remote: super::handlers::remote_streams::RemoteStreams,
    /// Background prefetch of the next queue items (transport owner only).
    pub prefetch: super::handlers::prefetch::PrefetchState,
    /// AutoMix analysis on a miss (desktop).
    pub(crate) analysis: super::handlers::analysis::AnalysisState,
    /// AutoMix records fetched from and uploaded to the coordinator.
    pub(crate) share: super::handlers::analysis_share::ShareState,
    /// AutoMix's choice of what follows the next track (shuffle, autoplay).
    pub(crate) mix_order: super::handlers::mix_order::MixOrderState,
    /// One log line per planned AutoMix transition, once its outcome is known.
    pub(crate) mix_log: super::handlers::mix_log::MixLog,
    /// The album primer (first seconds of a track the user is about to play).
    pub prime: super::handlers::prime::PrimeState,
    /// Stream-cache bookkeeping (offline skips, budget checks).
    pub cache: super::handlers::cache::CacheState,
    pub caches: Caches,
    pub scrobbler: Scrobbler,
    pub sleep: SleepTimerMachine,
    pub autoplay: Option<Box<AutoplayEngine>>,
    pub autoplay_generation: u32,
    pub autoplay_wanted: bool,
    /// The queue ran out waiting on the autoplay batch in flight: play it
    /// when it lands. Unset while it is fetched ahead of the end (#13).
    pub autoplay_advance: bool,
    /// The current item autoplay was last asked for (ahead of its end or at
    /// it): a batch that found nothing is not asked for again on every
    /// change, and one that lands after the queue moved on is dropped.
    pub autoplay_prefetched: Option<QueueKey>,
    /// The batch being fetched: what to cancel it with, and the item
    /// playing when it was asked for. Cancelled once the queue moves to
    /// another item (or autoplay goes off): its picks would be dropped.
    pub autoplay_inflight: Option<(tokio_util::sync::CancellationToken, Option<QueueKey>)>,
    /// Stands in for [`crate::connect::session_adapter::RealReducer`] when set (tests: a room running
    /// another build).
    pub reducer_override: Option<crate::connect::ReducerHandle>,
    pub entropy: Arc<dyn Entropy>,

    pub backend: Arc<dyn PlaybackBackend>,
    pub backend_poll: Option<PollFn>,
    pub external: Option<Arc<ExternalBackend>>,
    pub audio: AudioSettings,
    pub output_devices: Vec<OutputDevice>,

    pub io: Arc<dyn ConnectIo>,
    pub peer_ids: Arc<PeerIds>,
    pub conns: HashMap<PeerId, mpsc::UnboundedSender<WireMessage>>,
    pub listener_port: Option<u16>,
    pub listener_stop: Option<tokio::sync::oneshot::Sender<()>>,
    /// The upstream connect attempt in flight; a newer one replaces it.
    pub connect_task: Option<tokio::task::AbortHandle>,
    /// The last connect attempt id a closed session's engine handed out: the
    /// next engine's ids continue after it.
    pub connect_ids_used: u64,
    pub discovery: Option<Box<dyn Discovery>>,
    /// The LAN adverts seen and not lost, for a session opened later (a
    /// sign-in moved this device to its account's scope).
    pub lan_adverts: HashMap<DeviceId, crate::connect::discovery::PeerAdvert>,
    pub lyrics_http: Option<Arc<dyn crate::lyrics::LyricsHttp>>,

    /// The install's one account (`None`: signed out, setup shows).
    pub account: Option<AccountState>,
    /// An account signed in to but not yet verified by a probe.
    pub pending_account: Option<super::PendingAccount>,
    /// The last Navidrome capability probe attempt number.
    pub probe_attempts: u64,
    /// The Google sign-in whose session check is in flight (its attempt
    /// number); a logout or a newer sign-in drops it, and the check's
    /// answer with it.
    pub pending_ytm_sign_in: Option<u64>,
    /// The last Google sign-in attempt's number.
    pub ytm_sign_in_attempts: u64,
    /// Live home shelves by account, with when they were fetched.
    pub live_home: LiveHome,
    pub live_home_fetching: Arc<Mutex<std::collections::HashSet<String>>>,
    /// The InnerTube transport tests inject (`None`: reqwest).
    pub ytm_http: Option<Arc<dyn crate::ytm::http::YtmHttp>>,
    /// YouTube Music JS host requests waiting for the platform's answer.
    pub ytm_js_pending:
        HashMap<String, tokio::sync::oneshot::Sender<Result<crate::api::YtmJsAnswer, String>>>,
    pub engine: Option<Engine>,
    /// The session's scope (the account's) while a session is open.
    pub scope: Option<String>,
    /// The hosted coordinator's join key, with the address it is for.
    pub join_key: Option<crate::core::handlers::connect_auth::StoredJoinKey>,
    /// The Navidrome LAN key: the one derived for the account's scope and
    /// password, and the derivation running off the loop.
    pub lan_key: crate::core::handlers::connect_auth::LanKeyCache,
    pub queued_inputs: VecDeque<Input>,
    /// Effects the reducer reported for the local op being submitted.
    pub pending_effects: Option<Vec<crate::session::Effect>>,
    pub last_doc: Option<SessionDocument>,
    pub last_saved_queues: Vec<SavedQueue>,
    pub last_saved_deletions: SavedQueueDeletions,
    /// The signed-in account's song stash, tombstones included (`crate::stash`).
    pub stash: Vec<crate::api::StashEntry>,
    /// The last `TransportChanged`, `MediaSession` and `DevicesChanged`
    /// sent: one that would only repeat it is not sent (see
    /// [`Actor::emit_transport_state`]).
    pub emitted_transport: Option<TransportState>,
    pub emitted_media_session: Option<MediaSessionState>,
    pub emitted_devices: Option<Vec<DeviceInfo>>,
    /// Plays waiting for the session's scrobble verdict (mirrors the durable
    /// [`super::state::PendingScrobble`] records of the open scope).
    pub pending_submits: HashMap<(TrackRef, u64), super::state::PendingScrobble>,
    /// The shared play-log exchange with the current room.
    pub(crate) plays_sync: super::handlers::plays::PlaysSync,
    pub pending_cas: HashMap<String, PendingCas>,
    pub resume_undo: Option<(String, String)>,
    pub outbox_entries: HashMap<String, String>,

    pub playback: Playback,
    /// Song preview, separate from the transport. `None` when nothing is
    /// being previewed.
    pub preview: Option<super::state::PreviewSession>,
    /// Track summaries already read from the mirror, for the queue view
    /// (rebuilt on every queue change): see [`Actor::summaries`].
    pub summary_cache: Mutex<super::state::SummaryCache>,
    /// When the last skip (Next, Previous, a peer's queue jump) moved the
    /// current item: a skip soon after it is part of a burst, whose loads
    /// wait until the burst settles (see `Actor::defer_load`).
    pub last_skip_at: Option<f64>,
    /// The current local op is a skip (set around `local_op`).
    pub skip_op: bool,
    /// The settle deadline the pending-load timer was armed for.
    pub pending_load_timer: Option<f64>,
    /// The network the core acts on: the device's, or offline while offline
    /// mode is on (`Actor::effective_network`).
    pub network: Option<NetworkState>,
    /// The network as the platform last reported it (`SetNetworkState`).
    pub device_network: Option<NetworkState>,
    pub visible: bool,
    pub focused: bool,
    /// The jobs as the platform last heard of them, and progress held back
    /// since the time given while nothing is visible (`handlers::visibility`).
    pub shown_jobs: Vec<crate::api::Job>,
    pub held_jobs: Option<(f64, Vec<crate::api::Job>)>,
    /// The device's own power-save state (`SetPowerSave`).
    pub power_save: bool,
    /// Battery saver as engaged ([`crate::saver::resolve`]).
    pub battery_saver: crate::api::BatterySaver,
    pub selection: ActionTarget,
    pub sync_progress: Option<SyncProgress>,
    pub resume_offer: Option<ResumeOffer>,
    pub picker_open: bool,
    pub picker_targets: Vec<DeviceInfo>,
    pub media_art: Option<(String, u32, Option<String>)>,
    /// Track the last lyrics fetch was announced for (now-playing changes).
    pub lyrics_for: Option<TrackId>,
    /// Lyrics fetches running, by `(source, track)`.
    pub lyrics_inflight: HashMap<(ServerId, TrackId), LyricsInflight>,
    /// Live copy of `lyrics.external.enabled`, checked by in-flight lyrics
    /// tasks immediately before sending track metadata to LRCLIB.
    pub external_lyrics_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// The last lyrics fetch generation handed out.
    pub lyrics_generation: u64,
    /// Lyrics fetches that failed on the network, until when (ms) they are
    /// not tried again.
    pub lyrics_failed: HashMap<(ServerId, TrackId), f64>,
    /// The last lyrics fetch generation handed out when the lyrics cache was
    /// cleared: answers of fetches up to it are dropped.
    pub lyrics_cleared_at: Option<u64>,
    /// The server search still running: its sequence number (its
    /// `ServerSearch` carries it; callers may reuse a request id), request
    /// id, query and task.
    pub server_search: Option<(u64, String, String, tokio::task::AbortHandle)>,
    /// The last server search sequence number handed out.
    pub server_search_seq: u64,
    pub media_art_pending: Option<(String, u32)>,
    /// When an artwork ask last re-probed an unreachable account (ms).
    pub art_probe_at: f64,
    pub log_ring: VecDeque<String>,
    /// `Query::RoomDiagnostics` waiting for the room's answers.
    pub diagnostics_collections: Vec<(
        crate::connect::diagnostics::Collection,
        tokio::sync::oneshot::Sender<QueryResult>,
    )>,
    /// The newest room diagnostics collection the room answered (its final
    /// status and text), kept for a request the room turns away.
    pub last_room_diagnostics: Option<(RoomDiagnosticsStatus, String)>,
    /// Other devices' diagnostics requests waiting for the platform's bundle.
    pub diagnostics_answers: Vec<crate::core::handlers::diagnostics::PendingAnswer>,
    /// Save to Coordinator: the coordinator's grant and the upload.
    pub reports: crate::core::handlers::reports::ReportsState,

    pub startup: super::startup::Startup,
    pub started: bool,
    pub shutting_down: bool,
    pub in_flight: usize,
    pub flush_in_flight: bool,
    pub doc_dirty_since: Option<f64>,
    pub undo_dirty: bool,
    pub position_saved_at: f64,
    pub last_engine_tick: f64,
    pub last_outbox_retry: f64,
    pub last_sync_check: f64,
    pub last_meta_prune: f64,
    /// Artists whose cached top songs are being refreshed in the background
    /// (one `getTopSongs` at a time per artist, however often the page asks).
    pub top_songs_refreshing: HashSet<ArtistId>,
    /// Network answers to queries, shared by their askers; recent failures.
    pub net_fetches: Arc<crate::core::net_fetches::NetFetches>,
    /// Sources whose pins are being reconciled with a finished sync off the
    /// loop; `true`: another sync finished meanwhile, run once more.
    pub pin_reconciles: HashMap<String, bool>,
    /// Local ops issued from this device (undo labels).
    pub open_report: crate::db::OpenReport,
}

impl Actor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: CoreConfig,
        rt: tokio::runtime::Handle,
        tx: mpsc::UnboundedSender<ActorMsg>,
        sinks: Arc<Mutex<Vec<Arc<dyn EventSink>>>>,
        processed: Arc<AtomicU64>,
        tick_interval_ms: Arc<AtomicU64>,
        tick_wake: Arc<Notify>,
        deps: Deps,
    ) -> Result<Actor, CoreError> {
        let creation = Instant::now();
        let deferred = cfg.platform == Platform::Android;
        let data_dir = PathBuf::from(&cfg.data_dir);
        let cache_dir = PathBuf::from(&cfg.cache_dir);
        std::fs::create_dir_all(&data_dir).map_err(|e| CoreError::Other(e.to_string()))?;
        std::fs::create_dir_all(&cache_dir).map_err(|e| CoreError::Other(e.to_string()))?;
        let open = if deferred {
            Db::open_deferred
        } else {
            Db::open
        };
        let mut startup = super::startup::Startup::default();
        let db_start = Instant::now();
        let db = open(&data_dir.join("hocket.sqlite"), &data_dir.join("backups"))
            .map_err(|e| CoreError::Other(format!("open database: {e}")))?;
        startup.record("database_open", db_start);
        let open_report = db.open_report().clone();
        let clock = deps.clock.clone();
        let settings_store = DbSettingsStore {
            db: db.clone(),
            clock: clock.clone(),
        };
        // A settings document that does not parse is backed up verbatim
        // before defaults take its place; the platform gets an `Error` at
        // start and synced settings are not broadcast until a user edit.
        let (settings, settings_corrupt) = match settings_store.load() {
            Ok(Some(json)) => match Settings::from_json(&json) {
                Ok(s) => {
                    // An older document was migrated on load: keep the
                    // original, then persist the migrated one.
                    if let Some(v) = Settings::document_version(&json)
                        .filter(|v| *v < crate::settings::SETTINGS_DOC_VERSION)
                    {
                        let key = format!("settings.v{v}-backup");
                        match db.saved_state_set_raw(&key, &json, clock.as_ref()) {
                            Ok(()) => {
                                if let Err(e) = s.save(&settings_store) {
                                    tracing::warn!(error = %e, "saving migrated settings");
                                }
                            }
                            Err(e) => {
                                tracing::warn!(error = %e, "backing up settings before migrating")
                            }
                        }
                    }
                    (s, None)
                }
                Err(e) => {
                    let key = format!("settings.corrupt-{}", clock.now_ms() as i64);
                    let backed_up = db.saved_state_set_raw(&key, &json, clock.as_ref());
                    tracing::error!(error = %e, backup = %key, "settings document unreadable; starting from defaults");
                    let detail = match backed_up {
                        Ok(()) => format!("{e}; the original was kept as {key}"),
                        Err(b) => format!("{e}; backing up the original failed: {b}"),
                    };
                    (Settings::new(), Some(detail))
                }
            },
            Ok(None) => (Settings::new(), None),
            Err(e) => {
                tracing::error!(error = %e, "settings store unreadable; starting from defaults");
                (Settings::new(), Some(e.to_string()))
            }
        };
        let audio: AudioSettings = settings
            .get_typed(keys::AUDIO_SETTINGS)
            .unwrap_or_else(default_audio_settings);

        let mut registry = ActionRegistry::new(cfg.platform);
        load_registry_customisation(&mut registry, &settings);

        let jobs = JobQueue::new(db.clone(), clock.clone());
        let outbox = Outbox::new(db.clone(), clock.clone());
        let create_downloads = if deferred {
            Downloads::new_deferred
        } else {
            Downloads::new
        };
        let downloads_start = Instant::now();
        let downloads = create_downloads(
            db.clone(),
            clock.clone(),
            deps.storage.clone(),
            &data_dir,
            &cache_dir,
            cfg.platform,
        );
        startup.record("downloads_init", downloads_start);
        let offline_gate = crate::subsonic::transport::OfflineGate::new();
        let stream_reader = if cfg.platform == Platform::Coordinator {
            None
        } else {
            let upstream: Option<Arc<dyn super::stream_reader::StreamUpstream>> =
                match deps.stream_upstream.clone() {
                    Some(u) => Some(u),
                    None => match super::stream_reader::ReqwestUpstream::new() {
                        Ok(u) => Some(Arc::new(u)),
                        Err(e) => {
                            tracing::error!(error = %e, "stream reader http client");
                            None
                        }
                    },
                };
            let notify_tx = tx.clone();
            let notify: super::stream_reader::CacheNotify = Arc::new(move |tracks| {
                let _ = notify_tx.send(ActorMsg::Internal(Internal::StreamCacheChanged { tracks }));
            });
            downloads.set_change_notify(notify.clone());
            upstream.map(|u| {
                let u: Arc<dyn super::stream_reader::StreamUpstream> = Arc::new(
                    super::stream_reader::GatedUpstream::new(u, offline_gate.clone()),
                );
                super::stream_reader::StreamReader::new(downloads.clone(), clock.clone(), u, notify)
            })
        };
        let caches = Caches::new(db.clone(), clock.clone(), &cache_dir);
        let seed = deps.seed.unwrap_or_else(|| db.random_seed().unsigned_abs());
        let entropy: Arc<dyn Entropy> = match deps.seed {
            Some(s) => Arc::new(DeterministicEntropy::new(s)),
            None => Arc::new(SystemEntropy),
        };
        let autoplay_settings = settings
            .get_typed(keys::AUTOPLAY_SETTINGS)
            .unwrap_or_else(crate::autoplay::default_settings);
        let mut autoplay = AutoplayEngine::new(autoplay_settings, seed);
        if let Ok(Some(ids)) = db.saved_state_get::<Vec<TrackId>>("autoplay:exclusion") {
            autoplay.restore_exclusion(ids);
        }

        let (backend, backend_poll, external): (
            Arc<dyn PlaybackBackend>,
            Option<PollFn>,
            Option<Arc<ExternalBackend>>,
        ) = match deps.backend {
            BackendChoice::Provided {
                backend,
                sink: _,
                poll,
            } => (backend, poll, None),
            BackendChoice::Auto => {
                let report_tx = tx.clone();
                let sink: crate::audio::backend::ReportSink = Arc::new(move |r: BackendReport| {
                    let _ = report_tx.send(ActorMsg::Internal(Internal::Backend(r)));
                });
                match cfg.audio {
                    AudioMode::External => {
                        let cmd_tx = tx.clone();
                        let commands: crate::audio::external::CommandSink =
                            Arc::new(move |c: BackendCommand| {
                                let _ =
                                    cmd_tx.send(ActorMsg::Internal(Internal::BackendCommand(c)));
                            });
                        let ext = Arc::new(ExternalBackend::new(commands, sink));
                        (ext.clone() as Arc<dyn PlaybackBackend>, None, Some(ext))
                    }
                    AudioMode::Native => (
                        native_backend(
                            &rt,
                            &audio,
                            sink,
                            stream_reader.clone(),
                            offline_gate.clone(),
                        ),
                        None,
                        None,
                    ),
                    AudioMode::None => (Arc::new(NullBackend::new()), None, None),
                }
            }
        };
        // Every command the player is given is logged on its way (debug).
        let backend: Arc<dyn PlaybackBackend> =
            Arc::new(crate::audio::logged::LoggedBackend::new(backend));

        let core_stream = cfg.audio == AudioMode::Native;
        let volume = saved_volume(&db, clock.as_ref());
        let renderer_formats = db
            .saved_state_get(crate::downloads::receivers::STATE_KEY)
            .ok()
            .flatten()
            .unwrap_or_default();
        let muted = db
            .saved_state_get::<bool>(MUTED_KEY)
            .ok()
            .flatten()
            .unwrap_or(false);
        let external_lyrics_enabled = Arc::new(std::sync::atomic::AtomicBool::new(
            settings.get_bool(crate::settings::keys::LYRICS_EXTERNAL_ENABLED),
        ));
        let now = clock.now_ms();
        let reader = db.reader();
        let mut actor = Actor {
            cfg,
            clock: clock.clone(),
            rt,
            tx,
            sinks,
            processed,
            tick_interval_ms,
            tick_wake,
            db,
            reader,
            settings,
            settings_store,
            settings_corrupt,
            finished_downloads: Default::default(),
            download_progress: Default::default(),
            registry,
            undo: UndoStack::new("", crate::undo::DEFAULT_MAX_BYTES),
            jobs,
            outbox,
            downloads,
            stream_reader,
            core_stream,
            renderer: None,
            renderer_formats,
            remote: Default::default(),
            prefetch: Default::default(),
            analysis: Default::default(),
            share: Default::default(),
            mix_order: Default::default(),
            mix_log: Default::default(),
            prime: Default::default(),
            cache: Default::default(),
            caches,
            offline_gate,
            scrobbler: Scrobbler::new(clock.clone()),
            sleep: SleepTimerMachine::new(clock.clone()),
            autoplay: Some(Box::new(autoplay)),
            autoplay_generation: 0,
            autoplay_wanted: false,
            autoplay_advance: false,
            autoplay_prefetched: None,
            autoplay_inflight: None,
            reducer_override: deps.reducer.clone(),
            entropy,
            backend,
            backend_poll,
            external,
            audio,
            output_devices: vec![],
            io: deps.io,
            peer_ids: Arc::new(PeerIds::default()),
            conns: HashMap::new(),
            listener_port: None,
            listener_stop: None,
            connect_task: None,
            connect_ids_used: 0,
            discovery: None,
            lan_adverts: HashMap::new(),
            lyrics_http: deps.lyrics_http,
            account: None,
            pending_account: None,
            probe_attempts: 0,
            pending_ytm_sign_in: None,
            ytm_sign_in_attempts: 0,
            ytm_js_pending: HashMap::new(),
            ytm_http: deps.ytm_http.clone(),
            live_home: Arc::default(),
            live_home_fetching: Arc::default(),
            engine: None,
            scope: None,
            join_key: None,
            lan_key: Default::default(),
            queued_inputs: VecDeque::new(),
            pending_effects: None,
            last_doc: None,
            last_saved_queues: vec![],
            last_saved_deletions: Default::default(),
            stash: vec![],
            emitted_transport: None,
            emitted_media_session: None,
            emitted_devices: None,
            pending_submits: HashMap::new(),
            plays_sync: Default::default(),
            pending_cas: HashMap::new(),
            resume_undo: None,
            outbox_entries: HashMap::new(),
            playback: Playback {
                volume,
                muted,
                ..Default::default()
            },
            preview: None,
            summary_cache: Mutex::new(Default::default()),
            last_skip_at: None,
            skip_op: false,
            pending_load_timer: None,
            network: None,
            device_network: None,
            visible: true,
            focused: true,
            shown_jobs: vec![],
            held_jobs: None,
            power_save: false,
            battery_saver: crate::api::BatterySaver::default(),
            selection: ActionTarget::None,
            sync_progress: None,
            resume_offer: None,
            picker_open: false,
            picker_targets: vec![],
            media_art: None,
            lyrics_for: None,
            lyrics_inflight: HashMap::new(),
            external_lyrics_enabled,
            lyrics_generation: 0,
            lyrics_failed: HashMap::new(),
            lyrics_cleared_at: None,
            server_search: None,
            server_search_seq: 0,
            media_art_pending: None,
            art_probe_at: f64::NEG_INFINITY,
            log_ring: VecDeque::new(),
            diagnostics_collections: vec![],
            last_room_diagnostics: None,
            diagnostics_answers: vec![],
            reports: Default::default(),
            startup,
            started: false,
            shutting_down: false,
            in_flight: 0,
            flush_in_flight: false,
            doc_dirty_since: None,
            undo_dirty: false,
            position_saved_at: now,
            last_engine_tick: 0.0,
            last_outbox_retry: now,
            last_sync_check: 0.0,
            last_meta_prune: now,
            top_songs_refreshing: HashSet::new(),
            net_fetches: crate::core::net_fetches::NetFetches::new(clock.clone()),
            pin_reconciles: HashMap::new(),
            open_report,
        };
        actor.undo = UndoStack::new(actor.cfg.device_id.clone(), crate::undo::DEFAULT_MAX_BYTES);
        actor.apply_storage_settings();
        actor.apply_transcoding_settings();
        // Offline mode left on is in force before the platform reports a network.
        actor.apply_network();
        // A level chosen earlier is in force from the start (no event yet: nothing listens).
        actor.battery_saver = crate::saver::resolve(
            crate::saver::parse_level(&actor.settings.get(crate::settings::keys::BATTERY_LEVEL))
                .unwrap_or(crate::api::SaverLevel::Off),
            crate::api::SaverLevel::Off,
            false,
            false,
            &crate::saver::parse_custom(&actor.settings.get(crate::settings::keys::BATTERY_CUSTOM)),
        );
        crate::devlog::set_detailed(actor.settings.get_bool(keys::DEVELOPER_MODE));
        if let Some(preset) = deps.server {
            actor.attach_preset_server(preset);
        }
        actor.startup.record("core_create_total", creation);
        Ok(actor)
    }

    // -- loop -----------------------------------------------------------------

    pub async fn run(mut self, mut rx: mpsc::UnboundedReceiver<ActorMsg>) {
        // Shutdown acknowledgements, signalled after the flush.
        let mut acks: Vec<tokio::sync::oneshot::Sender<()>> = Vec::new();
        while let Some(msg) = rx.recv().await {
            let stop = self.handle_msg(msg, &mut acks);
            if !stop && self.started {
                self.update_tick_interval();
            }
            self.processed.fetch_add(1, Ordering::SeqCst);
            if stop {
                break;
            }
        }
        self.shutdown();
        // Anything queued behind the shutdown is dropped; further shutdown
        // requests are acknowledged too, since the flush has happened.
        rx.close();
        while let Ok(msg) = rx.try_recv() {
            if let ActorMsg::Shutdown(ack) = msg {
                acks.push(ack);
            }
        }
        for ack in acks {
            let _ = ack.send(());
        }
    }

    fn handle_msg(
        &mut self,
        msg: ActorMsg,
        acks: &mut Vec<tokio::sync::oneshot::Sender<()>>,
    ) -> bool {
        match msg {
            ActorMsg::Command(Command::Shutdown, _) => {
                self.shutting_down = true;
                return true;
            }
            ActorMsg::Shutdown(ack) => {
                self.shutting_down = true;
                acks.push(ack);
                return true;
            }
            ActorMsg::Command(cmd, queued) => {
                if matches!(cmd, Command::TogglePlay)
                    && !self
                        .startup
                        .timings
                        .iter()
                        .any(|(name, _)| *name == "first_toggle_queue")
                {
                    self.startup.record("first_toggle_queue", queued);
                }
                self.handle_command(cmd);
            }
            ActorMsg::Query(q, reply) => self.answer_query(q, reply),
            ActorMsg::Internal(i) => self.handle_internal(i),
        }
        false
    }

    pub(crate) fn handle_internal(&mut self, internal: Internal) {
        match internal {
            Internal::Tick => self.on_tick(),
            Internal::StartupMaintenance {
                epoch,
                files,
                cache,
                timings,
            } => {
                self.startup.timings.extend(timings);
                if epoch == self.db.account_epoch() {
                    self.finish_download_reconcile(files);
                    match cache {
                        Ok(changed) if !changed.is_empty() => self.on_stream_cache_changed(changed),
                        Ok(_) => {}
                        Err(e) => self.log("warn", format!("stream cache reconcile: {e}")),
                    }
                }
            }
            Internal::LanKeyDerived {
                scope,
                password_hash,
                psk,
            } => self.on_lan_key_derived(scope, password_hash, psk),
            Internal::Backend(report) => self.on_backend_report(report),
            Internal::PendingLoadDue => self.on_pending_load_due(),
            Internal::BackendCommand(command) => self.emit(Event::Backend { command }),
            Internal::Jobs(ev) => match ev {
                QueueEvent::JobsChanged(jobs) => {
                    self.on_jobs_changed(&jobs);
                    self.emit_jobs_changed(jobs);
                }
                QueueEvent::ProblemsChanged(problems) => {
                    self.emit(Event::ProblemsChanged { problems })
                }
            },
            Internal::SyncProgress(p) => self.on_sync_progress(p),
            Internal::Probed {
                account_id,
                attempt,
                result,
            } => self.on_probed(account_id, attempt, result),
            Internal::YtmProbed {
                attempt,
                cookies,
                js_host,
                result,
            } => self.on_ytm_probed(attempt, cookies, js_host, result),
            Internal::YtmJs { request, reply } => self.on_ytm_js(request, reply),
            Internal::YtmVisitor { visitor } => self.on_ytm_visitor(visitor),
            Internal::RemoteStreamResolved {
                source,
                track_id,
                error,
            } => self.on_remote_stream_resolved(source, track_id, error),
            Internal::LiveHomeFetched { account_id } => self.on_live_home_fetched(account_id),
            Internal::Connected {
                attempt_id,
                peer,
                url,
                tx,
            } => {
                self.conns.insert(peer.clone(), tx);
                self.engine_input(Input::Connected {
                    attempt_id,
                    peer,
                    url,
                });
            }
            Internal::ConnectFailed { attempt_id, error } => {
                self.engine_input(Input::ConnectFailed { attempt_id, error });
            }
            Internal::WireIn { peer, msg } => self.engine_input(Input::WireIn { peer, msg }),
            Internal::Disconnected { peer } => {
                self.conns.remove(&peer);
                self.engine_input(Input::Disconnected { peer });
            }
            Internal::ListenerStarted { port } => {
                self.listener_port = Some(port);
                self.engine_input(Input::ListenerStarted { port });
            }
            Internal::ListenerFailed { error } => {
                self.log("warn", format!("LAN listener failed: {error}"));
                self.listener_port = None;
                self.engine_input(Input::ListenerStopped);
            }
            Internal::PeerAccepted { peer, tx } => {
                self.conns.insert(peer.clone(), tx);
                self.engine_input(Input::PeerConnected { peer });
            }
            Internal::Discovery(ev) => match ev {
                crate::connect::discovery::DiscoveryEvent::Found(a) => {
                    if a.device_id != self.cfg.device_id {
                        self.lan_adverts.insert(a.device_id.clone(), a.clone());
                        self.engine_input(Input::PeerDiscovered(a));
                    }
                }
                crate::connect::discovery::DiscoveryEvent::Lost { device_id } => {
                    self.lan_adverts.remove(&device_id);
                    self.engine_input(Input::PeerLost { device_id });
                }
            },
            Internal::Autoplay {
                engine,
                picks,
                generation,
                offline_top_up,
            } => self.on_autoplay_picks(engine, picks, generation, offline_top_up),
            Internal::ServerSearch { seq, results } => self.on_server_search(seq, results),
            Internal::LyricsFetched {
                server_id,
                track_id,
                lyrics,
                announce,
                failed,
                refresh,
                same,
                forced,
                checked_external,
                generation,
            } => self.on_lyrics_fetched(
                server_id,
                track_id,
                lyrics,
                super::handlers::library::LyricsOutcome {
                    announce,
                    failed,
                    refresh,
                    same,
                    forced,
                    checked_external,
                },
                generation,
            ),
            Internal::ExternalInfoRefreshed { server_id, id } => {
                self.on_external_info_refreshed(server_id, id)
            }
            Internal::TopSongsRefreshed {
                server_id,
                artist_id,
                changed,
            } => self.on_top_songs_refreshed(server_id, artist_id, changed),
            Internal::Artwork { id, size, path } => self.on_artwork(id, size, path),
            Internal::OutboxFlushed { report } => self.on_outbox_flushed(report),
            Internal::CasResult { entry_id, result } => self.on_cas_result(entry_id, result),
            Internal::NspWritten {
                filter_id,
                document,
                path,
                error,
            } => {
                if let Some(e) = error {
                    self.toast_error(format!("Couldn't export: {e}"));
                } else {
                    self.emit(Event::NspExported {
                        filter_id,
                        document,
                        path,
                    });
                }
            }
            Internal::PlaylistCreated { server_id } => {
                self.emit(Event::LibraryChanged {
                    server_id,
                    tables: vec!["playlists".into()],
                    ids: vec![],
                });
            }
            Internal::PlaylistRefreshed { playlist } => {
                let id = playlist.id.clone();
                if let Err(e) = self.db.upsert_playlists(std::slice::from_ref(&playlist), 0) {
                    tracing::warn!(error = %e, "playlist refresh");
                    return;
                }
                self.emit(Event::LibraryChanged {
                    server_id: playlist.server_id,
                    tables: vec!["playlists".into()],
                    ids: vec![id],
                });
            }
            Internal::Toast { message, kind } => match kind {
                ToastKind::Info => self.toast(message, None),
                ToastKind::Error => self.toast_error(message),
            },
            Internal::StreamCacheChanged { tracks } => self.on_stream_cache_changed(tracks),
            Internal::PrefetchDone {
                track_id,
                generation,
                outcome,
            } => self.on_prefetch_done(track_id, generation, outcome),
            Internal::AnalysisDone {
                server_id,
                track_id,
                result,
            } => self.on_analysis_done(server_id, track_id, result),
            Internal::SkipOffline { key } => self.on_skip_offline(key),
            Internal::ClearOfflineSkips => self.clear_offline_skips(),
            Internal::OrderForMix => self.order_for_mix(),
            Internal::RetryOfflineClear => self.run_offline_clear(false),
            Internal::PrimeDone { generation } => self.on_prime_done(generation),
            Internal::ReportUpload(msg) => self.on_report_upload(msg),
            #[cfg(any(feature = "sim", test))]
            Internal::ReportGrant(grant) => self.reports.grant = Some(grant),
            Internal::CatalogueFallback {
                id,
                want,
                fallback,
                reply,
            } => self.on_catalogue_fallback(id, want, fallback, reply),
            Internal::LocalSavedApplied(done) => self.on_local_saved_applied(done),
            Internal::PinsReconciled {
                source,
                epoch,
                done,
            } => self.on_pins_reconciled(source, epoch, done),
            Internal::TaskDone => {
                self.in_flight = self.in_flight.saturating_sub(1);
            }
            Internal::Barrier(reply) => {
                let busy = self.in_flight > 0
                    || self.flush_in_flight
                    || self.jobs_busy()
                    || self.downloads.housework_pending();
                let _ = reply.send(busy);
            }
            #[cfg(feature = "sim")]
            Internal::HoldDbWriter { ms, held } => {
                let db = self.db.clone();
                std::thread::spawn(move || {
                    let _writer = db.lock();
                    let _ = held.send(());
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                });
            }
            #[cfg(feature = "sim")]
            Internal::EngineSlowSync(reply) => {
                let _ = reply.send(self.engine.as_ref().map(|e| e.slow_sync()));
            }
        }
    }

    fn jobs_busy(&self) -> bool {
        self.jobs
            .jobs()
            .map(|j| {
                j.iter().any(|j| {
                    j.state == JobState::Running
                        || (j.state == JobState::Queued && j.waiting.is_none())
                })
            })
            .unwrap_or(false)
    }

    /// Spawn a short task and count it (tests wait for it in `settle`).
    /// `TaskDone` is sent from a drop guard, so a task that panics still
    /// decrements `in_flight`.
    pub(crate) fn spawn<F>(&mut self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.spawn_abortable(fut);
    }

    /// [`spawn`](Self::spawn), keeping a handle to stop the task (its drop
    /// guard still counts it done).
    pub(crate) fn spawn_abortable<F>(&mut self, fut: F) -> tokio::task::AbortHandle
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.in_flight += 1;
        let guard = TaskDoneGuard(self.tx.clone());
        self.rt
            .spawn(async move {
                let _guard = guard;
                fut.await;
            })
            .abort_handle()
    }

    // -- start / shutdown -------------------------------------------------------

    pub(crate) fn start(&mut self) {
        if self.started {
            self.emit_everything(false);
            return;
        }
        self.started = true;
        let start = Instant::now();
        if self.cfg.platform == Platform::Android {
            self.startup.defer(self.now());
        }
        if let Some(detail) = self.settings_corrupt.clone() {
            self.error(
                ErrorKind::Storage,
                "Settings could not be read; defaults are in effect",
                Some(detail),
            );
        }
        if self.cfg.coordinator_listen.is_some() {
            // The hosted coordinator role is served by `hocket-coordinator`,
            // which drives the same `connect::Room`; a core in this mode only
            // holds session state and never touches audio or credentials.
            self.log(
                "info",
                "coordinator mode: no audio, no credentials, room served by hocket-coordinator",
            );
        }
        // The account (metadata only; credentials arrive with SignIn).
        let loaded = match self.db.account() {
            Ok(Some(info)) if self.account.is_none() => {
                self.account = Some(AccountState::new(info));
                true
            }
            Ok(_) => true,
            Err(e) => {
                self.error(ErrorKind::Storage, "load account", Some(e.to_string()));
                false
            }
        };
        // Files of accounts no longer here (dropped when the install went
        // down to one account, or logged out of before a crash) go.
        if loaded && self.cfg.coordinator_listen.is_none() {
            let keep: Vec<String> = self
                .account
                .iter()
                .flat_map(|a| [a.info.id.clone(), a.info.source.clone()])
                .collect();
            let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
            self.downloads.remove_foreign_files(&keep);
            self.caches.remove_foreign_images(&keep);
            if self
                .jobs
                .has_active(JobKind::ArtworkPrefetch)
                .unwrap_or(false)
            {
                if let Some(source) = self.account_source() {
                    if let Err(e) = self.caches.sweep_interrupted_artwork(&source) {
                        self.log("warn", format!("recovering artwork refresh: {e}"));
                    }
                }
            }
            // A logout's files, moved aside, that weren't deleted yet.
            self.sweep_trash();
        }
        self.load_join_key();
        // State kept per session scope by older versions (a version-10
        // database, the identity system) belongs to the account's session:
        // move it there, once, and carry the coordinator over.
        let scope = self
            .account
            .as_ref()
            .map(|a| crate::core::handlers::connect_auth::account_scope(&a.info));
        if let Some(scope) = &scope {
            crate::db::restore_v10::finish(&self.db, scope, self.clock.as_ref());
        }
        let pinned = crate::core::handlers::connect_auth::migrate_identity_state(
            &self.db,
            scope.as_deref(),
            self.clock.as_ref(),
        );
        let key = crate::settings::keys::CONNECT_COORDINATOR_URL;
        if let (Some(url), None) = (pinned, self.settings.get_string(key)) {
            self.log(
                "info",
                "carried the coordinator address over from the old identity",
            );
            self.set_setting_value(key, serde_json::Value::String(url));
        }
        self.startup.record("account_restore", start);
        let session_start = Instant::now();
        if self.engine.is_none() {
            self.open_session();
        }
        self.startup.record("session_restore", session_start);
        let jobs_start = Instant::now();
        // Jobs and outbox.
        self.register_job_runners();
        if let Err(e) = self.jobs.recover() {
            self.error(ErrorKind::Storage, "job recovery", Some(e.to_string()));
        }
        if let Err(e) = self.outbox.recover() {
            self.error(ErrorKind::Storage, "outbox recovery", Some(e.to_string()));
        }
        let tx = self.tx.clone();
        self.remember_finished_refreshes();
        self.jobs.on_change(move |ev| {
            let _ = tx.send(ActorMsg::Internal(Internal::Jobs(ev)));
        });
        self.jobs.start(&self.rt);
        // An account signed in reachable before the start (no probe to
        // answer): its failed downloads are tried again.
        self.retry_all_failed_downloads();
        self.apply_audio_to_backend();
        if let Err(e) = self.backend.set_volume(self.effective_volume()) {
            self.log("debug", format!("set_volume: {e}"));
        }
        self.output_devices = self.backend.output_devices();
        self.restore_report_upload();
        self.startup.record("jobs_and_backend", jobs_start);
        self.emit_everything(true);
        if self.cfg.platform != Platform::Android {
            self.reconcile_downloads();
        }
        // Kick the connect tier selection, library sync and the outbox.
        self.engine_input(Input::Tick);
        self.last_engine_tick = self.now();
        self.maybe_start_sync_on_launch();
        self.schedule_flush();
        // The local saved list on the mirror before any sign-in: an
        // anonymous account has no sync to do it.
        if !self.local_saved_sources().is_empty() {
            self.apply_local_saved();
        }
        self.startup.record("start_total", start);
    }

    fn shutdown(&mut self) {
        self.flush_persistence(true);
        self.save_position();
        if let Err(e) = self.settings.save(&self.settings_store) {
            tracing::warn!(error = %e, "settings save on shutdown");
        }
        if let Some(a) = &self.autoplay {
            let _ = self.db.saved_state_set(
                "autoplay:exclusion",
                &a.exclusion_ids(),
                self.clock.as_ref(),
            );
        }
        if let Some(d) = &mut self.discovery {
            d.stop();
        }
        if let Some(stop) = self.listener_stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.connect_task.take() {
            task.abort();
        }
        let _ = self.backend.stop();
        self.cancel_prefetch();
        self.cancel_prime();
        // An upload still running carries on from `job.json` next time.
        self.reports.abort();
        if let Some(r) = &self.stream_reader {
            r.stop();
        }
        self.downloads.save_traffic();
        if self.cfg.platform == Platform::Android {
            self.downloads.stop_startup_maintenance();
        }
        if let Err(e) = self.db.checkpoint_and_optimize() {
            tracing::warn!(error = %e, "wal checkpoint on shutdown");
        }
        tracing::info!("core stopped");
    }

    /// Emit `Started` (once) or `Snapshot` (replay), followed only by state not
    /// carried in `Snapshot` itself. Every client's `applySnapshot` reads
    /// account, session, queue, transport, settings, devices, jobs, network,
    /// battery saver, media session, etc. directly from the snapshot, so
    /// re-emitting ~100 redundant `*Changed` events (including 80+ individual
    /// `SettingChanged`) only duplicated serialization and UI churn.
    pub(crate) fn emit_everything(&mut self, first: bool) {
        let start = Instant::now();
        let snapshot = self.snapshot();
        self.emitted_transport = Some(snapshot.transport.clone());
        self.held_jobs = None;
        self.shown_jobs = snapshot.jobs.clone();
        self.emitted_devices = Some(snapshot.devices.clone());
        self.emitted_media_session = Some(snapshot.media_session.clone());
        let visible_saved_queues = snapshot
            .session
            .as_ref()
            .map(|d| self.visible_of(&d.saved_queues))
            .unwrap_or_default();
        if first {
            self.emit(Event::Started { snapshot });
            self.startup.record("snapshot_delivery", start);
        } else {
            self.emit(Event::Snapshot { snapshot });
        }
        self.emit(Event::SavedQueuesChanged {
            queues: visible_saved_queues,
        });
        self.emit_stash();
        self.emit_album_resumes();
        self.emit(Event::HandoffPickerChanged {
            open: self.picker_open,
            targets: self.picker_targets.clone(),
        });
        self.emit_download_summaries();
        let filters = self.filters();
        self.emit(Event::FiltersChanged { filters });
        self.emit(Event::OutputDevicesChanged {
            devices: self.output_devices.clone(),
        });
        self.emit(Event::ReportUploadChanged {
            status: self.reports.status.clone(),
        });
        let shortcuts = self.registry.shortcuts();
        self.emit(Event::ShortcutsChanged { shortcuts });
        for surface in crate::actions::Surface::ALL {
            self.emit(Event::ActionsChanged {
                surface: surface.as_str().into(),
            });
        }
        self.emit_preview();
        if first {
            self.startup.record("snapshot_and_extras", start);
        }
    }

    // -- tick -----------------------------------------------------------------

    /// Pick the coarsest tick interval that still serves every active timer.
    /// Steady-state playback only needs 1 s (4× fewer CPU wakeups than 250 ms),
    /// and a backgrounded paused Android app drops to 5 s.
    fn update_tick_interval(&self) {
        let need_hot = self.playback.buffering
            || self.pending_load_timer.is_some()
            || self.doc_dirty_since.is_some()
            || self.playback.adopted_at.is_some()
            || self.playback.transition.is_some()
            || self.playback.remote_volume_hold.is_some()
            || self.preview.as_ref().is_some_and(|p| p.playing)
            || self.sleep.remaining_ms().is_some_and(|r| r <= 12_000.0);
        let next = if need_hot {
            HOT_TICK_MS
        } else if matches!(self.cfg.platform, Platform::Android)
            && !self.visible
            && !self.playback.playing
            && self.preview.is_none()
            && !self.sleep.is_active()
            && self.held_jobs.is_none()
            && self
                .shown_jobs
                .iter()
                .all(|j| !matches!(j.state, JobState::Running | JobState::Queued))
        {
            IDLE_BG_TICK_MS
        } else {
            STEADY_TICK_MS
        };
        let prev = self.tick_interval_ms.swap(next, Ordering::Relaxed);
        if next < prev {
            self.tick_wake.notify_one();
        }
    }

    fn on_tick(&mut self) {
        let now = self.now();
        if self.startup.due(now) {
            self.start_maintenance();
        }
        // Virtual-time backends emit what fell due.
        if let Some(poll) = self.backend_poll.clone() {
            for r in poll() {
                // The sink already delivered these onto the channel in
                // production; the scripted backend also returns them, so the
                // poll path delivers directly to keep the order tight.
                let _ = r;
            }
        }
        if !self.started {
            return;
        }
        self.check_preview_handoff();
        if now - self.last_engine_tick >= ENGINE_TICK_MS - 1.0 {
            self.last_engine_tick = now;
            self.engine_input(Input::Tick);
        }
        self.diagnostics_tick(now);
        self.flush_held_jobs(false);
        self.prefetch_tick(now);
        self.analysis_tick(now);
        self.flush_pending_load(false);
        self.playback_tick(now);
        self.remote_volume_tick(now);
        self.prime_next();
        self.cache_tick(now);
        // Sleep timer.
        let action = self.sleep.tick();
        self.apply_sleep_action(action);
        // Persistence.
        self.flush_persistence(false);
        if self.playback.playing && now - self.position_saved_at >= POSITION_HEARTBEAT_MS {
            self.save_position();
        }
        // Outbox retry.
        if now - self.last_outbox_retry >= OUTBOX_RETRY_MS {
            self.last_outbox_retry = now;
            if self.outbox.pending_count().unwrap_or(0) > 0 {
                self.schedule_flush();
            }
        }
        // Library sync timer (checked once a minute).
        if now - self.last_sync_check >= 60_000.0 {
            self.last_sync_check = now;
            self.maybe_start_sync(false, false);
        }
        // Housekeeping.
        if now - self.last_meta_prune >= 3_600_000.0 {
            self.last_meta_prune = now;
            self.housekeeping();
        }
        self.update_tick_interval();
    }

    /// Hourly: prune cache metadata, finished outbox entries and terminal
    /// jobs so the database does not grow with listening history.
    pub(crate) fn housekeeping(&mut self) {
        if let Err(e) = self.caches.meta_prune() {
            self.log("warn", format!("cache prune: {e}"));
        }
        if let Err(e) = self.outbox.prune(OUTBOX_RETENTION) {
            self.log("warn", format!("outbox prune: {e}"));
        }
        if let Err(e) = self.jobs.prune() {
            self.log("warn", format!("job prune: {e}"));
        }
        // The OS may have cleared cache files behind our back.
        match self.downloads.reconcile_stream_cache() {
            Ok(changed) if !changed.is_empty() => self.on_stream_cache_changed(changed),
            Ok(_) => {}
            Err(e) => self.log("warn", format!("stream cache reconcile: {e}")),
        }
        // ...and downloaded files too: they go back to wanted and are fetched again.
        self.reconcile_downloads();
        self.downloads.save_traffic();
        if let Err(e) = self.db.checkpoint_and_optimize() {
            self.log("warn", format!("wal checkpoint: {e}"));
        }
    }

    /// Pinned files missing from disk: mark them wanted again, queue their
    /// fetch and tell the UI they are no longer downloaded.
    pub(crate) fn reconcile_downloads(&mut self) {
        let result = self
            .downloads
            .reconcile_downloads()
            .map_err(|e| e.to_string());
        self.finish_download_reconcile(result);
    }

    fn finish_download_reconcile(
        &mut self,
        result: Result<(Vec<crate::downloads::TrackKey>, Vec<crate::jobs::JobSpec>), String>,
    ) {
        match result {
            Ok((lost, specs)) if !lost.is_empty() => {
                self.log(
                    "warn",
                    format!("{} downloaded file(s) missing; fetching again", lost.len()),
                );
                for spec in specs {
                    if let Err(e) = self.jobs.submit(spec) {
                        self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                    }
                }
                self.on_stream_cache_changed(lost);
                let pins = self.pins();
                self.emit(Event::PinsChanged { pins });
            }
            Ok(_) => {}
            Err(e) => self.log("warn", format!("downloads reconcile: {e}")),
        }
    }

    // -- persistence ----------------------------------------------------------

    pub(crate) fn undo_changed(&mut self) {
        self.undo_dirty = true;
        self.mark_doc_dirty();
        self.emit(Event::UndoChanged {
            state: self.undo.state(),
        });
    }

    pub(crate) fn mark_doc_dirty(&mut self) {
        if self.doc_dirty_since.is_none() {
            self.doc_dirty_since = Some(self.now());
        }
    }

    pub(crate) fn flush_persistence(&mut self, force: bool) {
        let Some(since) = self.doc_dirty_since else {
            return;
        };
        if !force && self.now() - since < DOC_SAVE_DEBOUNCE_MS {
            return;
        }
        self.doc_dirty_since = None;
        let Some(engine) = &self.engine else { return };
        let Some(scope) = self.scope.clone() else {
            return;
        };
        let sync_base = engine.sync_base().cloned();
        let doc_json = match crate::session::save(engine.document()) {
            Ok(json) => json,
            Err(e) => {
                self.error(
                    ErrorKind::Internal,
                    "serialise session",
                    Some(e.to_string()),
                );
                return;
            }
        };
        let state = PersistedConnectState {
            sync_base,
            known_scrobbled: engine.known_scrobbled(),
        };
        let state_json = match serde_json::to_string(&state) {
            Ok(j) => j,
            Err(e) => {
                self.error(
                    ErrorKind::Internal,
                    "serialise connect state",
                    Some(e.to_string()),
                );
                return;
            }
        };
        let undo_json = if self.undo_dirty {
            match serde_json::to_string(&(&engine.document().session_id, &self.undo)) {
                Ok(json) => Some(json),
                Err(e) => {
                    self.error(
                        ErrorKind::Internal,
                        "serialise history",
                        Some(e.to_string()),
                    );
                    return;
                }
            }
        } else {
            None
        };
        // One transaction: the document and the sync base it was classified
        // against are never seen apart after a crash.
        let now = self.now();
        let r = self.db.with_tx(|tx| {
            for (key, json) in [
                (format!("session:{scope}"), &doc_json),
                (format!("connect:{scope}"), &state_json),
            ].into_iter().chain(undo_json.as_ref().map(|json| (format!("undo:{scope}"), json))) {
                tx.execute(
                    "INSERT INTO saved_state(key, json, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
                    rusqlite::params![key, json, now],
                )?;
            }
            Ok(())
        });
        if let Err(e) = r {
            self.error(ErrorKind::Storage, "save session", Some(e.to_string()));
            self.mark_doc_dirty();
        } else {
            self.undo_dirty = false;
        }
    }

    pub(crate) fn save_position(&mut self) {
        self.position_saved_at = self.now();
        let Some(scope) = self.scope.clone() else {
            return;
        };
        let pos = SavedPosition {
            key: self.playback.doc_key.clone(),
            position_ms: self.playback.position_now(self.now()),
        };
        if let Err(e) =
            self.db
                .saved_state_set(&format!("position:{scope}"), &pos, self.clock.as_ref())
        {
            self.log("warn", format!("save position: {e}"));
        }
    }

    pub(crate) fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&self.settings_store) {
            self.error(ErrorKind::Storage, "save settings", Some(e.to_string()));
        }
    }

    // -- helpers --------------------------------------------------------------

    pub(crate) fn now(&self) -> f64 {
        self.clock.now_ms()
    }

    pub(crate) fn session_now(&self) -> f64 {
        self.engine
            .as_ref()
            .map(|e| e.now_session_ms())
            .unwrap_or_else(|| self.now())
    }

    pub(crate) fn emit(&self, event: Event) {
        super::fanout_event(&self.sinks.lock(), event);
    }

    /// Into the recent-log ring (diagnostics) only; [`Self::log`] also traces.
    pub(crate) fn push_log_ring(&mut self, level: &str, message: impl AsRef<str>) {
        self.log_ring
            .push_back(format!("[{:.0}] {level}: {}", self.now(), message.as_ref()));
        while self.log_ring.len() > LOG_RING {
            self.log_ring.pop_front();
        }
    }

    pub(crate) fn log(&mut self, level: &str, message: impl Into<String>) {
        let message = message.into();
        match level {
            "error" => tracing::error!(target: "hocket_core", "{message}"),
            "warn" => tracing::warn!(target: "hocket_core", "{message}"),
            "info" => tracing::info!(target: "hocket_core", "{message}"),
            _ => tracing::debug!(target: "hocket_core", "{message}"),
        }
        self.push_log_ring(level, &message);
        if level == "error" || level == "warn" {
            self.emit(Event::Log {
                level: level.into(),
                target: "hocket_core".into(),
                message,
            });
        }
    }

    pub(crate) fn error(&mut self, kind: ErrorKind, message: &str, detail: Option<String>) {
        self.log(
            "error",
            format!("{message}: {}", detail.clone().unwrap_or_default()),
        );
        self.emit(Event::Error {
            kind,
            message: message.into(),
            detail,
            account_id: None,
        });
    }

    /// A toast: only for an immediate failure of something the user just did,
    /// and for undo.
    /// A player-bar notice: the core's English `message` with its stable
    /// `code` (and variable `detail`) for platforms that localise.
    pub(crate) fn player_notice(
        &mut self,
        code: PlayerNoticeCode,
        message: impl Into<String>,
        detail: Option<String>,
    ) {
        let message = message.into();
        // What the player bar showed: the user saw it, so a bundle should too.
        tracing::info!(target: "hocket::player", ?code, %message, "player notice");
        self.emit(Event::PlayerNotice {
            message: Some(message),
            code: Some(code),
            detail,
        });
    }

    /// Clears the player-bar notice.
    pub(crate) fn clear_player_notice(&mut self) {
        self.emit(Event::PlayerNotice {
            message: None,
            code: None,
            detail: None,
        });
    }

    pub(crate) fn toast(&mut self, message: impl Into<String>, action: Option<(String, Command)>) {
        self.toast_for(message, action, None);
    }

    /// A toast saying something failed (as opposed to a request turned down, which is a plain [`Self::toast`]).
    pub(crate) fn toast_error(&mut self, message: impl Into<String>) {
        self.emit_toast(message.into(), None, None, ToastKind::Error);
    }

    /// A toast reporting on an undo entry (the "Undid …" / "Redid …" pair).
    pub(crate) fn toast_for(
        &mut self,
        message: impl Into<String>,
        action: Option<(String, Command)>,
        undo_entry_id: Option<String>,
    ) {
        self.emit_toast(message.into(), action, undo_entry_id, ToastKind::Info);
    }

    fn emit_toast(
        &mut self,
        message: String,
        action: Option<(String, Command)>,
        undo_entry_id: Option<String>,
        kind: ToastKind,
    ) {
        let (action_label, action_command) = match action {
            Some((l, c)) => (Some(l), serde_json::to_string(&c).ok()),
            None => (None, None),
        };
        self.emit(Event::Toast {
            toast: Toast {
                id: crate::util::new_id(),
                message,
                action_label,
                action_command,
                duration_ms: 5_000,
                undo_entry_id,
                kind,
            },
        });
    }

    /// The source of the account the session is scoped to (`None` signed
    /// out): what library rows, contexts and pins of the session name when
    /// nothing more specific does.
    pub(crate) fn scope_account(&self) -> Option<String> {
        self.account_source()
    }

    /// The account, when its id is `id` (an answer for an account that has
    /// gone since finds none).
    pub(crate) fn account_with_id(&self, id: &str) -> Option<&AccountState> {
        self.account.as_ref().filter(|a| a.info.id == id)
    }

    pub(crate) fn account_with_id_mut(&mut self, id: &str) -> Option<&mut AccountState> {
        self.account.as_mut().filter(|a| a.info.id == id)
    }

    /// The account, when its ids are valid in `source` (a queue item or pin
    /// of an account logged out of finds none).
    pub(crate) fn account_for(&self, source: &str) -> Option<&AccountState> {
        self.account.as_ref().filter(|a| a.info.source == source)
    }

    /// The account's id (`None` while signed out).
    pub(crate) fn account_id(&self) -> Option<AccountId> {
        self.account.as_ref().map(|a| a.info.id.clone())
    }

    /// The account's source (`None` while signed out).
    pub(crate) fn account_source(&self) -> Option<SourceId> {
        self.account.as_ref().map(|a| a.info.source.clone())
    }

    /// The provider, when its ids are valid in `source` and it has
    /// credentials.
    pub(crate) fn provider_for(&self, source: &str) -> Option<Arc<dyn crate::provider::Provider>> {
        self.account_for(source).and_then(|a| a.provider.clone())
    }

    /// The Subsonic client for `source`, when it is a Navidrome account
    /// with credentials: for work that is Subsonic through and through.
    pub(crate) fn subsonic_for(
        &self,
        source: &str,
    ) -> Option<Arc<dyn crate::subsonic::SubsonicApi>> {
        self.account_for(source).and_then(|a| a.subsonic())
    }

    /// The account's provider, once it has credentials.
    pub(crate) fn provider(&self) -> Option<Arc<dyn crate::provider::Provider>> {
        self.account.as_ref().and_then(|a| a.provider.clone())
    }

    /// Whether the account has credentials right now.
    pub(crate) fn any_provider(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a.provider.is_some())
    }

    /// The gain the backend applies: the volume slider, scaled by the sleep
    /// timer's fade, on a dB scale (so the fade sounds even too). With a
    /// system volume the platform applies the volume and mute itself and the
    /// gain carries only the fade.
    pub(crate) fn effective_volume(&self) -> f64 {
        use crate::audio::backend::volume_to_gain;
        let fade = self.playback.fade_gain.unwrap_or(1.0);
        if self.playback.system_volume {
            volume_to_gain(fade)
        } else if self.playback.muted {
            0.0
        } else {
            volume_to_gain(self.playback.volume * fade)
        }
    }

    pub(crate) fn snapshot(&mut self) -> Snapshot {
        let account = self.account_info();
        let session = self.engine.as_ref().map(|e| e.document().clone());
        let queue = self.queue_view();
        let transport = self.transport_state();
        let (connection, devices) = match &self.engine {
            Some(e) => (e.connection_state(), e.devices()),
            None => (ConnectionState::default(), vec![]),
        };
        let media_session = self.media_session_state(&queue, &transport);
        Snapshot {
            account,
            session,
            queue,
            transport,
            connection,
            devices,
            jobs: self.jobs.jobs().unwrap_or_default(),
            problems: self.jobs.problems().unwrap_or_default(),
            undo: self.undo.state(),
            settings: self.settings.to_api(),
            audio: self.audio.clone(),
            media_session,
            resume_offer: self.resume_offer.clone(),
            sleep_timer: self.sleep.state(),
            network: self.network.clone(),
            battery_saver: self.battery_saver.clone(),
            sync_progress: self.sync_progress.clone(),
        }
    }
}

/// Registry customisation lives in the settings document (`shortcuts` and
/// `actions.order.<surface>`).
/// Saved-state key for the volume slider position.
pub(crate) const VOLUME_KEY: &str = "volumeSlider";
/// Saved-state key for this device's mute.
pub(crate) const MUTED_KEY: &str = "volumeMuted";
/// Before the slider moved to a dB scale it was saved here as a linear gain.
const LEGACY_VOLUME_KEY: &str = "volume";

/// The saved volume slider position. A volume saved before the dB scale is
/// carried over at the same loudness (and re-saved under the new key), so
/// an upgrade doesn't change how loud playback is.
fn saved_volume(db: &Db, clock: &dyn Clock) -> f64 {
    if let Ok(Some(v)) = db.saved_state_get::<f64>(VOLUME_KEY) {
        return v;
    }
    let Ok(Some(gain)) = db.saved_state_get::<f64>(LEGACY_VOLUME_KEY) else {
        return 1.0;
    };
    let v = crate::audio::backend::gain_to_volume(gain);
    let _ = db.saved_state_set(VOLUME_KEY, &v, clock);
    v
}

fn load_registry_customisation(registry: &mut ActionRegistry, settings: &Settings) {
    let mut c = crate::actions::ActionCustomisation::default();
    if let Some(map) = settings.get(keys::SHORTCUTS).as_object() {
        for (id, v) in map {
            c.shortcuts
                .insert(id.clone(), v.as_str().map(str::to_string));
        }
    }
    for surface in crate::actions::Surface::ALL {
        let key = keys::action_order(surface.as_str());
        if let Some(list) = settings.get(&key).as_array() {
            let ids: Vec<String> = list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if !ids.is_empty() {
                c.orders.insert(surface.as_str().to_string(), ids);
            }
        }
    }
    registry.apply_customisation(&c);
}

#[cfg(feature = "native-audio")]
fn native_backend(
    rt: &tokio::runtime::Handle,
    audio: &AudioSettings,
    sink: crate::audio::backend::ReportSink,
    reader: Option<super::stream_reader::StreamReader>,
    offline_gate: crate::subsonic::transport::OfflineGate,
) -> Arc<dyn PlaybackBackend> {
    use crate::audio::native::{
        NativeBackend, NativeConfig, OutputConfig, RangeFetcher, ReqwestFetcher,
    };
    let http: Arc<dyn RangeFetcher> = Arc::new(crate::audio::native::GatedFetcher::new(
        Arc::new(ReqwestFetcher::default()),
        offline_gate,
    ));
    let fetcher: Arc<dyn RangeFetcher> = match reader {
        Some(reader) => Arc::new(super::stream_reader::CoreStreamFetcher {
            reader,
            fallback: http,
        }),
        None => http,
    };
    let cfg = NativeConfig {
        fetcher,
        runtime: rt.clone(),
        output: OutputConfig {
            device_id: audio.output_device.clone(),
            sample_rate: None,
            null_sink: false,
            tap: None,
        },
        audio: audio.clone(),
        watch_devices: true,
    };
    match NativeBackend::new(cfg, sink) {
        Ok(b) => Arc::new(b),
        Err(e) => {
            tracing::error!(error = %e, "native audio unavailable; playback disabled");
            Arc::new(NullBackend::new())
        }
    }
}

#[cfg(not(feature = "native-audio"))]
fn native_backend(
    _rt: &tokio::runtime::Handle,
    _audio: &AudioSettings,
    _sink: crate::audio::backend::ReportSink,
    _reader: Option<super::stream_reader::StreamReader>,
    _offline_gate: crate::subsonic::transport::OfflineGate,
) -> Arc<dyn PlaybackBackend> {
    tracing::error!(
        "AudioMode::Native requested but the native-audio feature is off; playback disabled"
    );
    Arc::new(NullBackend::new())
}
