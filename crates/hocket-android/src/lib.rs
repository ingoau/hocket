//! Minimal UniFFI surface: JSON in, JSON out, events via a callback interface.
//! Kotlin types come from `typeshare` (see `android/core-api`), not from UniFFI.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::Duration;

use hocket_core::api::Event;
use hocket_core::core::stream_reader;
use hocket_core::{Core, CoreError};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum HocketError {
    /// `reason`, not `message`: UniFFI turns the variant into a Kotlin exception and a field called
    /// `message` collides with `Throwable.message`.
    #[error("{reason}")]
    Failed { reason: String },
}

impl From<CoreError> for HocketError {
    fn from(e: CoreError) -> Self {
        HocketError::Failed {
            reason: e.to_string(),
        }
    }
}

/// A failed stream call, mirroring the core's `stream_reader::StreamError`. Payloads never carry a
/// URL (the core strips it from network errors), so the Kotlin exception is safe to log.
#[derive(Debug, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum StreamError {
    /// The `hocket-stream://` token is unknown or expired: the player should ask the core to
    /// resolve the queue item again.
    #[error("unknown or expired stream token")]
    UnknownToken,
    #[error("unknown stream handle")]
    UnknownHandle,
    #[error("too many open streams")]
    TooManyHandles,
    #[error("no server connection")]
    NoServer,
    #[error("offset is past the end of the stream")]
    RangeNotSatisfiable,
    #[error("server answered HTTP {code}")]
    Status { code: u16 },
    #[error("server sent an error instead of audio")]
    ErrorEnvelope,
    #[error("network: {reason}")]
    Network { reason: String },
    #[error("io: {reason}")]
    Io { reason: String },
    #[error("stream closed")]
    Closed,
    #[error("core is shut down")]
    ShutDown,
}

impl From<stream_reader::StreamError> for StreamError {
    fn from(e: stream_reader::StreamError) -> Self {
        use stream_reader::StreamError as E;
        match e {
            E::UnknownToken => StreamError::UnknownToken,
            E::UnknownHandle => StreamError::UnknownHandle,
            E::TooManyHandles => StreamError::TooManyHandles,
            E::NoServer => StreamError::NoServer,
            E::RangeNotSatisfiable => StreamError::RangeNotSatisfiable,
            E::Status(code) => StreamError::Status { code },
            E::ErrorEnvelope => StreamError::ErrorEnvelope,
            E::Network(reason) => StreamError::Network { reason },
            E::Io(reason) => StreamError::Io { reason },
            E::Closed => StreamError::Closed,
            E::ShutDown => StreamError::ShutDown,
        }
    }
}

/// What `stream_open` returned.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StreamInfo {
    pub handle: u64,
    /// Where the first byte read comes from (always the requested offset).
    pub offset: u64,
    /// Size of the whole resource, when known (a transcode may not know it).
    pub total_length: Option<u64>,
    /// Bytes this handle returns before end of input, when known.
    pub length: Option<u64>,
    pub content_type: Option<String>,
}

impl From<stream_reader::StreamInfo> for StreamInfo {
    fn from(i: stream_reader::StreamInfo) -> Self {
        StreamInfo {
            handle: i.handle,
            offset: i.offset,
            total_length: i.total_length,
            length: i.length,
            content_type: i.content_type,
        }
    }
}

/// Implemented on the Kotlin side. Called on a core thread; hop to Main before touching UI.
#[uniffi::export(with_foreign)]
pub trait EventListener: Send + Sync {
    fn on_event(&self, event_json: String);
}

struct Bridge(Arc<dyn EventListener>);

/// Whether the app reads `event` at all. The local search batch (the screen shows only the server
/// one; local results come from the query), log lines and desktop shortcuts are dropped here, so
/// they never cost a serialisation, a JNI crossing and a decode on the Kotlin side.
fn android_reads(event: &Event) -> bool {
    !matches!(
        event,
        Event::SearchResults { results } if !results.from_server
    ) && !matches!(event, Event::Log { .. } | Event::ShortcutsChanged { .. })
}

