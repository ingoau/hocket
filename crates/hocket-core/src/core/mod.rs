//! The actor. Owns every subsystem; the only thing platform layers touch.
//!
//! [`Core`] is a cheap handle: commands go in on an unbounded channel,
//! queries are answered asynchronously and events stream to every registered
//! [`EventSink`]. One actor task ([`actor::Actor`]) owns the session engine,
//! the undo stack, the action registry, the Connect engine, the Subsonic
//! client, the SQLite mirror, outbox, job queue, downloads, caches, filters,
//! autoplay, settings, stats, the playback backend and the media-session
//! state, and handles one message at a time. Long work is spawned onto the
//! runtime and reports back through [`Internal`] messages, so the loop never
//! blocks. Everything time-based runs off an injected [`Clock`] and a tick.

mod actor;
pub(crate) mod handlers;
pub mod io;
pub mod net_fetches;
mod queries;
mod startup;
mod state;
pub mod stream_reader;
#[cfg(any(feature = "sim", test))]
pub mod test_support;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::api::*;
use crate::audio::backend::{PlaybackBackend, ReportSink};
use crate::autoplay::{AutoplayEngine, AutoplayPick};
use crate::connect::discovery::DiscoveryEvent;
use crate::connect::wire::WireMessage;
use crate::connect::PeerId;
use crate::downloads::StorageProbe;
use crate::jobs::QueueEvent;
use crate::lyrics::LyricsHttp;
use crate::outbox::FlushReport;
use crate::subsonic::SubsonicApi;
use crate::undo::CasResult;
use crate::util::{Clock, WallClock};

pub use actor::default_audio_settings;
pub use io::{ConnectIo, Listener, RealIo};

/// Receives events on a core-owned thread. Implementations must be cheap and
/// non-blocking; hand off to the UI thread.
pub trait EventSink: Send + Sync + 'static {
    fn on_event(&self, event: Event);
}

