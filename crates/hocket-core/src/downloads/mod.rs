//! Pins (never evicted) and the evictable stream cache. Owner: core-server.
//!
//! Entry points:
//! - [`Downloads::new`] with `data_dir`/`cache_dir` from `CoreConfig`, the
//!   `Db`, a `Clock` and a [`StorageProbe`] (free-space source; the platform
//!   or `fs2`-less default).
//! - Pins: [`Downloads::pin`] / [`Downloads::unpin`] / [`Downloads::pins`]
//!   (→ `Vec<api::Pin>`), [`Downloads::plan`] (→ the track ids a pin still
//!   needs, as a `JobSpec` for `JobKind::Download`), [`DownloadRunner`] which
//!   fetches them through a [`SubsonicApi`] with bounded concurrency and files
//!   out-of-space as a loud `Problem`. [`Downloads::reconcile_playlist`] keeps
//!   a playlist pin in step when the playlist changes (enqueues fetches and
//!   removals); [`Downloads::reconcile_after_sync`] keeps album pins in step
//!   with their albums after each sync, drops pinned tracks the server no
//!   longer has, and fetches again those whose file changed on the server
//!   (`pin_tracks.source_tag`). [`Downloads::set_gain`] stores gain computed at download
//!   time; when the server provides none, a background worker measures the
//!   finished file on this device ([`GainScanner`], EBU R128, one thread)
//!   and stores the result — for downloads and for complete stream-cache
//!   entries alike, so levelling works for untagged tracks.
//!   A track already complete in the stream cache (the pin's profile or the
//!   original) is moved into downloads instead of fetched again; one a
//!   reader is filling right now (the track playing) is waited for and
//!   kept the same way.
//! - Stream cache (see `stream_cache.rs`): complete and partial entries
//!   ([`Downloads::cache_begin`] / [`Downloads::cache_merge`] with
//!   [`spans::SpanSet`]s, promoted in place when whole), validated against
//!   the disk and the track's server metadata on every lookup
//!   ([`Downloads::cache_complete`], [`Downloads::cache_partial`]), dropped
//!   when a sync sees the track change
//!   ([`Downloads::invalidate_changed_sources`]) or the OS removed the file
//!   ([`Downloads::reconcile_stream_cache`]); scored eviction
//!   ([`eviction_score`], [`Downloads::enforce_cache_budget`]) that skips
//!   files in use; an automatic budget ([`Downloads::auto_cache_budget`]);
//!   traffic counters for "data saved"; [`Downloads::clear_stream_cache`].
//!   Separate directory, separate policy.
//! - [`Downloads::resolve`] → `api::MediaSource` for a track: downloaded file →
//!   cached file → stream URL with the transcoding profile chosen per network
//!   and per platform `cannot_decode` list.
//! - [`Downloads::storage_summary`] → `api::StorageSummary`.
//!
//! Layout: `<data_dir>/downloads/<server_id>/<track_id>.<suffix>` and
//! `<cache_dir>/stream/<server_id>/<track_id>[.<profile key>].<random>.<suffix>`
//! (partial entries are sparse files of the stream's full length).

mod housework;
pub mod receivers;
pub mod spans;
mod stream_cache;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};

pub use housework::ChangeNotify;
pub use stream_cache::{
    eviction_score, CacheRow, CacheSignal, EntryKey, EvictFacts, MergeOutcome, Traffic,
    TrafficTotals,
};

use futures::future::BoxFuture;
use parking_lot::RwLock;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::api::{
    self, MediaSource, NetworkKind, OfflineState, Pin, PinTarget, Platform, StorageSummary,
    TranscodingProfile,
};
use crate::audio::formats::{default_cannot_decode, needs_transcode};
use crate::db::{Db, DbError, DbResult};
use crate::jobs::{JobContext, JobError, JobResult, JobRunner, JobSpec, RetryAction};
use crate::provider::{Provider, ResolvedStream, StreamRequest};
use crate::subsonic::client::StreamOptions;
use crate::subsonic::SubsonicError;
use crate::util::Clock;
use tokio_util::sync::CancellationToken;

/// Free-space source, injected so tests can simulate a full disk.
pub trait StorageProbe: Send + Sync + 'static {
    /// Free bytes on the volume holding `path`, if known.
    fn free_bytes(&self, path: &Path) -> Option<f64>;
}

/// Default probe: unknown free space (platform layers supply a real one).
pub struct UnknownStorage;
impl StorageProbe for UnknownStorage {
    fn free_bytes(&self, _: &Path) -> Option<f64> {
        None
    }
}

/// Simulated volume (tests): `capacity` minus the bytes of files under the
/// queried directory; `None` capacity means unknown.
pub struct FixedStorage(pub parking_lot::Mutex<Option<f64>>);
impl StorageProbe for FixedStorage {
    fn free_bytes(&self, path: &Path) -> Option<f64> {
        let capacity = (*self.0.lock())?;
        Some((capacity - dir_bytes(path)).max(0.0))
    }
}

fn dir_bytes(path: &Path) -> f64 {
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0.0;
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                dir_bytes(&p)
            } else {
                e.metadata().map(|m| m.len() as f64).unwrap_or(0.0)
            }
        })
        .sum()
}

/// Measures ReplayGain of a finished file, off the playback path: the
/// download or stream-cache entry of a track the server left without a
/// track gain. Injected so tests substitute a fake; the real one needs the
/// Symphonia decoder (feature `decode`, included by `native-audio` and
/// `automix-analysis`).
pub trait GainScanner: Send + Sync + 'static {
    /// `(track gain dB, peak)` for the file, or `None` when it cannot be
    /// decoded (unsupported format, unreadable). Digital silence measures
    /// 0 dB, not `None`.
    fn scan(&self, path: &Path) -> Option<(f64, f64)>;
}

/// The real scanner: a full EBU R128 pass with the native decoder.
#[cfg(feature = "decode")]
struct NativeGainScanner;

#[cfg(feature = "decode")]
impl GainScanner for NativeGainScanner {
    fn scan(&self, path: &Path) -> Option<(f64, f64)> {
        match crate::audio::dsp::loudness::compute_replaygain(path) {
            Ok(rg) => rg.track_gain_db.map(|g| (g, rg.track_peak.unwrap_or(0.0))),
            Err(e) => {
                tracing::debug!(error = %e, path = %path.display(), "measuring ReplayGain");
                None
            }
        }
    }
}

struct GainWorker {
    scanner: RwLock<Arc<dyn GainScanner>>,
    tx: mpsc::Sender<TrackKey>,
    queued: parking_lot::Mutex<HashSet<TrackKey>>,
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Server(#[from] SubsonicError),
    #[error("out of space: need {needed} bytes, {free} free")]
    OutOfSpace { needed: f64, free: f64 },
    #[error("unknown track {0}")]
    UnknownTrack(String),
    /// An album known only from a live listing, without its songs.
    #[error("the songs on {0} aren't known yet: open the album first")]
    UnknownAlbumTracks(String),
    /// No pin wants the track any more (unpinned while the job ran).
    #[error("track {0} is no longer pinned")]
    NotPinned(String),
    /// The job was cancelled (or its pin removed) mid-fetch.
    #[error("cancelled")]
    Cancelled,
}

impl DownloadError {
    /// A failure trying again unasked can't fix: the server said no (not
    /// found, forbidden, any other 4xx but a timeout or rate limit) or the
    /// track isn't known. Network trouble, 5xx, a sign-in that may be
    /// renewed, an answer that isn't media (a captive portal's or sign-in
    /// proxy's page, an empty body, a redirect), a stream that wouldn't
    /// resolve (YouTube Music's JS host not ready) and local trouble may
    /// pass.
    pub fn is_permanent(&self) -> bool {
        match self {
            DownloadError::Server(e) => match e {
                SubsonicError::NotFound(_) | SubsonicError::Forbidden(_) => true,
                SubsonicError::Server { code, .. } => {
                    (400..500).contains(code) && *code != 408 && *code != 429
                }
                SubsonicError::Protocol(_)
                | SubsonicError::Unsupported(_)
                | SubsonicError::Auth(_)
                | SubsonicError::Network(_)
                | SubsonicError::Io(_) => false,
            },
            DownloadError::UnknownTrack(_) | DownloadError::UnknownAlbumTracks(_) => true,
            DownloadError::Db(_)
            | DownloadError::Io(_)
            | DownloadError::OutOfSpace { .. }
            | DownloadError::NotPinned(_)
            | DownloadError::Cancelled => false,
        }
    }

    /// Whether the failure counts against [`MAX_AUTO_RETRY_FAILURES`]: not
    /// when the network failed, which isn't the track's fault (and is what
    /// a job deferred for want of a network fails its track with).
    pub fn counts_toward_cap(&self) -> bool {
        !matches!(self, DownloadError::Server(SubsonicError::Network(_)))
    }
}

/// Failed attempts after which a track is no longer retried unasked (the
/// user's retry still fetches it, and clears the count).
pub const MAX_AUTO_RETRY_FAILURES: i64 = 5;

impl From<DownloadError> for JobError {
    fn from(e: DownloadError) -> Self {
        match e {
            DownloadError::Db(d) => JobError::Db(d),
            DownloadError::Cancelled => JobError::Cancelled,
            other => JobError::Failed(other.to_string()),
        }
    }
}

/// Minimum free space kept after a download (out-of-space threshold).
pub const MIN_FREE_BYTES: f64 = 200.0 * 1024.0 * 1024.0;
/// A pin waits for a stream-cache entry a reader is filling (the track
/// playing) instead of downloading it a second time, until the entry has
/// not grown for this long. The reader merges what it fetched every few MB
/// (`PERSIST_EVERY`), so a playback-paced fill of a low bit rate grows
/// about this often.
/// What a pin remembers of the server's file (`pin_tracks.source_tag`):
/// size, suffix and content type over a `tracks t` row. A change of any
/// fetches the track again; a new modification time alone (a re-tag, a
/// rescan) doesn't. Only a row with a size has one: without it, the tag is
/// unknown (NULL), and the first sync whose row has a size fills it in.
pub(crate) const PIN_TAG_SQL: &str = "COALESCE(CAST(t.size_bytes AS TEXT), '') || '|' || COALESCE(t.suffix, '') || '|' || COALESCE(t.content_type, '')";

/// Finished rows a sync plans a refresh for: marked, and not given up on
/// (the server refused the new file, or it failed too often), as for
/// [`Downloads::replan_failed`]. The user's retry starts them over.
fn refresh_due() -> String {
    format!(
        "state = 'done' AND refresh = 1 AND permanent = 0 AND failures < {MAX_AUTO_RETRY_FAILURES}"
    )
}

/// A pinned track missing from the server's library is dropped (row and
/// file) only once it stayed missing across this many syncs...
pub const VANISHED_MIN_SYNCS: i64 = 2;
/// ...and for this long since the first sync that missed it.
pub const VANISHED_MIN_AGE_MS: f64 = 7.0 * 86_400_000.0;
/// No vanished track is dropped while more than this share of the account's
/// pinned tracks is missing at once (a NAS share that dropped out, a library
/// folder unmounted): that is the server's storage, not deleted songs.
pub const VANISHED_MAX_SHARE: f64 = 0.10;
/// ...unless no more than this many are missing (a small pin set would
/// otherwise never lose a song deleted on the server).
pub const VANISHED_FEW: usize = 3;

const FILL_STALL: std::time::Duration = std::time::Duration::from_secs(120);
/// How often that wait looks at the entry again.
const FILL_POLL: std::time::Duration = std::time::Duration::from_millis(250);
/// Default (and largest automatic) budget for the stream cache.
pub const DEFAULT_CACHE_BUDGET: f64 = 2.0 * 1024.0 * 1024.0 * 1024.0;
/// Smallest automatic budget.
pub const MIN_AUTO_CACHE_BUDGET: f64 = 64.0 * 1024.0 * 1024.0;
/// Share of the cache volume an automatic budget takes.
pub const AUTO_CACHE_BUDGET_SHARE: f64 = 0.10;

/// Per-network transcoding choice. `None` profile = original.
///
/// Picked in order: the profile for this exact network, the metered one on
/// a metered connection (mobile data, a hotspot, metered Wi-Fi), the one for
/// the network's kind, the default.
#[derive(Debug, Clone, Default)]
pub struct TranscodingPolicy {
    /// Keyed by `NetworkState.network_id`.
    pub by_network_id: HashMap<String, TranscodingProfile>,
    /// For any metered connection.
    pub metered: Option<TranscodingProfile>,
    pub by_kind: HashMap<NetworkKind, TranscodingProfile>,
    pub default: Option<TranscodingProfile>,
}

impl TranscodingPolicy {
    pub fn profile_for(&self, network: Option<&api::NetworkState>) -> Option<TranscodingProfile> {
        if let Some(n) = network {
            if let Some(id) = &n.network_id {
                if let Some(p) = self.by_network_id.get(id) {
                    return Some(p.clone());
                }
            }
            if n.metered {
                if let Some(p) = &self.metered {
                    return Some(p.clone());
                }
            }
            if let Some(p) = self.by_kind.get(&n.kind) {
                return Some(p.clone());
            }
        }
        self.default.clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DownloadJobPayload {
    pub server_id: String,
    /// None for a manual refresh shared across the account's pins.
    pub target: Option<PinTarget>,
    pub transcode: bool,
}

fn kind_name(t: &PinTarget) -> &'static str {
    match t {
        PinTarget::Track { .. } => "track",
        PinTarget::Album { .. } => "album",
        PinTarget::Playlist { .. } => "playlist",
    }
}

fn target_id(t: &PinTarget) -> &str {
    match t {
        PinTarget::Track { id } | PinTarget::Album { id } | PinTarget::Playlist { id } => id,
    }
}

fn target_from(kind: &str, id: &str) -> PinTarget {
    match kind {
        "album" => PinTarget::Album { id: id.into() },
        "playlist" => PinTarget::Playlist { id: id.into() },
        _ => PinTarget::Track { id: id.into() },
    }
}

struct Inner {
    db: Db,
    clock: Arc<dyn Clock>,
    storage: Arc<dyn StorageProbe>,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    platform: Platform,
    cache_budget: RwLock<f64>,
    cache_budget_auto: RwLock<bool>,
    warn_threshold: RwLock<Option<f64>>,
    policy: RwLock<TranscodingPolicy>,
    /// Track gain a provider reported when it resolved a stream (YouTube
    /// Music's `loudnessDb`), by (source, track): used when nothing was scanned.
    provider_gain: RwLock<HashMap<(String, String), f64>>,
    network: RwLock<Option<api::NetworkState>>,
    /// `storage.prefetchOnMobileData`.
    prefetch_on_mobile_data: RwLock<bool>,
    /// `library.playlistFolders`: a playlist's download job is titled by its last name segment.
    playlist_folders: RwLock<bool>,
    cache_use: parking_lot::Mutex<CacheUse>,
    traffic: Traffic,
    /// The traffic totals last persisted.
    traffic_saved: parking_lot::Mutex<Option<TrafficTotals>>,
    /// Absent on Android and builds without a decoder unless a scanner is injected.
    gain_worker: OnceLock<GainWorker>,
    /// Names taken by writers before the startup sweep finishes.
    startup_writes: parking_lot::Mutex<Option<HashSet<PathBuf>>>,
    /// File removals and evictions off the caller's thread (`housework`).
    housework: housework::Housework,
    /// `SUM(cache_entries.bytes)` and the [`Db::cache_generation`] it was
    /// taken at (see [`Downloads::cache_bytes`]).
    cache_total: parking_lot::Mutex<Option<(u64, f64)>>,
}

/// `(server_id, track_id)`: a track whose offline state may have changed.
pub type TrackKey = (String, String);

/// A finished download: server, track, path, bytes and suffix.
type DoneRow = (String, String, Option<String>, f64, Option<String>);

/// A parked partial download nobody resumed in this long is swept at startup.
const RESUME_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

/// Which stream-cache files are in use right now, and which removals wait
/// for them. A file is in use while a reader (the loopback proxy serving
/// it) holds it open, or while its track is loaded or preloaded in the
/// player ("protected"): eviction skips it and `ClearStreamCache` defers it.
#[derive(Default)]
struct CacheUse {
    readers: HashMap<PathBuf, usize>,
    protected: std::collections::HashSet<TrackKey>,
    /// Removals deferred until the file is no longer in use. The row is
    /// removed with the file only while it still points at `path`.
    doomed: Vec<Doomed>,
}

struct Doomed {
    server_id: String,
    track_id: String,
    profile: String,
    path: PathBuf,
}

impl CacheUse {
    fn in_use(&self, server_id: &str, track_id: &str, path: &Path) -> bool {
        self.readers.get(path).is_some_and(|n| *n > 0)
            || self
                .protected
                .contains(&(server_id.to_string(), track_id.to_string()))
    }
}

#[derive(Clone)]
pub struct Downloads {
    inner: Arc<Inner>,
    /// `inner.db`, or pinned to an account epoch
    /// ([`Downloads::in_account_epoch`]).
    db: Db,
}

impl Downloads {
    fn from_inner(inner: Arc<Inner>) -> Self {
        let db = inner.db.clone();
        Downloads { inner, db }
    }

    /// A handle for work off the actor's loop (a pin reconcile): once a
    /// logout moves the account epoch past `epoch`, its database writes
    /// fail ([`Db::account_scoped`]).
    pub fn in_account_epoch(&self, epoch: u64) -> Downloads {
        Downloads {
            inner: self.inner.clone(),
            db: self.inner.db.in_account_epoch(epoch),
        }
    }

    pub fn new(
        db: Db,
        clock: Arc<dyn Clock>,
        storage: Arc<dyn StorageProbe>,
        data_dir: &Path,
        cache_dir: &Path,
        platform: Platform,
    ) -> Self {
        let downloads = Self::new_deferred(db, clock, storage, data_dir, cache_dir, platform);
        if let Err(e) = downloads.run_startup_maintenance() {
            tracing::warn!(error = %e, "reconciling the stream cache");
        }
        downloads
    }