/// Empties the session document's track lists, which the app never reads: it renders the queue
/// from `QueueChanged`, takes only the context's kind from the document, and labels saved queues
/// by `track_count`. On a long queue those lists (history, upcoming, the context's tracks and each
/// saved queue's own) are megabytes of JSON on every track advance.
fn slim_session(doc: &mut hocket_core::api::SessionDocument) {
    doc.history = Vec::new();
    doc.upcoming = Vec::new();
    if let Some(context) = &mut doc.context {
        context.tracks = Vec::new();
    }
    slim_saved(&mut doc.saved_queues);
}

fn slim_saved(queues: &mut [hocket_core::api::SavedQueue]) {
    for saved in queues {
        saved.history = Vec::new();
        saved.upcoming = Vec::new();
        saved.context.tracks = Vec::new();
    }
}

fn slim(event: &mut Event) {
    match event {
        Event::SessionChanged { document } => slim_session(document),
        Event::SavedQueuesChanged { queues } => slim_saved(queues),
        Event::Started { snapshot } | Event::Snapshot { snapshot } => {
            if let Some(doc) = &mut snapshot.session {
                slim_session(doc);
            }
        }
        _ => {}
    }
}

impl hocket_core::EventSink for Bridge {
    fn on_event(&self, mut event: Event) {
        if !android_reads(&event) {
            return;
        }
        slim(&mut event);
        let Ok(json) = serde_json::to_string(&event) else {
            return;
        };
        // The sink is called synchronously on the actor task. UniFFI turns an unexpected exception
        // from the Kotlin listener into a panic here, which would kill the actor; contain it so one
        // bad event on the app side cannot take the core down with it.
        if catch_unwind(AssertUnwindSafe(|| self.0.on_event(json))).is_err() {
            tracing::error!(target: "hocket_android", "event listener failed; event dropped");
        }
    }
}

#[derive(uniffi::Object)]
pub struct HocketCore {
    core: Core,
}

#[uniffi::export]
impl HocketCore {
    /// `config_json` is a serialised `CoreConfig`.
    #[uniffi::constructor]
    pub fn new(config_json: String) -> Result<Arc<Self>, HocketError> {
        let config = serde_json::from_str(&config_json).map_err(|e| HocketError::Failed {
            reason: e.to_string(),
        })?;
        let core = Core::new(config)?;
        Ok(Arc::new(Self { core }))
    }

    pub fn set_listener(&self, listener: Arc<dyn EventListener>) {
        self.core.add_sink(Arc::new(Bridge(listener)));
    }

    /// Serialised `Command`. Never blocks.
    pub fn dispatch(&self, command_json: String) -> Result<(), HocketError> {
        Ok(self.core.dispatch_json(&command_json)?)
    }

    /// Serialised `Query` → serialised `QueryResult`.
    pub async fn query(&self, query_json: String) -> Result<String, HocketError> {
        Ok(self.core.query_json(&query_json).await?)
    }

    // -- stream reader (ExoPlayer's `HocketStreamDataSource`) -------------------------------------
    //
    // All three BLOCK the calling thread: call them from ExoPlayer's loader threads, never from the
    // main thread and never from inside a tokio runtime. The work runs on the core's own runtime.

    /// Open a `hocket-stream://<token>` media source at `offset`, returning at most `length` bytes
    /// when given.
    pub fn stream_open(
        &self,
        url: String,
        offset: u64,
        length: Option<u64>,
    ) -> Result<StreamInfo, StreamError> {
        Ok(self.core.stream_open_blocking(&url, offset, length)?.into())
    }

    /// Up to `max_bytes` (capped by the core at 256 KiB) from an open stream. Empty = end of input.
    pub fn stream_read(&self, handle: u64, max_bytes: u32) -> Result<Vec<u8>, StreamError> {
        Ok(self
            .core
            .stream_read_blocking(handle, max_bytes as usize)?
            .to_vec())
    }

    /// Whether a `hocket-stream://` source needs no network now: a download, or the complete cache
    /// entry an open would serve for its profile. A quick index lookup, but it touches the database:
    /// call it off the main thread.
    pub fn stream_local(&self, url: String) -> bool {
        self.core.stream_local(&url)
    }