impl<F: Fn(Event) + Send + Sync + 'static> EventSink for F {
    fn on_event(&self, event: Event) {
        self(event)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("invalid json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("core is shut down")]
    ShutDown,
    #[error("{0}")]
    Other(String),
}

impl From<anyhow::Error> for CoreError {
    fn from(e: anyhow::Error) -> Self {
        CoreError::Other(format!("{e:#}"))
    }
}

/// Deliver `event` to every sink without cloning it for the last (or only) one.
pub(crate) fn fanout_event(sinks: &[Arc<dyn EventSink>], event: Event) {
    match sinks {
        [] => {}
        [s] => s.on_event(event),
        [rest @ .., last] => {
            for s in rest {
                s.on_event(event.clone());
            }
            last.on_event(event);
        }
    }
}

/// Messages subsystems and spawned tasks post back to the actor loop.
/// Subsystems never reach into each other's state: they are called by the
/// actor with explicit arguments, or they post one of these.
pub enum Internal {
    /// The periodic tick (250 ms while hot, 1 s while idle; tests drive it explicitly).
    Tick,
    /// Disk checks from an Android cold start, scoped to the account that launched them.
    StartupMaintenance {
        epoch: u64,
        files: Result<(Vec<crate::downloads::TrackKey>, Vec<crate::jobs::JobSpec>), String>,
        cache: Result<Vec<crate::downloads::TrackKey>, String>,
        timings: [(&'static str, u128); 3],
    },
    /// A Navidrome LAN key derived off the loop (it takes ~0.3 s): the
    /// scope and SHA-256 of the password it is for, and the key.
    LanKeyDerived {
        scope: String,
        password_hash: [u8; 32],
        psk: crate::connect::auth::Psk,
    },
    /// A report from the playback backend.
    Backend(BackendReport),
    /// The settle window of a skip burst may have passed: load the item
    /// the burst landed on (see `Actor::defer_load`).
    PendingLoadDue,
    /// A command the external backend wants the platform player to run.
    BackendCommand(BackendCommand),
    /// Job queue visible-state change.
    Jobs(QueueEvent),
    /// Library sync progress.
    SyncProgress(SyncProgress),
    /// A server capability probe finished. `Err` carries the error kind
    /// (auth / network / server) and a message.
    /// A YouTube Music sign-in was checked: `(channel id, name, premium)`.
    YtmProbed {
        /// Which sign-in it answers (`Actor::pending_ytm_sign_in`).
        attempt: u64,
        cookies: Option<crate::api::Secret>,
        js_host: bool,
        result: Result<(String, String, bool), (ErrorKind, String)>,
    },
    /// Personalised anonymous YouTube Music fetched its visitor id: save it
    /// (`Actor::on_ytm_visitor`).
    YtmVisitor {
        visitor: String,
    },
    /// A provider's live home shelves arrived.
    LiveHomeFetched {
        account_id: AccountId,
    },
    /// A stream URL for the remote renderer was fetched (`error`: or not).
    RemoteStreamResolved {
        source: String,
        track_id: String,
        error: Option<String>,
    },
    /// The YouTube Music JS host is asked something; the reply goes back to
    /// the provider's resolve.
    YtmJs {
        request: crate::api::YtmJsRequest,
        reply: tokio::sync::oneshot::Sender<Result<crate::api::YtmJsAnswer, String>>,
    },
    Probed {
        account_id: AccountId,
        /// Which probe attempt this answers (`None` for synthetic test injections).
        attempt: Option<u64>,
        result: Result<ServerCapabilities, (ErrorKind, String)>,
    },
    /// Connect I/O reports.
    Connected {
        attempt_id: u64,
        peer: PeerId,
        url: String,
        tx: mpsc::UnboundedSender<WireMessage>,
    },
    ConnectFailed {
        attempt_id: u64,
        error: String,
    },
    WireIn {
        peer: PeerId,
        msg: WireMessage,
    },
    Disconnected {
        peer: PeerId,
    },
    ListenerStarted {
        port: u16,
    },
    ListenerFailed {
        error: String,
    },
    PeerAccepted {
        peer: PeerId,
        tx: mpsc::UnboundedSender<WireMessage>,
    },
    Discovery(DiscoveryEvent),
    /// The autoplay engine comes back from a fetch with its picks.
    Autoplay {
        engine: Box<AutoplayEngine>,
        picks: Vec<AutoplayPick>,
        generation: u32,
        /// The server could not be reached: top the batch up from what
        /// plays offline, seeded from these.
        offline_top_up: Option<crate::autoplay::SeedInput>,
    },
    /// The server half of a two-batch search.
    ServerSearch {
        /// The search's sequence number (`Actor::server_search`).
        seq: u64,
        results: SearchResults,
    },
    /// A lyrics fetch (server or external) finished.
    LyricsFetched {
        server_id: ServerId,
        track_id: TrackId,
        lyrics: Option<Lyrics>,
        /// Emit `LyricsChanged` (false for a silent prefetch).
        announce: bool,
        /// Nothing found because a request failed (not "no lyrics").
        failed: bool,
        /// A background refresh: announced only if it changed what is shown.
        refresh: bool,
        /// The answer is what was shown (a refresh) or cached (a forced
        /// fetch).
        same: bool,
        /// Asked for (`FetchLyrics`): a failure is reported.
        forced: bool,
        /// Whether this fetch checked external lyrics (after consent check).
        checked_external: bool,
        /// The fetch's generation (`Actor::lyrics_inflight`).
        generation: u64,
    },
    /// A background refresh of an artist's cached top songs ended;
    /// `changed` when the cache now holds a different list.
    TopSongsRefreshed {
        server_id: ServerId,
        artist_id: ArtistId,
        changed: bool,
    },
    /// A background refresh of stale artist or album notes found them
    /// changed.
    ExternalInfoRefreshed {
        server_id: ServerId,
        id: String,
    },
    /// Artwork resolved through the image cache.
    Artwork {
        id: String,
        size: u32,
        path: Option<String>,
    },
    /// An outbox flush finished (`None` when no server was available).
    OutboxFlushed {
        report: Option<FlushReport>,
    },
    /// One compare-and-swap step of an undo finished.
    CasResult {
        entry_id: String,
        result: CasResult,
    },
    /// An `.nsp` export was written (or failed).
    NspWritten {
        filter_id: FilterId,
        document: String,
        path: Option<String>,
        error: Option<String>,
    },
    /// A resolved playlist id for a playlist created through the outbox.
    PlaylistCreated {
        server_id: ServerId,
    },
    /// A playlist row read back from the server (a new cover).
    PlaylistRefreshed {
        playlist: crate::api::Playlist,
    },
    /// A user action failed, or was turned down, asynchronously right after it was issued.
    Toast {
        message: String,
        kind: crate::api::ToastKind,
    },
    /// The stream reader cached a track, or cache entries were evicted or
    /// removed after their reader let go: these tracks' offline state
    /// changed.
    StreamCacheChanged {
        tracks: Vec<crate::downloads::TrackKey>,
    },
    /// Offline: the current item cannot play here; skip it (posted so the
    /// skip never runs inside the reaction that tried to load it).
    SkipOffline {
        key: QueueKey,
    },
    /// Clear offline skip marks if online (posted when this device takes
    /// transport, so it never runs inside the lease reaction).
    ClearOfflineSkips,
    /// Decide AutoMix's order (`handlers::mix_order`). Posted, never run
    /// inside a document or lease reaction: its op must reach the room
    /// after the op that changed the document.
    OrderForMix,
    /// Run a refused offline-skip clear once more (see `CacheState::offline_clear_sent`).
    RetryOfflineClear,
    /// An album-primer fetch ended.
    PrimeDone {
        generation: u64,
    },
    /// A background prefetch ended.
    PrefetchDone {
        track_id: TrackId,
        generation: u64,
        outcome: handlers::prefetch::PrefetchOutcome,
    },
    /// The AutoMix analysis worker finished a track.
    AnalysisDone {
        server_id: String,
        track_id: TrackId,
        result: handlers::analysis::AnalysisResult,
    },
    /// The report upload's background task moved on.
    ReportUpload(handlers::reports::UploadMsg),
    /// Test hook: hold this report grant as if the coordinator had sent it.
    #[cfg(any(feature = "sim", test))]
    ReportGrant(crate::reports::HeldGrant),
    /// A query answered off the loop found no such album or artist in the
    /// library: the catalogue may have it (`queries::ReadAnswer`).
    CatalogueFallback {
        id: String,
        want: handlers::catalogue::CatalogueWant,
        fallback: QueryResult,
        reply: oneshot::Sender<QueryResult>,
    },
    /// The local saved list was put back on the mirror (rows changed).
    LocalSavedApplied(Result<usize, String>),
    /// A source's pins were reconciled with its finished sync, off the loop:
    /// the fetch jobs to submit and whether any pin changed.
    PinsReconciled {
        source: String,
        /// The account epoch it started in ([`crate::db::Db::account_epoch`]).
        epoch: u64,
        done: Result<(Vec<crate::jobs::JobSpec>, bool), String>,
    },
    /// A spawned short task finished (bookkeeping for `settle`).
    TaskDone,
    /// Test barrier: answered once every message before it was handled, with
    /// whether anything is still in flight.
    Barrier(oneshot::Sender<bool>),
    /// Test hook: hold the database writer for `ms` on another thread, as a
    /// long write would; `held` is answered once it is held.
    #[cfg(feature = "sim")]
    HoldDbWriter {
        ms: u64,
        held: oneshot::Sender<()>,
    },
    /// Test probe: the Connect engine's `SlowSync` flag (`None` without a
    /// session).
    #[cfg(feature = "sim")]
    EngineSlowSync(oneshot::Sender<Option<bool>>),
}

/// What the actor loop receives. One channel keeps commands, queries and
/// internal reports strictly ordered.
pub(crate) enum ActorMsg {
    Command(Command, std::time::Instant),
    Query(Query, oneshot::Sender<QueryResult>),
    Internal(Internal),
    /// Flush everything and stop; the sender is signalled after the flush.
    Shutdown(oneshot::Sender<()>),
}

/// How the actor obtains its playback backend.
pub(crate) enum BackendChoice {
    /// Pick from [`CoreConfig::audio`].
    Auto,
    /// A backend the caller built (tests). Its report sink is wired to the
    /// actor through `sink`; `poll` is called on every tick.
    #[cfg_attr(not(any(feature = "sim", test)), allow(dead_code))]
    Provided {
        backend: Arc<dyn PlaybackBackend>,
        sink: LateSink,
        poll: Option<PollFn>,
    },
}

/// A callback the actor invokes on every tick to let a virtual-time backend
/// emit the reports that fell due.
pub type PollFn = Arc<dyn Fn() -> Vec<BackendReport> + Send + Sync>;

/// A [`ReportSink`] whose destination is connected after construction, so a
/// backend can be built before the actor that will receive its reports.
#[derive(Clone, Default)]
pub struct LateSink {
    target: Arc<Mutex<Option<mpsc::UnboundedSender<ActorMsg>>>>,
    buffered: Arc<Mutex<Vec<BackendReport>>>,
}

impl LateSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// The sink to hand to a backend.
    pub fn sink(&self) -> ReportSink {
        let me = self.clone();
        Arc::new(move |report: BackendReport| me.push(report))
    }

    fn push(&self, report: BackendReport) {
        let target = self.target.lock().clone();
        match target {
            Some(tx) => {
                let _ = tx.send(ActorMsg::Internal(Internal::Backend(report)));
            }
            None => self.buffered.lock().push(report),
        }
    }

    fn connect(&self, tx: mpsc::UnboundedSender<ActorMsg>) {
        *self.target.lock() = Some(tx.clone());
        for r in self.buffered.lock().drain(..) {
            let _ = tx.send(ActorMsg::Internal(Internal::Backend(r)));
        }
    }
}

/// A server whose credentials are being verified before it is signed in to.
pub(crate) struct PendingAccount {
    pub info: AccountInfo,
    pub client: Arc<crate::subsonic::Client>,
    pub password: crate::api::Secret,
    pub attempt: u64,
}

/// A server the core is attached to from construction (tests): the fake
/// server plus the metadata the platform would otherwise supply through
/// `Command::SignIn`.
pub(crate) struct PresetServer {
    pub api: Arc<dyn SubsonicApi>,
    pub url: String,
    pub username: String,
    pub password: String,
}

/// Everything injectable. Production uses [`Deps::production`].
pub(crate) struct Deps {
    pub clock: Arc<dyn Clock>,
    pub backend: BackendChoice,
    pub io: Arc<dyn ConnectIo>,
    pub storage: Arc<dyn StorageProbe>,
    pub lyrics_http: Option<Arc<dyn LyricsHttp>>,
    pub server: Option<PresetServer>,
    /// Session entropy seed for deterministic tests (`None` = OS random).
    pub seed: Option<u64>,
    /// Drive time from the tick only (no wall-clock ticker task).
    pub manual_tick: bool,
    /// How the in-process stream reader reaches the server (`None` = reqwest).
    pub stream_upstream: Option<Arc<dyn stream_reader::StreamUpstream>>,
    /// How YouTube Music's InnerTube client reaches YouTube (`None` = reqwest).
    pub ytm_http: Option<Arc<dyn crate::ytm::http::YtmHttp>>,
    /// The session reducer Connect applies ops with (`None` = this build's).
    pub reducer: Option<crate::connect::ReducerHandle>,
}

impl Deps {
    fn production(config: &CoreConfig) -> Deps {
        Deps {
            clock: Arc::new(WallClock),
            backend: BackendChoice::Auto,
            io: Arc::new(RealIo::new(config)),
            storage: Arc::new(crate::downloads::UnknownStorage),
            lyrics_http: None,
            server: None,
            seed: None,
            manual_tick: false,
            stream_upstream: None,
            ytm_http: None,
            reducer: None,
        }
    }
}

/// Handle to a running core. Cheap to clone.
#[derive(Clone)]
pub struct Core {
    inner: Arc<Inner>,
}

struct Inner {
    config: CoreConfig,
    runtime: tokio::runtime::Handle,
    /// The runtime [`Core::new`] built; torn down in `Drop for Inner`.
    owned_runtime: Option<tokio::runtime::Runtime>,
    tx: mpsc::UnboundedSender<ActorMsg>,
    sinks: Arc<Mutex<Vec<Arc<dyn EventSink>>>>,
    /// Messages the actor has handled (test barrier bookkeeping).
    processed: Arc<AtomicU64>,
    /// The in-process stream reader (`None` on the coordinator).
    stream_reader: Option<stream_reader::StreamReader>,
}

impl Drop for Inner {
    /// The last [`Core`] handle can go away anywhere: a plain thread, a task
    /// on the platform's runtime (napi, a JNI coroutine bridge) or a task or
    /// blocking thread of the core's own runtime. A blocking `Runtime` drop
    /// panics inside any runtime context ("Cannot drop a runtime in a
    /// context where blocking is not allowed") and on one of its own
    /// blocking threads would wait for itself, so inside a runtime the owned
    /// one is shut down in the background instead: its tasks are cancelled
    /// and its threads exit on their own. On a plain thread the drop still
    /// waits for them.
    fn drop(&mut self) {
        if let Some(runtime) = self.owned_runtime.take() {
            if tokio::runtime::Handle::try_current().is_ok() {
                runtime.shutdown_background();
            } else {
                drop(runtime);
            }
        }
    }
}

impl Core {
    /// Construct a core with its own multi-threaded tokio runtime.
    pub fn new(config: CoreConfig) -> Result<Core, CoreError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hocket-core")
            .enable_all()
            .build()
            .map_err(|e| CoreError::Other(e.to_string()))?;
        let handle = runtime.handle().clone();
        let deps = Deps::production(&config);
        Self::with_runtime(config, handle, Some(runtime), deps)
    }

    /// Construct a core on an existing runtime (napi, tests, coordinator).
    pub fn on_runtime(
        config: CoreConfig,
        handle: tokio::runtime::Handle,
    ) -> Result<Core, CoreError> {
        let deps = Deps::production(&config);
        Self::with_runtime(config, handle, None, deps)
    }

    pub(crate) fn with_runtime(
        config: CoreConfig,
        runtime: tokio::runtime::Handle,
        owned: Option<tokio::runtime::Runtime>,
        deps: Deps,
    ) -> Result<Core, CoreError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let sinks: Arc<Mutex<Vec<Arc<dyn EventSink>>>> = Arc::new(Mutex::new(Vec::new()));
        let processed = Arc::new(AtomicU64::new(0));
        let tick_interval_ms = Arc::new(AtomicU64::new(actor::HOT_TICK_MS));
        let tick_wake = Arc::new(Notify::new());
        if let BackendChoice::Provided { sink, .. } = &deps.backend {
            sink.connect(tx.clone());
        }
        let manual_tick = deps.manual_tick;
        let actor = {
            let _guard = runtime.enter();
            actor::Actor::new(
                config.clone(),
                runtime.clone(),
                tx.clone(),
                sinks.clone(),
                processed.clone(),
                tick_interval_ms.clone(),
                tick_wake.clone(),
                deps,
            )?
        };
        let stream_reader = actor.stream_reader.clone();
        let inner = Arc::new(Inner {
            config,
            runtime: runtime.clone(),
            owned_runtime: owned,
            tx: tx.clone(),
            sinks,
            processed,
            stream_reader,
        });
        runtime.spawn(actor.run(rx));
        if !manual_tick {
            let tick_tx = tx;
            runtime.spawn(async move {
                loop {
                    let ms = tick_interval_ms.load(Ordering::Relaxed);
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_millis(ms)) => {}
                        _ = tick_wake.notified() => {
                            // Interval tightened (e.g. skip/play/buffering started):
                            // restart the sleep at the shorter interval without
                            // burning a spurious extra tick immediately.
                            continue;
                        }
                    }
                    if tick_tx.send(ActorMsg::Internal(Internal::Tick)).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Core { inner })
    }

    pub fn config(&self) -> &CoreConfig {
        &self.inner.config
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.inner.runtime
    }

    /// Subscribe to events. Multiple sinks are allowed (UI + media session + tests).
    pub fn add_sink(&self, sink: Arc<dyn EventSink>) {
        self.inner.sinks.lock().push(sink);
    }

    pub fn emit(&self, event: Event) {
        fanout_event(&self.inner.sinks.lock(), event);
    }

    /// Fire-and-forget. Never blocks the caller.
    pub fn dispatch(&self, command: Command) -> Result<(), CoreError> {
        self.inner
            .tx
            .send(ActorMsg::Command(command, std::time::Instant::now()))
            .map_err(|_| CoreError::ShutDown)
    }

    /// Flush everything and stop the actor; resolves once the session
    /// document, position, settings, autoplay exclusion set and sync base
    /// are written and the backend is stopped. Idempotent: a second call
    /// (or a call after `Command::Shutdown`) resolves as soon as the actor
    /// is gone. Platforms await this before dropping the core or exiting.
    pub async fn shutdown(&self) {
        if let Some(ack) = self.request_shutdown() {
            // `Err` means the actor dropped the sender: it stopped, and
            // every sender is dropped only after the flush.
            let _ = ack.await;
        }
    }

    /// Ask the actor to flush and stop. `None` when it already stopped (its
    /// flush ran before the receiver was dropped); otherwise the receiver
    /// resolves once the flush is done.
    fn request_shutdown(&self) -> Option<oneshot::Receiver<()>> {
        let (tx, rx) = oneshot::channel();
        self.inner.tx.send(ActorMsg::Shutdown(tx)).ok()?;
        Some(rx)
    }

    /// [`Core::shutdown`] for FFI callers on a plain thread: blocks the
    /// calling thread for at most `timeout`. Returns `true` when the flush
    /// completed in time. Never call this from inside an async context; use
    /// [`Core::shutdown`] there.
    pub fn shutdown_blocking(&self, timeout: std::time::Duration) -> bool {
        let Some(ack) = self.request_shutdown() else {
            return true;
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        // The waiter holds only the acknowledgement, never a `Core`: were it
        // left with the last handle, the owned runtime would be dropped on
        // one of its own workers.
        self.inner.runtime.spawn(async move {
            let _ = ack.await;
            let _ = done_tx.send(());
        });
        done_rx.recv_timeout(timeout).is_ok()
    }

    pub fn dispatch_json(&self, json: &str) -> Result<(), CoreError> {
        self.dispatch(serde_json::from_str(json)?)
    }

    /// Post an [`Internal`] message (subsystem completions, timers).
    pub fn post_internal(&self, internal: Internal) -> Result<(), CoreError> {
        self.inner
            .tx
            .send(ActorMsg::Internal(internal))
            .map_err(|_| CoreError::ShutDown)
    }

    /// Async request/response.
    pub async fn query(&self, query: Query) -> Result<QueryResult, CoreError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .tx
            .send(ActorMsg::Query(query, tx))
            .map_err(|_| CoreError::ShutDown)?;
        // A reply dropped by a running core is a query that failed (a live
        // page that couldn't be fetched), not a shutdown.
        rx.await.map_err(|_| {
            if self.inner.tx.is_closed() {
                CoreError::ShutDown
            } else {
                CoreError::Other("the query failed".into())
            }
        })
    }

    pub async fn query_json(&self, json: &str) -> Result<String, CoreError> {
        let q: Query = serde_json::from_str(json)?;
        Ok(serde_json::to_string(&self.query(q).await?)?)
    }

    // -- stream reader (backends with the `core_stream` capability) -------

    fn reader(&self) -> Result<&stream_reader::StreamReader, stream_reader::StreamError> {
        self.inner
            .stream_reader
            .as_ref()
            .ok_or(stream_reader::StreamError::ShutDown)
    }

    /// Open a `hocket-stream://` media source at `offset`, returning at
    /// most `length` bytes when given. See [`stream_reader`].
    pub async fn stream_open(
        &self,
        url: &str,
        offset: u64,
        length: Option<u64>,
    ) -> Result<stream_reader::StreamInfo, stream_reader::StreamError> {
        self.reader()?.open(url, offset, length).await
    }

    /// Up to `max_bytes` from an open stream; empty = end of input.
    pub async fn stream_read(
        &self,
        handle: u64,
        max_bytes: usize,
    ) -> Result<bytes::Bytes, stream_reader::StreamError> {
        self.reader()?.read(handle, max_bytes).await
    }

    /// Close a stream (a read in progress fails with `Closed`). Never blocks.
    pub fn stream_close(&self, handle: u64) {
        if let Ok(r) = self.reader() {
            r.close(handle);
        }
    }

    /// Whether a `hocket-stream://` source needs no network: a download,
    /// or the complete cache entry an open would serve for its profile
    /// (see [`stream_reader::StreamReader::is_local`]). A quick index
    /// lookup; unknown tokens are not local.
    pub fn stream_local(&self, url: &str) -> bool {
        self.reader().is_ok_and(|r| r.is_local(url))
    }

    /// [`Core::stream_open`] for FFI loader threads: runs on the core's
    /// runtime and blocks the calling thread (never the actor). Never call
    /// it from inside an async context.
    pub fn stream_open_blocking(
        &self,
        url: &str,
        offset: u64,
        length: Option<u64>,
    ) -> Result<stream_reader::StreamInfo, stream_reader::StreamError> {
        let reader = self.reader()?.clone();
        let url = url.to_string();
        self.run_blocking(async move { reader.open(&url, offset, length).await })
    }

    /// [`Core::stream_read`] for FFI loader threads (see
    /// [`Core::stream_open_blocking`]).
    pub fn stream_read_blocking(
        &self,
        handle: u64,
        max_bytes: usize,
    ) -> Result<bytes::Bytes, stream_reader::StreamError> {
        let reader = self.reader()?.clone();
        self.run_blocking(async move { reader.read(handle, max_bytes).await })
    }

    fn run_blocking<T: Send + 'static>(
        &self,
        fut: impl std::future::Future<Output = Result<T, stream_reader::StreamError>> + Send + 'static,
    ) -> Result<T, stream_reader::StreamError> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.inner.runtime.spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.recv()
            .unwrap_or(Err(stream_reader::StreamError::ShutDown))
    }

    /// Open stream-reader handles (tests, diagnostics).
    pub fn stream_open_handles(&self) -> usize {
        self.reader().map_or(0, |r| r.open_handles())
    }

    /// Whether the Connect engine runs with the battery saver's `SlowSync`
    /// (`None` without a session). Tests only.
    #[cfg(feature = "sim")]
    pub async fn engine_slow_sync(&self) -> Option<bool> {
        let (tx, rx) = oneshot::channel();
        self.post_internal(Internal::EngineSlowSync(tx)).ok()?;
        rx.await.ok().flatten()
    }

    /// Deliver one tick to the actor (tests with `manual_tick`).
    pub fn tick(&self) -> Result<(), CoreError> {
        self.post_internal(Internal::Tick)
    }

    /// Wait until the actor has handled everything sent so far and nothing
    /// it spawned is still running. Bounded: gives up after ten seconds of
    /// wall time so a stuck task fails a test instead of hanging it.
    pub async fn settle(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut quiet = 0;
        loop {
            let before = self.inner.processed.load(Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            if self
                .inner
                .tx
                .send(ActorMsg::Internal(Internal::Barrier(tx)))
                .is_err()
            {
                return;
            }
            let busy = rx.await.unwrap_or(false);
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
            let after = self.inner.processed.load(Ordering::SeqCst);
            if !busy && after == before + 1 {
                quiet += 1;
                if quiet >= 2 {
                    return;
                }
            } else {
                quiet = 0;
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            if std::time::Instant::now() > deadline {
                tracing::warn!("settle: giving up after 10 s");
                return;
            }
        }
    }
}