    /// Make downloads usable immediately. The caller runs
    /// [`Self::run_startup_maintenance`] once the first screen is ready.
    pub(crate) fn new_deferred(
        db: Db,
        clock: Arc<dyn Clock>,
        storage: Arc<dyn StorageProbe>,
        data_dir: &Path,
        cache_dir: &Path,
        platform: Platform,
    ) -> Self {
        // A previous process may have died mid-fetch: those rows would
        // otherwise never be re-planned, and a fetch waiting on the
        // (now nonexistent) writer would wait forever.
        if let Err(e) = db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'wanted' WHERE state = 'downloading'",
                [],
            )?;
            c.execute("UPDATE pin_tracks SET refresh = CASE refresh WHEN 2 THEN 1 ELSE 0 END WHERE refresh >= 2", [])?;
            Ok(())
        }) {
            tracing::warn!(error = %e, "resetting interrupted downloads");
        }
        let (housework, housework_rx) = housework::Housework::new();
        let downloads = Downloads::from_inner(Arc::new(Inner {
            db,
            clock,
            storage,
            data_dir: data_dir.to_path_buf(),
            cache_dir: cache_dir.to_path_buf(),
            platform,
            cache_budget: RwLock::new(DEFAULT_CACHE_BUDGET),
            cache_budget_auto: RwLock::new(true),
            warn_threshold: RwLock::new(None),
            policy: RwLock::new(TranscodingPolicy::default()),
            provider_gain: RwLock::new(HashMap::new()),
            network: RwLock::new(None),
            prefetch_on_mobile_data: RwLock::new(false),
            playlist_folders: RwLock::new(false),
            cache_use: parking_lot::Mutex::new(CacheUse::default()),
            traffic: Traffic::default(),
            traffic_saved: parking_lot::Mutex::new(None),
            gain_worker: OnceLock::new(),
            startup_writes: parking_lot::Mutex::new(Some(HashSet::new())),
            housework,
            cache_total: parking_lot::Mutex::new(None),
        }))
        .spawn_housework(housework_rx);
        downloads.load_traffic();
        // Android uses the platform player. Even an all-features build
        // should not start decoding the offline library on the phone.
        #[cfg(feature = "decode")]
        if platform != Platform::Android {
            downloads.install_gain_scanner(Arc::new(NativeGainScanner));
        }
        downloads
    }

    /// Replace the ReplayGain measurement (tests inject a fake). The
    /// catch-up queue goes round again: files whose first scan ran with the
    /// replaced scanner get another chance.
    pub fn with_gain_scanner(self, scanner: Arc<dyn GainScanner>) -> Self {
        self.install_gain_scanner(scanner);
        self.schedule_catchup_scans();
        self
    }

    /// The scan worker: one file at a time on its own thread, nothing on
    /// the playback or pin path. Exits when the `Downloads` is gone.
    fn install_gain_scanner(&self, scanner: Arc<dyn GainScanner>) {
        let worker = self.inner.gain_worker.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            self.spawn_gain_worker(rx);
            GainWorker {
                scanner: RwLock::new(scanner.clone()),
                tx,
                queued: parking_lot::Mutex::new(HashSet::new()),
            }
        });
        *worker.scanner.write() = scanner;
    }

    fn spawn_gain_worker(&self, rx: mpsc::Receiver<TrackKey>) {
        let weak = Arc::downgrade(&self.inner);
        if let Err(e) = std::thread::Builder::new()
            .name("replaygain-scan".into())
            .spawn(move || {
                while let Ok(key) = rx.recv() {
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let worker = inner.gain_worker.get().expect("sender installed");
                    worker.queued.lock().remove(&key);
                    let scanner = worker.scanner.read().clone();
                    Downloads::from_inner(inner).run_gain_scan(&key.0, &key.1, scanner.as_ref());
                }
            })
        {
            tracing::warn!(error = %e, "spawning the ReplayGain scan worker");
        }
    }

    /// Queue an on-device ReplayGain scan for the track: when its finished
    /// file (download or complete stream-cache entry) is the only gain we
    /// will ever have, the worker measures it and stores the result.
    /// Deduplicated while a scan is already pending; a send failure (the
    /// worker never started) does not leave the key stuck in the set.
    fn schedule_gain_scan(&self, server_id: &str, track_id: &str) {
        let Some(worker) = self.inner.gain_worker.get() else {
            return;
        };
        let key = (server_id.to_string(), track_id.to_string());
        if worker.queued.lock().insert(key.clone()) && worker.tx.send(key.clone()).is_err() {
            worker.queued.lock().remove(&key);
        }
    }

    /// The worker's step: measure the track's finished file once and store
    /// the result. Skips when the server already provides a track gain, a
    /// value is already stored, or there is no complete file to measure.
    fn run_gain_scan(&self, server_id: &str, track_id: &str, scanner: &dyn GainScanner) {
        let server_gain: Option<f64> = self
            .inner
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT rg_track_gain FROM tracks WHERE server_id = ?1 AND id = ?2",
                    params![server_id, track_id],
                    |r| r.get::<_, Option<f64>>(0),
                )
                .optional()?
                .flatten())
            })
            .unwrap_or(None);
        if server_gain.is_some() || self.gain(server_id, track_id).unwrap_or(None).is_some() {
            return;
        }
        // The pin's file when there is one, else the newest complete cache
        // entry — the same track either way, only the format differs.
        let pin_path = self.downloaded_path(server_id, track_id).unwrap_or(None);
        let file = pin_path.clone().or_else(|| {
            self.inner
                .db
                .with_conn(|c| {
                    Ok(c.query_row(
                        "SELECT path FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND complete = 1 ORDER BY last_used_at DESC LIMIT 1",
                        params![server_id, track_id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?)
                })
                .unwrap_or(None)
                .map(PathBuf::from)
                .filter(|p| p.exists())
        });
        let Some(file) = file else {
            return;
        };
        let Some((gain_db, peak)) = scanner.scan(&file) else {
            tracing::debug!(path = %file.display(), "ReplayGain scan could not decode the file");
            return;
        };
        tracing::info!(track = %track_id, gain_db, peak, "stored a measured ReplayGain");
        if pin_path.is_some() {
            let _ = self.set_gain(server_id, track_id, Some(gain_db), Some(peak));
        } else {
            let _ = self.db.with_conn(|c| {
                c.execute(
                    "UPDATE cache_entries SET gain_db = ?3, peak = ?4 WHERE server_id = ?1 AND track_id = ?2 AND path = ?5 AND complete = 1",
                    params![server_id, track_id, gain_db, peak, file.to_string_lossy().as_ref()],
                )?;
                Ok(())
            });
        }
    }

    /// A writer may start after the sweep read the index, then finish before
    /// it reaches the file. Remember its name for the entire sweep. The
    /// prefix is the sanitised track id, shared with every profile, temp
    /// and resume file for the track in this directory.
    fn note_startup_write(&self, path: &Path) {
        if let Some(writes) = self.inner.startup_writes.lock().as_mut() {
            writes.insert(path.with_file_name(path.file_prefix().unwrap_or_default()));
        }
    }

    /// Serialise just the removal with writers taking the name. Directory
    /// walks, index reads and validation run without this lock.
    fn unless_startup_write(
        &self,
        path: &Path,
        remove: impl FnOnce() -> DbResult<()>,
    ) -> DbResult<()> {
        let writes = self.inner.startup_writes.lock();
        if let Some(names) = writes.as_ref() {
            if names.contains(&path.with_file_name(path.file_prefix().unwrap_or_default())) {
                return Ok(());
            }
            self.db.with_conn(|_| Ok(()))?;
        } else {
            drop(writes);
        }
        remove()
    }

    fn sweep_file(&self, path: &Path) {
        if let Err(e) = self.unless_startup_write(path, || {
            if path.is_file() {
                std::fs::remove_file(path)?;
            }
            Ok(())
        }) {
            tracing::warn!(error = %e, "removing stale audio file");
        }
    }

    /// A blocking sweep may outlive its actor. Fence its file removals as
    /// well as its scoped DB writes before another core can use this directory.
    pub(crate) fn stop_startup_maintenance(&self) {
        let _writes = self.inner.startup_writes.lock();
        self.db.bump_account_epoch();
    }

    /// Startup: drop temp files a previous process left mid-write, and
    /// files no cache row references (the rebuildable `cache_entries` table
    /// may have been dropped by a migration).
    fn sweep_stream_cache(&self) {
        let root = self.inner.cache_dir.join("stream");
        // Unknown index (a database error): only temp files go.
        let known: Option<HashSet<String>> = self
            .db
            .reader()
            .with_conn(|c| {
                let mut st = c.prepare_cached("SELECT path FROM cache_entries")?;
                let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .ok();
        let Ok(servers) = std::fs::read_dir(&root) else {
            return;
        };
        for dir in servers.flatten().filter(|e| e.path().is_dir()) {
            let Ok(files) = std::fs::read_dir(dir.path()) else {
                continue;
            };
            for f in files.flatten() {
                let p = f.path();
                let part = p.extension().is_some_and(|e| e == "part");
                let orphan = known
                    .as_ref()
                    .is_some_and(|k| !k.contains(p.to_string_lossy().as_ref()));
                if (part || orphan) && !self.is_doomed(&p) {
                    self.sweep_file(&p);
                }
            }
        }
    }

    /// Startup: temp files in the downloads directories nothing will
    /// finish: `.part` files of a process that died mid-download, and
    /// partials parked for resuming ([`resume_path`]) that no fetch picked
    /// up within [`RESUME_MAX_AGE`] (their pin went, or the file changed).
    ///
    /// Finished files no pin row names go too: a download that completed
    /// after its pin was removed (by a process that died before deleting
    /// it), or an account's folder its removal left behind.
    ///
    /// [`resume_path`]: crate::subsonic::transport::resume_path
    fn sweep_download_temps(&self) {
        let Ok(servers) = std::fs::read_dir(self.inner.data_dir.join("downloads")) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for dir in servers.flatten().filter(|e| e.path().is_dir()) {
            let Ok(files) = std::fs::read_dir(dir.path()) else {
                continue;
            };
            // By file name: a moved data directory leaves the stored paths
            // stale, not the files unowned. Unknown (a database error):
            // nothing is an orphan.
            let sid = dir.file_name().to_string_lossy().into_owned();
            let owned = self.download_file_names(&sid).ok();
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let stale = if name.ends_with(".part") {
                    true
                } else if name.ends_with(".resume") || name.ends_with(".resume.meta") {
                    f.metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| now.duration_since(t).ok())
                        .is_some_and(|age| age > RESUME_MAX_AGE)
                } else {
                    owned.as_ref().is_some_and(|o| !o.contains(&name))
                };
                if stale {
                    self.sweep_file(&f.path());
                }
            }
        }
    }

    /// The file names `server_id`'s pin rows name.
    fn download_file_names(&self, server_id: &str) -> DbResult<HashSet<String>> {
        let paths: Vec<String> = self.db.reader().with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT path FROM pin_tracks WHERE server_id = ?1 AND path IS NOT NULL",
            )?;
            let rows = st.query_map([server_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        Ok(paths
            .iter()
            .filter_map(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect())
    }

    /// Run once after opening. File and index scans can overlap playback
    /// and pin jobs, which validate their own files before using them.
    pub(crate) fn run_startup_maintenance(&self) -> DbResult<Vec<TrackKey>> {
        let changed = self.db.with_conn(|_| Ok(())).and_then(|()| {
            self.sweep_stream_cache();
            self.sweep_download_temps();
            self.reconcile_stream_cache()
        });
        // A logout cancels the work, but must still release the name set.
        self.inner.startup_writes.lock().take();
        self.schedule_catchup_scans();
        changed
    }

    /// The scan queue lives in memory: a process that died between a file's
    /// completion and its scan loses the measurement. Completed files
    /// without a stored gain go back in; the worker's own skip checks make
    /// the extra entries cheap (server-tagged tracks are dropped there).
    fn schedule_catchup_scans(&self) {
        if self.inner.gain_worker.get().is_none() {
            return;
        }
        let Ok(candidates) = self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT server_id, track_id FROM pin_tracks WHERE state = 'done' AND gain_db IS NULL
                 UNION
                 SELECT server_id, track_id FROM cache_entries WHERE complete = 1 AND gain_db IS NULL",
            )?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        }) else {
            return;
        };
        for (server_id, track_id) in candidates {
            self.schedule_gain_scan(&server_id, &track_id);
        }
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn downloads_dir(&self, server_id: &str) -> PathBuf {
        self.inner.data_dir.join("downloads").join(server_id)
    }

    pub fn stream_cache_dir(&self, server_id: &str) -> PathBuf {
        self.inner.cache_dir.join("stream").join(server_id)
    }

    /// Logout: the downloaded and stream-cache folders move (rename) into
    /// the trash folders at once, for [`sweep_trash`](Self::sweep_trash) to
    /// delete off the loop; a folder that can't move is deleted here. Cancel
    /// the download jobs first. A cache file a reader still holds moves
    /// along and goes with the trash. The rows go with the database wipe.
    pub fn remove_all_files(&self) -> DbResult<()> {
        self.clear_stream_cache_of(None)?;
        let roots = [
            self.inner.data_dir.join("downloads"),
            self.inner.cache_dir.join("stream"),
        ];
        for (dir, trash) in roots.into_iter().zip(self.trash_dirs()) {
            if !dir.exists() {
                continue;
            }
            let moved = std::fs::create_dir_all(&trash).and_then(|_| {
                let mut n = self.now() as u64;
                loop {
                    let to = trash.join(format!("logout.{n}"));
                    if !to.exists() {
                        return std::fs::rename(&dir, &to);
                    }
                    n += 1;
                }
            });
            if moved.is_err() {
                let _ = remove_dir_logged(&dir);
            }
        }
        Ok(())
    }

    /// At start: the folders of accounts other than `keep` (logged out of)
    /// go.
    pub fn remove_foreign_files(&self, keep: &[&str]) {
        for root in [
            self.inner.data_dir.join("downloads"),
            self.inner.cache_dir.join("stream"),
        ] {
            remove_foreign_dirs(&root, keep);
        }
    }

    /// Delete everything the trash folders hold (a logout's files, or an
    /// older build's removed accounts'). Off the loop: it may be a lot.
    /// Goes on past a failure and returns the first; the next start tries
    /// again.
    pub fn sweep_trash(&self) -> std::io::Result<()> {
        let mut first = Ok(());
        for trash in self.trash_dirs() {
            let entries = match std::fs::read_dir(&trash) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    keep_first(&mut first, Err(e));
                    continue;
                }
            };
            for e in entries.flatten() {
                keep_first(&mut first, remove_dir_logged(&e.path()));
            }
        }
        first
    }

    /// Where a logout's downloads and stream-cache folders wait to be
    /// deleted (on the same volume, so moving them there is a rename).
    fn trash_dirs(&self) -> [PathBuf; 2] {
        [
            self.inner.data_dir.join("downloads.trash"),
            self.inner.cache_dir.join("stream.trash"),
        ]
    }

    pub fn set_cache_budget(&self, bytes: f64) {
        *self.inner.cache_budget.write() = bytes.max(0.0);
    }

    pub fn cache_budget(&self) -> f64 {
        *self.inner.cache_budget.read()
    }

    pub fn set_warn_threshold(&self, bytes: Option<f64>) {
        *self.inner.warn_threshold.write() = bytes;
    }

    pub fn set_transcoding_policy(&self, policy: TranscodingPolicy) {
        *self.inner.policy.write() = policy;
    }

    /// `Command::SetTranscodingProfile { network_id, profile }`.
    pub fn set_transcoding_profile(&self, network_id: Option<String>, profile: TranscodingProfile) {
        let mut p = self.inner.policy.write();
        match network_id {
            Some(id) => {
                p.by_network_id.insert(id, profile);
            }
            None => p.default = Some(profile),
        }
    }

    pub fn set_network(&self, network: Option<api::NetworkState>) {
        *self.inner.network.write() = network;
    }

    pub fn set_prefetch_on_mobile_data(&self, on: bool) {
        *self.inner.prefetch_on_mobile_data.write() = on;
    }

    pub fn set_playlist_folders(&self, on: bool) {
        *self.inner.playlist_folders.write() = on;
    }

    /// On a metered network without `storage.prefetchOnMobileData`, or
    /// offline (offline mode switched on under an open stream): fetch only a
    /// little ahead of what plays (the rest may never be heard).
    pub fn fetch_ahead_limited(&self) -> bool {
        match self.inner.network.read().as_ref() {
            Some(n) if n.kind == api::NetworkKind::Offline => true,
            Some(n) if n.metered => !*self.inner.prefetch_on_mobile_data.read(),
            _ => false,
        }
    }

    fn now(&self) -> f64 {
        self.inner.clock.now_ms()
    }

    // -- pins ---------------------------------------------------------------

    /// Create (or re-affirm) a pin and materialise its wanted tracks. Returns
    /// the `JobSpec` to submit for fetching, or `None` when nothing is missing.
    pub fn pin(
        &self,
        server_id: &str,
        target: &PinTarget,
        transcode: bool,
    ) -> Result<Option<JobSpec>, DownloadError> {
        let (label, cover) = self.describe(server_id, target)?;
        // A pin made before keeps how it downloads (a retry re-pins with
        // whatever the caller says; the stored choice and profile stand).
        let transcode = self.pin_transcoded(server_id, target)?.unwrap_or(transcode);
        if let PinTarget::Album { id } = target {
            // A catalogue album seen only in a list (search, an artist's
            // page) has no songs yet: a pin of it would download nothing.
            if self.db.album(id)?.is_none() && self.member_ids(server_id, target)?.is_empty() {
                return Err(DownloadError::UnknownAlbumTracks(label));
            }
        }
        let profile = if transcode {
            self.profile_for_downloads()
                .map(|p| serde_json::to_string(&p).unwrap_or_default())
        } else {
            None
        };
        let now = self.now();
        self.db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO pins(server_id, target_kind, target_id, label, cover_art, created_at, transcoded, profile) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(server_id, target_kind, target_id) DO UPDATE SET label = excluded.label, cover_art = excluded.cover_art",
                params![server_id, kind_name(target), target_id(target), label, cover, now, transcode as i64, profile],
            )?;
            Ok(())
        })?;
        self.materialise(server_id, target)?;
        self.plan(server_id, target, transcode)
    }

    /// Remove a pin and delete files no other pin needs. The rows and the
    /// offline states change now; the files go on the housework thread.
    /// Returns how many files were handed over for removal.
    pub fn unpin(&self, server_id: &str, target: &PinTarget) -> Result<usize, DownloadError> {
        let kind = kind_name(target);
        let id = target_id(target);
        let orphans: Vec<(String, Option<String>)> = self.db.with_tx(|tx| {
            tx.execute("DELETE FROM pins WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3", params![server_id, kind, id])?;
            // Another pin that merely *wants* one of these tracks inherits the
            // finished file instead of re-downloading it later (L3).
            satisfy_wanted_from_done(tx, server_id, None)?;
            let mut st = tx.prepare_cached(
                "SELECT track_id, path FROM pin_tracks WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3 AND track_id NOT IN (SELECT track_id FROM pin_tracks WHERE server_id = ?1 AND NOT (target_kind = ?2 AND target_id = ?3))",
            )?;
            let rows = st.query_map(params![server_id, kind, id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let orphans = rows.collect::<Result<Vec<_>, _>>()?;
            tx.execute("DELETE FROM pin_tracks WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3", params![server_id, kind, id])?;
            Ok(orphans)
        })?;
        let ids: Vec<&str> = orphans.iter().map(|(t, _)| t.as_str()).collect();
        self.refresh_offline_many(server_id, &ids)?;
        let files = orphans
            .into_iter()
            .filter_map(|(t, p)| Some((t, PathBuf::from(p?))))
            .collect();
        Ok(self.remove_files_later(server_id, files))
    }

    pub fn pins(&self, server_id: &str) -> DbResult<Vec<Pin>> {
        // Per row not on the device: fetched by a queued or running job of
        // the pin (or being fetched now) → coming; pending in a paused job
        // of it, or wanted with no job → paused; failed with no job →
        // failed. The jobs' pending items are grouped once per (pin, track)
        // and joined to the rows, then the rows grouped per pin: a single
        // pass over each, whatever the number of pins or pending items.
        self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "WITH jt AS (
                     SELECT json_extract(j.payload, '$.target.type') AS kind, json_extract(j.payload, '$.target.data.id') AS tid, ji.item AS item,
                            max(j.state IN ('queued','running')) AS active, max(j.state = 'paused') AS held
                     FROM job_items ji JOIN jobs j ON j.id = ji.job_id
                     WHERE j.kind = 'download' AND j.state IN ('queued','running','paused') AND ji.state = 'pending'
                       AND json_extract(j.payload, '$.serverId') = ?1
                     GROUP BY 1, 2, 3),
                 agg AS (
                     SELECT t.target_kind AS kind, t.target_id AS tid, count(*) AS n,
                            sum(t.state = 'done') AS done,
                            sum(CASE WHEN t.state = 'done' THEN t.bytes ELSE 0 END) AS bytes,
                            sum(t.state = 'failed' AND COALESCE(jt.active OR jt.held, 0) = 0) AS failed,
                            sum(t.state = 'downloading' OR (t.state IN ('wanted','failed') AND COALESCE(jt.active, 0))) AS coming,
                            sum(t.state IN ('wanted','failed') AND COALESCE(jt.active, 0) = 0 AND (COALESCE(jt.held, 0) OR t.state = 'wanted')) AS paused
                     FROM pin_tracks t LEFT JOIN jt ON jt.kind = t.target_kind AND jt.tid = t.target_id AND jt.item = t.track_id
                     WHERE t.server_id = ?1
                     GROUP BY t.target_kind, t.target_id)
                 SELECT p.target_kind, p.target_id, p.label, p.cover_art, p.created_at, p.transcoded,
                        COALESCE(a.n, 0), COALESCE(a.done, 0), COALESCE(a.bytes, 0.0), COALESCE(a.failed, 0), COALESCE(a.coming, 0), COALESCE(a.paused, 0)
                 FROM pins p LEFT JOIN agg a ON a.kind = p.target_kind AND a.tid = p.target_id
                 WHERE p.server_id = ?1 ORDER BY p.created_at DESC",
            )?;
            let rows = st.query_map(params![server_id], |r| {
                let kind: String = r.get(0)?;
                let id: String = r.get(1)?;
                let mut pin = Pin {
                    target: target_from(&kind, &id),
                    label: r.get(2)?,
                    cover_art: r.get(3)?,
                    created_at: r.get(4)?,
                    transcoded: r.get::<_, i64>(5)? != 0,
                    track_count: r.get::<_, i64>(6)?.max(0) as u32,
                    downloaded_count: r.get::<_, i64>(7)?.max(0) as u32,
                    bytes: r.get::<_, f64>(8)?,
                    failed_count: r.get::<_, i64>(9)?.max(0) as u32,
                    coming_count: r.get::<_, i64>(10)?.max(0) as u32,
                    paused_count: r.get::<_, i64>(11)?.max(0) as u32,
                    state: api::PinState::Downloading,
                    waiting: None,
                };
                // Without the queue's hold: the actor settles it again with it.
                pin.settle_state(None);
                Ok(pin)
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// The stored pin's `transcoded`, when `target` is pinned.
    pub(crate) fn pin_transcoded(
        &self,
        server_id: &str,
        target: &PinTarget,
    ) -> DbResult<Option<bool>> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT transcoded FROM pins WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                params![server_id, kind_name(target), target_id(target)],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|t| t != 0))
        })
    }

    pub fn is_pinned(&self, server_id: &str, target: &PinTarget) -> DbResult<bool> {
        self.db.with_conn(|c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM pins WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                params![server_id, kind_name(target), target_id(target)],
                |r| r.get(0),
            )?;
            Ok(n > 0)
        })
    }

    /// A pin's label and cover. Songs and albums a provider answered live
    /// (YouTube Music's catalogue) have no mirror row: the catalogue
    /// describes them.
    fn describe(
        &self,
        server_id: &str,
        target: &PinTarget,
    ) -> Result<(String, Option<String>), DownloadError> {
        let db = &self.db;
        Ok(match target {
            PinTarget::Track { id } => {
                let t = match db.track_ref(&api::TrackRef::new(server_id, id.as_str()))? {
                    Some(t) => t,
                    None => db
                        .track(id)?
                        .ok_or_else(|| DownloadError::UnknownTrack(id.clone()))?,
                };
                // Kept as its album's cover, as the song shows it: one image
                // per album (`Db::album_cover_for`).
                (t.title, t.cover_art.map(|c| db.album_cover_for(&c)))
            }
            PinTarget::Album { id } => match db.album(id)? {
                Some(a) => (a.name, a.cover_art),
                None => match self.catalogue_album(server_id, id)? {
                    Some(c) => (c.album.name, c.album.cover_art),
                    None => (id.clone(), None),
                },
            },
            PinTarget::Playlist { id } => match db.playlist(id)? {
                Some(p) => (p.name, p.cover_art),
                None => (id.clone(), None),
            },
        })
    }

    /// `server_id`'s catalogue copy of an album.
    fn catalogue_album(
        &self,
        server_id: &str,
        id: &str,
    ) -> DbResult<Option<crate::db::catalogue::CatalogueAlbum>> {
        Ok(self
            .inner
            .db
            .catalogue_album(id)?
            .filter(|c| c.album.server_id == server_id))
    }

    /// The songs a pin of `target` under `server_id` downloads (from the
    /// mirror, else the live catalogue): for a playlist, those from that
    /// source.
    fn member_ids(&self, server_id: &str, target: &PinTarget) -> DbResult<Vec<String>> {
        Ok(match target {
            PinTarget::Track { id } => vec![id.clone()],
            PinTarget::Album { id } => {
                let mirror = album_member_ids(&self.db, server_id, Some(id))?
                    .remove(id)
                    .unwrap_or_default();
                if mirror.is_empty() {
                    self.catalogue_album(server_id, id)?
                        .map(|c| c.tracks)
                        .unwrap_or_default()
                } else {
                    mirror
                }
            }
            PinTarget::Playlist { id } => self.db.playlist_track_ids_on(id, server_id)?,
        })
    }

    /// Insert `wanted` rows for members not yet tracked. Playlists re-run
    /// this on change, album pins after each sync
    /// ([`reconcile_after_sync`](Self::reconcile_after_sync)).
    fn materialise(&self, server_id: &str, target: &PinTarget) -> Result<(), DownloadError> {
        let members = self.member_ids(server_id, target)?;
        let kind = kind_name(target);
        let id = target_id(target);
        self.db.with_tx(|tx| {
            // Only for a pin that still exists (unpinned meanwhile, from
            // another thread: no rows that nothing owns).
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO pin_tracks(server_id, target_kind, target_id, track_id, state)
                 SELECT ?1, ?2, ?3, ?4, 'wanted' WHERE EXISTS (SELECT 1 FROM pins WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3)",
            )?;
            for m in &members {
                st.execute(params![server_id, kind, id, m])?;
            }
            // A file another pin already fetched satisfies this one too.
            satisfy_wanted_from_done(tx, server_id, Some((kind, id)))?;
            Ok(())
        })?;
        Ok(())
    }

    /// Job spec fetching whatever the pin still needs. Tracks still pending in
    /// an unfinished download job for this pin are left to it, so re-planning
    /// while a job runs (a sync reconciling a playlist pin, a second tap on
    /// download) doesn't start a duplicate job for the same tracks. Other
    /// pins' jobs don't count: they stop once their own pin goes, and
    /// `claim` already keeps two jobs from fetching one track at once.
    pub fn plan(
        &self,
        server_id: &str,
        target: &PinTarget,
        transcode: bool,
    ) -> Result<Option<JobSpec>, DownloadError> {
        self.plan_rows(server_id, target, transcode, "state IN ('wanted','failed')")
    }

    /// [`plan`](Self::plan) for the pin's rows matching `rows` (SQL over
    /// `pin_tracks`).
    fn plan_rows(
        &self,
        server_id: &str,
        target: &PinTarget,
        transcode: bool,
        rows: &str,
    ) -> Result<Option<JobSpec>, DownloadError> {
        let missing: Vec<(String, bool)> = self.db.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT track_id, state = 'done' FROM pin_tracks WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3 AND {rows}
                 AND track_id NOT IN (
                     SELECT ji.item FROM job_items ji JOIN jobs j ON j.id = ji.job_id
                     WHERE j.kind = 'download' AND j.state IN ('queued','running','paused') AND ji.state = 'pending'
                       AND json_extract(j.payload, '$.serverId') = ?1
                       AND json_extract(j.payload, '$.target.type') = ?2
                       AND json_extract(j.payload, '$.target.data.id') = ?3)
                 ORDER BY rowid"
            ))?;
            let rows = st.query_map(params![server_id, kind_name(target), target_id(target)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        if missing.is_empty() {
            return Ok(None);
        }
        // A refresh's old file still plays: the track stays downloaded.
        for (m, _) in missing.iter().filter(|(_, done)| !done) {
            self.inner
                .db
                .set_track_offline(server_id, m, OfflineState::Downloading)?;
        }
        let missing: Vec<String> = missing.into_iter().map(|(m, _)| m).collect();
        let (label, _) = self.describe(server_id, target)?;
        Ok(Some(self.download_job(
            server_id, target, transcode, label, missing,
        )?))
    }

    fn download_job(
        &self,
        server_id: &str,
        target: &PinTarget,
        transcode: bool,
        mut label: String,
        missing: Vec<String>,
    ) -> DbResult<JobSpec> {
        // The pin keeps the raw name (the UI names it); the job's title is shown as is.
        if matches!(target, PinTarget::Playlist { .. }) {
            label =
                crate::playlist_folders::display_name(&label, *self.inner.playlist_folders.read());
        }
        let payload = serde_json::to_string(&DownloadJobPayload {
            server_id: server_id.into(),
            target: Some(target.clone()),
            transcode,
        })
        .map_err(DbError::from)?;
        Ok(
            JobSpec::new(api::JobKind::Download, format!("Download {label}"))
                .payload(payload)
                .items(missing),
        )
    }

    /// Fetch jobs for this account's pins with wanted tracks no unfinished
    /// job is fetching: pins restored from a version-10 backup, which come
    /// without their jobs. Run once, after the account's first sync
    /// (planning and fetching need its tracks, and an account that synced
    /// is signed in); see `restore_v10::REPLAN_PREFIX`.
    pub fn replan_wanted(&self, server_id: &str) -> Result<Vec<JobSpec>, DownloadError> {
        let mut out = vec![];
        for pin in self.pins(server_id)? {
            let unplanned: i64 = self.db.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM pin_tracks WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3 AND state = 'wanted'
                     AND track_id NOT IN (
                         SELECT ji.item FROM job_items ji JOIN jobs j ON j.id = ji.job_id
                         WHERE j.kind = 'download' AND j.state IN ('queued','running','paused') AND ji.state = 'pending'
                           AND json_extract(j.payload, '$.serverId') = ?1
                           AND json_extract(j.payload, '$.target.type') = ?2
                           AND json_extract(j.payload, '$.target.data.id') = ?3)",
                    params![server_id, kind_name(&pin.target), target_id(&pin.target)],
                    |r| r.get(0),
                )?)
            })?;
            if unplanned > 0 {
                if let Some(spec) = self.plan(server_id, &pin.target, pin.transcoded)? {
                    out.push(spec);
                }
            }
        }
        Ok(out)
    }

    /// Fetch jobs for this account's pins with tracks that failed in a way
    /// that may pass (on a network that went away, a server that wasn't
    /// reachable) and no unfinished job is fetching: the account is
    /// reachable again. Only those tracks: not ones still `wanted` (a job the
    /// user cancelled stays cancelled), not ones the server refused, nor ones
    /// that failed [`MAX_AUTO_RETRY_FAILURES`] times.
    pub fn replan_failed(&self, server_id: &str) -> Result<Vec<JobSpec>, DownloadError> {
        let rows =
            format!("state = 'failed' AND permanent = 0 AND failures < {MAX_AUTO_RETRY_FAILURES}");
        let mut out = vec![];
        for pin in self.pins(server_id)? {
            if let Some(spec) = self.plan_rows(server_id, &pin.target, pin.transcoded, &rows)? {
                out.push(spec);
            }
        }
        Ok(out)
    }

    /// One transfer per physical download. Prefer original quality when
    /// a track belongs to pins with different transcoding preferences.
    pub(crate) fn refresh_audio(&self, server_id: &str) -> DbResult<Vec<JobSpec>> {
        let groups = self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT t.track_id, MIN(p.transcoded) FROM pin_tracks t
                 JOIN pins p USING(server_id, target_kind, target_id)
                 WHERE t.server_id = ?1 AND t.state = 'done'
                   AND t.track_id NOT IN (
                      SELECT i.item FROM job_items i JOIN jobs j ON j.id = i.job_id
                       WHERE j.kind = 'download' AND j.state IN ('queued','running','paused')
                         AND i.state = 'pending' AND json_extract(j.payload, '$.serverId') = ?1)
                 GROUP BY t.track_id",
            )?;
            let mut groups = [Vec::new(), Vec::new()];
            let mut rows = st.query([server_id])?;
            while let Some(row) = rows.next()? {
                groups[usize::from(row.get::<_, bool>(1)?)].push(row.get::<_, String>(0)?);
            }
            Ok(groups)
        })?;
        let mut specs = vec![];
        for (index, items) in groups.into_iter().enumerate() {
            if !items.is_empty() {
                let payload = DownloadJobPayload {
                    server_id: server_id.into(),
                    target: None,
                    transcode: index == 1,
                };
                specs.push(
                    JobSpec::new(api::JobKind::Download, "Refresh downloaded audio")
                        .payload(serde_json::to_string(&payload)?)
                        .items(items),
                );
            }
        }
        Ok(specs)
    }

    /// The user retries the pin's downloads: its tracks' failure counts and
    /// "a retry can't fix it" marks start over, so the core's own retries
    /// try them again too.
    pub fn reset_failures(&self, server_id: &str, target: &PinTarget) -> DbResult<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET failures = 0, permanent = 0
                 WHERE server_id = ?1 AND (failures > 0 OR permanent != 0) AND track_id IN (
                     SELECT track_id FROM pin_tracks WHERE server_id = ?1 AND target_kind = ?2 AND target_id = ?3)",
                params![server_id, kind_name(target), target_id(target)],
            )?;
            Ok(())
        })
    }

    /// [`reset_failures`](Self::reset_failures) for the pin a download job
    /// fetches for (the user retries the job). Nothing for another kind of
    /// job.
    pub fn reset_job_failures(&self, payload: &str) -> DbResult<()> {
        match serde_json::from_str::<DownloadJobPayload>(payload) {
            Ok(DownloadJobPayload {
                server_id,
                target: Some(target),
                ..
            }) => self.reset_failures(&server_id, &target),
            _ => Ok(()),
        }
    }

    /// Unfinished download jobs fetching for this pin.
    pub fn unfinished_jobs(&self, server_id: &str, target: &PinTarget) -> DbResult<Vec<String>> {
        self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT id FROM jobs WHERE kind = 'download' AND state IN ('queued','running','paused')
                 AND json_extract(payload, '$.serverId') = ?1
                 AND json_extract(payload, '$.target.type') = ?2
                 AND json_extract(payload, '$.target.data.id') = ?3",
            )?;
            let rows = st.query_map(params![server_id, kind_name(target), target_id(target)], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// A pinned playlist changed: add new members, drop removed ones (deleting
    /// files no other pin needs). Returns a fetch job for additions, if any.
    pub fn reconcile_playlist(
        &self,
        server_id: &str,
        playlist_id: &str,
    ) -> Result<Option<JobSpec>, DownloadError> {
        let target = PinTarget::Playlist {
            id: playlist_id.into(),
        };
        if !self.is_pinned(server_id, &target)? {
            return Ok(None);
        }
        // A playlist deleted (or unshared) on the server leaves the mirror,
        // and with it all its members. That is not "every song was removed":
        // keep the pin and its files, so what was downloaded stays playable.
        if self.db.playlist(playlist_id)?.is_none() {
            return Ok(None);
        }
        let members = self.member_ids(server_id, &target)?;
        let tracked: Vec<(String, Option<String>)> = self.db.with_conn(|c| {
            let mut st = c.prepare_cached("SELECT track_id, path FROM pin_tracks WHERE server_id = ?1 AND target_kind = 'playlist' AND target_id = ?2")?;
            let rows = st.query_map(params![server_id, playlist_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let transcoded: bool = self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT transcoded FROM pins WHERE server_id = ?1 AND target_kind = 'playlist' AND target_id = ?2",
                params![server_id, playlist_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
                != 0)
        })?;
        let members: HashSet<&String> = members.iter().collect();
        let dropped: Vec<&(String, Option<String>)> = tracked
            .iter()
            .filter(|(t, _)| !members.contains(t))
            .collect();
        // One transaction for every song the playlist lost: the rows go, and
        // a file no other pin has finished is removed (off this thread).
        let unneeded: Vec<(String, PathBuf)> = self.db.with_tx(|tx| {
            let mut delete = tx.prepare_cached(
                "DELETE FROM pin_tracks WHERE server_id = ?1 AND target_kind = 'playlist' AND target_id = ?2 AND track_id = ?3",
            )?;
            let mut held = tx.prepare_cached(
                "SELECT count(*) FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND state = 'done'",
            )?;
            let mut unneeded = vec![];
            for (track_id, path) in &dropped {
                delete.execute(params![server_id, playlist_id, track_id])?;
                let n: i64 = held.query_row(params![server_id, track_id], |r| r.get(0))?;
                if let (0, Some(p)) = (n, path) {
                    unneeded.push((track_id.clone(), PathBuf::from(p)));
                }
            }
            Ok(unneeded)
        })?;
        let ids: Vec<&str> = dropped.iter().map(|(t, _)| t.as_str()).collect();
        self.refresh_offline_many(server_id, &ids)?;
        self.remove_files_later(server_id, unneeded);
        self.materialise(server_id, &target)?;
        self.plan(server_id, &target, transcoded)
    }

    /// After `server_id`'s library sync finished, pins follow what changed on
    /// the server:
    /// - tracks gone from the library (removed, or given a new id by a path
    ///   change) leave every pin, and their files go;
    /// - album pins take the album's tracks as the server has them now
    ///   (songs added since the pin, or not synced yet when it was made, are
    ///   fetched; songs no longer on the album leave the pin);
    /// - downloads whose file changed on the server since (upgraded,
    ///   replaced: its size, suffix or content type differs) are fetched
    ///   again. The old file stays `done` and playable until the new one
    ///   replaces it.
    ///
    /// Only those tracks are planned: a pin's other `wanted` or `failed`
    /// tracks (a job the user cancelled, a retry that gave up) are left as
    /// they are. Returns the fetch jobs and whether any pin changed.
    pub fn reconcile_after_sync(
        &self,
        server_id: &str,
    ) -> Result<(Vec<JobSpec>, bool), DownloadError> {
        let mut changed = self.drop_vanished_tracks(server_id)?;
        // A refresh leaves the pin as it shows (its rows stay `done`).
        let mut fresh = self.refetch_changed_sources(server_id)?;
        let (mut added, removed) = self.reconcile_albums(server_id)?;
        changed |= removed || !added.is_empty();
        let mut specs = vec![];
        for pin in self.pins(server_id)? {
            let key = (
                kind_name(&pin.target).to_string(),
                target_id(&pin.target).to_string(),
            );
            let mut plan = fresh.remove(&key).unwrap_or_default();
            if let PinTarget::Album { id } = &pin.target {
                plan.extend(added.remove(id).unwrap_or_default());
            }
            if plan.is_empty() {
                continue;
            }
            let rows = format!(
                "(state = 'wanted' OR ({})) AND track_id IN ({})",
                refresh_due(),
                sql_text_list(&plan)
            );
            if let Some(spec) = self.plan_rows(server_id, &pin.target, pin.transcoded, &rows)? {
                specs.push(spec);
            }
        }
        Ok((specs, changed))
    }

    /// Album and track pin rows of `server_id` whose track the library no
    /// longer has (nor the live catalogue) are dropped, and their files
    /// removed unless a playlist pin still lists the track (playlist pins
    /// follow the playlist: `reconcile_playlist`); a track pin left without
    /// its track goes too.
    ///
    /// Not after one sync: a server can hide files it can't read for a while
    /// (Navidrome's "missing" files while a NAS share is down). A row goes
    /// once its track was missing in [`VANISHED_MIN_SYNCS`] syncs and for
    /// [`VANISHED_MIN_AGE_MS`]; until then the row and the file stay. While
    /// more than [`VANISHED_MAX_SHARE`] of the account's pinned tracks are
    /// missing at once, nothing is dropped. Nothing either when the account's
    /// mirror is empty (being rebuilt, or the server's library missing).
    fn drop_vanished_tracks(&self, server_id: &str) -> Result<bool, DownloadError> {
        let reader = self.db.reader();
        let (have, total, gone): (i64, i64, Vec<String>) = reader.with_conn(|c| {
            let have = c.query_row(
                "SELECT count(*) FROM tracks WHERE server_id = ?1",
                [server_id],
                |r| r.get(0),
            )?;
            let total = c.query_row(
                "SELECT count(DISTINCT track_id) FROM pin_tracks WHERE server_id = ?1 AND target_kind IN ('album', 'track')",
                [server_id],
                |r| r.get(0),
            )?;
            let mut st = c.prepare_cached(
                "SELECT DISTINCT pt.track_id FROM pin_tracks pt WHERE pt.server_id = ?1 AND pt.target_kind IN ('album', 'track')
                 AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.server_id = pt.server_id AND t.id = pt.track_id)",
            )?;
            let rows = st.query_map([server_id], |r| r.get::<_, String>(0))?;
            Ok((have, total, rows.collect::<Result<Vec<_>, _>>()?))
        })?;
        if have == 0 {
            return Ok(false);
        }
        let mut vanished = vec![];
        for track_id in gone {
            if reader.catalogue_track_ref(server_id, &track_id)?.is_none() {
                vanished.push(track_id);
            }
        }
        let now = self.now();
        let outage = vanished.len() > VANISHED_FEW
            && vanished.len() as f64 > total as f64 * VANISHED_MAX_SHARE;
        if outage {
            tracing::warn!(
                missing = vanished.len(),
                pinned = total,
                "many pinned tracks are missing from the server's library at once; keeping them"
            );
        }
        // Rows whose track is back start over; the missing ones count this
        // sync (not during an outage: that is not evidence of a deletion).
        // Then the rows missing long enough go, in the same transaction;
        // the files go on the housework thread (which leaves any a pin
        // holds again by then).
        let (dropped, files): (Vec<String>, Vec<(String, PathBuf)>) =
            self.db.with_tx(|tx| {
                let missing: HashSet<&str> = vanished.iter().map(String::as_str).collect();
                let counted: Vec<String> = {
                    let mut st = tx.prepare_cached(
                        "SELECT DISTINCT track_id FROM pin_tracks WHERE server_id = ?1 AND missing_syncs > 0",
                    )?;
                    let rows = st.query_map([server_id], |r| r.get::<_, String>(0))?;
                    rows.collect::<Result<_, _>>()?
                };
                let mut reset = tx.prepare_cached(
                    "UPDATE pin_tracks SET missing_since = NULL, missing_syncs = 0 WHERE server_id = ?1 AND track_id = ?2",
                )?;
                for t in counted.iter().filter(|t| !missing.contains(t.as_str())) {
                    reset.execute(params![server_id, t])?;
                }
                if outage {
                    return Ok((vec![], vec![]));
                }
                let mut bump = tx.prepare_cached(
                    "UPDATE pin_tracks SET missing_syncs = missing_syncs + 1, missing_since = COALESCE(missing_since, ?3)
                     WHERE server_id = ?1 AND track_id = ?2 AND target_kind IN ('album', 'track')",
                )?;
                let mut due = tx.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND target_kind IN ('album', 'track')
                     AND missing_syncs >= ?3 AND missing_since <= ?4)",
                )?;
                let mut paths = tx.prepare_cached(
                    "SELECT DISTINCT path FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND path IS NOT NULL",
                )?;
                let mut delete = tx.prepare_cached(
                    "DELETE FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND target_kind IN ('album', 'track')",
                )?;
                let mut kept = tx.prepare_cached(
                    "SELECT count(*) FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2",
                )?;
                let mut dropped = vec![];
                let mut files = vec![];
                for track_id in &vanished {
                    bump.execute(params![server_id, track_id, now])?;
                    let ripe: bool = due.query_row(
                        params![server_id, track_id, VANISHED_MIN_SYNCS, now - VANISHED_MIN_AGE_MS],
                        |r| r.get(0),
                    )?;
                    if !ripe {
                        continue;
                    }
                    let ps: Vec<String> = paths
                        .query_map(params![server_id, track_id], |r| r.get(0))?
                        .collect::<Result<_, _>>()?;
                    delete.execute(params![server_id, track_id])?;
                    let n: i64 = kept.query_row(params![server_id, track_id], |r| r.get(0))?;
                    if n == 0 {
                        files.extend(ps.into_iter().map(|p| (track_id.clone(), PathBuf::from(p))));
                    }
                    dropped.push(track_id.clone());
                }
                // A song pin is its one track: without it, nothing is left.
                // Only the dropped tracks' own: a song pinned just now has
                // its row only once `pin` materialises it.
                let mut emptied = tx.prepare_cached(
                    "DELETE FROM pins WHERE server_id = ?1 AND target_kind = 'track' AND target_id = ?2 AND NOT EXISTS (
                         SELECT 1 FROM pin_tracks pt WHERE pt.server_id = ?1 AND pt.target_kind = 'track' AND pt.target_id = ?2)",
                )?;
                for track_id in &dropped {
                    emptied.execute(params![server_id, track_id])?;
                }
                Ok((dropped, files))
            })?;
        if dropped.is_empty() {
            return Ok(false);
        }
        tracing::info!(
            tracks = dropped.len(),
            "pinned tracks left the server's library; dropping their downloads"
        );
        self.refresh_offline_many(server_id, &dropped)?;
        self.remove_files_later(server_id, files);
        Ok(true)
    }

    /// Finished downloads of `server_id` whose server file changed since
    /// (another size, suffix or content type than [`PIN_TAG_SQL`] stored;
    /// a mirror row without a size, such as one listed from a library
    /// record's snapshot, says nothing) are marked for a refresh, and those
    /// marked before and not fetched yet are planned again. A finished row
    /// with no tag yet, or one stored without a size, takes the mirror's
    /// tag once its row has a size, without a comparison. They stay
    /// `done`: the old file keeps playing (and counting) until the new one
    /// replaces it. Returns, per pin (kind, id), the tracks to fetch again.
    fn refetch_changed_sources(
        &self,
        server_id: &str,
    ) -> Result<HashMap<(String, String), Vec<String>>, DownloadError> {
        let rows: Vec<(String, String, String)> = self.db.with_tx(|tx| {
            tx.execute(
                &format!(
                    "UPDATE pin_tracks AS pt SET source_tag = ({PIN_TAG_SQL}) FROM tracks t
                     WHERE t.server_id = pt.server_id AND t.id = pt.track_id
                       AND pt.server_id = ?1 AND pt.state = 'done' AND pt.refresh = 0
                       AND (pt.source_tag IS NULL OR pt.source_tag LIKE '|%') AND t.size_bytes IS NOT NULL"
                ),
                [server_id],
            )?;
            tx.execute(
                &format!(
                    "UPDATE pin_tracks AS pt SET refresh = 1 FROM tracks t
                     WHERE t.server_id = pt.server_id AND t.id = pt.track_id
                       AND pt.server_id = ?1 AND pt.state = 'done' AND pt.refresh = 0
                       AND pt.source_tag IS NOT NULL AND t.size_bytes IS NOT NULL
                       AND pt.source_tag <> ({PIN_TAG_SQL})"
                ),
                [server_id],
            )?;
            // A pending manual transfer already covers every pin of the
            // track. Keep the change mark in case that job is cancelled.
            let mut st = tx.prepare_cached(&format!(
                "SELECT target_kind, target_id, track_id FROM pin_tracks WHERE server_id = ?1 AND {}
                 AND track_id NOT IN (
                     SELECT i.item FROM job_items i JOIN jobs j ON j.id = i.job_id
                     WHERE j.kind = 'download' AND j.state IN ('queued','running','paused')
                       AND i.state = 'pending' AND json_extract(j.payload, '$.serverId') = ?1
                       AND json_type(j.payload, '$.target') = 'null')",
                refresh_due()
            ))?;
            let rows = st.query_map([server_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut pins: HashMap<(String, String), Vec<String>> = HashMap::new();
        for (kind, id, track_id) in rows {
            pins.entry((kind, id)).or_default().push(track_id);
        }
        Ok(pins)
    }

    /// Album pins take their albums' tracks as the mirror (or the live
    /// catalogue) has them now: the account's own copy of each album, read
    /// for all of its album pins at once. Returns, per album, the members
    /// it gained, and whether any lost some. Members leave only while the
    /// mirror has the album with tracks: an album the mirror lost is the
    /// vanished tracks' business.
    fn reconcile_albums(
        &self,
        server_id: &str,
    ) -> Result<(HashMap<String, Vec<String>>, bool), DownloadError> {
        let reader = self.db.reader();
        // (album, the mirror has it) per album pin, the pins' rows, and the
        // albums' songs: three reads, whatever the number of pins.
        type Rows = (
            Vec<(String, bool)>,
            Vec<(String, String, Option<String>, bool)>,
        );
        let (albums, tracked): Rows =
            reader.with_conn(|c| {
                let mut st = c.prepare_cached(
                    "SELECT p.target_id, EXISTS(SELECT 1 FROM albums a WHERE a.server_id = p.server_id AND a.id = p.target_id)
                     FROM pins p WHERE p.server_id = ?1 AND p.target_kind = 'album'",
                )?;
                let albums = st
                    .query_map([server_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut st = c.prepare_cached(
                    "SELECT pt.target_id, pt.track_id, pt.path, EXISTS(SELECT 1 FROM tracks t WHERE t.server_id = pt.server_id AND t.id = pt.track_id)
                     FROM pin_tracks pt WHERE pt.server_id = ?1 AND pt.target_kind = 'album'",
                )?;
                let tracked = st
                    .query_map([server_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((albums, tracked))
            })?;
        if albums.is_empty() {
            return Ok((HashMap::new(), false));
        }
        let mut members = album_member_ids(&reader, server_id, None)?;
        // Per album: (track, path, the mirror lists the track).
        type Row<'a> = (&'a str, Option<&'a str>, bool);
        let mut by_album: HashMap<&str, Vec<Row>> = HashMap::new();
        for (album, track, path, listed) in &tracked {
            by_album.entry(album.as_str()).or_default().push((
                track.as_str(),
                path.as_deref(),
                *listed,
            ));
        }
        let mut dropped: Vec<(&str, &str, Option<&str>)> = vec![];
        let mut added: HashMap<String, Vec<String>> = HashMap::new();
        for (album, in_mirror) in &albums {
            let mut now = members.remove(album).unwrap_or_default();
            if now.is_empty() {
                now = self
                    .catalogue_album(server_id, album)?
                    .map(|c| c.tracks)
                    .unwrap_or_default();
            }
            let rows = by_album.get(album.as_str()).cloned().unwrap_or_default();
            let set: HashSet<&str> = now.iter().map(String::as_str).collect();
            // A song the mirror no longer lists at all is the vanished
            // tracks' business (it goes only once missing long enough);
            // one listed on another album leaves this pin now.
            if !now.is_empty() && *in_mirror {
                dropped.extend(
                    rows.iter()
                        .filter(|(t, _, listed)| *listed && !set.contains(t))
                        .map(|(t, p, _)| (album.as_str(), *t, *p)),
                );
            }
            let have: HashSet<&str> = rows.iter().map(|(t, _, _)| *t).collect();
            let new: Vec<String> = now
                .iter()
                .filter(|m| !have.contains(m.as_str()))
                .cloned()
                .collect();
            if !new.is_empty() {
                added.insert(album.clone(), new);
            }
        }
        if !dropped.is_empty() {
            // One transaction for every song the albums lost; a file no
            // other pin row uses goes on the housework thread.
            let unneeded: Vec<(String, PathBuf)> = self.db.with_tx(|tx| {
                let mut delete = tx.prepare_cached(
                    "DELETE FROM pin_tracks WHERE server_id = ?1 AND target_kind = 'album' AND target_id = ?2 AND track_id = ?3",
                )?;
                let mut used = tx.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND path IS ?3)",
                )?;
                let mut unneeded = vec![];
                for (album, track_id, path) in &dropped {
                    delete.execute(params![server_id, album, track_id])?;
                    let still_used: bool =
                        used.query_row(params![server_id, track_id, path], |r| r.get(0))?;
                    if let (false, Some(p)) = (still_used, path) {
                        unneeded.push((track_id.to_string(), PathBuf::from(p)));
                    }
                }
                Ok(unneeded)
            })?;
            let ids: Vec<&str> = dropped.iter().map(|(_, t, _)| *t).collect();
            self.refresh_offline_many(server_id, &ids)?;
            self.remove_files_later(server_id, unneeded);
        }
        if !added.is_empty() {
            self.db.with_tx(|tx| {
                let mut st = tx.prepare_cached(
                    "INSERT OR IGNORE INTO pin_tracks(server_id, target_kind, target_id, track_id, state)
                     SELECT ?1, 'album', ?2, ?3, 'wanted' WHERE EXISTS (SELECT 1 FROM pins WHERE server_id = ?1 AND target_kind = 'album' AND target_id = ?2)",
                )?;
                for (album, tracks) in &added {
                    for t in tracks {
                        st.execute(params![server_id, album, t])?;
                    }
                }
                // A file another pin already fetched satisfies these too.
                satisfy_wanted_from_done(tx, server_id, None)?;
                Ok(())
            })?;
        }
        Ok((added, !dropped.is_empty()))
    }

    /// Gain for the track's downloads: computed at download time (from the
    /// server, or the audio module's on-device scan of the finished file),
    /// stored on every pin row for the track.
    pub fn set_gain(
        &self,
        server_id: &str,
        track_id: &str,
        gain_db: Option<f64>,
        peak: Option<f64>,
    ) -> DbResult<bool> {
        self.db.with_conn(|c| {
            Ok(c.execute(
                "UPDATE pin_tracks SET gain_db = ?3, peak = ?4 WHERE server_id = ?1 AND track_id = ?2",
                params![server_id, track_id, gain_db, peak],
            )? > 0)
        })
    }

    /// Stored gain for a track: a download's value, else one measured from
    /// a complete stream-cache entry (the on-device ReplayGain scan), so
    /// levelling also works for untagged tracks that were never pinned.
    /// The original beats a transcoded variant when both were measured.
    pub fn gain_with_peak(
        &self,
        server_id: &str,
        track_id: &str,
    ) -> DbResult<Option<(f64, Option<f64>)>> {
        let pin = self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT gain_db, peak FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND gain_db IS NOT NULL LIMIT 1",
                params![server_id, track_id],
                |r| Ok((r.get::<_, f64>(0)?, r.get::<_, Option<f64>>(1)?)),
            )
            .optional()?)
        })?;
        if pin.is_some() {
            return Ok(pin);
        }
        let scanned = self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT gain_db, peak FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND complete = 1 AND gain_db IS NOT NULL ORDER BY (profile = '') DESC, last_used_at DESC LIMIT 1",
                params![server_id, track_id],
                |r| Ok((r.get::<_, f64>(0)?, r.get::<_, Option<f64>>(1)?)),
            )
            .optional()?)
        })?;
        Ok(scanned.or_else(|| {
            self.inner
                .provider_gain
                .read()
                .get(&(server_id.to_string(), track_id.to_string()))
                .map(|g| (*g, None))
        }))
    }

    /// The track gain a provider reported for a stream it resolved.
    pub fn note_provider_gain(&self, server_id: &str, track_id: &str, gain_db: f64) {
        let mut m = self.inner.provider_gain.write();
        if m.len() > 4096 {
            m.clear();
        }
        m.insert((server_id.to_string(), track_id.to_string()), gain_db);
    }

    /// Stored gain for a track, if any.
    pub fn gain(&self, server_id: &str, track_id: &str) -> DbResult<Option<f64>> {
        Ok(self
            .gain_with_peak(server_id, track_id)?
            .map(|(gain_db, _)| gain_db))
    }

    /// The track's [`PIN_TAG_SQL`] tag, when the mirror has it with a size.
    fn pin_tag(&self, server_id: &str, track_id: &str) -> DbResult<Option<String>> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {PIN_TAG_SQL} FROM tracks t WHERE t.server_id = ?1 AND t.id = ?2 AND t.size_bytes IS NOT NULL"),
                params![server_id, track_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
        })
    }

    /// Playback may beat the deferred sweep. Check just this file on demand.
    pub fn downloaded_path(&self, server_id: &str, track_id: &str) -> DbResult<Option<PathBuf>> {
        let row: Option<(String, f64, Option<String>)> = self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT path, bytes, suffix FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND path IS NOT NULL LIMIT 1",
                params![server_id, track_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?)
        })?;
        Ok(row
            .filter(|(path, bytes, suffix)| {
                file_intact(path, *bytes) && self.decodes(suffix.as_deref())
            })
            .map(|(path, ..)| PathBuf::from(path)))
    }

    /// Verify completed files off the writer. Each batch commits the reset,
    /// offline state and fetch jobs together, even if the actor stops before
    /// the worker reports its result.
    pub fn reconcile_downloads(&self, jobs: &crate::jobs::JobQueue) -> DbResult<Vec<TrackKey>> {
        let done: Vec<DoneRow> = self.db.reader().with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT DISTINCT server_id, track_id, path, bytes, suffix FROM pin_tracks WHERE state = 'done'",
            )?;
            let rows = st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        // A downloads folder that is missing altogether (storage not mounted
        // yet, say) is not every file deleted: leave its rows for next time.
        let mut roots: HashMap<String, bool> = HashMap::new();
        let lost: Vec<(String, String, Option<String>)> = done
            .into_iter()
            .filter(|(sid, ..)| {
                *roots
                    .entry(sid.clone())
                    .or_insert_with(|| self.downloads_dir(sid).is_dir())
            })
            // A file this platform can't decode (an original fetched before
            // it was known to need a transcode) is fetched again too.
            .filter(|(_, _, path, bytes, suffix)| {
                !path.as_deref().is_some_and(|p| file_intact(p, *bytes))
                    || !self.decodes(suffix.as_deref())
            })
            .map(|(sid, tid, path, ..)| (sid, tid, path))
            .collect();
        let mut changed = Vec::new();
        for batch in lost.chunks(64) {
            self.reset_missing(batch, jobs, &mut changed)?;
        }
        Ok(changed)
    }

    fn reset_missing(
        &self,
        batch: &[(String, String, Option<String>)],
        jobs: &crate::jobs::JobQueue,
        changed: &mut Vec<TrackKey>,
    ) -> DbResult<()> {
        // A refresh can finish at the very same path while we stat files.
        // Keep new writers out for the reset and removal of damaged files.
        let writes = self.inner.startup_writes.lock();
        let lost = self.db.with_tx(|tx| {
            let mut targets = std::collections::BTreeMap::new();
            let mut reset = vec![];
            for (sid, tid, path) in batch {
                if writes.as_ref().is_some_and(|names| {
                    names.contains(&self.downloads_dir(sid).join(safe_name(tid)))
                }) {
                    continue;
                }
                // Another pin is fetching the track already: its file will
                // serve this row too, and a second fetch would race it.
                let busy: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND (state = 'downloading' OR refresh >= 2))",
                    params![sid, tid],
                    |r| r.get(0),
                )?;
                if busy {
                    continue;
                }
                let mut st = tx.prepare_cached(
                    "SELECT t.target_kind, t.target_id, COALESCE(p.transcoded, 0), COALESCE(p.label, t.target_id) FROM pin_tracks t
                     LEFT JOIN pins p ON p.server_id = t.server_id AND p.target_kind = t.target_kind AND p.target_id = t.target_id
                     WHERE t.server_id = ?1 AND t.track_id = ?2 AND t.state = 'done' AND t.path IS ?3
                       AND NOT EXISTS (SELECT 1 FROM job_items i JOIN jobs j ON j.id = i.job_id
                           WHERE i.item = ?2 AND i.state = 'pending' AND j.kind = 'download' AND j.state IN ('queued','running','paused')
                             AND json_extract(j.payload, '$.serverId') = ?1
                             AND json_extract(j.payload, '$.target.type') = t.target_kind
                             AND json_extract(j.payload, '$.target.data.id') = t.target_id)",
                )?;
                let rows = st.query_map(params![sid, tid, path], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, String>(3)?))
                })?;
                for row in rows {
                    let (kind, id, transcode, label) = row?;
                    targets.entry((sid, kind, id, transcode, label)).or_insert_with(Vec::new).push(tid.clone());
                }
                let count = tx.execute(
                    "UPDATE pin_tracks SET state = 'wanted', path = NULL, bytes = 0, downloaded_at = NULL, error = NULL
                     WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND path IS ?3",
                    params![sid, tid, path],
                )?;
                if count != 0 {
                    tx.execute(
                        "UPDATE tracks SET offline = ?3 WHERE server_id = ?1 AND id = ?2
                         AND NOT EXISTS (SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND state = 'done')",
                        params![sid, tid, crate::db::queries::offline_to_i64(OfflineState::Downloading)],
                    )?;
                    reset.push((sid, tid, path));
                }
            }
            for ((sid, kind, id, transcode, label), items) in targets {
                let target = target_from(&kind, &id);
                let spec = self.download_job(sid, &target, transcode, label, items)?;
                jobs.insert_job(tx, spec)?;
            }
            Ok(reset)
        })?;
        for (_, tid, path) in &lost {
            tracing::warn!(track = %tid, path = ?path, "downloaded file missing, damaged or undecodable here; fetching it again");
            // A truncated file is no longer anyone's: remove it now rather
            // than leave it if the pin goes before the fetch.
            if let Some(p) = path {
                if let Err(e) = remove_if_exists(p) {
                    tracing::warn!(error = %e, path = %p, "removing damaged download");
                }
            }
        }
        drop(writes);
        if !lost.is_empty() {
            jobs.jobs_inserted();
            changed.extend(
                lost.into_iter()
                    .map(|(sid, tid, _)| (sid.clone(), tid.clone())),
            );
        }
        Ok(())
    }

    /// Recompute `tracks.offline` from pins and cache.
    pub fn refresh_offline(&self, server_id: &str, track_id: &str) -> DbResult<()> {
        self.refresh_offline_many(server_id, &[track_id])
    }

    /// [`refresh_offline`](Self::refresh_offline) for many tracks of one
    /// account: one statement per [`CHUNK_ROWS`](crate::db::CHUNK_ROWS) tracks, writing only
    /// the rows whose state changes.
    pub fn refresh_offline_many<S: AsRef<str>>(
        &self,
        server_id: &str,
        track_ids: &[S],
    ) -> DbResult<()> {
        use crate::db::queries::offline_to_i64 as code;
        for chunk in track_ids.chunks(crate::db::CHUNK_ROWS) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "UPDATE tracks SET offline = w.state FROM (
                    SELECT t.id AS id, CASE
                        WHEN EXISTS (SELECT 1 FROM pin_tracks p WHERE p.server_id = t.server_id AND p.track_id = t.id AND p.state = 'done') THEN {done}
                        WHEN EXISTS (SELECT 1 FROM pin_tracks p WHERE p.server_id = t.server_id AND p.track_id = t.id AND p.state IN ('wanted','downloading')) THEN {downloading}
                        WHEN EXISTS (SELECT 1 FROM cache_entries e WHERE e.server_id = t.server_id AND e.track_id = t.id AND e.complete = 1) THEN {cached}
                        ELSE {none} END AS state
                    FROM tracks t WHERE t.server_id = ?1 AND t.id IN ({marks})
                 ) AS w
                 WHERE tracks.server_id = ?1 AND tracks.id = w.id AND tracks.offline IS NOT w.state",
                done = code(OfflineState::Downloaded),
                downloading = code(OfflineState::Downloading),
                cached = code(OfflineState::Cached),
                none = code(OfflineState::None),
            );
            let args = std::iter::once(server_id).chain(chunk.iter().map(|id| id.as_ref()));
            let refs = if chunk.len() <= 32 {
                Some(
                    chunk
                        .iter()
                        .map(|id| crate::api::TrackRef::new(server_id, id.as_ref()))
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            let (before_gen, after_gen) = self.db.with_conn(|c| {
                let before = self.db.tracks_generation();
                c.prepare_cached(&sql)?
                    .execute(rusqlite::params_from_iter(args))?;
                Ok((before, self.db.tracks_generation()))
            })?;
            if let Some(refs) = refs {
                self.db.note_dirty_tracks(before_gen, after_gen, refs);
            }
        }
        Ok(())
    }

    /// Where a download for this track goes. Both halves of the file name
    /// are sanitised: the id through [`safe_name`], the server-supplied
    /// suffix through [`safe_ext`] (a hostile suffix cannot leave the
    /// downloads directory).
    pub fn download_path(&self, server_id: &str, track_id: &str, suffix: Option<&str>) -> PathBuf {
        self.downloads_dir(server_id)
            .join(format!("{}.{}", safe_name(track_id), safe_ext(suffix)))
    }

    fn profile_for_downloads(&self) -> Option<TranscodingProfile> {
        self.inner.policy.read().default.clone()
    }

    /// The profile a pin fetches a track with `suffix` in: the default
    /// profile when the pin transcodes, else the original. A file this
    /// platform can't decode is always fetched transcoded, into a format
    /// it can.
    fn download_profile(
        &self,
        suffix: Option<&str>,
        transcode: bool,
    ) -> Option<TranscodingProfile> {
        let profile = if transcode {
            self.profile_for_downloads()
                .filter(|p| p.format.is_some() || p.max_bit_rate.is_some())
        } else {
            None
        };
        let undecodable = !self.decodes(suffix);
        let mut profile = match profile {
            Some(p) => p,
            None if undecodable => TranscodingProfile {
                format: None,
                max_bit_rate: None,
                cannot_decode: vec![],
            },
            None => return None,
        };
        if undecodable || profile.format.is_some() {
            profile.format = Some(self.playable_format(profile.format.take()));
        }
        Some(profile)
    }

    /// Fetch one track for a pin. Checks free space first; records the
    /// result on every pin row for the track.
    ///
    /// Exactly one fetch runs per `(server, track)` at a time: the caller
    /// claims the track by flipping its rows `wanted`/`failed` →
    /// `downloading` (compare-and-set). When another job holds the claim
    /// this call waits for it and returns its outcome, so two pins sharing
    /// a track never write the same file concurrently.
    ///
    /// `cancel` (the job's) stops the transfer mid-file: the claim goes back
    /// to `wanted` and nothing is written.
    pub async fn fetch_track(
        &self,
        provider: &dyn Provider,
        server_id: &str,
        track_id: &str,
        transcode: bool,
        cancel: &CancellationToken,
    ) -> Result<u64, DownloadError> {
        self.fetch_track_inner(provider, server_id, track_id, transcode, cancel, false)
            .await
    }

    async fn fetch_track_inner(
        &self,
        provider: &dyn Provider,
        server_id: &str,
        track_id: &str,
        transcode: bool,
        cancel: &CancellationToken,
        manual: bool,
    ) -> Result<u64, DownloadError> {
        // Failing before the claim (an unknown track, no space, a stream
        // that wouldn't resolve) leaves nothing claimed: the rows still
        // waiting are failed here, or the pin would say "downloading" with
        // nothing fetching it, and a later retry would never see them.
        let (track, profile, stream) = match self
            .prepare_fetch(provider, server_id, track_id, transcode)
            .await
        {
            Ok(p) => p,
            Err(e) if manual => return Err(e),
            Err(e) => {
                if let Err(db) = self.fail_unclaimed(server_id, track_id, &e) {
                    tracing::warn!(error = %db, "marking a download failed");
                }
                return Err(e);
            }
        };
        let suffix = stream.container.clone().or(track.suffix.clone());
        let dest = self.download_path(server_id, track_id, suffix.as_deref());
        debug_assert!(dest.starts_with(self.downloads_dir(server_id)));
        // A refresh replaces a finished file the server changed: its rows
        // stay `done` (the old file plays meanwhile) and only a copy of the
        // new file may be kept from the cache. A first fetch can carry one
        // too, for the track's finished rows in another pin.
        let mut wait_ms = 50u64;
        let (fetch, refresh) = loop {
            match self.claim(server_id, track_id, manual)? {
                Claim::Fetch { refresh } => break (true, refresh),
                Claim::Refresh => break (false, true),
                Claim::None => {}
            }
            match self.track_state(server_id, track_id)? {
                None => return Err(DownloadError::NotPinned(track_id.into())),
                Some((state, bytes)) if state == "done" => return Ok(bytes.max(0.0) as u64),
                // Another job won the race during stream preparation.
                // It owns the transfer, just as at the runner's precheck.
                Some((state, bytes)) if manual && state == "downloading" => {
                    return Ok(bytes.max(0.0) as u64)
                }
                Some((state, _)) if state == "downloading" => {
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                        _ = tokio::time::sleep(std::time::Duration::from_millis(wait_ms)) => {}
                    }
                    wait_ms = (wait_ms * 2).min(250);
                }
                Some(_) if manual => return Err(DownloadError::NotPinned(track_id.into())),
                Some(_) => {
                    wait_ms = 50;
                } // wanted/failed again: retry the claim
            }
        };
        // From here on this call owns the fetch. The transport only ever
        // creates `dest` through a completed rename, so on failure there is
        // nothing of ours to remove (a file already there belongs to an
        // earlier complete download and is left alone).
        self.note_startup_write(&dest);
        //
        // What the server's file looked like when fetched: a later sync that
        // sees it change plans the track again.
        let source_tag = self.pin_tag(server_id, track_id)?;
        // A reader filling the cache entry this pin could keep (the track
        // playing) finishes first; a second transfer of the same file
        // would only double the traffic.
        if !manual
            && self
                .wait_for_filling_cache(server_id, track_id, profile.as_ref(), refresh, cancel)
                .await
                .is_err()
        {
            self.unclaim(server_id, track_id)?;
            return Err(DownloadError::Cancelled);
        }
        // A complete stream-cache copy (the profile this pin would fetch,
        // or the original) is kept instead of downloaded again.
        let adopted = if manual {
            None
        } else {
            match self
                .adopt_cached_for_pin(server_id, &track, profile.as_ref(), refresh)
                .await
            {
                Ok(a) => a,
                Err(e) => {
                    tracing::warn!(error = %e, "keeping the cached copy for a pin");
                    None
                }
            }
        };
        let (dest, suffix, result, adopted_gain) = match adopted {
            Some((path, suffix, out, gain)) => (path, suffix, Ok(out), gain),
            None => {
                let result = tokio::select! {
                    r = provider.download_to_file(&stream, &dest) => r,
                    _ = cancel.cancelled() => {
                        // Dropped mid-transfer: only a temp (or a resume
                        // partial) is left, which the transport and the
                        // startup sweep own. Another job may want the track.
                        self.unclaim(server_id, track_id)?;
                        return Err(DownloadError::Cancelled);
                    }
                };
                (dest, suffix, result, None)
            }
        };
        match result {
            Ok(out) => {
                let rg = track.replay_gain.as_ref();
                // A gain measured on the kept cache copy, else the server's.
                let (gain_db, peak) = match adopted_gain {
                    Some((g, p)) => (Some(g), p),
                    None => (
                        rg.and_then(|g| g.track_gain_db),
                        rg.and_then(|g| g.track_peak),
                    ),
                };
                let dest_str = dest.to_string_lossy();
                let (kept, replaced) = self.db.with_tx(|tx| {
                    // A copy fetched again (the server's file changed) may
                    // have had another suffix: that file is nobody's now.
                    let replaced: Vec<String> = {
                        let mut st = tx.prepare_cached(
                            "SELECT DISTINCT path FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND path IS NOT NULL AND path <> ?3",
                        )?;
                        let rows = st.query_map(params![server_id, track_id, dest_str.as_ref()], |r| r.get(0))?;
                        rows.collect::<Result<_, _>>()?
                    };
                    // A refresh's gain is the new file's: the old one's goes.
                    let kept = tx.execute(
                        "UPDATE pin_tracks SET state = 'done', path = ?3, bytes = ?4, suffix = ?5, content_type = ?6,
                             gain_db = CASE WHEN ?11 THEN ?7 ELSE COALESCE(gain_db, ?7) END,
                             peak = CASE WHEN ?11 THEN ?8 ELSE COALESCE(peak, ?8) END,
                             downloaded_at = ?9, error = NULL, failures = 0, permanent = 0, source_tag = ?10, refresh = 0
                         WHERE server_id = ?1 AND track_id = ?2",
                        params![
                            server_id,
                            track_id,
                            dest_str.as_ref(),
                            out.bytes as f64,
                            suffix,
                            out.content_type,
                            gain_db,
                            peak,
                            self.now(),
                            source_tag,
                            refresh
                        ],
                    )? > 0;
                    Ok((kept, replaced))
                })?;
                if kept {
                    let replaced = replaced
                        .into_iter()
                        .map(|p| (track_id.to_string(), PathBuf::from(p)))
                        .collect();
                    self.remove_files_later(server_id, replaced);
                }
                if !kept {
                    // Unpinned while it downloaded: no row owns the file.
                    if let Err(e) = remove_if_exists(&dest.to_string_lossy()) {
                        tracing::warn!(error = %e, "removing an unpinned download");
                    }
                    self.refresh_offline(server_id, track_id)?;
                    return Err(DownloadError::NotPinned(track_id.into()));
                }
                self.refresh_offline(server_id, track_id)?;
                // No server-provided track gain: measure the finished file
                // in the background, so levelling works for untagged tracks.
                if gain_db.is_none() {
                    self.schedule_gain_scan(server_id, track_id);
                }
                Ok(out.bytes)
            }
            Err(e) => {
                let e = DownloadError::from(e);
                if fetch {
                    self.mark_failed(server_id, track_id, &e)?;
                }
                if manual {
                    self.unclaim(server_id, track_id)?;
                } else if refresh {
                    // The old file stays: the next sync plans the refresh
                    // again, while a retry may help.
                    self.fail_refresh(server_id, track_id, &e)?;
                }
                Err(e)
            }
        }
    }

    /// What [`fetch_track`](Self::fetch_track) needs before it claims the
    /// track: the track, the profile it is fetched in and its stream.
    async fn prepare_fetch(
        &self,
        provider: &dyn Provider,
        server_id: &str,
        track_id: &str,
        transcode: bool,
    ) -> Result<(api::Track, Option<TranscodingProfile>, ResolvedStream), DownloadError> {
        let track = self
            .inner
            .db
            .track_ref(&api::TrackRef::new(server_id, track_id))?
            .ok_or_else(|| DownloadError::UnknownTrack(track_id.into()))?;
        let profile = self.download_profile(track.suffix.as_deref(), transcode);
        let needed = track.size_bytes.unwrap_or(0.0);
        let dir = self.downloads_dir(server_id);
        std::fs::create_dir_all(&dir)?;
        if let Some(free) = self.inner.storage.free_bytes(&dir) {
            if free - needed < MIN_FREE_BYTES {
                return Err(DownloadError::OutOfSpace { needed, free });
            }
        }
        // The original file when the provider offers one, else its stream
        // (in the profile, when transcoding).
        let original = profile
            .is_none()
            .then(|| provider.download_url(track_id))
            .flatten();
        let stream = match original {
            Some(url) => ResolvedStream {
                url,
                headers: HashMap::new(),
                expires_at: None,
                container: track.suffix.clone(),
                codec: None,
                gain_db: None,
                range_capable: true,
                transcoded: false,
                max_range: None,
                content_length: None,
                variant: String::new(),
                follow_redirects: false,
            },
            None => {
                provider
                    .resolve_stream(
                        track_id,
                        &StreamRequest {
                            profile: profile.clone(),
                            offset_s: None,
                            suffix: track.suffix.clone(),
                        },
                    )
                    .await?
            }
        };
        Ok((track, profile, stream))
    }

    /// Fail the track's rows nobody has claimed (still `wanted`, or
    /// `failed` before): see [`mark_failed`](Self::mark_failed). Its
    /// finished rows waiting for a refresh stay `done` and count the
    /// attempt likewise ([`fail_refresh`](Self::fail_refresh)).
    pub fn fail_unclaimed(
        &self,
        server_id: &str,
        track_id: &str,
        error: &DownloadError,
    ) -> DbResult<()> {
        self.count_refresh_failure(server_id, track_id, error, 1)?;
        self.set_failed(
            server_id,
            track_id,
            error,
            "AND state IN ('wanted','failed')",
        )
    }

    /// Fail the track's rows after a fetch that claimed them: the error is
    /// kept, with whether a retry unasked could help, and the attempt counts
    /// against [`MAX_AUTO_RETRY_FAILURES`] unless the network failed. Its
    /// finished rows keep their file.
    fn mark_failed(&self, server_id: &str, track_id: &str, error: &DownloadError) -> DbResult<()> {
        self.set_failed(server_id, track_id, error, "AND state <> 'done'")
    }

    /// A refresh that failed: its rows stay `done` with the old file and
    /// marked for the refresh (`refresh` 2 → 1). The attempt counts as a
    /// download's does, so a sync plans it again only while a retry unasked
    /// may help (not after the server refused it, nor after
    /// [`MAX_AUTO_RETRY_FAILURES`] attempts).
    fn fail_refresh(&self, server_id: &str, track_id: &str, error: &DownloadError) -> DbResult<()> {
        self.count_refresh_failure(server_id, track_id, error, 2)?;
        self.refresh_offline(server_id, track_id)
    }

    /// `failures` and `permanent` for the track's finished rows with
    /// `refresh` = `marked`, set back to 1.
    fn count_refresh_failure(
        &self,
        server_id: &str,
        track_id: &str,
        error: &DownloadError,
        marked: i64,
    ) -> DbResult<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET refresh = 1, failures = failures + ?4, permanent = ?3
                 WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND refresh = ?5",
                params![
                    server_id,
                    track_id,
                    error.is_permanent(),
                    error.counts_toward_cap() as i64,
                    marked
                ],
            )?;
            Ok(())
        })
    }

    fn set_failed(
        &self,
        server_id: &str,
        track_id: &str,
        error: &DownloadError,
        rows: &str,
    ) -> DbResult<()> {
        self.db.with_conn(|c| {
            c.execute(
                &format!(
                    "UPDATE pin_tracks SET state = 'failed', error = ?3, failures = failures + ?5, permanent = ?4 WHERE server_id = ?1 AND track_id = ?2 {rows}"
                ),
                params![
                    server_id,
                    track_id,
                    error.to_string(),
                    error.is_permanent(),
                    error.counts_toward_cap() as i64
                ],
            )?;
            Ok(())
        })?;
        self.refresh_offline(server_id, track_id)
    }

    /// Keep a complete stream-cache copy as the pin's file: moved into the
    /// downloads directory (copied while a reader has it open, or across
    /// volumes), its cache row dropped. Only the profile the pin would
    /// fetch, or the original, qualifies; for a `refresh` (the server's file
    /// changed), only an entry tagged with the current file. Returns where it
    /// went, its suffix, what the download would have reported and the gain
    /// measured on it, if any.
    #[allow(clippy::type_complexity)]
    async fn adopt_cached_for_pin(
        &self,
        server_id: &str,
        track: &api::Track,
        profile: Option<&TranscodingProfile>,
        refresh: bool,
    ) -> Result<
        Option<(
            PathBuf,
            Option<String>,
            crate::subsonic::transport::DownloadOutcome,
            Option<(f64, Option<f64>)>,
        )>,
        DownloadError,
    > {
        let want = profile_key(profile);
        // The original serves any profile, unless this platform can't play it.
        let original_ok = self.decodes(track.suffix.as_deref());
        let mut rows: Vec<CacheRow> = self
            .cache_rows(server_id, &track.id)?
            .into_iter()
            .filter(|r| r.complete && (r.profile == want || (r.profile.is_empty() && original_ok)))
            .collect();
        rows.sort_by_key(|r| r.profile != want);
        let mut changed = vec![];
        for row in rows {
            let len = std::fs::metadata(&row.path).ok().map(|m| m.len());
            let bytes = row.total.unwrap_or(row.bytes);
            if self.is_doomed(&row.path) || len != Some(bytes) {
                continue;
            }
            let now = self.source_tag(server_id, &track.id)?;
            if let (Some(tag), Some(now)) = (&row.source_tag, &now) {
                if tag != now {
                    self.drop_row(&row, &mut changed)?;
                    continue;
                }
            }
            if !tag_fits(row.source_tag.as_deref(), now.as_deref(), refresh) {
                continue;
            }
            let suffix = if row.profile.is_empty() {
                track.suffix.clone()
            } else {
                profile
                    .and_then(|p| p.format.clone())
                    .or(track.suffix.clone())
            };
            let dest = self.download_path(server_id, &track.id, suffix.as_deref());
            let open = self
                .inner
                .cache_use
                .lock()
                .readers
                .get(&row.path)
                .is_some_and(|n| *n > 0);
            let moved = !open && std::fs::rename(&row.path, &dest).is_ok();
            if !moved {
                // A whole track's bytes: on the blocking pool, not a
                // runtime worker the stream reads share.
                let (src, to) = (row.path.clone(), dest.clone());
                let copied = tokio::task::spawn_blocking(move || {
                    let tmp = crate::subsonic::transport::part_path(&to);
                    let r = std::fs::copy(&src, &tmp).and_then(|_| std::fs::rename(&tmp, &to));
                    if r.is_err() {
                        let _ = std::fs::remove_file(&tmp);
                    }
                    r
                })
                .await
                .unwrap_or_else(|e| Err(std::io::Error::other(e)));
                if let Err(e) = copied {
                    tracing::warn!(error = %e, "copying a cached file for a pin");
                    continue;
                }
            }
            if moved {
                self.db.with_conn(|c| {
                    c.execute(
                        "DELETE FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND profile = ?3 AND path = ?4",
                        params![row.server_id, row.track_id, row.profile, row.path.to_string_lossy().as_ref()],
                    )?;
                    Ok(())
                })?;
            } else {
                // The pinned copy wins every lookup: the cache one is dead weight.
                self.drop_row(&row, &mut changed)?;
            }
            tracing::info!(track = %track.id, moved, "pinned from the stream cache, no download");
            // A measured gain follows the file into the pins (a rescan of
            // the same bytes would only repeat the work).
            return Ok(Some((
                dest,
                suffix,
                crate::subsonic::transport::DownloadOutcome {
                    status: 200,
                    content_type: row.content_type.clone(),
                    bytes,
                },
                row.gain_db.map(|g| (g, row.peak)),
            )));
        }
        Ok(None)
    }

    /// Compare-and-set claim of every `wanted`/`failed` row for the track
    /// ([`Claim::Fetch`]), with its finished rows marked for a refresh (the
    /// fetch replaces their file too), else of those finished rows alone
    /// (`refresh` 1 → 2, [`Claim::Refresh`]). [`Claim::None`] when nothing
    /// was claimable (another fetch holds it, it is done, or it is no
    /// longer pinned).
    fn claim(&self, server_id: &str, track_id: &str, manual: bool) -> DbResult<Claim> {
        self.db.with_tx(|tx| {
            // Unlike a source change (2), a manual claim (3) is only
            // retried by its job. Cancelling it must not make the next
            // library sync download the file again.
            if manual {
                let claimed = tx.execute(
                    "UPDATE pin_tracks SET refresh = CASE refresh WHEN 1 THEN 2 ELSE 3 END
                     WHERE server_id = ?1 AND track_id = ?2 AND state = 'done'
                       AND NOT EXISTS (SELECT 1 FROM pin_tracks o WHERE o.server_id = ?1 AND o.track_id = ?2 AND (o.state = 'downloading' OR o.refresh >= 2))",
                    params![server_id, track_id],
                )?;
                return Ok(if claimed > 0 { Claim::Refresh } else { Claim::None });
            }
            if tx.execute(
                "UPDATE pin_tracks SET state = 'downloading', error = NULL WHERE server_id = ?1 AND track_id = ?2 AND state IN ('wanted','failed')",
                params![server_id, track_id],
            )? > 0
            {
                tx.execute(
                    "UPDATE pin_tracks SET refresh = 2 WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND refresh = 1",
                    params![server_id, track_id],
                )?;
                let refresh: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND refresh >= 1)",
                    params![server_id, track_id],
                    |r| r.get(0),
                )?;
                return Ok(Claim::Fetch { refresh });
            }
            let c = tx;
            // Not while another row of the track is being fetched.
            Ok(
                if c.execute(
                    "UPDATE pin_tracks SET refresh = 2 WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND refresh = 1
                     AND NOT EXISTS (SELECT 1 FROM pin_tracks o WHERE o.server_id = ?1 AND o.track_id = ?2 AND (o.state = 'downloading' OR o.refresh >= 2))",
                    params![server_id, track_id],
                )? > 0
                {
                    Claim::Refresh
                } else {
                    Claim::None
                },
            )
        })
    }

    /// Give a claimed track back (the fetch stopped): another job may want
    /// it. A refresh's rows stay `done`, marked for the refresh.
    fn unclaim(&self, server_id: &str, track_id: &str) -> DbResult<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'wanted' WHERE server_id = ?1 AND track_id = ?2 AND state = 'downloading'",
                params![server_id, track_id],
            )?;
            c.execute(
                "UPDATE pin_tracks SET refresh = CASE refresh WHEN 2 THEN 1 ELSE 0 END WHERE server_id = ?1 AND track_id = ?2 AND refresh >= 2",
                params![server_id, track_id],
            )?;
            Ok(())
        })?;
        self.refresh_offline(server_id, track_id)
    }

    /// Bytes so far of the track's partial stream-cache entry a pin in
    /// `profile` could keep once complete (that profile, or the original)
    /// while a reader holds it open, i.e. is filling it. `None` when no
    /// such entry is being filled.
    ///
    /// `refresh`: the pin's file is being replaced by the server's new one,
    /// so only an entry known to be of the current file counts (an untagged
    /// one may be the old file).
    fn filling_cache_bytes(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        refresh: bool,
    ) -> DbResult<Option<u64>> {
        let want = profile_key(profile);
        let now = self.source_tag(server_id, track_id)?;
        // A raw entry is no use to a pin when this platform can't play it.
        let original_ok = self.original_plays_here(server_id, track_id)?;
        Ok(self
            .cache_rows(server_id, track_id)?
            .into_iter()
            .filter(|r| !r.complete && (r.profile == want || (r.profile.is_empty() && original_ok)))
            .filter(|r| tag_fits(r.source_tag.as_deref(), now.as_deref(), refresh))
            .filter(|r| self.readers_of(&r.path) > 0 && !self.is_doomed(&r.path))
            .map(|r| r.bytes)
            .max())
    }

    /// Whether a reader is filling a cache entry the pin's fetch of this
    /// track could keep: the download job leaves such tracks for last.
    pub fn cache_being_filled(
        &self,
        server_id: &str,
        track_id: &str,
        transcode: bool,
    ) -> DbResult<bool> {
        let suffix = self.track_suffix(server_id, track_id)?;
        let profile = self.download_profile(suffix.as_deref(), transcode);
        Ok(self
            .filling_cache_bytes(server_id, track_id, profile.as_ref(), false)?
            .is_some())
    }

    /// Wait while a reader fills a cache entry
    /// [`adopt_cached_for_pin`](Self::adopt_cached_for_pin) could keep, so
    /// the track is not fetched twice at once: until it completes, its
    /// reader lets go, or it stops growing for [`FILL_STALL`]. `Err` when
    /// cancelled.
    async fn wait_for_filling_cache(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        refresh: bool,
        cancel: &CancellationToken,
    ) -> Result<(), ()> {
        let mut last: Option<u64> = None;
        let mut since = tokio::time::Instant::now();
        loop {
            let bytes = match self.filling_cache_bytes(server_id, track_id, profile, refresh) {
                Ok(Some(b)) => b,
                Ok(None) => return Ok(()),
                Err(e) => {
                    tracing::warn!(error = %e, "looking for a cache entry being filled");
                    return Ok(());
                }
            };
            if last != Some(bytes) {
                if last.is_none() {
                    tracing::info!(track = %track_id, "waiting for the stream cache to finish the track instead of downloading it again");
                }
                last = Some(bytes);
                since = tokio::time::Instant::now();
            } else if since.elapsed() >= FILL_STALL {
                tracing::info!(track = %track_id, "the stream cache stopped filling; downloading the track");
                return Ok(());
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(()),
                _ = tokio::time::sleep(FILL_POLL) => {}
            }
        }
    }

    /// The track's effective state across its pin rows (`downloading` wins
    /// over `done` over the rest) with the stored byte count.
    fn track_state(&self, server_id: &str, track_id: &str) -> DbResult<Option<(String, f64)>> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT CASE WHEN refresh >= 2 THEN 'downloading' ELSE state END AS s, bytes FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2
                 ORDER BY CASE s WHEN 'downloading' THEN 0 WHEN 'done' THEN 1 ELSE 2 END LIMIT 1",
                params![server_id, track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
    }

    // -- stream cache -------------------------------------------------------

    /// Path a cached stream for (track, profile) lives at.
    pub fn cache_path(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        suffix: Option<&str>,
    ) -> PathBuf {
        let ext = safe_ext(suffix);
        let key = profile_key(profile);
        let name = if key.is_empty() {
            format!("{}.{}", safe_name(track_id), ext)
        } else {
            format!("{}.{}.{}", safe_name(track_id), key, ext)
        };
        self.stream_cache_dir(server_id).join(name)
    }

    /// A fresh, never-reused path for a new cache file of (track, profile):
    /// [`cache_path`](Self::cache_path) with a random component, so a new
    /// copy never replaces a file a reader still has open (and a deferred
    /// removal of the old copy can never hit the new one).
    pub fn cache_path_unique(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        suffix: Option<&str>,
    ) -> PathBuf {
        let base = self.cache_path(server_id, track_id, profile, suffix);
        let ext = safe_ext(suffix);
        let stem = base
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = stem.strip_suffix(&format!(".{ext}")).unwrap_or(&stem);
        let id = crate::util::new_id();
        base.with_file_name(format!("{stem}.{}.{ext}", &id[..12]))
    }

    /// Whether the cache volume has room for `bytes` more (plus the
    /// out-of-space margin). Unknown free space counts as room.
    pub fn cache_has_room(&self, server_id: &str, bytes: f64) -> bool {
        let dir = self.stream_cache_dir(server_id);
        let probe = if dir.exists() {
            dir
        } else {
            self.inner.cache_dir.clone()
        };
        match self.inner.storage.free_bytes(&probe) {
            Some(free) => free - bytes >= MIN_FREE_BYTES,
            None => true,
        }
    }

    /// Register a fully written cache file and enforce the budget. A copy
    /// it replaces is removed (or, while in use, once it is released).
    /// Returns the tracks whose offline state changed (the new entry and
    /// anything evicted to make room).
    pub fn cache_put(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        path: &Path,
        bytes: f64,
        content_type: Option<&str>,
    ) -> DbResult<Vec<TrackKey>> {
        let now = self.now();
        let key = profile_key(profile);
        let new_path = path.to_string_lossy().into_owned();
        let tag = self.source_tag(server_id, track_id)?;
        let old: Option<String> = self.db.with_tx(|tx| {
            let old: Option<String> = tx
                .query_row(
                    "SELECT path FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND profile = ?3",
                    params![server_id, track_id, key],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute(
                "INSERT INTO cache_entries(server_id, track_id, path, bytes, content_type, profile, created_at, last_used_at, complete, total_bytes, spans, source_tag) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 1, ?4, ?8, ?9)
                 ON CONFLICT(server_id, track_id, profile) DO UPDATE SET path = excluded.path, bytes = excluded.bytes, content_type = excluded.content_type, last_used_at = excluded.last_used_at, complete = 1, total_bytes = excluded.total_bytes, spans = excluded.spans, source_tag = excluded.source_tag",
                params![server_id, track_id, new_path, bytes, content_type, key, now, spans::SpanSet::of(0, bytes.max(0.0) as u64).encode(), tag],
            )?;
            Ok(old)
        })?;
        {
            // A deferred removal only deletes the row while it still points
            // at the doomed file, so the new copy survives one of the old.
            let mut u = self.inner.cache_use.lock();
            if let Some(old) = old.filter(|o| *o != new_path) {
                let old = PathBuf::from(old);
                if u.in_use(server_id, track_id, &old) {
                    u.doomed.push(Doomed {
                        server_id: server_id.into(),
                        track_id: track_id.into(),
                        profile: key.clone(),
                        path: old,
                    });
                } else if let Err(e) = remove_if_exists(&old.to_string_lossy()) {
                    tracing::warn!(error = %e, "removing replaced cache file");
                }
            }
        }
        self.refresh_offline(server_id, track_id)?;
        let mut changed = vec![(server_id.to_string(), track_id.to_string())];
        changed.extend(self.evict_over_budget()?);
        Ok(changed)
    }

    /// Cached file for the track (any profile, preferring the requested one);
    /// touches its LRU stamp.
    pub fn cache_get(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
    ) -> DbResult<Option<(PathBuf, Option<String>)>> {
        Ok(self
            .cache_lookup(server_id, track_id, profile, true)?
            .map(|e| (e.path, e.content_type)))
    }

    /// The complete entry that serves (track, profile) — see
    /// [`cache_complete`](Self::cache_complete) — with its size. `touch`
    /// stamps it as used. A file the OS removed or truncated is a miss.
    pub fn cache_lookup(
        &self,
        server_id: &str,
        track_id: &str,
        profile: Option<&TranscodingProfile>,
        touch: bool,
    ) -> DbResult<Option<CacheEntry>> {
        let (row, _) = self.cache_complete(server_id, track_id, profile, touch)?;
        Ok(row.map(|r| CacheEntry {
            bytes: r.total.unwrap_or(r.bytes),
            path: r.path,
            content_type: r.content_type,
            profile: r.profile,
        }))
    }

    /// Bytes the stream cache holds. A running total: summed again only
    /// after a change to `cache_entries` it did not account for (any write
    /// bumps [`Db::cache_generation`]; a merge adds its own difference, see
    /// [`note_cache_delta`](Self::note_cache_delta)).
    pub fn cache_bytes(&self) -> DbResult<f64> {
        let db = &self.db;
        if let Some((gen, total)) = *self.inner.cache_total.lock() {
            if gen == db.cache_generation() {
                return Ok(total);
            }
        }
        // On the writer: no write lands between the sum and the generation.
        let (gen, total) = db.with_conn(|c| {
            let total: f64 = c.query_row(
                "SELECT COALESCE(SUM(bytes), 0) FROM cache_entries",
                [],
                |r| r.get(0),
            )?;
            Ok((db.cache_generation(), total))
        })?;
        *self.inner.cache_total.lock() = Some((gen, total));
        Ok(total)
    }

    /// A write that moved `cache_entries` from generation `before` to
    /// `after` changed the total by `delta`: carry the running total along,
    /// if it was current before the write.
    pub(crate) fn note_cache_delta(&self, before: u64, after: u64, delta: f64) {
        let mut t = self.inner.cache_total.lock();
        if let Some((gen, total)) = *t {
            if gen == before {
                *t = Some((after, total + delta));
            }
        }
    }

    /// Evict cache entries (see [`eviction_score`]) until under budget.
    /// Never touches downloads, and skips files in use. Returns the number
    /// of files removed.
    pub fn enforce_cache_budget(&self) -> DbResult<usize> {
        Ok(self.evict_over_budget()?.len())
    }

    /// `Command::ClearStreamCache`. Files in use are removed once released
    /// (see [`release_reader`](Self::release_reader) and
    /// [`set_protected`](Self::set_protected)). Returns the number of files
    /// removed now.
    pub fn clear_stream_cache(&self) -> DbResult<usize> {
        self.clear_stream_cache_of(None)
    }

    /// [`clear_stream_cache`](Self::clear_stream_cache), for one account's
    /// entries only (`Some`).
    fn clear_stream_cache_of(&self, server_id: Option<&str>) -> DbResult<usize> {
        let entries: Vec<(String, String, String, String)> = self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT server_id, track_id, profile, path FROM cache_entries WHERE ?1 IS NULL OR server_id = ?1",
            )?;
            let rows =
                st.query_map([server_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let mut n = 0;
        for (sid, tid, prof, path) in entries {
            let p = PathBuf::from(&path);
            {
                let mut u = self.inner.cache_use.lock();
                if u.in_use(&sid, &tid, &p) {
                    let already = u.doomed.iter().any(|d| d.path == p);
                    if !already {
                        u.doomed.push(Doomed {
                            server_id: sid,
                            track_id: tid,
                            profile: prof,
                            path: p,
                        });
                    }
                    continue;
                }
            }
            match remove_if_exists(&path) {
                Ok(true) => n += 1,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, path, "clearing cache file");
                    continue;
                }
            }
            self.db.with_conn(|c| {
                c.execute(
                    "DELETE FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND profile = ?3",
                    params![sid, tid, prof],
                )?;
                Ok(())
            })?;
            self.refresh_offline(&sid, &tid)?;
        }
        Ok(n)
    }

    /// A reader (the loopback proxy) opened a cache file: it is not evicted
    /// or removed until [`release_reader`](Self::release_reader).
    pub fn acquire_reader(&self, path: &Path) {
        *self
            .inner
            .cache_use
            .lock()
            .readers
            .entry(path.to_path_buf())
            .or_insert(0) += 1;
    }

    /// Handles holding `path` open right now.
    pub fn readers_of(&self, path: &Path) -> usize {
        self.inner
            .cache_use
            .lock()
            .readers
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    /// The reader of `path` is done. Runs deferred removals and the budget;
    /// returns the tracks whose offline state changed.
    pub fn release_reader(&self, path: &Path) -> Vec<TrackKey> {
        {
            let mut u = self.inner.cache_use.lock();
            if let Some(n) = u.readers.get_mut(path) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    u.readers.remove(path);
                }
            }
        }
        self.reap()
    }

    /// The tracks the player has loaded or preloaded: their cache files are
    /// kept (a seek re-reads them) until they leave this set. Returns the
    /// tracks whose offline state changed from deferred removals.
    pub fn set_protected(&self, tracks: Vec<TrackKey>) -> Vec<TrackKey> {
        {
            let mut u = self.inner.cache_use.lock();
            let next: std::collections::HashSet<TrackKey> = tracks.into_iter().collect();
            if next == u.protected {
                return vec![];
            }
            u.protected = next;
        }
        self.reap()
    }

    /// Carry out deferred removals whose files are no longer in use, then
    /// the budget (entries skipped while in use may now go).
    fn reap(&self) -> Vec<TrackKey> {
        let ready: Vec<Doomed> = {
            let mut u = self.inner.cache_use.lock();
            let (ready, keep): (Vec<Doomed>, Vec<Doomed>) = std::mem::take(&mut u.doomed)
                .into_iter()
                .partition(|d| !u.in_use(&d.server_id, &d.track_id, &d.path));
            u.doomed = keep;
            ready
        };
        let mut changed = vec![];
        for d in ready {
            if let Err(e) = remove_if_exists(&d.path.to_string_lossy()) {
                tracing::warn!(error = %e, "removing released cache file");
            }
            let r = self.db.with_conn(|c| {
                c.execute(
                    "DELETE FROM cache_entries WHERE server_id = ?1 AND track_id = ?2 AND profile = ?3 AND path = ?4",
                    params![d.server_id, d.track_id, d.profile, d.path.to_string_lossy().as_ref()],
                )?;
                Ok(())
            });
            if let Err(e) = r.and_then(|()| self.refresh_offline(&d.server_id, &d.track_id)) {
                tracing::warn!(error = %e, "deferred cache removal");
            }
            changed.push((d.server_id, d.track_id));
        }
        // Entries skipped while in use may go now.
        self.evict_if_over_budget();
        changed
    }

    // -- resolution ---------------------------------------------------------

    /// Effective transcoding profile for streaming now: the per-network
    /// profile, with the platform's `cannot_decode` list merged in, forced
    /// to a transcode when the track's container can't be decoded.
    /// The profile a track streams with: none for a source that can't
    /// transcode (YouTube Music streams its one AAC format).
    pub fn track_profile(&self, track: &api::Track) -> Option<TranscodingProfile> {
        if track.server_id == crate::ytm::SOURCE {
            return None;
        }
        self.effective_profile(track.suffix.as_deref())
    }

    /// Whether this platform's engine plays a file with `suffix` as it is.
    fn decodes(&self, suffix: Option<&str>) -> bool {
        !needs_transcode(suffix, &default_cannot_decode(self.inner.platform))
    }

    /// Whether this platform plays the track's original file.
    fn original_plays_here(&self, server_id: &str, track_id: &str) -> DbResult<bool> {
        Ok(self.decodes(self.track_suffix(server_id, track_id)?.as_deref()))
    }

    fn track_suffix(&self, server_id: &str, track_id: &str) -> DbResult<Option<String>> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT suffix FROM tracks WHERE server_id = ?1 AND id = ?2",
                params![server_id, track_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
        })
    }

    /// Whether this platform plays a cache entry kept in `profile` (a
    /// profile key: `""` for the original, else `<format>-<bitrate>`).
    /// Only a transcode's named format is judged: `raw` is the server's
    /// choice.
    fn cached_transcode_plays_here(&self, profile: &str) -> bool {
        match profile.split_once('-') {
            Some((format, _)) if format != "raw" => self.decodes(Some(format)),
            _ => true,
        }
    }

    /// The format to transcode to: `format` when this platform decodes it,
    /// mp3 when it doesn't (Opus on desktop, as the default metered profile
    /// asks: a lossy format stays lossy, so its bitrate cap still saves
    /// data), and the platform's own target when the profile names none.
    fn playable_format(&self, format: Option<String>) -> String {
        match format {
            Some(f) if self.decodes(Some(&f)) => f,
            Some(_) => LOSSY_FALLBACK_FORMAT.into(),
            None => default_transcode_format(self.inner.platform).into(),
        }
    }

    pub fn effective_profile(&self, suffix: Option<&str>) -> Option<TranscodingProfile> {
        let network = self.inner.network.read().clone();
        let mut profile = self
            .inner
            .policy
            .read()
            .profile_for(network.as_ref())
            .unwrap_or(TranscodingProfile {
                format: None,
                max_bit_rate: None,
                cannot_decode: vec![],
            });
        for c in default_cannot_decode(self.inner.platform) {
            if !profile
                .cannot_decode
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&c))
            {
                profile.cannot_decode.push(c);
            }
        }
        let undecodable = suffix.is_some_and(|s| {
            profile
                .cannot_decode
                .iter()
                .any(|c| c.eq_ignore_ascii_case(s))
        });
        if undecodable || profile.format.is_some() {
            profile.format = Some(self.playable_format(profile.format.take()));
        }
        if profile.format.is_none() && profile.max_bit_rate.is_none() && !undecodable {
            return None;
        }
        Some(profile)
    }

    /// Resolve how to play a track without the loopback proxy: downloaded
    /// file → cached file → stream URL (credentials in its query). The core
    /// uses [`resolve_with`](Self::resolve_with) and a proxy.
    pub fn resolve(
        &self,
        provider: &dyn Provider,
        key: &str,
        track: &api::Track,
    ) -> DbResult<MediaSource> {
        self.resolve_with(provider, key, track, None)
    }

    /// Resolve how to play a track: a completed download is a `file://`
    /// URL; anything else goes through `proxy` (which serves a complete
    /// stream-cache copy from disk or fetches from the server, caching a
    /// complete read). Without a proxy (or when it declines) this falls back
    /// to a cached `file://` or the server's stream URL.
    pub fn resolve_with(
        &self,
        provider: &dyn Provider,
        key: &str,
        track: &api::Track,
        proxy: Option<&dyn StreamMinter>,
    ) -> DbResult<MediaSource> {
        let sid = &track.server_id;
        let summary = crate::subsonic::convert::summary_of(track);
        let gain_db = self.gain(sid, &track.id)?.unwrap_or(0.0);
        // A download in a format this platform can't decode (an original
        // fetched before it was known to need a transcode) streams instead,
        // until housekeeping fetches it again.
        let downloaded = self
            .downloaded_path(sid, &track.id)?
            .filter(|p| self.decodes(p.extension().and_then(|e| e.to_str())));
        if let Some(p) = downloaded {
            let ct = self.db.with_conn(|c| {
                Ok(c.query_row("SELECT content_type FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' LIMIT 1", params![sid, track.id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
            })?;
            return Ok(MediaSource {
                key: key.into(),
                track: summary,
                url: file_url(&p),
                headers: HashMap::new(),
                mime_type: ct.or(track.content_type.clone()),
                gain_db,
                transcoded: false,
                local: true,
                artwork_url: None,
                mix_in: None,
                mix_out_ms: None,
            });
        }
        // A provider that can't transcode (YouTube Music) streams its one format.
        let profile = if provider.capabilities().transcode {
            self.track_profile(track)
        } else {
            None
        };
        let transcoded = profile
            .as_ref()
            .is_some_and(|p| p.format.is_some() || p.max_bit_rate.is_some());
        let mime = if transcoded {
            profile
                .as_ref()
                .and_then(|p| p.format.as_deref())
                .map(mime_for)
        } else {
            track.content_type.clone()
        };
        if let Some(proxy) = proxy {
            // Touched: a source resolved as local is about to play, so it is
            // the last entry the budget should evict.
            let cached = self.cache_lookup(sid, &track.id, profile.as_ref(), true)?;
            // A complete original serves a transcoded request as it is.
            let transcoded = transcoded && !cached.as_ref().is_some_and(|e| e.profile.is_empty());
            let local = cached.is_some();
            let cached_type = cached.and_then(|e| e.content_type);
            let suffix = if transcoded {
                profile.as_ref().and_then(|p| p.format.clone())
            } else {
                track.suffix.clone()
            };
            let mime_type = cached_type.or(mime.clone());
            if let Some(url) = proxy.mint(StreamTarget {
                server_id: sid.clone(),
                track_id: track.id.clone(),
                profile: profile.clone(),
                suffix,
                mime_type: mime_type.clone(),
                duration_ms: (track.duration_ms > 0).then_some(track.duration_ms as f64),
            }) {
                return Ok(MediaSource {
                    key: key.into(),
                    track: summary,
                    url,
                    headers: HashMap::new(),
                    mime_type,
                    gain_db,
                    transcoded,
                    local,
                    artwork_url: None,
                    mix_in: None,
                    mix_out_ms: None,
                });
            }
        }
        if let Some((p, ct)) = self.cache_get(sid, &track.id, profile.as_ref())? {
            return Ok(MediaSource {
                key: key.into(),
                track: summary,
                url: file_url(&p),
                headers: HashMap::new(),
                mime_type: ct.or(track.content_type.clone()),
                gain_db,
                transcoded: profile.is_some(),
                local: true,
                artwork_url: None,
                mix_in: None,
                mix_out_ms: None,
            });
        }
        let stream = resolve_now(provider, &track.id, profile.as_ref(), track.suffix.clone())?;
        Ok(MediaSource {
            key: key.into(),
            track: summary,
            url: stream.url.to_string(),
            headers: stream.headers,
            mime_type: mime,
            gain_db,
            transcoded,
            local: false,
            artwork_url: None,
            mix_in: None,
            mix_out_ms: None,
        })
    }

    /// Resolve a track for a remote renderer (a Cast device), which fetches
    /// it itself: always the server's stream URL, never a download, the
    /// stream cache or a `hocket-stream://` handle it can't open. Formats
    /// the renderer can't play (no Cast receiver's, or this one's:
    /// `cannot_play`, see [`receivers`]), and transcodes to a format it
    /// can't, become mp3; the network's transcoding profile still applies
    /// otherwise.
    /// [`Self::resolve_remote`] for a provider that resolves streams over
    /// the network: the URL it already fetched (`stream`), as it is. Nothing
    /// is transcoded; the receiver fetches the URL without its headers.
    pub fn resolve_remote_live(
        &self,
        provider: &dyn Provider,
        key: &str,
        track: &api::Track,
        stream: crate::provider::ResolvedStream,
    ) -> DbResult<MediaSource> {
        let mime_type = match stream.container.as_deref() {
            Some(c) => mime_for(c),
            None => track.content_type.clone().unwrap_or_else(|| mime_for("")),
        };
        Ok(MediaSource {
            key: key.into(),
            track: crate::subsonic::convert::summary_of(track),
            url: stream.url.to_string(),
            headers: HashMap::new(),
            mime_type: Some(mime_type),
            gain_db: stream.gain_db.unwrap_or(0.0),
            transcoded: false,
            local: false,
            artwork_url: self.remote_artwork_url(provider, track),
            mix_in: None,
            mix_out_ms: None,
        })
    }

    /// A remote renderer's artwork: the song's album cover, as shown here.
    fn remote_artwork_url(&self, provider: &dyn Provider, track: &api::Track) -> Option<String> {
        let id = self.db.album_cover_for(track.cover_art.as_deref()?);
        provider
            .cover_art_url(&id, Some(REMOTE_ARTWORK_SIZE))
            .map(|u| u.to_string())
    }

    pub fn resolve_remote(
        &self,
        provider: &dyn Provider,
        key: &str,
        track: &api::Track,
        cannot_play: bool,
    ) -> DbResult<MediaSource> {
        let gain_db = self.gain(&track.server_id, &track.id)?.unwrap_or(0.0);
        let profile = remote_profile(
            self.effective_profile(track.suffix.as_deref()),
            track.suffix.as_deref(),
            cannot_play,
        );
        let transcoded = profile
            .as_ref()
            .is_some_and(|p| p.format.is_some() || p.max_bit_rate.is_some());
        let mime_type = match profile.as_ref().and_then(|p| p.format.as_deref()) {
            Some(f) => Some(mime_for(f)),
            None => track.content_type.clone(),
        };
        Ok(MediaSource {
            key: key.into(),
            track: crate::subsonic::convert::summary_of(track),
            url: resolve_now(provider, &track.id, profile.as_ref(), track.suffix.clone())?
                .url
                .to_string(),
            headers: HashMap::new(),
            mime_type,
            gain_db,
            transcoded,
            local: false,
            artwork_url: self.remote_artwork_url(provider, track),
            mix_in: None,
            mix_out_ms: None,
        })
    }

    // -- storage ------------------------------------------------------------

    pub fn downloads_bytes(&self) -> DbResult<f64> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(SUM(b), 0) FROM (SELECT MAX(bytes) AS b FROM pin_tracks WHERE state = 'done' GROUP BY server_id, track_id)",
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// Storage summary (images_bytes is filled in by the image cache).
    pub fn storage_summary(&self, images_bytes: f64) -> DbResult<StorageSummary> {
        let mut summary = StorageSummary {
            downloads_bytes: self.downloads_bytes()?,
            cache_bytes: self.cache_bytes()?,
            images_bytes,
            partial_cache_bytes: self.partial_cache_bytes()?,
            ..Default::default()
        };
        self.refresh_storage_summary(&mut summary);
        Ok(summary)
    }

    /// Refresh live values that can change independently of the database.
    pub(crate) fn refresh_storage_summary(&self, summary: &mut StorageSummary) {
        let traffic = self.inner.traffic.totals();
        summary.warn_threshold_bytes = *self.inner.warn_threshold.read();
        summary.free_bytes = self.inner.storage.free_bytes(&self.inner.data_dir);
        summary.cache_budget_bytes = self.cache_budget();
        summary.cache_budget_auto = *self.inner.cache_budget_auto.read();
        summary.served_from_disk_bytes = traffic.from_disk as f64;
        summary.fetched_bytes = (traffic.fetched + traffic.fetched_background) as f64;
        summary.data_saved_bytes = traffic.saved() as f64;
    }

    /// The budget when the user never set one: 10% of the cache volume's
    /// space (free plus what the cache already holds, so filling the cache
    /// does not shrink its own budget), between [`MIN_AUTO_CACHE_BUDGET`]
    /// and [`DEFAULT_CACHE_BUDGET`]. Unknown free space: the default.
    pub fn auto_cache_budget(&self) -> f64 {
        let probe = if self.inner.cache_dir.join("stream").exists() {
            self.inner.cache_dir.join("stream")
        } else {
            self.inner.cache_dir.clone()
        };
        match self.inner.storage.free_bytes(&probe) {
            Some(free) => {
                let held = self.cache_bytes().unwrap_or(0.0);
                ((free + held) * AUTO_CACHE_BUDGET_SHARE)
                    .clamp(MIN_AUTO_CACHE_BUDGET, DEFAULT_CACHE_BUDGET)
            }
            None => DEFAULT_CACHE_BUDGET,
        }
    }

    pub fn set_cache_budget_auto(&self, auto: bool) {
        *self.inner.cache_budget_auto.write() = auto;
    }

    /// True when downloads exceed the configured warn threshold.
    pub fn over_warn_threshold(&self) -> DbResult<bool> {
        let Some(t) = *self.inner.warn_threshold.read() else {
            return Ok(false);
        };
        Ok(self.downloads_bytes()? > t)
    }
}

/// `stream` options for an effective profile (`None` = original).
pub fn stream_options(profile: Option<&TranscodingProfile>) -> StreamOptions {
    match profile {
        Some(p) => StreamOptions {
            format: p.format.clone(),
            max_bit_rate: p.max_bit_rate,
            estimate_content_length: true,
            ..Default::default()
        },
        None => StreamOptions::default(),
    }
}

/// What a stream URL stands for, handed to a [`StreamMinter`].
#[derive(Debug, Clone, PartialEq)]
pub struct StreamTarget {
    pub server_id: String,
    pub track_id: String,
    /// Effective transcoding profile (`None` = original).
    pub profile: Option<TranscodingProfile>,
    /// File extension of what will be served (URL hint, cache file name).
    pub suffix: Option<String>,
    pub mime_type: Option<String>,
    /// The track's length, when known (how many bytes a span of playing
    /// time is).
    pub duration_ms: Option<f64>,
}

/// Turns a [`StreamTarget`] into a URL a platform player can open (the
/// core's loopback proxy). `None` declines (resolution falls back).
pub trait StreamMinter {
    fn mint(&self, target: StreamTarget) -> Option<String>;
}

/// A complete stream-cache entry.
#[derive(Debug, Clone, PartialEq)]
pub struct CacheEntry {
    pub path: PathBuf,
    pub content_type: Option<String>,
    pub bytes: u64,
    /// `profile_key` of what the file holds (`""` = the original).
    pub profile: String,
}

/// File types a Cast receiver can't play (the Default Media Receiver plays
/// MP3, AAC, FLAC, Opus, Vorbis and WAV in MP3, MP4, Ogg, WAV and WebM).
const REMOTE_CANNOT_DECODE: &[&str] = &[
    "ape", "dsf", "dff", "wv", "tak", "shn", "wma", "aif", "aiff", "mpc", "alac",
];
/// Transcode formats a Cast receiver plays.
const REMOTE_FORMATS: &[&str] = &["mp3", "aac", "m4a", "flac", "opus", "ogg", "oga", "wav"];
/// Cover art size for a remote renderer (a TV shows it large).
const REMOTE_ARTWORK_SIZE: u32 = 800;
/// What a remote renderer transcodes to when it can't play the original.
const REMOTE_TRANSCODE_FORMAT: &str = "mp3";
/// The bitrate (kbps) of that transcode, unless the profile caps it lower.
const REMOTE_TRANSCODE_BIT_RATE: u32 = 320;

/// `profile` (this device's) adjusted for a remote renderer: the original
/// is transcoded (to mp3 at up to 320 kbps) when the renderer can't play
/// its `suffix` (`cannot_play`: this receiver can't, whatever others do),
/// and a format the renderer can't play becomes mp3.
fn remote_profile(
    profile: Option<TranscodingProfile>,
    suffix: Option<&str>,
    cannot_play: bool,
) -> Option<TranscodingProfile> {
    let undecodable = cannot_play
        || suffix.is_some_and(|s| {
            REMOTE_CANNOT_DECODE
                .iter()
                .any(|c| c.eq_ignore_ascii_case(s))
        });
    let mut profile = match profile {
        Some(p) => p,
        None if undecodable => TranscodingProfile {
            format: None,
            max_bit_rate: None,
            cannot_decode: vec![],
        },
        None => return None,
    };
    let playable = |f: &str| REMOTE_FORMATS.iter().any(|x| x.eq_ignore_ascii_case(f));
    match profile.format.as_deref() {
        Some(f) if !playable(f) => profile.format = Some(REMOTE_TRANSCODE_FORMAT.into()),
        // A bitrate cap alone transcodes to the server's default format,
        // which the receiver may not play and the MIME type can't name.
        None if undecodable || profile.max_bit_rate.is_some() => {
            profile.format = Some(REMOTE_TRANSCODE_FORMAT.into())
        }
        _ => {}
    }
    // Forced, not chosen: as good as the receiver takes (the server's
    // default bitrate for mp3 is often lower).
    if undecodable && profile.format.as_deref() == Some(REMOTE_TRANSCODE_FORMAT) {
        let cap = profile.max_bit_rate.unwrap_or(REMOTE_TRANSCODE_BIT_RATE);
        profile.max_bit_rate = Some(cap.min(REMOTE_TRANSCODE_BIT_RATE));
    }
    Some(profile)
}

/// What a profile's format becomes on a platform that can't decode it.
const LOSSY_FALLBACK_FORMAT: &str = "mp3";

fn default_transcode_format(platform: Platform) -> &'static str {
    match platform {
        Platform::Android => "opus",
        _ => "flac",
    }
}

/// A provider's stream for a track, resolved on the spot. Navidrome's is
/// ready at once (a URL with credentials); a provider that must ask its
/// service first is played through the stream reader, which awaits it.
fn resolve_now(
    provider: &dyn Provider,
    id: &str,
    profile: Option<&TranscodingProfile>,
    suffix: Option<String>,
) -> DbResult<ResolvedStream> {
    use futures::FutureExt;
    let req = StreamRequest {
        profile: profile.cloned(),
        offset_s: None,
        suffix,
    };
    match provider.resolve_stream(id, &req).now_or_never() {
        Some(Ok(s)) => Ok(s),
        Some(Err(e)) => Err(DbError::Io(std::io::Error::other(e.to_string()))),
        None => Err(DbError::Io(std::io::Error::other(
            "this provider's streams play through the stream reader",
        ))),
    }
}

fn mime_for(format: &str) -> String {
    match format.to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "opus" | "ogg" | "oga" => "audio/ogg",
        "aac" | "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
    .into()
}

/// The transcoding profile a [`profile_key`] stands for, as far as the
/// server request goes (`None` = the original).
pub(crate) fn profile_from_key(key: &str) -> Option<TranscodingProfile> {
    if key.is_empty() {
        return None;
    }
    let (format, rate) = key.rsplit_once('-').unwrap_or((key, "0"));
    let rate: u32 = rate.parse().unwrap_or(0);
    Some(TranscodingProfile {
        format: (format != "raw").then(|| format.to_string()),
        max_bit_rate: (rate > 0).then_some(rate),
        cannot_decode: vec![],
    })
}

pub(crate) fn profile_key(p: Option<&TranscodingProfile>) -> String {
    match p {
        Some(p) if p.format.is_some() || p.max_bit_rate.is_some() => {
            format!(
                "{}-{}",
                p.format.as_deref().unwrap_or("raw"),
                p.max_bit_rate.unwrap_or(0)
            )
        }
        _ => String::new(),
    }
}

/// Copy the finished file of one pin onto the `wanted` rows of others for
/// the same track (all of the server's targets, or just one). Only a file
/// still on disk at its stored size is shared: a dead path stays `wanted`
/// and is fetched again.
fn satisfy_wanted_from_done(
    tx: &rusqlite::Connection,
    server_id: &str,
    target: Option<(&str, &str)>,
) -> DbResult<()> {
    let (kind, id) = target.unwrap_or(("", ""));
    let scoped = target.is_some() as i64;
    let tracks: Vec<String> = {
        let mut st = tx.prepare_cached(
            "SELECT DISTINCT w.track_id FROM pin_tracks w
             WHERE w.server_id = ?1 AND (?4 = 0 OR (w.target_kind = ?2 AND w.target_id = ?3)) AND w.state = 'wanted'
               AND EXISTS (SELECT 1 FROM pin_tracks o WHERE o.server_id = w.server_id AND o.track_id = w.track_id AND o.state = 'done' AND o.path IS NOT NULL)",
        )?;
        let rows = st.query_map(params![server_id, kind, id, scoped], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for track_id in tracks {
        #[allow(clippy::type_complexity)]
        let sources: Vec<(String, f64, Option<f64>, Option<f64>, Option<String>)> = {
            let mut st = tx.prepare_cached(
                "SELECT path, bytes, gain_db, peak, source_tag FROM pin_tracks WHERE server_id = ?1 AND track_id = ?2 AND state = 'done' AND path IS NOT NULL",
            )?;
            let rows = st.query_map(params![server_id, track_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let Some((path, bytes, gain_db, peak, source_tag)) = sources
            .into_iter()
            .find(|(p, b, _, _, _)| file_intact(p, *b))
        else {
            continue;
        };
        tx.execute(
            "UPDATE pin_tracks SET state = 'done', path = ?5, bytes = ?6, gain_db = COALESCE(gain_db, ?7), peak = COALESCE(peak, ?8), source_tag = ?10
             WHERE server_id = ?1 AND track_id = ?9 AND (?4 = 0 OR (target_kind = ?2 AND target_id = ?3)) AND state = 'wanted'",
            params![server_id, kind, id, scoped, path, bytes, gain_db, peak, track_id, source_tag],
        )?;
    }
    Ok(())
}

/// The songs of `server_id`'s own copy of one album, or of every album it
/// has an album pin of, per album id, in album order.
fn album_member_ids(
    db: &Db,
    server_id: &str,
    album: Option<&str>,
) -> DbResult<HashMap<String, Vec<String>>> {
    db.with_conn(|c| {
        let mut st = c.prepare_cached(
            "SELECT album_id, id FROM tracks WHERE server_id = ?1
               AND album_id IN (SELECT ?2 WHERE ?2 IS NOT NULL UNION ALL SELECT target_id FROM pins WHERE ?2 IS NULL AND server_id = ?1 AND target_kind = 'album')
             ORDER BY album_id, disc_number ASC, track_number ASC, title COLLATE NOCASE ASC",
        )?;
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        let rows = st.query_map(params![server_id, album], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (a, t) = row?;
            out.entry(a).or_default().push(t);
        }
        Ok(out)
    })
}

/// Remove a folder and everything in it; a missing one is fine.
pub(crate) fn remove_dir_logged(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => {
            tracing::warn!(error = %e, dir = %dir.display(), "removing an account's files");
            Err(e)
        }
    }
}

fn keep_first(first: &mut std::io::Result<()>, next: std::io::Result<()>) {
    if first.is_ok() {
        *first = next;
    }
}

/// What [`Downloads::claim`] took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// The track's `wanted`/`failed` rows: a first fetch (or a retry).
    /// `refresh`: some of its rows are finished ones being replaced.
    Fetch {
        refresh: bool,
    },
    /// Its finished rows marked for a refresh: they stay `done`.
    Refresh,
    None,
}

/// Whether a cache entry with source tag `entry` may stand for the track's
/// file as the mirror describes it now (`now`). Untagged entries (or an
/// untagged track) pass, except for a `refresh`: the file the pin has is
/// being replaced because it changed, and an untagged entry may be the old
/// one.
fn tag_fits(entry: Option<&str>, now: Option<&str>, refresh: bool) -> bool {
    match (entry, now) {
        (Some(e), Some(n)) => e == n,
        _ => !refresh,
    }
}

/// `ids` as a list of SQL string literals, for an `IN (…)`.
fn sql_text_list(ids: &[String]) -> String {
    ids.iter()
        .map(|id| format!("'{}'", id.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A finished download is still usable: the file exists and, when a size
/// was stored, has that size.
fn file_intact(path: &str, bytes: f64) -> bool {
    match std::fs::metadata(path) {
        Ok(m) => m.is_file() && (bytes <= 0.0 || m.len() as f64 == bytes),
        Err(_) => false,
    }
}

/// Remove `root`'s subfolders (one per account) not named in `keep`. Files
/// directly in `root` stay.
pub(crate) fn remove_foreign_dirs(root: &Path, keep: &[&str]) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && !keep.iter().any(|k| std::ffi::OsStr::new(k) == name) {
            tracing::info!(dir = %entry.path().display(), "removing a dropped account's files");
            let _ = remove_dir_logged(&entry.path());
        }
    }
}

/// `remove_file` that treats "already gone" as success. `Ok(true)` when a
/// file was removed.
fn remove_if_exists(path: &str) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// A server-supplied suffix as a file extension: `[A-Za-z0-9]{1,8}`, else
/// `bin`. Anything else (`..`, separators, dots) is not an extension.
pub fn safe_ext(suffix: Option<&str>) -> &str {
    match suffix {
        Some(s)
            if !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            s
        }
        _ => "bin",
    }
}

fn safe_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `file://` URL for a local path.
pub fn file_url(p: &Path) -> String {
    match url::Url::from_file_path(p) {
        Ok(u) => u.to_string(),
        Err(_) => format!("file://{}", p.to_string_lossy()),
    }
}

/// Runs `JobKind::Download` jobs: each item is a track id of the pin in the
/// payload. Out-of-space aborts the job with a loud problem instead of
/// silently unpinning.
pub struct DownloadRunner {
    downloads: Downloads,
    provider: Option<Arc<dyn Provider>>,
    /// Where a finished job keeps its covers, and at which sizes.
    covers: Option<(crate::cache::Caches, &'static [u32])>,
}

impl DownloadRunner {
    pub fn new(downloads: Downloads, provider: Option<Arc<dyn Provider>>) -> Self {
        DownloadRunner {
            downloads,
            provider,
            covers: None,
        }
    }

    /// After each job, fetch the covers of what is downloaded at [sizes], so
    /// downloaded music shows its art offline.
    pub fn with_covers(mut self, caches: crate::cache::Caches, sizes: &'static [u32]) -> Self {
        self.covers = Some((caches, sizes));
        self
    }
}

impl JobRunner for DownloadRunner {
    fn run(&self, ctx: JobContext) -> BoxFuture<'static, JobResult<()>> {
        let dl = self.downloads.clone();
        let provider = self.provider.clone();
        // Covers and lyrics are kept for the account this job runs for:
        // a logout meanwhile stops their writes.
        let covers = self
            .covers
            .as_ref()
            .map(|(caches, sizes)| (caches.account_scoped(), *sizes));
        Box::pin(async move {
            let payload: DownloadJobPayload = serde_json::from_str(&ctx.payload)
                .map_err(|e| JobError::Failed(format!("bad payload: {e}")))?;
            // The pin's account: its provider fetches every track of it.
            let Some(provider) = provider.filter(|p| p.source() == payload.server_id) else {
                if payload.target.is_none() {
                    // A manual job owns no pending pin rows.
                    return Err(JobError::Cancelled);
                }
                let error = format!("account {} is not signed in", payload.server_id);
                // Its tracks fail rather than wait as "downloading" for a
                // job that ended; signing in (the account reachable again)
                // retries them.
                let why = DownloadError::Server(SubsonicError::Auth(error.clone()));
                for it in ctx.pending_items()? {
                    dl.fail_unclaimed(&payload.server_id, &it.item, &why)?;
                }
                return Err(JobError::Failed(error));
            };
            let mut items = ctx.pending_items()?;
            // Tracks a reader is caching right now (the one playing) go
            // last: their fetch waits for that cache entry to keep it,
            // which shouldn't hold up the rest.
            if payload.target.is_some() {
                let filling: HashSet<String> = items
                    .iter()
                    .filter(|it| {
                        dl.cache_being_filled(&payload.server_id, &it.item, payload.transcode)
                            .unwrap_or(false)
                    })
                    .map(|it| it.item.clone())
                    .collect();
                items.sort_by_key(|it| filling.contains(&it.item));
            }
            let total = items.len() as u32;
            let mut done = 0u32;
            let cancel = ctx.cancel_token();
            ctx.set_progress(0, Some(total));
            for it in items {
                ctx.checkpoint().await?;
                // Pin removed meanwhile → stop quietly.
                if let Some(target) = &payload.target {
                    if !dl.is_pinned(&payload.server_id, target)? {
                        return Err(JobError::Cancelled);
                    }
                } else if !matches!(dl.track_state(&payload.server_id, &it.item)?, Some((s, _)) if s == "done")
                {
                    done += 1;
                    ctx.item_done(it.seq)?;
                    continue;
                }
                match dl
                    .fetch_track_inner(
                        provider.as_ref(),
                        &payload.server_id,
                        &it.item,
                        payload.transcode,
                        &cancel,
                        payload.target.is_none(),
                    )
                    .await
                {
                    Ok(_) => {
                        done += 1;
                        ctx.item_done(it.seq)?;
                    }
                    // Cancelled, or unpinned under the fetch: stop quietly.
                    Err(DownloadError::Cancelled) => return Err(JobError::Cancelled),
                    Err(DownloadError::NotPinned(_)) if payload.target.is_none() => {
                        done += 1;
                        ctx.item_done(it.seq)?;
                    }
                    Err(DownloadError::NotPinned(_)) if matches!(&payload.target, Some(t) if !dl.is_pinned(&payload.server_id, t)?) =>
                    {
                        return Err(JobError::Cancelled);
                    }
                    Err(DownloadError::OutOfSpace { needed, free }) => {
                        ctx.item_failed(it.seq, "out of space")?;
                        ctx.queue().add_problem(
                            Some(&ctx.job_id),
                            "Not enough space to finish downloading",
                            Some(&format!(
                                "Needed about {:.0} MB, {:.0} MB free. Free up space and retry.",
                                needed / 1e6,
                                free / 1e6
                            )),
                            Some(RetryAction::RetryJob {
                                job_id: ctx.job_id.clone(),
                            }),
                        )?;
                        return Err(JobError::Failed("out of space".into()));
                    }
                    Err(e) => {
                        // The network going away usually fails the request
                        // before the platform says so: if it has by now, the
                        // track waits with the job instead of failing.
                        // (A network failure doesn't count against the
                        // track's retry cap, so a deferral costs it nothing.)
                        if matches!(e, DownloadError::Server(SubsonicError::Network(_))) {
                            ctx.checkpoint().await?;
                        }
                        ctx.item_failed(it.seq, &e.to_string())?;
                    }
                }
                ctx.set_progress(done, Some(total));
            }
            // Covers after, off the job: the job's slot is for tracks.
            if let Some((caches, sizes)) = covers {
                if done > 0 && payload.target.is_some() {
                    let provider = provider.clone();
                    tokio::spawn(async move {
                        caches.keep_download_covers(provider.clone(), sizes).await;
                        caches.keep_download_lyrics(provider).await;
                    });
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    // Batched writes, background file removal and eviction.
    mod housework;

    use super::*;
    use crate::jobs::JobQueue;
    use crate::subsonic::fake::FakeServer;
    use crate::util::WallClock;

    struct Fixture {
        dir: tempfile::TempDir,
        db: Db,
        server: FakeServer,
        dl: Downloads,
        storage: Arc<FixedStorage>,
        scanner: Arc<FakeScanner>,
    }

    /// Counts the files it is asked to measure and reports a fixed result.
    struct FakeScanner {
        result: Option<(f64, f64)>,
        calls: parking_lot::Mutex<Vec<String>>,
    }

    impl FakeScanner {
        fn silent() -> Arc<Self> {
            Arc::new(Self {
                result: None,
                calls: parking_lot::Mutex::new(vec![]),
            })
        }

        fn measuring(gain_db: f64, peak: f64) -> Arc<Self> {
            Arc::new(Self {
                result: Some((gain_db, peak)),
                calls: parking_lot::Mutex::new(vec![]),
            })
        }
    }

    impl GainScanner for FakeScanner {
        fn scan(&self, path: &Path) -> Option<(f64, f64)> {
            self.calls.lock().push(path.display().to_string());
            self.result
        }
    }

    fn fixture() -> Fixture {
        fixture_with(FakeScanner::silent())
    }

    fn reopen_deferred(f: &Fixture) -> Downloads {
        Downloads::new_deferred(
            f.db.clone(),
            Arc::new(WallClock),
            f.storage.clone(),
            &f.dir.path().join("data"),
            &f.dir.path().join("cache"),
            Platform::Android,
        )
    }

    #[test]
    fn android_has_no_replaygain_worker_unless_injected() {
        let f = fixture();
        let dl = reopen_deferred(&f);
        dl.run_startup_maintenance().unwrap();
        dl.schedule_gain_scan("srv", "t0");
        assert!(dl.inner.gain_worker.get().is_none());
        let dl = dl.with_gain_scanner(FakeScanner::silent());
        assert!(dl.inner.gain_worker.get().is_some());
    }

    #[test]
    fn deferred_sweep_leaves_new_writers_alone() {
        let f = fixture();
        let dir = f.dl.downloads_dir("srv");
        std::fs::create_dir_all(&dir).unwrap();
        let stale = dir.join("t0.flac.id.part");
        std::fs::write(&stale, [1]).unwrap();
        let missing = f.dl.cache_path("srv", "t3", None, Some("flac"));
        f.dl.cache_put("srv", "t3", None, &missing, 10.0, None)
            .unwrap();

        let dl = reopen_deferred(&f);
        assert!(stale.exists());
        assert_eq!(dl.cache_rows("srv", "t3").unwrap().len(), 1);
        // A download between claim and commit. Both the temporary file
        // and its final name are unreferenced in the index at this point.
        let dest = dl.download_path("srv", "t1", Some("flac"));
        dl.note_startup_write(&dest);
        let part = crate::subsonic::transport::part_path(&dest);
        std::fs::write(&dest, [1]).unwrap();
        std::fs::write(&part, [1]).unwrap();
        // Simulate a stream writer between row insertion and file creation.
        let new_row = dl
            .cache_begin("srv", "t2", None, Some("flac"), Some(10), None, None)
            .unwrap()
            .unwrap();
        std::fs::remove_file(new_row.path).unwrap();
        let changed = dl.run_startup_maintenance().unwrap();
        assert!(changed.contains(&("srv".into(), "t3".into())));
        assert!(!stale.exists());
        assert!(dest.exists() && part.exists());
        assert_eq!(dl.cache_rows("srv", "t2").unwrap().len(), 1);
        assert!(dl.inner.startup_writes.lock().is_none());
    }

    #[test]
    fn logout_cancels_deferred_sweep_and_releases_names() {
        let f = fixture();
        let dl = reopen_deferred(&f).in_account_epoch(f.db.account_epoch());
        let dir = dl.downloads_dir("srv");
        std::fs::create_dir_all(&dir).unwrap();
        f.db.bump_account_epoch();
        let new_file = dir.join("t0.flac");
        std::fs::write(&new_file, [1]).unwrap();
        assert!(matches!(
            dl.run_startup_maintenance(),
            Err(DbError::AccountChanged)
        ));
        assert!(new_file.exists());
        assert!(dl.inner.startup_writes.lock().is_none());
    }

    fn fixture_with(scanner: Arc<FakeScanner>) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_in_memory().unwrap();
        let server = FakeServer::new("srv", "alice");
        let mut tracks = vec![];
        for i in 0..6 {
            let mut c = FakeServer::song(
                &format!("t{i}"),
                &format!("Track {i}"),
                &format!("al{}", i / 3),
                "ar",
                100.0,
            );
            c.size = Some(1000.0);
            c.replay_gain = Some(crate::subsonic::types::ReplayGainBody {
                track_gain: Some(-3.5),
                track_peak: Some(0.9),
                ..Default::default()
            });
            server.add_song(c.clone());
            server.set_media(&format!("t{i}"), vec![b'x'; 1000]);
            tracks.push(crate::subsonic::convert::track_from_child("srv", &c));
        }
        server.add_playlist("pl", "Mix", "alice", &["t0", "t4"], false);
        db.upsert_tracks(&tracks, &[], 1).unwrap();
        db.upsert_albums(
            &[
                api::Album {
                    id: "al0".into(),
                    server_id: "srv".into(),
                    name: "Album 0".into(),
                    cover_art: Some("c0".into()),
                    ..Default::default()
                },
                api::Album {
                    id: "al1".into(),
                    server_id: "srv".into(),
                    name: "Album 1".into(),
                    ..Default::default()
                },
            ],
            &[],
            1,
        )
        .unwrap();
        db.upsert_playlists(
            &[api::Playlist {
                id: "pl".into(),
                server_id: "srv".into(),
                name: "Mix".into(),
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        db.set_playlist_tracks("srv", "pl", &["t0".into(), "t4".into()])
            .unwrap();
        let storage = Arc::new(FixedStorage(parking_lot::Mutex::new(None)));
        let dl = Downloads::new(
            db.clone(),
            Arc::new(WallClock),
            storage.clone(),
            &dir.path().join("data"),
            &dir.path().join("cache"),
            Platform::Linux,
        )
        .with_gain_scanner(scanner.clone());
        Fixture {
            dir,
            db,
            server,
            dl,
            storage,
            scanner,
        }
    }

    /// A track the server left without ReplayGain, plus its media bytes.
    fn add_untagged_track(f: &Fixture, id: &str) {
        let mut c = FakeServer::song(id, &format!("Track {id}"), "al0", "ar", 100.0);
        c.size = Some(1000.0);
        f.server.add_song(c.clone());
        f.server.set_media(id, vec![b'x'; 1000]);
        f.db.upsert_tracks(
            &[crate::subsonic::convert::track_from_child("srv", &c)],
            &[],
            1,
        )
        .unwrap();
    }

    /// The scan runs on its own thread: poll for the stored gain.
    fn wait_for_gain(f: &Fixture, track: &str) -> Option<f64> {
        for _ in 0..400 {
            if let Some(g) = f.dl.gain("srv", track).unwrap() {
                return Some(g);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        f.dl.gain("srv", track).unwrap()
    }

    fn download_queue(f: &Fixture) -> JobQueue {
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            2,
            Arc::new(DownloadRunner::new(
                f.dl.clone(),
                Some(Arc::new(f.server.provider())),
            )),
        );
        q
    }

    async fn run_job(f: &Fixture, spec: JobSpec) -> api::Job {
        let q = download_queue(f);
        let id = q.submit(spec).unwrap();
        q.run_until_idle().await.unwrap();
        q.job(&id).unwrap().unwrap()
    }

    #[tokio::test]
    async fn pin_album_downloads_all_tracks_and_stores_gain() {
        let f = fixture();
        let target = PinTarget::Album { id: "al0".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        assert_eq!(spec.items, vec!["t0", "t1", "t2"]);
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::Downloading
        );
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Done);
        let pins = f.dl.pins("srv").unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].label, "Album 0");
        assert_eq!(pins[0].cover_art.as_deref(), Some("c0"));
        assert_eq!((pins[0].track_count, pins[0].downloaded_count), (3, 3));
        assert_eq!(pins[0].bytes, 3000.0);
        assert!(!pins[0].transcoded);
        let p = f.dl.downloaded_path("srv", "t1").unwrap().unwrap();
        assert!(p.starts_with(f.dir.path().join("data").join("downloads").join("srv")));
        assert_eq!(p.extension().unwrap(), "flac");
        assert_eq!(std::fs::read(&p).unwrap().len(), 1000);
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::Downloaded
        );
        assert_eq!(
            f.dl.gain("srv", "t1").unwrap(),
            Some(-3.5),
            "server-reported gain stored at download time"
        );
        assert!(f.dl.set_gain("srv", "t1", Some(-4.0), Some(0.8)).unwrap());
        assert_eq!(f.dl.gain("srv", "t1").unwrap(), Some(-4.0));
        assert!(
            f.dl.plan("srv", &target, false).unwrap().is_none(),
            "nothing left to fetch"
        );
        assert_eq!(f.dl.downloads_bytes().unwrap(), 3000.0);
        // download URL, never a stream/transcode
        assert!(f.server.calls().iter().all(|c| c != "stream"));
    }

    #[tokio::test]
    async fn untagged_download_measures_replaygain_in_background() {
        let f = fixture_with(FakeScanner::measuring(-7.5, 0.7));
        add_untagged_track(&f, "u1");
        let target = PinTarget::Track { id: "u1".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        assert_eq!(wait_for_gain(&f, "u1"), Some(-7.5));
        // The measured file is the pin's download, measured once, with peak.
        let p = f.dl.downloaded_path("srv", "u1").unwrap().unwrap();
        let calls = f.scanner.calls.lock().clone();
        assert_eq!(calls, vec![p.display().to_string()]);
        let peak: Option<f64> = f
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT peak FROM pin_tracks WHERE server_id = 'srv' AND track_id = 'u1' LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?
                .flatten())
            })
            .unwrap();
        assert_eq!(peak, Some(0.7));
        // The resolved source levels with the measured gain.
        let track = f.db.track("u1").unwrap().unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert_eq!(s.gain_db, -7.5);
    }

    #[tokio::test]
    async fn server_reported_gain_needs_no_scan() {
        let f = fixture_with(FakeScanner::measuring(-7.5, 0.7));
        run_job(
            &f,
            f.dl.pin("srv", &PinTarget::Track { id: "t0".into() }, false)
                .unwrap()
                .unwrap(),
        )
        .await;
        // Give a wrongly scheduled scan its chance to run.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(f.dl.gain("srv", "t0").unwrap(), Some(-3.5));
        assert!(
            f.scanner.calls.lock().is_empty(),
            "the server provides a track gain"
        );
    }

    #[test]
    fn complete_stream_cache_entry_measured_for_untagged_track() {
        let f = fixture_with(FakeScanner::measuring(-6.0, 0.5));
        add_untagged_track(&f, "u2");
        let row =
            f.dl.cache_begin(
                "srv",
                "u2",
                None,
                Some("flac"),
                Some(1000),
                Some("audio/flac"),
                None,
            )
            .unwrap()
            .unwrap();
        let key = row.key();
        write_at(&row.path, 0, &[1u8; 1000]);
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(0, 1000), Some(1000), None)
                .unwrap();
        assert!(out.complete);
        assert_eq!(wait_for_gain(&f, "u2"), Some(-6.0));
        // Stored on the cache entry: no pin rows exist for this track.
        let (gain_db, peak): (Option<f64>, Option<f64>) = f
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT gain_db, peak FROM cache_entries WHERE server_id = 'srv' AND track_id = 'u2'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .unwrap())
            })
            .unwrap();
        assert_eq!((gain_db, peak), (Some(-6.0), Some(0.5)));
        let pinned: i64 =
            f.db.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM pin_tracks WHERE server_id = 'srv' AND track_id = 'u2'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(pinned, 0);
        // The resolved source levels with the measured gain.
        let track = f.db.track("u2").unwrap().unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert_eq!(s.gain_db, -6.0);
    }

    #[tokio::test]
    async fn undecodable_file_stays_gainless_without_rescans() {
        let f = fixture_with(FakeScanner::silent());
        add_untagged_track(&f, "u3");
        run_job(
            &f,
            f.dl.pin("srv", &PinTarget::Track { id: "u3".into() }, false)
                .unwrap()
                .unwrap(),
        )
        .await;
        assert_eq!(
            wait_for_gain(&f, "u3"),
            None,
            "a decode failure stores no gain"
        );
        // Measured once: a failed scan is not retried on every completion.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(f.scanner.calls.lock().len(), 1);
    }

    #[test]
    fn startup_scans_files_completed_while_away() {
        let f = fixture_with(FakeScanner::silent());
        add_untagged_track(&f, "u4");
        let row =
            f.dl.cache_begin(
                "srv",
                "u4",
                None,
                Some("flac"),
                Some(1000),
                Some("audio/flac"),
                None,
            )
            .unwrap()
            .unwrap();
        let key = row.key();
        write_at(&row.path, 0, &[1u8; 1000]);
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(0, 1000), Some(1000), None)
                .unwrap();
        assert!(out.complete);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(f.dl.gain("srv", "u4").unwrap(), None, "the scan was silent");

        // A fresh process finds the completed file without a stored gain
        // and measures it.
        let dl2 = Downloads::new(
            f.db.clone(),
            Arc::new(WallClock),
            f.storage.clone(),
            &f.dir.path().join("data"),
            &f.dir.path().join("cache"),
            Platform::Linux,
        )
        .with_gain_scanner(FakeScanner::measuring(-5.0, 0.4));
        for _ in 0..400 {
            if dl2.gain("srv", "u4").unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(dl2.gain("srv", "u4").unwrap(), Some(-5.0));
        assert_eq!(f.dl.gain("srv", "u4").unwrap(), Some(-5.0));
    }

    #[tokio::test]
    async fn unpin_keeps_files_other_pins_need() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        let song = PinTarget::Track { id: "t0".into() };
        run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
        assert!(
            f.dl.pin("srv", &song, false).unwrap().is_none(),
            "already downloaded by the album pin"
        );
        assert_eq!(f.dl.pins("srv").unwrap().len(), 2);
        assert_eq!(
            f.dl.downloads_bytes().unwrap(),
            3000.0,
            "shared files counted once"
        );
        let paths: Vec<PathBuf> = ["t0", "t1", "t2"]
            .iter()
            .map(|t| f.dl.downloaded_path("srv", t).unwrap().unwrap())
            .collect();
        let removed = f.dl.unpin("srv", &album).unwrap();
        assert_eq!(removed, 2, "t1 and t2 deleted, t0 kept for the song pin");
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(10)));
        assert!(paths[0].exists() && !paths[1].exists() && !paths[2].exists());
        assert!(f.dl.downloaded_path("srv", "t0").unwrap().is_some());
        assert!(f.dl.downloaded_path("srv", "t1").unwrap().is_none());
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::None
        );
        assert_eq!(
            f.db.track("t0").unwrap().unwrap().offline,
            OfflineState::Downloaded
        );
        f.dl.unpin("srv", &song).unwrap();
        assert!(f.dl.pins("srv").unwrap().is_empty());
        assert_eq!(f.dl.downloads_bytes().unwrap(), 0.0);
    }

    #[test]
    fn a_playlist_download_job_is_titled_by_its_folder_display_name() {
        let f = fixture();
        f.db.upsert_playlists(
            &[api::Playlist {
                id: "pl".into(),
                server_id: "srv".into(),
                name: r"Rock/AC\/DC".into(),
                ..Default::default()
            }],
            2,
        )
        .unwrap();
        let pl = PinTarget::Playlist { id: "pl".into() };
        let spec = f.dl.pin("srv", &pl, false).unwrap().unwrap();
        assert_eq!(spec.label, r"Download Rock/AC\/DC");
        assert_eq!(f.dl.pins("srv").unwrap()[0].label, r"Rock/AC\/DC");
        f.dl.set_playlist_folders(true);
        let spec = f.dl.plan("srv", &pl, false).unwrap().unwrap();
        assert_eq!(spec.label, "Download AC/DC");
        assert_eq!(
            f.dl.pins("srv").unwrap()[0].label,
            r"Rock/AC\/DC",
            "the pin keeps the raw name"
        );
    }

    #[tokio::test]
    async fn playlist_pin_tracks_changes() {
        let f = fixture();
        let pl = PinTarget::Playlist { id: "pl".into() };
        run_job(&f, f.dl.pin("srv", &pl, false).unwrap().unwrap()).await;
        assert!(f.dl.downloaded_path("srv", "t4").unwrap().is_some());
        // playlist changes: t4 out, t5 in
        f.db.set_playlist_tracks("srv", "pl", &["t0".into(), "t5".into()])
            .unwrap();
        let spec = f.dl.reconcile_playlist("srv", "pl").unwrap().unwrap();
        assert_eq!(spec.items, vec!["t5"]);
        assert!(
            f.dl.downloaded_path("srv", "t4").unwrap().is_none(),
            "removal deleted the file"
        );
        assert_eq!(
            f.db.track("t4").unwrap().unwrap().offline,
            OfflineState::None
        );
        run_job(&f, spec).await;
        assert!(f.dl.downloaded_path("srv", "t5").unwrap().is_some());
        assert!(f.dl.reconcile_playlist("srv", "pl").unwrap().is_none());
        assert!(f
            .dl
            .reconcile_playlist("srv", "unpinned")
            .unwrap()
            .is_none());
        // album pins are fixed: changing album contents doesn't matter (no reconcile API for them)
    }

    #[tokio::test]
    async fn a_missing_downloads_folder_is_left_alone() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
        let dir = f.dl.downloads_dir("srv");
        let moved = dir.with_extension("away");
        std::fs::rename(&dir, &moved).unwrap();
        // Storage not mounted yet: nothing is reset or fetched again.
        assert!(f
            .dl
            .reconcile_downloads(&download_queue(&f))
            .unwrap()
            .is_empty());
        std::fs::rename(&moved, &dir).unwrap();
        assert_eq!(f.dl.pins("srv").unwrap()[0].downloaded_count, 3);
        assert!(f.dl.downloaded_path("srv", "t1").unwrap().is_some());
    }

    /// Files deleted (or truncated) outside the app stop counting as
    /// downloaded and are fetched again.
    #[tokio::test]
    async fn missing_download_files_go_back_to_wanted_and_refetch() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
        assert!(f
            .dl
            .reconcile_downloads(&download_queue(&f))
            .unwrap()
            .is_empty());
        let t1 = f.dl.downloaded_path("srv", "t1").unwrap().unwrap();
        let t2 = f.dl.downloaded_path("srv", "t2").unwrap().unwrap();
        std::fs::remove_file(&t1).unwrap();
        std::fs::write(&t2, b"short").unwrap();
        assert!(f.dl.downloaded_path("srv", "t2").unwrap().is_none());

        let lost = f.dl.reconcile_downloads(&download_queue(&f)).unwrap();
        let mut lost_ids: Vec<_> = lost.iter().map(|(_, t)| t.as_str()).collect();
        lost_ids.sort();
        assert_eq!(lost_ids, vec!["t1", "t2"]);
        // No actor has received the scan result. A new queue can already recover
        // the exact retry, even after losing the worker that detected the damage.
        let queue = download_queue(&f);
        queue.recover().unwrap();
        let pending = queue
            .jobs()
            .unwrap()
            .into_iter()
            .filter(|j| j.state == api::JobState::Queued)
            .collect::<Vec<_>>();
        assert_eq!(pending.len(), 1, "one job for the album pin");
        assert_eq!(pending[0].total, Some(2));
        assert!(f.dl.downloaded_path("srv", "t1").unwrap().is_none());
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::Downloading
        );
        assert_eq!(
            f.db.track("t0").unwrap().unwrap().offline,
            OfflineState::Downloaded
        );
        let pin = f.dl.pins("srv").unwrap().remove(0);
        assert_eq!(pin.downloaded_count, 1);
        // Nothing more to do until the job runs; then it's whole again.
        assert!(f.dl.reconcile_downloads(&queue).unwrap().is_empty());
        queue.run_until_idle().await.unwrap();
        assert!(f.dl.downloaded_path("srv", "t1").unwrap().is_some());
        assert_eq!(std::fs::read(&t2).unwrap().len(), 1000);
        assert_eq!(f.dl.pins("srv").unwrap()[0].downloaded_count, 3);
    }

    /// Startup drops crash-leftover `.part` files, resume partials nobody
    /// picked up for a week and finished files no pin names; fresh partials
    /// and pinned files stay.
    #[test]
    fn startup_sweeps_stale_download_temps() {
        let f = fixture();
        let d = f.dl.downloads_dir("srv");
        std::fs::create_dir_all(&d).unwrap();
        for n in [
            "a.flac",
            "b.flac.x1.part",
            "c.flac.resume",
            "c.flac.resume.meta",
            "o.flac.resume",
            "orphan.flac",
        ] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        // Pinned under a data directory since moved: still owned.
        f.db.with_conn(|c| {
            c.execute(
                "INSERT INTO pin_tracks(server_id, target_kind, target_id, track_id, state, path) VALUES ('srv', 'track', 't0', 't0', 'done', '/old/place/a.flac')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let gone = f.dl.downloads_dir("gone");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(gone.join("left.flac"), b"x").unwrap();
        let old = std::time::SystemTime::now() - RESUME_MAX_AGE * 2;
        std::fs::File::options()
            .write(true)
            .open(d.join("o.flac.resume"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let _again = Downloads::new(
            f.db.clone(),
            Arc::new(WallClock),
            f.storage.clone(),
            &f.dir.path().join("data"),
            &f.dir.path().join("cache"),
            Platform::Linux,
        );
        let mut left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, vec!["a.flac", "c.flac.resume", "c.flac.resume.meta"]);
        assert!(
            !gone.join("left.flac").exists(),
            "a removed account's leftovers"
        );
    }

    /// A second pin never inherits another pin's dead file: it fetches it.
    #[tokio::test]
    async fn a_new_pin_does_not_inherit_a_missing_file() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
        std::fs::remove_file(f.dl.downloaded_path("srv", "t0").unwrap().unwrap()).unwrap();
        let song = PinTarget::Track { id: "t0".into() };
        let spec = f.dl.pin("srv", &song, false).unwrap().expect("fetches t0");
        assert_eq!(spec.items, vec!["t0"]);
        // A live file is still shared.
        let t1 = PinTarget::Track { id: "t1".into() };
        assert!(f.dl.pin("srv", &t1, false).unwrap().is_none());
        run_job(&f, spec).await;
        assert!(f.dl.downloaded_path("srv", "t0").unwrap().is_some());
    }

    /// A pinned playlist that disappears from the server (deleted, or no
    /// longer shared) is swept from the mirror with all its members. That
    /// must not read as "every song removed": the pin and its files stay.
    #[tokio::test]
    async fn playlist_gone_from_server_keeps_its_downloads() {
        let f = fixture();
        let pl = PinTarget::Playlist { id: "pl".into() };
        run_job(&f, f.dl.pin("srv", &pl, false).unwrap().unwrap()).await;
        let t0 = f.dl.downloaded_path("srv", "t0").unwrap().unwrap();
        // A sync whose getPlaylists no longer lists it.
        f.db.with_tx(|tx| crate::db::queries::sweep(tx, "playlists", "srv", 99).map(|_| ()))
            .unwrap();
        assert!(f.db.playlist("pl").unwrap().is_none());
        assert!(f.dl.reconcile_playlist("srv", "pl").unwrap().is_none());
        assert!(t0.exists(), "file kept");
        assert!(f.dl.downloaded_path("srv", "t4").unwrap().is_some());
        assert!(f.dl.is_pinned("srv", &pl).unwrap());
        let pin = f.dl.pins("srv").unwrap().remove(0);
        assert_eq!((pin.track_count, pin.downloaded_count), (2, 2));
        assert_eq!(
            f.db.track("t0").unwrap().unwrap().offline,
            OfflineState::Downloaded
        );
    }

    #[tokio::test]
    async fn replanning_leaves_pending_tracks_to_the_unfinished_job() {
        let f = fixture();
        let pl = PinTarget::Playlist { id: "pl".into() };
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        let first = q
            .submit(f.dl.pin("srv", &pl, false).unwrap().unwrap())
            .unwrap();
        // A sync finishing mid-download reconciles the pin: only the new track.
        f.db.set_playlist_tracks("srv", "pl", &["t0".into(), "t4".into(), "t5".into()])
            .unwrap();
        let spec = f.dl.reconcile_playlist("srv", "pl").unwrap().unwrap();
        assert_eq!(spec.items, vec!["t5"]);
        q.submit(spec).unwrap();
        assert!(f.dl.reconcile_playlist("srv", "pl").unwrap().is_none());
        assert!(f.dl.pin("srv", &pl, false).unwrap().is_none(), "re-pin");
        // Another pin's job doesn't hold them: it stops if its own pin goes.
        let t4 = PinTarget::Track { id: "t4".into() };
        assert_eq!(
            f.dl.pin("srv", &t4, false).unwrap().unwrap().items,
            vec!["t4"]
        );
        assert!(f.dl.unfinished_jobs("srv", &t4).unwrap().is_empty());
        assert_eq!(f.dl.unfinished_jobs("srv", &pl).unwrap().len(), 2);
        // Cancelling hands the tracks back.
        q.cancel(&first).unwrap();
        let spec = f.dl.plan("srv", &pl, false).unwrap().unwrap();
        assert_eq!(spec.items, vec!["t0", "t4"]);
    }

    #[tokio::test]
    async fn out_of_space_is_a_loud_problem_not_a_silent_unpin() {
        let f = fixture();
        *f.storage.0.lock() = Some(MIN_FREE_BYTES + 1500.0);
        let target = PinTarget::Album { id: "al0".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            1,
            Arc::new(DownloadRunner::new(
                f.dl.clone(),
                Some(Arc::new(f.server.provider())),
            )),
        );
        let id = q.submit(spec).unwrap();
        q.run_until_idle().await.unwrap();
        let job = q.job(&id).unwrap().unwrap();
        assert_eq!(job.state, api::JobState::Failed);
        assert_eq!(job.done, 1, "first fit, second didn't");
        let problems = q.problems().unwrap();
        assert!(problems
            .iter()
            .any(|p| p.summary.contains("Not enough space") && p.retryable));
        assert!(f.dl.is_pinned("srv", &target).unwrap(), "pin kept");
        assert_eq!(f.dl.pins("srv").unwrap()[0].downloaded_count, 1);
        // space frees up → retry finishes the pin
        *f.storage.0.lock() = None;
        q.retry(&id).unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Done);
        assert_eq!(f.dl.pins("srv").unwrap()[0].downloaded_count, 3);
    }

    #[tokio::test]
    async fn server_failure_marks_item_failed_and_is_retryable() {
        let f = fixture();
        f.server.fail_next(
            SubsonicError::Server {
                code: 500,
                message: "x".into(),
            },
            1,
        );
        let target = PinTarget::Track { id: "t3".into() };
        let job = run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        assert_eq!(job.state, api::JobState::Failed);
        assert_eq!(
            f.db.track("t3").unwrap().unwrap().offline,
            OfflineState::None
        );
        let spec = f.dl.plan("srv", &target, false).unwrap().unwrap();
        assert_eq!(spec.items, vec!["t3"]);
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Done);
    }

    #[tokio::test]
    async fn failed_tracks_are_planned_again_when_the_network_returns() {
        let f = fixture();
        f.server
            .fail_next(SubsonicError::Network("tunnel".into()), 1);
        let album = PinTarget::Album { id: "al0".into() };
        let job = run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
        assert_eq!(job.failed, 1);
        assert!(f.dl.replan_wanted("srv").unwrap().is_empty());
        let specs = f.dl.replan_failed("srv").unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].items.len(), 1, "only the failed track");
        // Already queued: not planned twice.
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.submit(specs[0].clone()).unwrap();
        assert!(f.dl.replan_failed("srv").unwrap().is_empty());
    }

    fn row(f: &Fixture, track: &str) -> (String, i64, bool) {
        f.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT state, failures, permanent FROM pin_tracks WHERE server_id = 'srv' AND track_id = ?1",
                [track],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        })
        .unwrap()
    }

    #[tokio::test]
    async fn only_failures_a_retry_may_fix_are_planned_again_unasked() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        // Pinned, its job never run (or cancelled): t0..t2 are `wanted`.
        f.dl.pin("srv", &album, false).unwrap().unwrap();
        assert!(
            f.dl.replan_failed("srv").unwrap().is_empty(),
            "wanted tracks (a cancelled job) aren't requeued"
        );
        let fail = |track: &str, e: DownloadError| f.dl.fail_unclaimed("srv", track, &e).unwrap();
        fail(
            "t0",
            DownloadError::Server(SubsonicError::Server {
                code: 503,
                message: "http 503".into(),
            }),
        );
        fail(
            "t1",
            DownloadError::Server(SubsonicError::NotFound("http 404".into())),
        );
        assert_eq!(row(&f, "t0"), ("failed".into(), 1, false));
        assert_eq!(row(&f, "t1"), ("failed".into(), 1, true));
        assert_eq!(row(&f, "t2").0, "wanted");
        let specs = f.dl.replan_failed("srv").unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(
            specs[0].items,
            vec!["t0"],
            "not the refused or the wanted one"
        );
        // Failing again and again: no longer retried unasked.
        for _ in 1..MAX_AUTO_RETRY_FAILURES {
            fail(
                "t0",
                DownloadError::Server(SubsonicError::Server {
                    code: 503,
                    message: "http 503".into(),
                }),
            );
        }
        assert_eq!(row(&f, "t0").1, MAX_AUTO_RETRY_FAILURES);
        assert!(f.dl.replan_failed("srv").unwrap().is_empty());
        // The user's own retry (a plan) still fetches all of them, and a
        // download clears the count.
        let spec = f.dl.plan("srv", &album, false).unwrap().unwrap();
        assert_eq!(spec.items, vec!["t0", "t1", "t2"]);
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Done);
        assert_eq!(row(&f, "t0"), ("done".into(), 0, false));
        assert_eq!(row(&f, "t1"), ("done".into(), 0, false));
    }

    #[test]
    fn what_a_retry_cannot_fix() {
        let server = |e: SubsonicError| DownloadError::Server(e).is_permanent();
        let code = |code: u32| {
            server(SubsonicError::Server {
                code,
                message: String::new(),
            })
        };
        assert!(server(SubsonicError::NotFound("x".into())));
        assert!(server(SubsonicError::Forbidden("x".into())));
        assert!(code(400) && code(410) && code(416));
        assert!(!code(408) && !code(429) && !code(500) && !code(0));
        // A captive portal's or sign-in proxy's page, an empty body, a
        // redirect, a stream that wouldn't resolve: these pass.
        assert!(!server(SubsonicError::Protocol(
            "media response was text/html instead of audio/image".into()
        )));
        assert!(!server(SubsonicError::Protocol(
            "empty media response".into()
        )));
        assert!(!server(SubsonicError::Protocol(
            "unexpected http status 302".into()
        )));
        assert!(!code(302));
        assert!(!server(SubsonicError::Unsupported(
            "WEB_REMIX: the JS host signed nothing".into()
        )));
        assert!(!server(SubsonicError::Network("x".into())));
        assert!(!server(SubsonicError::Auth("x".into())));
        assert!(DownloadError::UnknownTrack("x".into()).is_permanent());
        assert!(!DownloadError::OutOfSpace {
            needed: 1.0,
            free: 0.0
        }
        .is_permanent());
    }

    #[test]
    fn network_failures_do_not_use_up_the_retry_cap() {
        let f = fixture();
        let target = PinTarget::Track { id: "t0".into() };
        f.dl.pin("srv", &target, false).unwrap().unwrap();
        let network = DownloadError::Server(SubsonicError::Network("tunnel".into()));
        // What a job deferred for want of a network (its runner's
        // checkpoint) fails its track with, however often that happens.
        for _ in 0..MAX_AUTO_RETRY_FAILURES * 2 {
            f.dl.fail_unclaimed("srv", "t0", &network).unwrap();
        }
        assert_eq!(row(&f, "t0"), ("failed".into(), 0, false));
        assert_eq!(f.dl.replan_failed("srv").unwrap()[0].items, vec!["t0"]);
        // Other failures still count.
        let portal = DownloadError::Server(SubsonicError::Protocol("text/html".into()));
        f.dl.fail_unclaimed("srv", "t0", &portal).unwrap();
        assert_eq!(row(&f, "t0"), ("failed".into(), 1, false));
    }

    #[test]
    fn the_users_retry_clears_failure_counts_and_permanent_marks() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        f.dl.pin("srv", &album, false).unwrap().unwrap();
        f.dl.fail_unclaimed(
            "srv",
            "t0",
            &DownloadError::Server(SubsonicError::NotFound("http 404".into())),
        )
        .unwrap();
        for _ in 0..MAX_AUTO_RETRY_FAILURES {
            f.dl.fail_unclaimed(
                "srv",
                "t1",
                &DownloadError::Server(SubsonicError::Server {
                    code: 500,
                    message: "http 500".into(),
                }),
            )
            .unwrap();
        }
        assert!(f.dl.replan_failed("srv").unwrap().is_empty());
        f.dl.reset_failures("srv", &album).unwrap();
        assert_eq!(row(&f, "t0"), ("failed".into(), 0, false));
        assert_eq!(row(&f, "t1"), ("failed".into(), 0, false));
        assert_eq!(
            f.dl.replan_failed("srv").unwrap()[0].items,
            vec!["t0", "t1"]
        );
        // The same through a download job's payload (the user retries it).
        f.dl.fail_unclaimed(
            "srv",
            "t0",
            &DownloadError::Server(SubsonicError::NotFound("http 404".into())),
        )
        .unwrap();
        let spec = f.dl.plan("srv", &album, false).unwrap().unwrap();
        f.dl.reset_job_failures(&spec.payload).unwrap();
        assert_eq!(row(&f, "t0"), ("failed".into(), 0, false));
        // Another kind of job's payload changes nothing.
        f.dl.reset_job_failures("{\"cursor\":1}").unwrap();
    }

    #[tokio::test]
    async fn a_failure_before_the_claim_fails_the_track_instead_of_leaving_it_downloading() {
        let f = fixture();
        let target = PinTarget::Track { id: "t2".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        // The track left the mirror before its job ran: nothing to resolve.
        f.db.with_conn(|c| {
            c.execute("DELETE FROM tracks WHERE id = 't2'", [])?;
            Ok(())
        })
        .unwrap();
        let job = run_job(&f, spec).await;
        assert_eq!(job.failed, 1);
        assert_eq!(row(&f, "t2"), ("failed".into(), 1, true));
        assert!(
            f.dl.replan_failed("srv").unwrap().is_empty(),
            "unknown: not retried unasked"
        );
    }

    #[tokio::test]
    async fn a_job_for_an_account_not_signed_in_fails_its_tracks() {
        let f = fixture();
        let target = PinTarget::Album { id: "al0".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            1,
            Arc::new(DownloadRunner::new(f.dl.clone(), None)),
        );
        let id = q.submit(spec).unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Failed);
        for t in ["t0", "t1", "t2"] {
            assert_eq!(row(&f, t), ("failed".into(), 1, false), "{t}");
        }
        // Signed in again: they are planned again.
        assert_eq!(f.dl.replan_failed("srv").unwrap()[0].items.len(), 3);
    }

    #[tokio::test]
    async fn catalogue_songs_and_albums_pin_and_download() {
        let f = fixture();
        let mut tracks = vec![];
        for id in ["c1", "c2", "c3"] {
            let mut c = FakeServer::song(id, &format!("Live {id}"), "cat-al", "ar", 100.0);
            c.size = Some(1000.0);
            f.server.add_song(c.clone());
            f.server.set_media(id, vec![b'x'; 1000]);
            tracks.push(crate::subsonic::convert::track_from_child("srv", &c));
        }
        let album = |id: &str| api::Album {
            id: id.into(),
            server_id: "srv".into(),
            name: format!("Live {id}"),
            cover_art: Some("cc".into()),
            ..Default::default()
        };
        // Only the catalogue knows these (a provider answered them live).
        f.db.catalogue_put_album(&album("cat-al"), &tracks[..2], 1.0)
            .unwrap();
        f.db.catalogue_put_tracks(&tracks[2..], 1.0).unwrap();
        f.db.catalogue_put_albums(&[album("bare-al")], 1.0).unwrap();

        let target = PinTarget::Album {
            id: "cat-al".into(),
        };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        assert_eq!(spec.items, vec!["c1", "c2"]);
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        let song = PinTarget::Track { id: "c3".into() };
        let spec = f.dl.pin("srv", &song, false).unwrap().unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        let pins = f.dl.pins("srv").unwrap();
        let album_pin = pins.iter().find(|p| p.target == target).unwrap();
        assert_eq!(album_pin.label, "Live cat-al");
        assert_eq!(album_pin.cover_art.as_deref(), Some("cc"));
        assert_eq!((album_pin.track_count, album_pin.downloaded_count), (2, 2));
        let song_pin = pins.iter().find(|p| p.target == song).unwrap();
        assert_eq!(song_pin.label, "Live c3");
        assert!(f.dl.downloaded_path("srv", "c3").unwrap().is_some());

        // An album seen only in a list has no songs to download yet.
        let bare = PinTarget::Album {
            id: "bare-al".into(),
        };
        assert!(matches!(
            f.dl.pin("srv", &bare, false),
            Err(DownloadError::UnknownAlbumTracks(_))
        ));
        assert!(!f.dl.is_pinned("srv", &bare).unwrap());
    }

    #[tokio::test]
    async fn logout_removes_every_file_and_a_start_removes_dropped_accounts_folders() {
        let f = fixture();
        let spec =
            f.dl.pin("srv", &PinTarget::Album { id: "al0".into() }, false)
                .unwrap()
                .unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        let p = f.dl.cache_path("srv", "t5", None, Some("flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0u8; 1000]).unwrap();
        f.dl.cache_put("srv", "t5", None, &p, 1000.0, None).unwrap();
        // A dropped account's cached file, and a file of no account.
        let other = f.dl.cache_path("other", "t5", None, Some("flac"));
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, vec![0u8; 10]).unwrap();
        let loose = f.dl.stream_cache_dir("").join("loose");
        std::fs::write(&loose, b"x").unwrap();

        f.dl.remove_foreign_files(&["srv"]);
        assert!(f.dl.downloads_dir("srv").exists());
        assert!(f.dl.stream_cache_dir("srv").exists());
        assert!(!f.dl.stream_cache_dir("other").exists());
        assert!(loose.exists());

        f.dl.remove_all_files().unwrap();
        assert!(!f.dl.downloads_dir("srv").exists());
        assert!(!f.dl.stream_cache_dir("srv").exists());
        assert!(f.dl.cache_get("srv", "t5", None).unwrap().is_none());
    }

    /// What a logout moved into the trash (and anything else there) is
    /// swept off the loop; nothing there at all is fine.
    #[tokio::test]
    async fn logout_trash_is_swept() {
        let f = fixture();
        f.dl.sweep_trash().unwrap();
        let spec =
            f.dl.pin("srv", &PinTarget::Track { id: "t0".into() }, false)
                .unwrap()
                .unwrap();
        run_job(&f, spec).await;
        f.dl.remove_all_files().unwrap();
        let [downloads, stream] = f.dl.trash_dirs();
        assert!(!f.dl.downloads_dir("srv").exists(), "moved aside at once");
        assert_eq!(files_in(&downloads).len(), 1);
        std::fs::create_dir_all(stream.join("srv.2")).unwrap();
        f.dl.sweep_trash().unwrap();
        assert!(files_in(&downloads).is_empty());
        assert!(files_in(&stream).is_empty());
    }

    /// A queue running `spec` in the background, and the job's id.
    fn spawn_job(
        f: &Fixture,
        spec: JobSpec,
    ) -> (JobQueue, String, tokio::task::JoinHandle<DbResult<()>>) {
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            2,
            Arc::new(DownloadRunner::new(
                f.dl.clone(),
                Some(Arc::new(f.server.provider())),
            )),
        );
        let id = q.submit(spec).unwrap();
        let runner = q.clone();
        let task = tokio::spawn(async move { runner.run_until_idle().await });
        (q, id, task)
    }

    async fn wait_for_download_call(f: &Fixture) {
        for _ in 0..400 {
            if f.server.calls_to("download") > 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the download never started");
    }

    fn files_in(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn cancelling_stops_the_transfer_mid_file() {
        let f = fixture();
        f.server
            .set_download_delay(Some(std::time::Duration::from_secs(30)));
        let target = PinTarget::Track { id: "t3".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let (q, id, task) = spawn_job(&f, spec);
        wait_for_download_call(&f).await;
        q.cancel(&id).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .expect("the transfer stopped")
            .unwrap()
            .unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Cancelled);
        // Still pinned: the claim went back, so a later job fetches it.
        f.server.set_download_delay(None);
        let spec = f.dl.plan("srv", &target, false).unwrap().unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
    }

    #[tokio::test]
    async fn a_download_finishing_after_its_unpin_leaves_no_file() {
        let f = fixture();
        f.server
            .set_download_delay(Some(std::time::Duration::from_millis(200)));
        let target = PinTarget::Track { id: "t3".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let (q, id, task) = spawn_job(&f, spec);
        wait_for_download_call(&f).await;
        // The rows go without the job hearing of it.
        f.dl.unpin("srv", &target).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Cancelled);
        let left = files_in(&f.dl.downloads_dir("srv"));
        assert!(
            left.iter().all(|n| !n.starts_with("t3")),
            "orphaned file left: {left:?}"
        );
    }

    #[tokio::test]
    async fn unpinning_mid_job_stops_it() {
        let f = fixture();
        let target = PinTarget::Album { id: "al1".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        f.dl.unpin("srv", &target).unwrap();
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Cancelled);
        assert!(f.dl.downloaded_path("srv", "t3").unwrap().is_none());
    }

    #[tokio::test]
    async fn transcoded_pin_uses_stream_with_profile() {
        let f = fixture();
        f.dl.set_transcoding_profile(
            None,
            TranscodingProfile {
                format: Some("mp3".into()),
                max_bit_rate: Some(128),
                cannot_decode: vec![],
            },
        );
        let target = PinTarget::Track { id: "t2".into() };
        run_job(&f, f.dl.pin("srv", &target, true).unwrap().unwrap()).await;
        let p = f.dl.downloaded_path("srv", "t2").unwrap().unwrap();
        assert_eq!(p.extension().unwrap(), "mp3");
        assert!(f.dl.pins("srv").unwrap()[0].transcoded);
        assert!(f.server.calls().contains(&"download".to_string()));
    }

    #[test]
    fn stream_cache_lru_budget_and_separation() {
        let f = fixture();
        f.dl.set_cache_budget(2500.0);
        let cdir = f.dl.stream_cache_dir("srv");
        std::fs::create_dir_all(&cdir).unwrap();
        let mut paths = vec![];
        for i in 0..3 {
            let p = f.dl.cache_path("srv", &format!("t{i}"), None, Some("flac"));
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            f.dl.cache_put(
                "srv",
                &format!("t{i}"),
                None,
                &p,
                1000.0,
                Some("audio/flac"),
            )
            .unwrap();
            paths.push(p);
        }
        assert!(paths[0].starts_with(f.dir.path().join("cache").join("stream")));
        assert_eq!(
            f.dl.cache_bytes().unwrap(),
            2000.0,
            "oldest evicted to stay under 2500"
        );
        assert!(!paths[0].exists() && paths[1].exists() && paths[2].exists());
        assert_eq!(
            f.db.track("t0").unwrap().unwrap().offline,
            OfflineState::None
        );
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::Cached
        );
        // touching t1 makes t2 the next victim (the LRU clock is the wall
        // clock in ms; make sure the touch lands after the puts)
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(f.dl.cache_get("srv", "t1", None).unwrap().is_some());
        let p = f.dl.cache_path("srv", "t5", None, Some("flac"));
        std::fs::write(&p, vec![0u8; 1000]).unwrap();
        f.dl.cache_put("srv", "t5", None, &p, 1000.0, None).unwrap();
        assert!(paths[1].exists() && !paths[2].exists());
        // a file deleted behind our back is dropped from the index
        std::fs::remove_file(&paths[1]).unwrap();
        assert!(f.dl.cache_get("srv", "t1", None).unwrap().is_none());
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::None
        );
        // profile-specific entries have their own key
        let prof = TranscodingProfile {
            format: Some("opus".into()),
            max_bit_rate: Some(96),
            cannot_decode: vec![],
        };
        let pp = f.dl.cache_path("srv", "t5", Some(&prof), Some("opus"));
        assert!(pp.to_string_lossy().contains("opus-96"));
        std::fs::write(&pp, vec![0u8; 500]).unwrap();
        f.dl.cache_put("srv", "t5", Some(&prof), &pp, 500.0, Some("audio/ogg"))
            .unwrap();
        assert_eq!(
            f.dl.cache_get("srv", "t5", Some(&prof)).unwrap().unwrap().0,
            pp
        );
        assert_eq!(f.dl.cache_get("srv", "t5", None).unwrap().unwrap().0, p);
        assert_eq!(f.dl.clear_stream_cache().unwrap(), 2);
        assert_eq!(f.dl.cache_bytes().unwrap(), 0.0);
        assert!(!pp.exists());
        // downloads directory untouched by any of this
        assert_eq!(f.dl.downloads_bytes().unwrap(), 0.0);
    }

    /// Files a reader holds, or whose track the player has loaded, are
    /// skipped by eviction and deferred by a clear; a replaced copy goes
    /// once released; the startup sweep drops temp and orphan files.
    #[test]
    fn stream_cache_files_in_use_are_kept_until_released() {
        let f = fixture();
        let off = |id: &str| f.db.track(id).unwrap().unwrap().offline;
        let put = |id: &str| {
            let p = f.dl.cache_path_unique("srv", id, None, Some("flac"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            f.dl.cache_put("srv", id, None, &p, 1000.0, None).unwrap();
            p
        };
        let p0 = put("t0");
        let p1 = put("t1");
        assert_ne!(p0, f.dl.cache_path_unique("srv", "t0", None, Some("flac")));
        f.dl.acquire_reader(&p0);
        assert!(f
            .dl
            .set_protected(vec![("srv".into(), "t1".into())])
            .is_empty());
        f.dl.set_cache_budget(500.0);
        assert_eq!(f.dl.enforce_cache_budget().unwrap(), 0, "both in use");
        assert_eq!(f.dl.clear_stream_cache().unwrap(), 0, "both deferred");
        assert!(p0.exists() && p1.exists());
        assert_eq!(off("t0"), OfflineState::Cached);
        let changed = f.dl.release_reader(&p0);
        assert!(
            changed.contains(&("srv".into(), "t0".into())),
            "{changed:?}"
        );
        assert!(!p0.exists());
        assert_eq!(off("t0"), OfflineState::None);
        assert!(p1.exists(), "still protected");
        let changed = f.dl.set_protected(vec![]);
        assert!(
            changed.contains(&("srv".into(), "t1".into())),
            "{changed:?}"
        );
        assert!(!p1.exists());
        assert_eq!(off("t1"), OfflineState::None);
        assert_eq!(f.dl.cache_bytes().unwrap(), 0.0);

        // A new copy replaces an old one; the old file goes once released.
        f.dl.set_cache_budget(1e9);
        let a = put("t2");
        f.dl.acquire_reader(&a);
        let b = put("t2");
        assert!(a.exists() && b.exists());
        assert_eq!(f.dl.cache_get("srv", "t2", None).unwrap().unwrap().0, b);
        f.dl.release_reader(&a);
        assert!(!a.exists() && b.exists());
        assert_eq!(off("t2"), OfflineState::Cached);
        let c = put("t2");
        assert!(!b.exists() && c.exists(), "not in use: removed at once");

        // Startup: temp files and files no row references are dropped.
        let dir = f.dl.stream_cache_dir("srv");
        let part = dir.join("t3.flac.abc.part");
        let orphan = dir.join("t4.flac");
        std::fs::write(&part, b"x").unwrap();
        std::fs::write(&orphan, b"x").unwrap();
        let _again = Downloads::new(
            f.db.clone(),
            Arc::new(WallClock),
            f.storage.clone(),
            &f.dir.path().join("data"),
            &f.dir.path().join("cache"),
            Platform::Linux,
        );
        assert!(!part.exists() && !orphan.exists());
        assert!(c.exists());
    }

    #[test]
    fn remote_profile_transcodes_what_a_cast_receiver_cannot_play() {
        assert_eq!(remote_profile(None, Some("flac"), false), None);
        let p = remote_profile(None, Some("ape"), false).unwrap();
        assert_eq!(p.format.as_deref(), Some("mp3"));
        assert_eq!(p.max_bit_rate, Some(320));
        let p = remote_profile(None, Some("flac"), true).unwrap();
        assert_eq!(p.format.as_deref(), Some("mp3"), "this receiver can't");
        assert_eq!(p.max_bit_rate, Some(320));
        let cellular = TranscodingProfile {
            format: Some("opus".into()),
            max_bit_rate: Some(96),
            cannot_decode: vec![],
        };
        let p = remote_profile(Some(cellular.clone()), Some("flac"), false).unwrap();
        assert_eq!(p, cellular, "a format the receiver plays stays");
        let p = remote_profile(Some(cellular.clone()), Some("flac"), true).unwrap();
        assert_eq!(p, cellular, "already transcoded to something it plays");
        let weird = TranscodingProfile {
            format: Some("wma".into()),
            ..cellular
        };
        let p = remote_profile(Some(weird), Some("flac"), false).unwrap();
        assert_eq!(p.format.as_deref(), Some("mp3"));
        assert_eq!(p.max_bit_rate, Some(96));
        let capped = TranscodingProfile {
            format: None,
            max_bit_rate: Some(192),
            cannot_decode: vec![],
        };
        let p = remote_profile(Some(capped.clone()), Some("flac"), false).unwrap();
        assert_eq!(
            p.format.as_deref(),
            Some("mp3"),
            "a bare cap names its format"
        );
        assert_eq!(p.max_bit_rate, Some(192));
        let p = remote_profile(Some(capped), Some("flac"), true).unwrap();
        assert_eq!(p.max_bit_rate, Some(192), "a lower cap stays");
    }

    #[tokio::test]
    async fn resolve_remote_streams_from_the_server_even_when_cached() {
        let f = fixture();
        let track = f.db.track("t0").unwrap().unwrap();
        let p = f.dl.cache_path("srv", "t0", None, Some("flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"abc").unwrap();
        f.dl.cache_put("srv", "t0", None, &p, 3.0, Some("audio/flac"))
            .unwrap();
        assert!(f
            .dl
            .resolve(&f.server.provider(), "k1", &track)
            .unwrap()
            .url
            .starts_with("file://"));
        let s =
            f.dl.resolve_remote(&f.server.provider(), "k1", &track, false)
                .unwrap();
        assert!(
            s.url.starts_with("https://srv.fake/rest/stream?id=t0"),
            "{}",
            s.url
        );
        assert!(!s.local && !s.transcoded);
        assert_eq!(s.key, "k1");
    }

    #[tokio::test]
    async fn resolve_prefers_download_then_cache_then_stream() {
        let f = fixture();
        let track = f.db.track("t0").unwrap().unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert!(
            s.url.starts_with("https://srv.fake/rest/stream?id=t0"),
            "{}",
            s.url
        );
        assert!(!s.transcoded);
        assert_eq!(s.mime_type.as_deref(), Some("audio/flac"));
        assert_eq!(s.key, "k1");
        assert_eq!(s.track.id, "t0");
        // metered profile → transcode
        f.dl.set_transcoding_profile(
            None,
            TranscodingProfile {
                format: None,
                max_bit_rate: None,
                cannot_decode: vec![],
            },
        );
        let policy = TranscodingPolicy {
            metered: Some(TranscodingProfile {
                format: Some("mp3".into()),
                max_bit_rate: Some(96),
                cannot_decode: vec![],
            }),
            ..Default::default()
        };
        f.dl.set_transcoding_policy(policy);
        f.dl.set_network(Some(api::NetworkState {
            kind: NetworkKind::Cellular,
            metered: true,
            network_id: None,
        }));
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert!(s.transcoded && s.url.contains("format=mp3") && s.url.contains("maxBitRate=96"));
        assert_eq!(s.mime_type.as_deref(), Some("audio/mpeg"));
        // A metered Wi-Fi (a phone hotspot) is metered too.
        f.dl.set_network(Some(api::NetworkState {
            kind: NetworkKind::Wifi,
            metered: true,
            network_id: None,
        }));
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert!(s.transcoded && s.url.contains("format=mp3"));
        // wifi with no profile → original
        f.dl.set_network(Some(api::NetworkState {
            kind: NetworkKind::Wifi,
            metered: false,
            network_id: Some("home".into()),
        }));
        assert!(
            !f.dl
                .resolve(&f.server.provider(), "k1", &track)
                .unwrap()
                .transcoded
        );
        // per-network-id override wins
        f.dl.set_transcoding_profile(
            Some("home".into()),
            TranscodingProfile {
                format: Some("mp3".into()),
                max_bit_rate: Some(320),
                cannot_decode: vec![],
            },
        );
        assert!(f
            .dl
            .resolve(&f.server.provider(), "k1", &track)
            .unwrap()
            .url
            .contains("format=mp3"));
        f.dl.set_transcoding_profile(
            Some("home".into()),
            TranscodingProfile {
                format: None,
                max_bit_rate: None,
                cannot_decode: vec![],
            },
        );
        // platform can't decode APE → forced transcode even on wifi
        let mut ape = track.clone();
        ape.suffix = Some("ape".into());
        let s = f.dl.resolve(&f.server.provider(), "k1", &ape).unwrap();
        assert!(s.transcoded && s.url.contains("format=flac"), "{}", s.url);
        // cached file wins over streaming
        let p = f.dl.cache_path("srv", "t0", None, Some("flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"abc").unwrap();
        f.dl.cache_put("srv", "t0", None, &p, 3.0, Some("audio/flac"))
            .unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert!(
            s.url.starts_with("file://") && s.url.ends_with("t0.flac"),
            "{}",
            s.url
        );
        // a download wins over everything and carries the stored gain
        run_job(
            &f,
            f.dl.pin("srv", &PinTarget::Track { id: "t0".into() }, false)
                .unwrap()
                .unwrap(),
        )
        .await;
        f.dl.set_gain("srv", "t0", Some(-6.0), None).unwrap();
        let track = f.db.track("t0").unwrap().unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k1", &track).unwrap();
        assert!(s.url.contains("/downloads/srv/"), "{}", s.url);
        assert_eq!(s.gain_db, -6.0);
        assert_eq!(track.offline, OfflineState::Downloaded);
    }

    /// H1: a server-supplied suffix is never a path; the file lands under
    /// the downloads directory with a sanitised extension.
    #[tokio::test]
    async fn hostile_suffix_cannot_escape_downloads_dir() {
        assert_eq!(safe_ext(Some("flac")), "flac");
        assert_eq!(safe_ext(Some("MP3")), "MP3");
        assert_eq!(safe_ext(Some("m4a")), "m4a");
        assert_eq!(safe_ext(None), "bin");
        assert_eq!(safe_ext(Some("")), "bin");
        assert_eq!(safe_ext(Some("../../evil")), "bin");
        assert_eq!(safe_ext(Some("a.b")), "bin");
        assert_eq!(safe_ext(Some("fl ac")), "bin");
        assert_eq!(safe_ext(Some("toolongext")), "bin");
        assert_eq!(safe_ext(Some("flac/../x")), "bin");

        let f = fixture();
        let mut c = FakeServer::song("evil", "Evil", "al0", "ar", 100.0);
        c.suffix = Some("../../../../escaped".into());
        f.server.add_song(c.clone());
        f.server.set_media("evil", b"payload".to_vec());
        f.db.upsert_tracks(
            &[crate::subsonic::convert::track_from_child("srv", &c)],
            &[],
            1,
        )
        .unwrap();
        assert_eq!(
            f.db.track("evil").unwrap().unwrap().suffix.as_deref(),
            Some("../../../../escaped")
        );
        let target = PinTarget::Track { id: "evil".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Done);
        let p = f.dl.downloaded_path("srv", "evil").unwrap().unwrap();
        let dir = f.dir.path().join("data").join("downloads").join("srv");
        assert!(p.starts_with(&dir), "{p:?}");
        assert_eq!(p.file_name().unwrap(), "evil.bin");
        assert!(!p
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir)));
        assert_eq!(std::fs::read(&p).unwrap(), b"payload");
        // nothing was written anywhere above the downloads directory
        for up in [f.dir.path().to_path_buf(), f.dir.path().join("data")] {
            let names: Vec<_> = std::fs::read_dir(&up)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert!(!names.iter().any(|n| n.contains("escaped")), "{names:?}");
        }
        let escaped = std::path::Path::new("/").join("escaped");
        assert!(!escaped.exists());
    }

    /// A transport whose downloads take a while and which counts concurrent
    /// writers per destination (a second writer would corrupt the file).
    struct SlowTransport {
        inflight: parking_lot::Mutex<HashMap<PathBuf, usize>>,
        max_per_dest: std::sync::atomic::AtomicUsize,
        downloads: std::sync::atomic::AtomicUsize,
    }

    impl crate::subsonic::HttpTransport for SlowTransport {
        fn execute(
            &self,
            _r: crate::subsonic::transport::HttpRequest,
        ) -> BoxFuture<
            '_,
            Result<
                crate::subsonic::transport::HttpResponse,
                crate::subsonic::transport::TransportError,
            >,
        > {
            Box::pin(async move {
                Ok(crate::subsonic::transport::HttpResponse {
                    status: 404,
                    content_type: None,
                    body: bytes::Bytes::new(),
                })
            })
        }

        fn download(
            &self,
            _url: url::Url,
            dest: &Path,
            _progress: Option<crate::subsonic::transport::ProgressFn>,
        ) -> BoxFuture<
            '_,
            Result<
                crate::subsonic::transport::DownloadOutcome,
                crate::subsonic::transport::TransportError,
            >,
        > {
            use std::sync::atomic::Ordering;
            let dest = dest.to_path_buf();
            Box::pin(async move {
                self.downloads.fetch_add(1, Ordering::SeqCst);
                let n = {
                    let mut m = self.inflight.lock();
                    let e = m.entry(dest.clone()).or_insert(0);
                    *e += 1;
                    *e
                };
                self.max_per_dest.fetch_max(n, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                if let Some(parent) = dest.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let tmp = crate::subsonic::transport::part_path(&dest);
                tokio::fs::write(&tmp, b"0123456789").await?;
                tokio::fs::rename(&tmp, &dest).await?;
                *self.inflight.lock().get_mut(&dest).unwrap() -= 1;
                Ok(crate::subsonic::transport::DownloadOutcome {
                    status: 200,
                    content_type: Some("audio/flac".into()),
                    bytes: 10,
                })
            })
        }
    }

    /// H3: an album pin and a playlist pin sharing `t0`, run concurrently,
    /// fetch it once; the second waits for the first instead of writing the
    /// same file, and both pins end up complete.
    #[tokio::test]
    async fn concurrent_pins_of_the_same_track_download_it_once() {
        use std::sync::atomic::Ordering;
        let f = fixture();
        let transport = Arc::new(SlowTransport {
            inflight: parking_lot::Mutex::new(HashMap::new()),
            max_per_dest: std::sync::atomic::AtomicUsize::new(0),
            downloads: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut cfg = crate::subsonic::ClientConfig::new(
            "srv",
            url::Url::parse("https://music.example.org/").unwrap(),
            crate::subsonic::AuthMode::ApiKey {
                api_key: crate::subsonic::Credential::new("k"),
            },
        );
        cfg.max_concurrent = 4;
        let api: Arc<dyn crate::subsonic::SubsonicApi> =
            Arc::new(crate::subsonic::Client::new(cfg, transport.clone()));
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            2,
            Arc::new(DownloadRunner::new(
                f.dl.clone(),
                Some(Arc::new(crate::provider::NavidromeProvider::new(api))),
            )),
        );
        let album = PinTarget::Album { id: "al0".into() };
        let playlist = PinTarget::Playlist { id: "pl".into() };
        let a = f.dl.pin("srv", &album, false).unwrap().unwrap();
        let b = f.dl.pin("srv", &playlist, false).unwrap().unwrap();
        assert!(a.items.contains(&"t0".to_string()) && b.items.contains(&"t0".to_string()));
        let ida = q.submit(a).unwrap();
        let idb = q.submit(b).unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&ida).unwrap().unwrap().state, api::JobState::Done);
        assert_eq!(q.job(&idb).unwrap().unwrap().state, api::JobState::Done);
        assert_eq!(
            transport.max_per_dest.load(Ordering::SeqCst),
            1,
            "never two writers on one file"
        );
        assert_eq!(
            transport.downloads.load(Ordering::SeqCst),
            4,
            "t0 fetched once, t1 t2 t4 once each"
        );
        let pins = f.dl.pins("srv").unwrap();
        assert_eq!(pins.len(), 2);
        for p in &pins {
            assert_eq!(p.track_count, p.downloaded_count, "{:?}", p.target);
        }
        let p = f.dl.downloaded_path("srv", "t0").unwrap().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"0123456789");
        // no temp files left behind
        let dir = f.dir.path().join("data/downloads/srv");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".part")), "{names:?}");
        assert_eq!(names.len(), 4);
        // the shared track's rows all point at the one file
        let paths: Vec<Option<String>> =
            f.db.with_conn(|c| {
                let mut st = c.prepare("SELECT path FROM pin_tracks WHERE track_id = 't0'")?;
                let rows = st.query_map([], |r| r.get(0))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths
            .iter()
            .all(|p| p.as_deref() == Some(p.as_deref().unwrap())));
        assert_eq!(f.dl.downloads_bytes().unwrap(), 40.0);
    }

    /// M8: a failed fetch leaves an earlier complete download alone and
    /// leaves no temp file; a retry re-claims the `failed` row.
    #[tokio::test]
    async fn failed_fetch_keeps_existing_file_and_is_reclaimable() {
        let f = fixture();
        let target = PinTarget::Track { id: "t1".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        let p = f.dl.downloaded_path("srv", "t1").unwrap().unwrap();
        // force the row back to failed (as a re-plan of a failed row would) and fail the fetch
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'failed' WHERE track_id = 't1'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        f.server.fail_next(
            SubsonicError::Server {
                code: 0,
                message: "boom".into(),
            },
            1,
        );
        let e =
            f.dl.fetch_track(
                &f.server.provider(),
                "srv",
                "t1",
                false,
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(matches!(e, DownloadError::Server(_)), "{e}");
        assert!(p.exists(), "the earlier complete download is not removed");
        assert_eq!(
            f.dl.fetch_track(
                &f.server.provider(),
                "srv",
                "t1",
                false,
                &CancellationToken::new()
            )
            .await
            .unwrap(),
            1000
        );
        assert_eq!(
            f.db.track("t1").unwrap().unwrap().offline,
            OfflineState::Downloaded
        );
        // an unpinned track is reported as such rather than fetched
        f.dl.unpin("srv", &target).unwrap();
        assert!(matches!(
            f.dl.fetch_track(
                &f.server.provider(),
                "srv",
                "t1",
                false,
                &CancellationToken::new()
            )
            .await
            .unwrap_err(),
            DownloadError::NotPinned(_)
        ));
    }

    /// L3: unpinning A while B merely wants the same track hands B the file.
    #[tokio::test]
    async fn unpin_hands_the_file_to_a_pin_that_still_wants_it() {
        let f = fixture();
        let album = PinTarget::Album { id: "al0".into() };
        let spec = f.dl.pin("srv", &album, false).unwrap().unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        let p = f.dl.downloaded_path("srv", "t0").unwrap().unwrap();
        // B wants t0 (materialised as done via A) — make it a plain 'wanted'
        // row as if B were pinned before A finished.
        let playlist = PinTarget::Playlist { id: "pl".into() };
        let _ = f.dl.pin("srv", &playlist, false).unwrap();
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'wanted', path = NULL, bytes = 0 WHERE target_kind = 'playlist' AND track_id = 't0'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let removed = f.dl.unpin("srv", &album).unwrap();
        assert_eq!(removed, 2, "t1 and t2 were orphans; t0 was handed over");
        assert!(p.exists());
        assert_eq!(f.dl.downloaded_path("srv", "t0").unwrap().unwrap(), p);
        assert!(
            f.dl.plan("srv", &playlist, false)
                .unwrap()
                .map(|s| s.items)
                .unwrap_or_default()
                == vec!["t4".to_string()],
            "t0 is not re-downloaded"
        );
        // L2: a file that vanished under us does not abort the removal
        std::fs::remove_file(&p).unwrap();
        assert_eq!(
            f.dl.unpin("srv", &playlist).unwrap(),
            1,
            "handed over; its removal finds it gone"
        );
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(10)));
        assert_eq!(
            f.db.track("t0").unwrap().unwrap().offline,
            OfflineState::None
        );
    }

    /// Desktop's engine has no Opus decoder, so an Opus track is streamed
    /// transcoded (to FLAC unless the profile names a format), whatever
    /// case the server reports its suffix in. Formats it decodes stay raw.
    #[test]
    fn desktop_transcodes_what_its_engine_cannot_decode() {
        let f = fixture();
        for suffix in ["opus", "OPUS", "wv", "ape"] {
            let p =
                f.dl.effective_profile(Some(suffix))
                    .unwrap_or_else(|| panic!("{suffix} needs a transcode"));
            assert_eq!(p.format.as_deref(), Some("flac"), "{suffix}");
        }
        for suffix in ["flac", "mp3", "m4a", "ogg"] {
            assert_eq!(f.dl.effective_profile(Some(suffix)), None, "{suffix}");
        }
        f.dl.set_transcoding_profile(
            None,
            TranscodingProfile {
                format: Some("mp3".into()),
                max_bit_rate: None,
                cannot_decode: vec![],
            },
        );
        let p = f.dl.effective_profile(Some("opus")).unwrap();
        assert_eq!(
            p.format.as_deref(),
            Some("mp3"),
            "the profile's format wins"
        );
        assert!(p.cannot_decode.iter().any(|c| c == "opus"));
        // A profile asking for Opus (the default metered one) gets mp3, a
        // lossy format desktop decodes, for every track.
        f.dl.set_transcoding_profile(
            None,
            TranscodingProfile {
                format: Some("opus".into()),
                max_bit_rate: Some(128),
                cannot_decode: vec![],
            },
        );
        for suffix in ["opus", "flac"] {
            let p = f.dl.effective_profile(Some(suffix)).unwrap();
            assert_eq!(p.format.as_deref(), Some("mp3"), "{suffix}");
            assert_eq!(p.max_bit_rate, Some(128), "{suffix}");
        }
        // An Opus transcode cached by an older build doesn't stand in for
        // another transcode: desktop can't play it.
        let opus = opus96();
        let tp =
            f.dl.cache_path_unique("srv", "t2", Some(&opus), Some("opus"));
        std::fs::create_dir_all(tp.parent().unwrap()).unwrap();
        std::fs::write(&tp, vec![0u8; 300]).unwrap();
        f.dl.cache_put("srv", "t2", Some(&opus), &tp, 300.0, Some("audio/ogg"))
            .unwrap();
        let mp3 = TranscodingProfile {
            format: Some("mp3".into()),
            max_bit_rate: Some(96),
            cannot_decode: vec![],
        };
        assert!(f
            .dl
            .cache_lookup("srv", "t2", Some(&mp3), false)
            .unwrap()
            .is_none());
        // Pins: an original desktop can't decode is fetched transcoded even
        // when the pin keeps originals; other originals stay as they are.
        f.dl.set_transcoding_policy(TranscodingPolicy::default());
        let p = f.dl.download_profile(Some("opus"), false).unwrap();
        assert_eq!(p.format.as_deref(), Some("flac"));
        assert_eq!(f.dl.download_profile(Some("mp3"), false), None);
    }

    /// An Opus download fetched as the original before desktop knew to
    /// transcode it streams instead, and housekeeping fetches it again in a
    /// format desktop decodes.
    #[tokio::test]
    async fn an_undecodable_download_is_fetched_again_transcoded() {
        let f = fixture();
        let target = PinTarget::Track { id: "t1".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        let orig = f.dl.downloaded_path("srv", "t1").unwrap().unwrap();
        // What an older build left: the raw Opus file.
        let opus = orig.with_extension("opus");
        std::fs::rename(&orig, &opus).unwrap();
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET path = ?1, suffix = 'opus' WHERE track_id = 't1'",
                params![opus.to_string_lossy()],
            )?;
            Ok(())
        })
        .unwrap();
        let mut track = f.db.track("t1").unwrap().unwrap();
        track.suffix = Some("opus".into());
        f.db.upsert_tracks(&[track.clone()], &[], 1).unwrap();
        let s = f.dl.resolve(&f.server.provider(), "k", &track).unwrap();
        assert!(!s.local && s.transcoded, "streams transcoded: {}", s.url);
        let lost = f.dl.reconcile_downloads(&download_queue(&f)).unwrap();
        assert_eq!(lost, vec![("srv".to_string(), "t1".to_string())]);
        assert!(!opus.exists(), "the undecodable file is gone");
        download_queue(&f).run_until_idle().await.unwrap();
        let p = f.dl.downloaded_path("srv", "t1").unwrap().unwrap();
        assert_eq!(p.extension().unwrap(), "flac");
        assert!(f
            .dl
            .reconcile_downloads(&download_queue(&f))
            .unwrap()
            .is_empty());
        let s = f.dl.resolve(&f.server.provider(), "k", &track).unwrap();
        assert!(s.local, "plays the new download");
    }

    #[test]
    fn storage_summary_and_thresholds() {
        let f = fixture();
        *f.storage.0.lock() = Some(1e9);
        f.dl.set_warn_threshold(Some(500.0));
        let s = f.dl.storage_summary(42.0).unwrap();
        assert_eq!(s.free_bytes, Some(1e9));
        assert_eq!(s.warn_threshold_bytes, Some(500.0));
        assert_eq!(s.images_bytes, 42.0);
        assert!(!f.dl.over_warn_threshold().unwrap());
        f.db.with_conn(|c| {
            c.execute("INSERT INTO pin_tracks(server_id, target_kind, target_id, track_id, state, bytes) VALUES ('srv','track','t0','t0','done',600)", [])?;
            Ok(())
        })
        .unwrap();
        assert!(f.dl.over_warn_threshold().unwrap());
        assert!(file_url(Path::new("/a/b c.flac")).starts_with("file:///a/b%20c.flac"));
    }

    fn write_at(path: &Path, at: u64, data: &[u8]) {
        use std::io::{Seek, Write};
        let mut f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.seek(std::io::SeekFrom::Start(at)).unwrap();
        f.write_all(data).unwrap();
    }

    fn opus96() -> TranscodingProfile {
        TranscodingProfile {
            format: Some("opus".into()),
            max_bit_rate: Some(96),
            cannot_decode: vec![],
        }
    }

    /// Spans merge into one partial row; a different total is refused; the
    /// row is promoted in place when they cover the stream; partial bytes
    /// count against the budget.
    #[test]
    fn partial_entries_merge_and_promote_in_place() {
        let f = fixture();
        let off = |id: &str| f.db.track(id).unwrap().unwrap().offline;
        let row =
            f.dl.cache_begin(
                "srv",
                "t0",
                None,
                Some("flac"),
                Some(1000),
                Some("audio/flac"),
                None,
            )
            .unwrap()
            .unwrap();
        assert!(!row.complete && row.spans.is_empty());
        assert_eq!(
            std::fs::metadata(&row.path).unwrap().len(),
            1000,
            "sparse, full length"
        );
        let key = row.key();
        write_at(&row.path, 0, &[1u8; 400]);
        write_at(&row.path, 600, &[3u8; 400]);
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(0, 400), Some(1000), None)
                .unwrap();
        assert!(out.accepted && !out.complete);
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(600, 1000), Some(1000), None)
                .unwrap();
        assert!(out.accepted && !out.complete && out.changed.is_empty());
        assert_eq!(f.dl.cache_bytes().unwrap(), 800.0);
        assert_eq!(f.dl.partial_cache_bytes().unwrap(), 800.0);
        assert_eq!(off("t0"), OfflineState::None);
        assert!(f
            .dl
            .cache_lookup("srv", "t0", None, false)
            .unwrap()
            .is_none());
        let (partial, _) = f.dl.cache_partial("srv", "t0", None).unwrap();
        assert_eq!(partial.unwrap().spans.encode(), "0-400,600-1000");
        // A second writer joins the same row.
        let again =
            f.dl.cache_begin("srv", "t0", None, Some("flac"), Some(1000), None, None)
                .unwrap()
                .unwrap();
        assert_eq!(again.path, row.path);
        // Another length: the stream changed, the merge is refused.
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(400, 600), Some(999), None)
                .unwrap();
        assert!(!out.accepted);
        write_at(&row.path, 400, &[2u8; 200]);
        let out =
            f.dl.cache_merge(&key, &spans::SpanSet::of(400, 600), Some(1000), None)
                .unwrap();
        assert!(out.accepted && out.complete);
        assert_eq!(out.changed, vec![("srv".to_string(), "t0".to_string())]);
        assert_eq!(off("t0"), OfflineState::Cached);
        let e =
            f.dl.cache_lookup("srv", "t0", None, false)
                .unwrap()
                .unwrap();
        assert_eq!((e.path, e.bytes), (row.path.clone(), 1000));
        assert_eq!(f.dl.partial_cache_bytes().unwrap(), 0.0);
        // begin on a complete entry writes nothing.
        assert!(f
            .dl
            .cache_begin("srv", "t0", None, Some("flac"), Some(1000), None, None)
            .unwrap()
            .is_none());
        // A row whose file shrank is a miss that removes it.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&row.path)
            .unwrap()
            .set_len(10)
            .unwrap();
        assert!(f
            .dl
            .cache_lookup("srv", "t0", None, false)
            .unwrap()
            .is_none());
        assert_eq!(off("t0"), OfflineState::None);
        assert!(f.dl.cache_rows("srv", "t0").unwrap().is_empty());
        // A new partial row with a length that disagrees is reset.
        let r =
            f.dl.cache_begin("srv", "t1", None, None, Some(500), None, None)
                .unwrap()
                .unwrap();
        f.dl.cache_merge(&r.key(), &spans::SpanSet::of(0, 100), Some(500), None)
            .unwrap();
        let r2 =
            f.dl.cache_begin("srv", "t1", None, None, Some(700), None, None)
                .unwrap()
                .unwrap();
        assert_eq!(
            (r2.path.clone(), r2.total, r2.spans.is_empty()),
            (r.path, Some(700), true)
        );
        // An empty row a failed fetch left is discarded.
        f.dl.cache_discard_if_empty(&r2.key()).unwrap();
        assert!(f.dl.cache_rows("srv", "t1").unwrap().is_empty());
        assert!(!r2.path.exists());
    }

    /// A complete original serves a transcoded request (unless the platform
    /// cannot decode it), and makes transcoded variants redundant.
    #[test]
    fn a_complete_original_serves_every_quality_and_replaces_variants() {
        let f = fixture();
        let prof = opus96();
        let tp =
            f.dl.cache_path_unique("srv", "t1", Some(&prof), Some("opus"));
        std::fs::create_dir_all(tp.parent().unwrap()).unwrap();
        std::fs::write(&tp, vec![0u8; 300]).unwrap();
        f.dl.cache_put("srv", "t1", Some(&prof), &tp, 300.0, Some("audio/ogg"))
            .unwrap();
        assert_eq!(
            f.dl.cache_lookup("srv", "t1", Some(&prof), false)
                .unwrap()
                .unwrap()
                .profile,
            "opus-96"
        );
        let row =
            f.dl.cache_begin(
                "srv",
                "t1",
                None,
                Some("flac"),
                Some(1000),
                Some("audio/flac"),
                None,
            )
            .unwrap()
            .unwrap();
        write_at(&row.path, 0, &[1u8; 1000]);
        let out =
            f.dl.cache_merge(&row.key(), &spans::SpanSet::of(0, 1000), Some(1000), None)
                .unwrap();
        assert!(out.complete);
        assert!(!tp.exists(), "the transcode is redundant now");
        let rows = f.dl.cache_rows("srv", "t1").unwrap();
        assert_eq!(rows.len(), 1);
        let e =
            f.dl.cache_lookup("srv", "t1", Some(&prof), false)
                .unwrap()
                .unwrap();
        assert_eq!((e.profile.as_str(), e.path), ("", row.path.clone()));
        // A profile that transcodes because the format cannot be decoded
        // never gets the original.
        f.db.with_conn(|c| {
            c.execute("UPDATE tracks SET suffix = 'ape' WHERE id = 't1'", [])?;
            Ok(())
        })
        .unwrap();
        let forced = TranscodingProfile {
            format: Some("flac".into()),
            max_bit_rate: None,
            cannot_decode: vec!["ape".into()],
        };
        assert!(f
            .dl
            .cache_lookup("srv", "t1", Some(&forced), false)
            .unwrap()
            .is_none());
        assert!(!f.dl.original_decodable("srv", "t1", Some(&forced)).unwrap());
        assert!(f.dl.original_decodable("srv", "t1", Some(&prof)).unwrap());
        assert_eq!(
            profile_from_key("opus-96"),
            Some(TranscodingProfile {
                cannot_decode: vec![],
                ..opus96()
            })
        );
        assert_eq!(profile_from_key("raw-128").unwrap().format, None);
        assert_eq!(profile_from_key(""), None);
    }

    /// Eviction weighs ratings, play counts and signals over plain LRU,
    /// deterministically, and still skips files in use.
    #[test]
    fn eviction_is_scored_keeping_what_the_listener_cares_about() {
        let f = fixture();
        let put = |id: &str, last: f64, complete: bool| {
            let p = f.dl.cache_path_unique("srv", id, None, Some("flac"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            f.dl.cache_put("srv", id, None, &p, 1000.0, None).unwrap();
            f.db.with_conn(|c| {
                c.execute(
                    "UPDATE cache_entries SET last_used_at = ?2, complete = ?3, spans = CASE WHEN ?3 = 1 THEN spans ELSE '0-1000' END, total_bytes = CASE WHEN ?3 = 1 THEN total_bytes ELSE 5000 END WHERE track_id = ?1",
                    rusqlite::params![id, last, complete as i64],
                )?;
                Ok(())
            })
            .unwrap();
            p
        };
        let day = 86_400_000.0;
        let base = 1.0e12;
        f.dl.set_cache_budget(1e12);
        let p0 = put("t0", base + 100.0, true); // plain
        let p1 = put("t1", base - 20.0 * day, true); // loved, used long ago
        let p2 = put("t2", base - 10.0 * day, true); // played often
        let p3 = put("t3", base + 200.0, true); // autoplay one-off
        let p4 = put("t4", base + 300.0, true); // skipped early
        let p5 = put("t5", base + 400.0, false); // primed, never played
        f.db.set_track_loved("srv", "t1", true).unwrap();
        for i in 0..5 {
            f.db.record_play("srv", "t2", base + f64::from(i), 60_000, false, "dev")
                .unwrap();
        }
        f.dl.cache_signal("srv", "t3", CacheSignal::Autoplay)
            .unwrap();
        f.db.record_play("srv", "t3", base, 60_000, false, "dev")
            .unwrap();
        f.dl.cache_signal("srv", "t4", CacheSignal::Skipped)
            .unwrap();
        f.dl.cache_signal("srv", "t5", CacheSignal::Primed).unwrap();
        let order: Vec<String> =
            f.dl.eviction_order()
                .unwrap()
                .into_iter()
                .map(|(r, _)| r.track_id)
                .collect();
        assert_eq!(order, ["t5", "t4", "t3", "t0", "t2", "t1"]);
        // The primed entry is protected while in use: the next one goes.
        f.dl.acquire_reader(&p5);
        f.dl.set_cache_budget(5000.0);
        assert_eq!(
            f.dl.evict_over_budget().unwrap(),
            vec![("srv".to_string(), "t4".to_string())]
        );
        assert!(p5.exists() && !p4.exists());
        f.dl.release_reader(&p5);
        f.dl.set_cache_budget(4000.0);
        f.dl.enforce_cache_budget().unwrap();
        assert!(!p5.exists() && p3.exists(), "released: it goes first");
        f.dl.set_cache_budget(2000.0);
        f.dl.enforce_cache_budget().unwrap();
        assert!(!p3.exists() && !p0.exists());
        assert!(p1.exists() && p2.exists(), "loved and often played stay");
        // Playing the primed track clears the flag.
        f.dl.cache_signal("srv", "t5", CacheSignal::Played).unwrap();
        let primed: i64 =
            f.db.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT primed FROM cache_signals WHERE track_id = 't5'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(primed, 0);
    }

    /// With free space known, the automatic budget is 10% of the cache
    /// volume (free plus what the cache holds), between 64 MiB and 2 GiB.
    #[test]
    fn the_automatic_budget_follows_the_cache_volume() {
        let f = fixture();
        let mib = 1024.0 * 1024.0;
        assert_eq!(
            f.dl.auto_cache_budget(),
            DEFAULT_CACHE_BUDGET,
            "unknown: default"
        );
        *f.storage.0.lock() = Some(5000.0 * mib);
        assert!((f.dl.auto_cache_budget() - 500.0 * mib).abs() < 1.0);
        // What the cache already holds does not shrink its own budget.
        let p = f.dl.cache_path("srv", "t0", None, Some("flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0u8; 1_000_000]).unwrap();
        f.dl.cache_put("srv", "t0", None, &p, 1_000_000.0, None)
            .unwrap();
        assert!((f.dl.auto_cache_budget() - 500.0 * mib).abs() < 1.0);
        *f.storage.0.lock() = Some(100.0 * mib);
        assert_eq!(f.dl.auto_cache_budget(), MIN_AUTO_CACHE_BUDGET);
        *f.storage.0.lock() = Some(1.0e12);
        assert_eq!(f.dl.auto_cache_budget(), DEFAULT_CACHE_BUDGET);
    }

    // -- a pin of what the stream reader is caching (#307) -------------------

    /// A partial original entry for `track` that a reader holds open (the
    /// player streaming it), with nothing fetched yet.
    fn filling_entry(f: &Fixture, track: &str) -> CacheRow {
        let tag = f.dl.source_tag("srv", track).unwrap();
        let row =
            f.dl.cache_begin(
                "srv",
                track,
                None,
                Some("flac"),
                Some(1000),
                Some("audio/flac"),
                tag.as_deref(),
            )
            .unwrap()
            .unwrap();
        f.dl.acquire_reader(&row.path);
        row
    }

    /// The reader fetched the rest and lets go.
    fn finish_filling(f: &Fixture, row: &CacheRow) {
        write_at(&row.path, 0, &[b'x'; 1000]);
        let out =
            f.dl.cache_merge(&row.key(), &spans::SpanSet::of(0, 1000), Some(1000), None)
                .unwrap();
        assert!(out.accepted && out.complete);
        f.dl.release_reader(&row.path);
    }

    async fn wait_for_downloads(f: &Fixture, n: usize) {
        for _ in 0..400 {
            if f.server.calls_to("download") >= n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("{n} downloads never started");
    }

    /// Pinning the album that is playing: the playing track is not fetched
    /// a second time next to the reader filling its cache entry. The job
    /// fetches the album's other tracks first, then keeps the reader's copy.
    #[tokio::test]
    async fn pinning_the_playing_track_keeps_the_cache_entry_being_filled() {
        let f = fixture();
        let entry = filling_entry(&f, "t3");
        let target = PinTarget::Album { id: "al1".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let (q, id, task) = spawn_job(&f, spec);
        wait_for_downloads(&f, 2).await;
        // The others are done; the playing one waits for its reader.
        for _ in 0..400 {
            if row(&f, "t4").0 == "done" && row(&f, "t5").0 == "done" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(row(&f, "t3").0, "downloading");
        tokio::time::sleep(FILL_POLL * 2).await;
        assert_eq!(f.server.calls_to("download"), 2);
        finish_filling(&f, &entry);
        task.await.unwrap().unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Done);
        assert_eq!(f.server.calls_to("download"), 2, "t3 kept from the cache");
        assert_eq!(f.server.calls_to("stream"), 0);
        assert_eq!(row(&f, "t3").0, "done");
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), vec![b'x'; 1000]);
        assert!(f.dl.cache_rows("srv", "t3").unwrap().is_empty());
    }

    /// A reader that stops filling (paused, its connection gone) does not
    /// hold the pin up: after `FILL_STALL` without growth it downloads.
    #[tokio::test(start_paused = true)]
    async fn a_cache_entry_that_stops_filling_is_downloaded_after_all() {
        let f = fixture();
        let _entry = filling_entry(&f, "t3");
        let target = PinTarget::Track { id: "t3".into() };
        assert!(f.dl.cache_being_filled("srv", "t3", false).unwrap());
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let started = tokio::time::Instant::now();
        let job = run_job(&f, spec).await;
        assert_eq!(job.state, api::JobState::Done);
        assert!(started.elapsed() >= FILL_STALL);
        assert_eq!(f.server.calls_to("download"), 1);
        assert_eq!(row(&f, "t3").0, "done");
    }

    // -- pins after a sync (#308) ---------------------------------------------

    fn song_on(f: &Fixture, id: &str, album: &str, suffix: &str, size: usize) {
        let mut c = FakeServer::song(id, &format!("Track {id}"), album, "ar", 100.0);
        c.size = Some(size as f64);
        c.suffix = Some(suffix.into());
        f.server.add_song(c.clone());
        f.server.set_media(id, vec![b'y'; size]);
        f.db.upsert_tracks(
            &[crate::subsonic::convert::track_from_child("srv", &c)],
            &[],
            1,
        )
        .unwrap();
    }

    fn pin_rows(f: &Fixture, kind: &str, id: &str) -> Vec<(String, String)> {
        f.db.with_conn(|c| {
            let mut st = c.prepare(
                "SELECT track_id, state FROM pin_tracks WHERE target_kind = ?1 AND target_id = ?2 ORDER BY track_id",
            )?;
            let rows = st.query_map([kind, id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .unwrap()
    }

    /// An album pin follows the album: a song added on the server is
    /// fetched, one deleted there (or given a new id) leaves with its file,
    /// one moved to another album leaves this pin.
    #[tokio::test]
    async fn album_pins_follow_the_album_after_a_sync() {
        let f = fixture();
        let target = PinTarget::Album { id: "al0".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        run_job(&f, spec).await;
        let dir = f.dl.downloads_dir("srv");
        let file = |id: &str| dir.join(format!("{id}.flac"));
        assert!(file("t1").exists() && file("t2").exists());
        // Nothing changed: nothing to do.
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && !changed);
        // On the server: t6 joins the album, t1 goes, t2 moves to al1.
        song_on(&f, "t6", "al0", "flac", 1000);
        f.db.with_conn(|c| {
            c.execute("DELETE FROM tracks WHERE id = 't1'", [])?;
            c.execute("UPDATE tracks SET album_id = 'al1' WHERE id = 't2'", [])?;
            Ok(())
        })
        .unwrap();
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(changed);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].items, vec!["t6".to_string()]);
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(5)));
        assert!(file("t1").exists(), "one sync without it is not enough");
        assert!(!file("t2").exists(), "a track no longer on the album goes");
        run_job(&f, specs.into_iter().next().unwrap()).await;
        // Missing for a second sync, and for a week: it goes.
        age_missing(&f, VANISHED_MIN_AGE_MS + 1.0);
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && changed);
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(5)));
        assert!(!file("t1").exists(), "a vanished track's file goes");
        assert_eq!(
            pin_rows(&f, "album", "al0"),
            vec![("t0".into(), "done".into()), ("t6".into(), "done".into())]
        );
        let pin = f.dl.pins("srv").unwrap().pop().unwrap();
        assert_eq!((pin.track_count, pin.downloaded_count), (2, 2));
        assert_eq!(pin.bytes, 2000.0, "the dropped files no longer count");
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && !changed);
    }

    /// Only what the sync changed is planned: tracks a cancelled job left
    /// `wanted` stay as they are. And an empty mirror (rebuilt, or the
    /// server's library missing) drops nothing.
    #[tokio::test]
    async fn a_sync_plans_only_what_it_changed() {
        let f = fixture();
        let target = PinTarget::Album { id: "al1".into() };
        f.dl.pin("srv", &target, false).unwrap().unwrap();
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && !changed);
        f.db.with_conn(|c| {
            c.execute("DELETE FROM tracks", [])?;
            Ok(())
        })
        .unwrap();
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && !changed);
        assert_eq!(pin_rows(&f, "album", "al1").len(), 3);
    }

    /// A pinned song whose file changed on the server (another format, a
    /// new size) is fetched again; the old file stays playable until the
    /// new one replaces it.
    #[tokio::test]
    async fn a_track_changed_on_the_server_is_fetched_again() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        run_job(&f, spec).await;
        let dir = f.dl.downloads_dir("srv");
        assert_eq!(files_in(&dir), vec!["t3.flac".to_string()]);
        song_on(&f, "t3", "al1", "mp3", 2000);
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(!changed, "the pin shows as it did");
        assert_eq!(specs.len(), 1);
        // Still downloaded meanwhile: it plays, it counts.
        assert_eq!(row(&f, "t3").0, "done");
        assert_eq!(refresh_of(&f, "t3"), 1);
        assert_eq!(
            f.dl.downloaded_path("srv", "t3").unwrap(),
            Some(dir.join("t3.flac"))
        );
        assert_eq!(f.dl.pins("srv").unwrap()[0].downloaded_count, 1);
        assert_eq!(offline_of(&f, "t3"), OfflineState::Downloaded);
        assert_eq!(
            files_in(&dir),
            vec!["t3.flac".to_string()],
            "kept meanwhile"
        );
        run_job(&f, specs.into_iter().next().unwrap()).await;
        assert_eq!(row(&f, "t3").0, "done");
        assert_eq!(refresh_of(&f, "t3"), 0);
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(5)));
        assert_eq!(files_in(&dir), vec!["t3.mp3".to_string()]);
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 2000);
        let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty() && !changed);
    }

    fn age_missing(f: &Fixture, ms: f64) {
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET missing_since = missing_since - ?1 WHERE missing_since IS NOT NULL",
                [ms],
            )?;
            Ok(())
        })
        .unwrap();
    }

    fn refresh_of(f: &Fixture, track: &str) -> i64 {
        f.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT max(refresh) FROM pin_tracks WHERE server_id = 'srv' AND track_id = ?1",
                [track],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    }

    fn offline_of(f: &Fixture, track: &str) -> OfflineState {
        f.db.track_ref(&api::TrackRef::new("srv", track))
            .unwrap()
            .unwrap()
            .offline
    }

    fn pin_count(f: &Fixture) -> usize {
        f.dl.pins("srv").unwrap().len()
    }

    /// A pinned song the server stops listing (a NAS share that dropped
    /// out) keeps its row and file until it has been missing for two syncs
    /// and a week; one that comes back starts over. A song pin left without
    /// its song goes with it.
    #[tokio::test]
    async fn a_vanished_track_goes_only_after_two_syncs_and_a_week() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        let file = f.dl.downloads_dir("srv").join("t3.flac");
        let hide = |f: &Fixture| {
            f.db.with_conn(|c| {
                c.execute("DELETE FROM tracks WHERE id = 't3'", [])?;
                Ok(())
            })
            .unwrap()
        };
        hide(&f);
        for _ in 0..3 {
            let (_, changed) = f.dl.reconcile_after_sync("srv").unwrap();
            assert!(!changed, "not a week yet");
        }
        assert_eq!(pin_rows(&f, "track", "t3").len(), 1);
        // Back on the server: the count starts over.
        song_on(&f, "t3", "al1", "flac", 1000);
        f.dl.reconcile_after_sync("srv").unwrap();
        let missing: i64 =
            f.db.with_conn(|c| {
                Ok(c.query_row("SELECT missing_syncs FROM pin_tracks", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(missing, 0);
        hide(&f);
        f.dl.reconcile_after_sync("srv").unwrap();
        age_missing(&f, VANISHED_MIN_AGE_MS + 1.0);
        assert!(file.exists());
        let (_, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(changed);
        assert!(pin_rows(&f, "track", "t3").is_empty());
        assert_eq!(pin_count(&f), 0, "an emptied song pin goes");
        assert!(f.dl.wait_for_housework(std::time::Duration::from_secs(5)));
        assert!(!file.exists());
    }

    /// Dropping a vanished song's pin leaves every other song pin alone,
    /// even one not materialised yet (`pin` writes its row first).
    #[tokio::test]
    async fn a_dropped_track_takes_only_its_own_song_pin() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        f.dl.pin("srv", &PinTarget::Track { id: "t4".into() }, false)
            .unwrap();
        f.db.with_conn(|c| {
            c.execute(
                "INSERT INTO pins(server_id, target_kind, target_id, label, created_at, transcoded) VALUES ('srv', 'track', 't5', 'T5', 0, 0)",
                [],
            )?;
            c.execute("DELETE FROM tracks WHERE id = 't3'", [])?;
            Ok(())
        })
        .unwrap();
        f.dl.reconcile_after_sync("srv").unwrap();
        age_missing(&f, VANISHED_MIN_AGE_MS + 1.0);
        let (_, changed) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(changed);
        let mut left: Vec<String> =
            f.dl.pins("srv")
                .unwrap()
                .into_iter()
                .map(|p| match p.target {
                    PinTarget::Track { id } => id,
                    other => panic!("{other:?}"),
                })
                .collect();
        left.sort();
        assert_eq!(left, vec!["t4".to_string(), "t5".to_string()]);
    }

    /// Many pinned songs missing at once is the server's storage, not
    /// deletions: none of them is counted or dropped.
    #[tokio::test]
    async fn many_tracks_missing_at_once_are_kept() {
        let f = fixture();
        for i in 0..6 {
            let target = PinTarget::Track {
                id: format!("t{i}"),
            };
            f.dl.pin("srv", &target, false).unwrap();
        }
        // Four of six gone (and the mirror not empty).
        f.db.with_conn(|c| {
            c.execute(
                "DELETE FROM tracks WHERE id IN ('t0', 't1', 't2', 't3')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        for _ in 0..3 {
            f.dl.reconcile_after_sync("srv").unwrap();
            age_missing(&f, VANISHED_MIN_AGE_MS + 1.0);
        }
        assert_eq!(pin_count(&f), 6);
        let counted: i64 =
            f.db.with_conn(|c| {
                Ok(
                    c.query_row("SELECT max(missing_syncs) FROM pin_tracks", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(counted, 0);
    }

    /// Only a change of size, suffix or content type fetches a pinned song
    /// again: not a new modification time, nor a mirror row without a size
    /// (one listed from a library record's snapshot).
    #[tokio::test]
    async fn a_new_mtime_or_a_sizeless_row_is_no_change() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE tracks SET changed = 12345, created = 999 WHERE id = 't3'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty());
        f.db.with_conn(|c| {
            c.execute("UPDATE tracks SET size_bytes = NULL, suffix = NULL, content_type = NULL WHERE id = 't3'", [])?;
            Ok(())
        })
        .unwrap();
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty());
        assert_eq!(refresh_of(&f, "t3"), 0);
    }

    /// A song downloaded while its mirror row had no size has no tag yet
    /// (nor does one stored without a size): the first sync with a size
    /// fills it in instead of fetching the song again, and a later change
    /// is a change.
    #[tokio::test]
    async fn a_tag_without_a_size_is_filled_in_not_compared() {
        let f = fixture();
        let set = |f: &Fixture, sql: &str| {
            f.db.with_conn(|c| {
                c.execute(sql, [])?;
                Ok(())
            })
            .unwrap()
        };
        let tag = |f: &Fixture| -> Option<String> {
            f.db.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT source_tag FROM pin_tracks WHERE track_id = 't3'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
        };
        set(&f, "UPDATE tracks SET size_bytes = NULL WHERE id = 't3'");
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        assert_eq!(tag(&f), None);
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty());
        set(&f, "UPDATE tracks SET size_bytes = 1000 WHERE id = 't3'");
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty(), "the size arriving is no change");
        let filled = tag(&f).expect("filled in");
        assert!(filled.starts_with("1000"), "{filled}");
        // A tag stored without a size (an older build) likewise.
        set(&f, "UPDATE pin_tracks SET source_tag = '|flac|audio/flac'");
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty());
        assert_eq!(tag(&f), Some(filled));
        assert_eq!(refresh_of(&f, "t3"), 0);
        song_on(&f, "t3", "al1", "mp3", 2000);
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert_eq!(specs.len(), 1, "a real change still fetches it again");
    }

    #[tokio::test]
    async fn manual_refresh_downloads_unchanged_audio_once_and_preserves_it_on_failure() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        f.dl.pin("srv", &PinTarget::Album { id: "al1".into() }, false)
            .unwrap();
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        let mut specs = f.dl.refresh_audio("srv").unwrap();
        assert_eq!(specs.len(), 1);
        let spec = specs.pop().unwrap();
        assert_eq!(spec.items, ["t3"]);
        assert_eq!(refresh_of(&f, "t3"), 0);
        f.server.set_media("t3", b"new audio".to_vec());
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Done);
        assert_eq!(std::fs::read(&path).unwrap(), b"new audio");
        f.server.set_offline(true);
        let spec = f.dl.refresh_audio("srv").unwrap().pop().unwrap();
        assert_eq!(run_job(&f, spec).await.state, api::JobState::Failed);
        assert_eq!(std::fs::read(&path).unwrap(), b"new audio");
        assert_eq!(refresh_of(&f, "t3"), 0);
        assert_eq!(offline_of(&f, "t3"), OfflineState::Downloaded);
    }

    #[tokio::test]
    async fn manual_refresh_cancellation_and_restart_release_claims() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        f.server
            .set_download_delay(Some(std::time::Duration::from_secs(30)));
        let (q, id, task) = spawn_job(&f, f.dl.refresh_audio("srv").unwrap().pop().unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while refresh_of(&f, "t3") != 3 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(q.cancel(&id).unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(refresh_of(&f, "t3"), 0);
        assert_eq!(std::fs::read(path).unwrap(), vec![b'x'; 1000]);
        assert!(f.dl.reconcile_after_sync("srv").unwrap().0.is_empty());

        assert!(matches!(
            f.dl.claim("srv", "t3", true).unwrap(),
            Claim::Refresh
        ));
        let _reopened = Downloads::new(
            f.db.clone(),
            Arc::new(WallClock),
            f.storage.clone(),
            &f.dir.path().join("data"),
            &f.dir.path().join("cache"),
            Platform::Linux,
        );
        assert_eq!(refresh_of(&f, "t3"), 0);
    }

    #[tokio::test]
    async fn manual_refresh_shares_changed_tracks_with_sync() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            1,
            Arc::new(DownloadRunner::new(
                f.dl.clone(),
                Some(Arc::new(f.server.provider())),
            )),
        );
        q.submit(f.dl.refresh_audio("srv").unwrap().pop().unwrap())
            .unwrap();
        assert!(f.dl.refresh_audio("srv").unwrap().is_empty());
        song_on(&f, "t3", "al1", "mp3", 2000);
        assert!(f.dl.reconcile_after_sync("srv").unwrap().0.is_empty());
        assert_eq!(refresh_of(&f, "t3"), 1);
        f.server.set_offline(true);
        q.run_until_idle().await.unwrap();
        assert_eq!(refresh_of(&f, "t3"), 1);
        f.server.set_offline(false);
        run_job(&f, f.dl.refresh_audio("srv").unwrap().pop().unwrap()).await;
        assert_eq!(refresh_of(&f, "t3"), 0);
        assert!(f.dl.reconcile_after_sync("srv").unwrap().0.is_empty());
    }

    #[tokio::test]
    async fn signed_out_manual_refresh_does_not_penalise_a_pending_sync() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        song_on(&f, "t3", "al1", "mp3", 2000);
        f.dl.reconcile_after_sync("srv").unwrap();
        let before = row(&f, "t3");
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::Download,
            1,
            Arc::new(DownloadRunner::new(f.dl.clone(), None)),
        );
        let id = q
            .submit(f.dl.refresh_audio("srv").unwrap().pop().unwrap())
            .unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Cancelled);
        assert_eq!(row(&f, "t3"), before);
        assert_eq!(refresh_of(&f, "t3"), 1);
    }

    #[tokio::test]
    async fn manual_refresh_groups_by_quality_and_skips_unpinned_tracks() {
        let f = fixture();
        let album = PinTarget::Album { id: "al1".into() };
        run_job(&f, f.dl.pin("srv", &album, true).unwrap().unwrap()).await;
        let track = PinTarget::Track { id: "t3".into() };
        f.dl.pin("srv", &track, false).unwrap();
        let mut specs = f.dl.refresh_audio("srv").unwrap();
        assert_eq!(specs.len(), 2);
        let transcoded = specs.pop().unwrap();
        assert_eq!(transcoded.items, ["t4", "t5"]);
        assert!(
            serde_json::from_str::<DownloadJobPayload>(&transcoded.payload)
                .unwrap()
                .transcode
        );
        assert_eq!(specs[0].items, ["t3"]);
        f.dl.unpin("srv", &album).unwrap();
        let before = f.server.calls_to("download");
        assert_eq!(run_job(&f, transcoded).await.state, api::JobState::Done);
        assert_eq!(before, f.server.calls_to("download"));
    }

    /// A refresh that fails keeps the old file playable; the next sync
    /// plans it again. One that is cancelled likewise.
    #[tokio::test]
    async fn a_failed_refresh_keeps_the_old_file() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        song_on(&f, "t3", "al1", "mp3", 2000);
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        f.server.set_offline(true);
        run_job(&f, specs.into_iter().next().unwrap()).await;
        assert_eq!(row(&f, "t3").0, "done");
        assert_eq!(refresh_of(&f, "t3"), 1);
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 1000, "the old file");
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert_eq!(specs.len(), 1, "planned again");
        f.server.set_offline(false);
        run_job(&f, specs.into_iter().next().unwrap()).await;
        assert_eq!(refresh_of(&f, "t3"), 0);
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 2000);
    }

    /// A track waiting in one pin and marked for a refresh in another is a
    /// refresh too: an untagged cache copy (maybe the old file) isn't kept
    /// for it, the new file is fetched for every row.
    #[tokio::test]
    async fn a_fetch_that_carries_a_refresh_takes_only_the_new_file() {
        let f = fixture();
        run_job(
            &f,
            f.dl.pin("srv", &PinTarget::Track { id: "t3".into() }, false)
                .unwrap()
                .unwrap(),
        )
        .await;
        song_on(&f, "t3", "al1", "mp3", 2000);
        f.dl.reconcile_after_sync("srv").unwrap();
        assert_eq!(refresh_of(&f, "t3"), 1);
        // The album pin's row of t3 is still to fetch.
        let album = PinTarget::Album { id: "al1".into() };
        f.dl.pin("srv", &album, false).unwrap();
        f.db.with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'wanted', path = NULL, bytes = 0, refresh = 0 WHERE target_kind = 'album' AND track_id = 't3'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        // An untagged complete copy in the stream cache: the old file.
        let p = f.dl.cache_path("srv", "t3", None, Some("flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![b'x'; 1000]).unwrap();
        f.dl.cache_put("srv", "t3", None, &p, 1000.0, None).unwrap();
        f.db.with_conn(|c| {
            c.execute("UPDATE cache_entries SET source_tag = NULL", [])?;
            Ok(())
        })
        .unwrap();
        let spec = f.dl.plan("srv", &album, false).unwrap().unwrap();
        assert!(spec.items.contains(&"t3".to_string()));
        run_job(&f, spec).await;
        assert_eq!(refresh_of(&f, "t3"), 0);
        let states: Vec<String> =
            f.db.with_conn(|c| {
                let mut st = c.prepare("SELECT state FROM pin_tracks WHERE track_id = 't3'")?;
                let rows = st.query_map([], |r| r.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap();
        assert_eq!(states, vec!["done".to_string(), "done".to_string()]);
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 2000, "the new file");
    }

    /// A refresh the server refuses (or that fails too often) keeps the old
    /// file and isn't planned again by every sync; the user's retry starts
    /// it over.
    #[tokio::test]
    async fn a_refresh_that_keeps_failing_is_given_up() {
        let f = fixture();
        let target = PinTarget::Track { id: "t3".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        song_on(&f, "t3", "al1", "mp3", 2000);
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        f.server
            .fail_next(SubsonicError::NotFound("http 404".into()), 1);
        run_job(&f, specs.into_iter().next().unwrap()).await;
        assert_eq!(row(&f, "t3"), ("done".into(), 1, true));
        assert_eq!(refresh_of(&f, "t3"), 1);
        let path = f.dl.downloaded_path("srv", "t3").unwrap().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 1000, "the old file");
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty(), "refused: not planned again unasked");
        // A failure a retry may fix, too often.
        f.dl.reset_failures("srv", &target).unwrap();
        for _ in 0..MAX_AUTO_RETRY_FAILURES {
            let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
            assert_eq!(specs.len(), 1);
            f.server.fail_next(
                SubsonicError::Server {
                    code: 503,
                    message: "http 503".into(),
                },
                1,
            );
            run_job(&f, specs.into_iter().next().unwrap()).await;
        }
        assert_eq!(
            row(&f, "t3"),
            ("done".into(), MAX_AUTO_RETRY_FAILURES, false)
        );
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        assert!(specs.is_empty(), "failed too often");
        f.dl.reset_failures("srv", &target).unwrap();
        let (specs, _) = f.dl.reconcile_after_sync("srv").unwrap();
        run_job(&f, specs.into_iter().next().unwrap()).await;
        assert_eq!(row(&f, "t3"), ("done".into(), 0, false));
        assert_eq!(refresh_of(&f, "t3"), 0);
    }

    /// A refresh doesn't keep an untagged cache copy: it may be the old file.
    #[test]
    fn a_refresh_takes_only_a_cache_copy_of_the_current_file() {
        assert!(tag_fits(None, Some("a"), false));
        assert!(tag_fits(Some("a"), None, false));
        assert!(!tag_fits(None, Some("a"), true));
        assert!(!tag_fits(Some("a"), None, true));
        assert!(!tag_fits(Some("a"), Some("b"), false));
        assert!(tag_fits(Some("a"), Some("a"), true));
    }

    /// An album pin follows its own account's album: another account's
    /// songs under the same album id neither join it nor push its own out.
    #[tokio::test]
    async fn an_album_pin_follows_its_own_accounts_album() {
        let f = fixture();
        let target = PinTarget::Album { id: "al0".into() };
        run_job(&f, f.dl.pin("srv", &target, false).unwrap().unwrap()).await;
        let mut other = FakeServer::song("x1", "Other", "al0", "ar", 100.0);
        other.size = Some(10.0);
        f.db.upsert_tracks(
            &[crate::subsonic::convert::track_from_child("other", &other)],
            &[],
            1,
        )
        .unwrap();
        f.db.upsert_albums(
            &[api::Album {
                id: "al0".into(),
                server_id: "other".into(),
                name: "Album 0".into(),
                ..Default::default()
            }],
            &[],
            1,
        )
        .unwrap();
        for _ in 0..2 {
            let (specs, changed) = f.dl.reconcile_after_sync("srv").unwrap();
            assert!(specs.is_empty() && !changed);
        }
        assert_eq!(pin_rows(&f, "album", "al0").len(), 3);
    }

    /// A pin says Downloading only while a job will fetch its tracks: a
    /// download nobody runs (cancelled, never submitted) reads as paused, a
    /// failure no job retries as failed (so Retry shows), and an empty pin
    /// as done.
    #[tokio::test]
    async fn a_pin_reads_downloading_only_while_a_job_fetches_it() {
        let f = fixture();
        let target = PinTarget::Track { id: "t0".into() };
        let spec = f.dl.pin("srv", &target, false).unwrap().unwrap();
        let state = |f: &Fixture| {
            let p = f.dl.pins("srv").unwrap().pop().unwrap();
            (p.state, p.failed_count)
        };
        assert_eq!(state(&f), (api::PinState::Paused, 0), "no job fetches it");
        let q = JobQueue::new(f.db.clone(), Arc::new(WallClock));
        let job = q.submit(spec.clone()).unwrap();
        assert_eq!(state(&f), (api::PinState::Downloading, 0));
        q.cancel(&job).unwrap();
        assert_eq!(state(&f), (api::PinState::Paused, 0), "cancelled");
        f.server.set_offline(true);
        run_job(&f, spec).await;
        assert_eq!(row(&f, "t0").0, "failed");
        assert_eq!(state(&f), (api::PinState::Failed, 1), "a retry may fix it");
        f.db.with_conn(|c| {
            c.execute("DELETE FROM pin_tracks", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(state(&f).0, api::PinState::Done, "nothing to fetch");
    }

    /// Pinning again (a retry) keeps how the pin downloads.
    #[test]
    fn a_retry_keeps_the_pins_transcoding() {
        let f = fixture();
        let target = PinTarget::Track { id: "t0".into() };
        f.dl.pin("srv", &target, false).unwrap();
        let spec = f.dl.pin("srv", &target, true).unwrap().unwrap();
        let payload: DownloadJobPayload = serde_json::from_str(&spec.payload).unwrap();
        assert!(!payload.transcode);
        assert!(!f.dl.pins("srv").unwrap()[0].transcoded);
    }
}