    /// Close a stream; a read in progress on it fails with `Closed`. Never blocks. Idempotent.
    pub fn stream_close(&self, handle: u64) {
        self.core.stream_close(handle);
    }

    /// Flush and stop the core (session document, position, settings, sync base), blocking the
    /// calling thread for at most `timeout_ms`. Returns `true` when the flush completed in time.
    /// Idempotent. Blocks: call it from a worker thread, never from the main thread, and free the
    /// object afterwards.
    pub fn shutdown(&self, timeout_ms: u64) -> bool {
        // `Core::shutdown_blocking` waits on a task that holds only the flush acknowledgement, never
        // a `Core`, so freeing this object right afterwards (as `NativeCore.close()` does) can never
        // leave the last handle, and with it the runtime, on one of the runtime's own workers.
        self.core
            .shutdown_blocking(Duration::from_millis(timeout_ms))
    }
}

/// Installs the tracing subscriber: stderr, plus the capture buffer behind the developer
/// diagnostics page (`hocket_core::devlog`), mirrored to a rotating file in `log_dir` when given.
/// Call once; later calls do nothing.
#[uniffi::export]
pub fn init_logging(level: String, log_dir: Option<String>) {
    hocket_core::devlog::install(&level, log_dir.as_deref().map(std::path::Path::new), false);
}

/// Adds a Kotlin line to the capture buffer. `debug`/`verbose` lines are kept only while
/// developer mode's detailed logging is on.
#[uniffi::export]
pub fn append_log(level: String, tag: String, message: String) {
    hocket_core::devlog::append(&level, &tag, &message);
}

/// The captured log of the last `window_ms` milliseconds, oldest first.
#[uniffi::export]
pub fn recent_logs(window_ms: u64) -> String {
    hocket_core::devlog::recent(window_ms)
}

/// Whether developer mode's detailed logging is on.
#[uniffi::export]
pub fn detailed_logging() -> bool {
    hocket_core::devlog::is_detailed()
}

/// Writes everything captured so far to the log file, blocking for at most `timeout_ms`. For the
/// uncaught-exception handler, before the process dies.
#[uniffi::export]
pub fn flush_logs(timeout_ms: u64) {
    hocket_core::devlog::flush(Duration::from_millis(timeout_ms));
}

/// How the full player shows a cover (`hocket_core::artwork`): its pixels as tightly packed RGBA8
/// plus an `ArtworkLayoutRequest` JSON (the faces found in it, the setting) in, an `ArtworkLayout`
/// JSON out. Pure and quick (the cover is resampled to 128 px); call it off the main thread.
#[uniffi::export]
pub fn artwork_layout(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    request_json: String,
) -> Result<String, HocketError> {
    hocket_core::artwork::layout_json(&rgba, width, height, &request_json).map_err(|e| {
        HocketError::Failed {
            reason: e.to_string(),
        }
    })
}

// -- AutoMix (src/dsp.rs) ----------------------------------------------------------------------
//
// One-shot calls for a background thread. PCM crosses as little-endian `f32` bytes (a Kotlin
// `ByteArray`; a `Vec<f32>` would be a boxed `List<Float>`). The per-buffer calls are JNI.

/// [`automix_prepare_tail`]'s result, each as LE `f32` bytes (see [`dsp::PreparedTail`]).
#[derive(uniffi::Record)]
pub struct PreparedTail {
    /// Exactly `tail_len_ms` at `out_rate` × `out_channels`.
    pub tail: Vec<u8>,
    /// A just before `tail_start_ms`, at `out_rate` × `out_channels`.
    pub lead: Vec<u8>,
    /// A from `tail_start_ms` through A's chain, at `in_rate` × `in_channels`.
    pub after: Vec<u8>,
}

/// The rendered tail of a transition (`docs/automix.md`): `pcm` is A from `tail_start_ms −
/// context_ms`, `in_channels` at `in_rate`; it goes through a DSP chain like A's
/// (`audio_settings_json`, an `AudioSettings`, and A's `gain_db`), is mapped to B's channels,
/// resampled to B's rate and rendered with `render_tail`. Also returns A's audio either side of
/// `tail_start_ms` for a seamless switch of the output resampler.
#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn automix_prepare_tail(
    plan_json: String,
    pcm: Vec<u8>,
    context_ms: u32,
    in_channels: u32,
    in_rate: u32,
    out_channels: u32,
    out_rate: u32,
    audio_settings_json: Option<String>,
    gain_db: f64,
) -> Result<PreparedTail, HocketError> {
    let failed = |reason: String| HocketError::Failed { reason };
    let plan = dsp::parse_plan(&plan_json).map_err(failed)?;
    let audio = audio_settings_json
        .as_deref()
        .map(dsp::parse_audio_settings)
        .transpose()
        .map_err(failed)?;
    let pcm = dsp::f32_from_le(&pcm);
    let prepared = dsp::prepare_tail(
        &plan,
        dsp::TailInput {
            pcm: &pcm,
            context_ms,
            in_channels: in_channels as usize,
            in_rate,
            out_channels: out_channels as usize,
            out_rate,
            audio: audio.as_ref(),
            gain_db,
        },
    )
    .map_err(failed)?;
    Ok(PreparedTail {
        tail: dsp::f32_to_le(&prepared.tail),
        lead: dsp::f32_to_le(&prepared.lead),
        after: dsp::f32_to_le(&prepared.after),
    })
}

/// `plan_json`'s transition as a short fade from a later `tail_start_ms` (`late_fade_at`), for a
/// tail that can't be ready at the planned tail start (a seek just before it). `None` when A, of
/// `a_duration_ms`, has too little left: it then plays to its end.
#[uniffi::export]
pub fn automix_late_fade(
    plan_json: String,
    tail_start_ms: u32,
    a_duration_ms: u32,
) -> Result<Option<String>, HocketError> {
    let failed = |reason: String| HocketError::Failed { reason };
    let plan = dsp::parse_plan(&plan_json).map_err(failed)?;
    hocket_core::automix::late_fade_at(&plan, tail_start_ms, a_duration_ms)
        .map(|p| serde_json::to_string(&p))
        .transpose()
        .map_err(|e| failed(e.to_string()))
}

/// A loudness-only `AnalysisRecord` (JSON, producer Device) from a track's decoded head (from 0)
/// and tail (from `tail_start_ms`), LE `f32` bytes, `channels` at `rate`.
#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn automix_loudness_record(
    head: Vec<u8>,
    tail: Vec<u8>,
    tail_start_ms: u32,
    channels: u32,
    rate: u32,
    duration_ms: u32,
    transcoded: bool,
    created_at: f64,
) -> Result<String, HocketError> {
    let r = dsp::loudness_record(
        &dsp::f32_from_le(&head),
        &dsp::f32_from_le(&tail),
        tail_start_ms,
        channels as usize,
        rate,
        duration_ms,
        transcoded,
        created_at,
    );
    serde_json::to_string(&r).map_err(|e| HocketError::Failed {
        reason: e.to_string(),
    })
}

/// Whether a stored record (`Query::TrackAnalysis`) is usable for a track of `duration_ms`: the
/// current analysis version and a matching duration. False for anything unparseable.
#[uniffi::export]
pub fn automix_record_usable(record_json: String, duration_ms: u32) -> bool {
    serde_json::from_str(&record_json)
        .map(|r| dsp::record_usable(&r, duration_ms))
        .unwrap_or(false)
}

#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

pub mod dsp;
pub mod resampler;

#[cfg(test)]
mod fixtures;

#[cfg(test)]
mod ffi_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, Once};

    use super::*;

    /// Messages of panics on any thread (the runtime's workers included), from a process-wide hook.
    static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static HOOK: Once = Once::new();

    fn record_panics() {
        HOOK.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                PANICS.lock().unwrap().push(info.to_string());
                previous(info);
            }));
        });
    }

    fn panics_matching(needle: &str) -> usize {
        PANICS
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.contains(needle))
            .count()
    }

    fn core(dir: &std::path::Path) -> Arc<HocketCore> {
        let config = serde_json::json!({
            "dataDir": dir.join("data").to_string_lossy(),
            "cacheDir": dir.join("cache").to_string_lossy(),
            "deviceId": "ffi-test",
            "deviceName": "test",
            "platform": "android",
            "appVersion": "0.0.0-test",
            "audio": "external",
        });
        HocketCore::new(config.to_string()).expect("core")
    }

    /// `NativeCore.close()`: shut down, then free the handle straight away. The last reference to
    /// the core (and its tokio runtime) must never be dropped on one of the runtime's own workers.
    /// The race is timing-dependent, hence the repetitions.
    #[test]
    fn shutdown_then_free_never_drops_the_runtime_on_its_own_worker() {
        record_panics();
        for _ in 0..24 {
            let dir = tempfile::tempdir().unwrap();
            let c = core(dir.path());
            c.dispatch(r#"{"type":"start"}"#.into()).unwrap();
            assert!(c.shutdown(10_000), "the flush completes in time");
            assert!(c.shutdown(10_000), "a second shutdown returns at once");
            drop(c);
            // Give a worker that would have dropped the runtime the chance to do (and panic) so.
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(panics_matching("Cannot drop a runtime"), 0);
    }

    /// The blocking stream surface from a plain (non-runtime) thread, the way ExoPlayer's loader
    /// threads call it: an unknown token is `UnknownToken` (the DataSource turns that into a
    /// re-resolve), an unknown handle is `UnknownHandle`, and close is idempotent.
    #[test]
    fn stream_calls_block_off_runtime_and_map_errors() {
        let dir = tempfile::tempdir().unwrap();
        let c = core(dir.path());
        c.dispatch(r#"{"type":"start"}"#.into()).unwrap();
        let worker = {
            let c = c.clone();
            std::thread::spawn(move || {
                let open = c.stream_open("hocket-stream://no-such-token".into(), 0, None);
                let read = c.stream_read(4242, 1024);
                c.stream_close(4242);
                c.stream_close(4242);
                (open, read)
            })
        };
        let (open, read) = worker.join().expect("no panic on the loader thread");
        assert_eq!(open, Err(StreamError::UnknownToken));
        assert_eq!(read, Err(StreamError::UnknownHandle));
        assert!(c.shutdown(10_000));
    }

    #[test]
    fn every_core_stream_error_maps_one_to_one() {
        use hocket_core::core::stream_reader::StreamError as E;
        let cases = [
            (E::UnknownToken, StreamError::UnknownToken),
            (E::UnknownHandle, StreamError::UnknownHandle),
            (E::TooManyHandles, StreamError::TooManyHandles),
            (E::NoServer, StreamError::NoServer),
            (E::RangeNotSatisfiable, StreamError::RangeNotSatisfiable),
            (E::Status(503), StreamError::Status { code: 503 }),
            (E::ErrorEnvelope, StreamError::ErrorEnvelope),
            (
                E::Network("reset".into()),
                StreamError::Network {
                    reason: "reset".into(),
                },
            ),
            (
                E::Io("disk".into()),
                StreamError::Io {
                    reason: "disk".into(),
                },
            ),
            (E::Closed, StreamError::Closed),
            (E::ShutDown, StreamError::ShutDown),
        ];
        for (core_err, ffi_err) in cases {
            assert_eq!(StreamError::from(core_err), ffi_err);
        }
    }

    fn item(key: &str, track: &str, index: u32) -> hocket_core::api::QueueItem {
        hocket_core::api::QueueItem {
            settled: false,
            key: key.into(),
            track: hocket_core::api::TrackRef::new("srv", track),
            source: hocket_core::api::QueueSource::Context { index },
            unavailable: false,
            added: false,
            queued: false,
            ordinal: index,
            alts: vec![],
        }
    }

    /// The document crosses with its track lists emptied and everything else (the current entry,
    /// the context's kind, saved queues' metadata and counts) intact.
    #[test]
    fn session_events_cross_without_their_track_lists() {
        use hocket_core::api::{ContextKind, QueueContext, SortOrder};
        let mut doc = hocket_core::session::document::new_document("s", "id".into(), 0.0);
        doc.context = Some(QueueContext {
            source: "srv".into(),
            kind: ContextKind::AdHoc {
                label: "sel".into(),
            },
            label: "sel".into(),
            sort: SortOrder::Default,
            tracks: ["t1", "t2", "t3"]
                .map(|t| hocket_core::api::TrackRef::new("srv", t))
                .to_vec(),
        });
        doc.history = vec![item("k0", "t1", 0)];
        doc.current = Some(item("k1", "t2", 1));
        doc.upcoming = vec![item("k2", "t3", 2)];
        let saved = hocket_core::session::saved::snapshot(&doc, 0, 1.0, "sq".into()).unwrap();
        assert_eq!(saved.context.tracks.len(), 3);
        doc.saved_queues = vec![saved];
        let full = doc.clone();

        let mut event = Event::SessionChanged { document: doc };
        slim(&mut event);
        let Event::SessionChanged { document } = event else {
            unreachable!()
        };
        assert!(document.history.is_empty() && document.upcoming.is_empty());
        assert_eq!(document.current, full.current);
        let context = document.context.as_ref().unwrap();
        assert!(context.tracks.is_empty());
        assert_eq!(context.kind, full.context.as_ref().unwrap().kind);
        let sq = &document.saved_queues[0];
        assert!(sq.history.is_empty() && sq.upcoming.is_empty() && sq.context.tracks.is_empty());
        assert_eq!(sq.current, full.saved_queues[0].current);
        assert_eq!(sq.track_count, 3);
        assert_eq!(sq.label, full.saved_queues[0].label);
    }

    #[test]
    fn events_the_app_never_reads_are_dropped() {
        let search = |from_server| Event::SearchResults {
            results: hocket_core::api::SearchResults {
                request_id: "r".into(),
                query: "q".into(),
                tracks: vec![],
                albums: vec![],
                artists: vec![],
                playlists: vec![],
                from_server,
                lyrics: vec![],
                server_answered: from_server,
            },
        };
        assert!(android_reads(&search(true)));
        assert!(!android_reads(&search(false)));
        assert!(!android_reads(&Event::Log {
            level: "info".into(),
            target: "t".into(),
            message: "m".into(),
        }));
        assert!(!android_reads(&Event::ShortcutsChanged {
            shortcuts: vec![]
        }));
        assert!(android_reads(&Event::SleepTimerChanged { timer: None }));
    }

    struct FailingListener(AtomicUsize);

    impl EventListener for FailingListener {
        fn on_event(&self, _event_json: String) {
            self.0.fetch_add(1, Ordering::SeqCst);
            // What UniFFI does with an unexpected exception from the Kotlin callback.
            panic!("listener failure (expected in this test)");
        }
    }

    /// A listener that throws must not kill the actor: every later event is still offered to it
    /// and the core keeps answering.
    #[test]
    fn a_failing_listener_never_takes_the_core_down() {
        record_panics();
        let dir = tempfile::tempdir().unwrap();
        let c = core(dir.path());
        let listener = Arc::new(FailingListener(AtomicUsize::new(0)));
        c.set_listener(listener.clone());
        c.dispatch(r#"{"type":"start"}"#.into()).unwrap();
        let first = futures::executor::block_on(c.query(r#"{"type":"accounts"}"#.into()));
        assert!(
            first.is_ok(),
            "the actor answers after a failing callback: {first:?}"
        );
        let seen = listener.0.load(Ordering::SeqCst);
        assert!(seen > 0, "Start emitted events to the listener");
        c.dispatch(r#"{"type":"requestSnapshot"}"#.into()).unwrap();
        let second = futures::executor::block_on(c.query(r#"{"type":"snapshot"}"#.into()));
        assert!(second.is_ok());
        assert!(
            listener.0.load(Ordering::SeqCst) > seen,
            "later events still reach it"
        );
        assert!(c.shutdown(10_000));
    }
}
