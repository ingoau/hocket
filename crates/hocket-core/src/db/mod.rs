//! SQLite mirror: schema, forward-only migrations, typed queries, library sync. Owner: core-server.
//!
//! Entry points:
//! - [`Db::open`] / [`Db::open_in_memory`] — one writer connection, WAL, busy
//!   timeout, migrations applied on open with the design's two policies
//!   (mirror tables are a cache and get dropped+rebuilt when a migration
//!   fails; the non-rebuildable tables get a file backup before any
//!   migration runs). A file database also gets a small pool of read
//!   connections ([`Db::reader`]): WAL lets them read while the writer
//!   writes, so a UI query never waits behind a long write.
//! - [`Db::with_conn`] / [`Db::with_tx`] — serialised access for the typed
//!   query layer in [`queries`] (tracks/albums/artists/genres/playlists, FTS
//!   search, by-ids, upserts, play history) and [`saved_state`] get/set JSON.
//! - [`sync::LibrarySync`] — the full and incremental library sync, run as a
//!   job through `jobs::JobQueue` with a persisted cursor so it resumes after a
//!   crash.
//!
//! The schema contract shared with the filters module is `schema.sql`.
//! `WhereClause` lets that module hand over raw SQL against `tracks`.

pub mod catalogue;
pub mod local_saved;
pub mod queries;
pub mod restore_v10;
pub mod sync;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::{Mutex, MutexGuard};
use rusqlite::{Connection, OpenFlags, Transaction};

use crate::util::{now_ms, Clock};

/// The schema, applied as one migration. Hocket has no users yet: a schema
/// change edits `schema.sql` and bumps the version, and a database from an
/// older version is backed up and recreated (`migrate`). 11 squashed the
/// earlier 0001–0010 and renamed `servers` to `accounts`; 12 added dedup
/// links, ISRCs and Mixed playlists' per-song sources; 13 the live catalogue.
///
/// Changes since are forward migrations on top, so a version-13 database
/// keeps its listening history: 14 shares play history between devices; 15
/// indexes bare ids; 16 records download failures; 17 kept album resume
/// points one row per album (unused now: albums resume from their saved
/// queues); 18 records the server file each download was
/// fetched from; 19 drops dedup links and Mixed playlists and moves the
/// Hocket library's saved songs into the local saved list; 20 keeps one
/// account and drops the others' rows; 21 indexes tracks by cover id.
pub const MIGRATIONS: &[(u32, &str, &str)] = &[
    (13, "0013_catalogue", include_str!("schema.sql")),
    (
        14,
        "0014_shared_play_history",
        include_str!("migrations/0014_shared_play_history.sql"),
    ),
    (
        15,
        "0015_id_indexes",
        include_str!("migrations/0015_id_indexes.sql"),
    ),
    (
        16,
        "0016_download_failures",
        include_str!("migrations/0016_download_failures.sql"),
    ),
    (
        17,
        "0017_album_resumes",
        include_str!("migrations/0017_album_resumes.sql"),
    ),
    (
        18,
        "0018_pin_source_tags",
        include_str!("migrations/0018_pin_source_tags.sql"),
    ),
    (
        19,
        "0019_local_saved",
        include_str!("migrations/0019_local_saved.sql"),
    ),
    (
        20,
        "0020_single_account",
        include_str!("migrations/0020_single_account.sql"),
    ),
    (
        21,
        "0021_cover_index",
        include_str!("migrations/0021_cover_index.sql"),
    ),
];

/// Current schema version (the last migration number).
pub const SCHEMA_VERSION: u32 = 21;

/// `saved_state` keys a logout keeps: this device's own state, not the
/// account's ([`Db::wipe_account_data`]). The version-10 restore's parked
/// state and its retry are the account's: they go, and the restore is
/// recorded as done so it never brings the old account back.
pub const DEVICE_STATE_KEYS: &[&str] = &[
    "settings",
    "volumeSlider",
    "volumeMuted",
    "volume",
    "storage:traffic",
    "renderer_formats",
    crate::core::handlers::connect_auth::JOIN_KEY_STATE,
    crate::db::restore_v10::DONE_KEY,
];

/// Tables that are a cache of the server and may be dropped and re-synced.
pub const MIRROR_TABLES: &[&str] = &[
    "tracks",
    "albums",
    "artists",
    "genres",
    "playlists",
    "playlist_tracks",
    "capabilities",
    "image_cache",
    "metadata_cache",
    "cache_entries",
    "catalogue",
];

/// Tables that cannot be rebuilt from the server (backed up before migrating).
/// Lyrics are fetched again on demand, but downloaded songs' lyrics must
/// last offline (and stay searchable): a mirror rebuild keeps them.
pub const DURABLE_TABLES: &[&str] = &[
    "accounts",
    "pins",
    "pin_tracks",
    "outbox",
    "jobs",
    "job_items",
    "problems",
    "play_history",
    "saved_state",
    "settings",
    "filters",
    "automix_records",
    "local_saved",
    "lyrics_cache",
    "lyrics_search",
];

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("migration {version} failed: {source}")]
    Migration {
        version: u32,
        #[source]
        source: rusqlite::Error,
    },
    #[error("database schema version {found} is newer than this build supports ({supported})")]
    TooNew { found: u32, supported: u32 },
    /// A handle pinned to an account ([`Db::account_scoped`]) after a
    /// logout: nothing it would write belongs to the account now here.
    #[error("the account changed")]
    AccountChanged,
    #[error("{0}")]
    Other(String),
}

impl DbError {
    pub fn kind(&self) -> crate::api::ErrorKind {
        crate::api::ErrorKind::Storage
    }
}

pub type DbResult<T> = Result<T, DbError>;

/// Report of what `open` did, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenReport {
    /// Database open phases, retained even after startup logs rotate out.
    pub(crate) timings_ms: Vec<(&'static str, u128)>,
    pub from_version: u32,
    pub to_version: u32,
    pub backup_path: Option<PathBuf>,
    /// The mirror was dropped and must be re-synced.
    pub mirror_rebuilt: bool,
    /// What was restored from the backup of a version-10 database
    /// ([`restore_v10`]); `None` when no restore ran.
    pub restore: Option<restore_v10::RestoreReport>,
}

/// Rows per statement or transaction in batched writes and chunked deletes:
/// short enough that another writer never waits long for the connection.
pub const CHUNK_ROWS: usize = 500;

/// Read connections a file database keeps beside its writer.
const READERS: usize = 2;

struct Inner {
    /// The writer (and every access of an in-memory database).
    conn: Mutex<Connection>,
    /// Read-only connections (`query_only`); empty for an in-memory
    /// database, whose reads then go to the writer.
    readers: Vec<Mutex<Connection>>,
    /// Round robin over `readers` when every one is busy.
    next_reader: std::sync::atomic::AtomicUsize,
    path: Option<PathBuf>,
    random_seed: i64,
    open_report: OpenReport,
    /// Bumped on every row change to `tracks` (see [`Db::tracks_generation`]).
    tracks_generation: Arc<std::sync::atomic::AtomicU64>,
    /// Recent surgical `tracks` updates: `(from_gen, to_gen, refs)`. Lets
    /// caches evict only the affected tracks when `tracks_generation` moved
    /// exclusively through known small updates (e.g. stream-cache offline
    /// state or scrobble play count), falling back to full clear on any gap.
    dirty_tracks: Mutex<std::collections::VecDeque<(u64, u64, Vec<crate::api::TrackRef>)>>,
    /// Bumped on every row change to `cache_entries` (see
    /// [`Db::cache_generation`]).
    cache_generation: Arc<std::sync::atomic::AtomicU64>,
    /// Changes to the other inputs to [`Db::summary_generation`].
    summary_generation: Arc<std::sync::atomic::AtomicU64>,
    /// Bumped by a logout, under the writer's lock ([`Db::account_epoch`]).
    account_epoch: std::sync::atomic::AtomicU64,
    /// Where `open` keeps the copies taken before a migration.
    backup_dir: Option<PathBuf>,
}

/// Handle to the database. Cheap to clone. Writes are serialised through one
/// connection (SQLite has one writer anyway). A handle from [`Db::reader`]
/// runs its statements on a read connection instead: under WAL it reads the
/// last committed state without waiting for the writer.
#[derive(Clone)]
pub struct Db {
    inner: Arc<Inner>,
    /// This handle's statements go to a read connection.
    read: bool,
    /// The account epoch this handle belongs to ([`Db::account_scoped`]):
    /// once a logout moves past it, its statements fail.
    epoch: Option<u64>,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl Db {
    /// Open (creating if needed) the database at `path`, applying migrations.
    /// `backup_dir` receives a copy of the file before a migration when the
    /// existing version is behind.
    pub fn open(path: &Path, backup_dir: &Path) -> DbResult<Db> {
        let db = Self::open_deferred(path, backup_dir)?;
        // The index only serves search. A failed repair can wait until the next open.
        if let Err(error) = db.repair_lyrics_index() {
            tracing::warn!(%error, "could not update the lyrics search index");
        }
        Ok(db)
    }

    /// Open without scanning the lyrics cache. The caller schedules
    /// [`Self::repair_lyrics_index`] once the UI is usable.
    pub(crate) fn open_deferred(path: &Path, backup_dir: &Path) -> DbResult<Db> {
        let start = Instant::now();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure(&conn)?;
        let configured = Instant::now();
        let mut report = migrate(&conn, Some(path), Some(backup_dir))?;
        let migrated = Instant::now();
        // Opened after the migration, so they see the current schema.
        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            match open_reader(path) {
                Ok(r) => readers.push(Mutex::new(r)),
                // Reads go to the writer instead: slower under load, still right.
                Err(e) => {
                    tracing::warn!(error = %e, "could not open a database read connection");
                    break;
                }
            }
        }
        report.timings_ms = vec![
            ("db_configure", (configured - start).as_millis()),
            ("db_migrate", (migrated - configured).as_millis()),
            ("db_readers", migrated.elapsed().as_millis()),
        ];
        let mut db = Self::wrap(conn, readers, Some(path.to_path_buf()), report);
        Arc::get_mut(&mut db.inner).expect("just made").backup_dir = Some(backup_dir.to_path_buf());
        Ok(db)
    }

    /// An in-memory database (tests).
    pub fn open_in_memory() -> DbResult<Db> {
        let conn = Connection::open_in_memory()?;
        configure(&conn)?;
        let report = migrate(&conn, None, None)?;
        Ok(Self::wrap(conn, vec![], None, report))
    }

    fn wrap(
        mut conn: Connection,
        readers: Vec<Mutex<Connection>>,
        path: Option<PathBuf>,
        open_report: OpenReport,
    ) -> Db {
        let random_seed = (now_ms() as i64) ^ 0x5DEE_CE66;
        let tracks_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let cache_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let summary_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let summary = summary_generation.clone();
        let (tracks, cache) = (tracks_generation.clone(), cache_generation.clone());
        conn.update_hook(Some(
            move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| match table {
                "tracks" => {
                    tracks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                "cache_entries" => {
                    cache.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                "pins" | "pin_tracks" | "jobs" | "job_items" | "image_cache" | "lyrics_cache" => {
                    summary.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                _ => {}
            },
        ))
        .expect("sqlite stores the update hook");
        Db {
            inner: Arc::new(Inner {
                conn: Mutex::new(conn),
                readers,
                next_reader: std::sync::atomic::AtomicUsize::new(0),
                path,
                random_seed,
                open_report,
                tracks_generation,
                dirty_tracks: Mutex::new(std::collections::VecDeque::with_capacity(64)),
                cache_generation,
                summary_generation,
                account_epoch: std::sync::atomic::AtomicU64::new(0),
                backup_dir: None,
            }),
            read: false,
            epoch: None,
        }
    }

    /// A handle whose statements run on a read connection: it never waits
    /// for the writer, and sees what was committed when each statement (or
    /// [`with_tx`](Self::with_tx) block) starts. Writes through it fail
    /// (`query_only`). An in-memory database has no read connections: the
    /// handle uses the writer.
    pub fn reader(&self) -> Db {
        Db {
            inner: self.inner.clone(),
            read: true,
            epoch: self.epoch,
        }
    }

    /// Which account's data the database holds: bumped by every logout
    /// ([`Db::bump_account_epoch`] before its files go, and
    /// [`Db::wipe_account_data`]). Work that runs off the actor's loop
    /// takes it when it starts and writes nothing once it moved on.
    pub fn account_epoch(&self) -> u64 {
        self.inner
            .account_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A handle for work on the account signed in now (a sync, an artwork
    /// fetch, a reconcile off the loop): after the next logout, its
    /// [`with_conn`](Self::with_conn) and [`with_tx`](Self::with_tx) fail
    /// with [`DbError::AccountChanged`]. The writer checks under its lock,
    /// which a logout's bump takes too: a write lands before the logout
    /// (and goes with the wipe) or not at all.
    pub fn account_scoped(&self) -> Db {
        self.in_account_epoch(self.account_epoch())
    }

    /// [`account_scoped`](Self::account_scoped) at an epoch taken earlier.
    pub fn in_account_epoch(&self, epoch: u64) -> Db {
        Db {
            inner: self.inner.clone(),
            read: self.read,
            epoch: Some(epoch),
        }
    }

    /// A logout begins: every [`account_scoped`](Self::account_scoped)
    /// handle stops writing from here on.
    pub fn bump_account_epoch(&self) {
        let _writer = self.inner.conn.lock();
        self.inner
            .account_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The connection, locked, unless this handle's account is gone.
    fn conn_checked(&self) -> DbResult<MutexGuard<'_, Connection>> {
        let conn = self.conn();
        match self.epoch {
            Some(e) if e != self.account_epoch() => Err(DbError::AccountChanged),
            _ => Ok(conn),
        }
    }

    /// The connection this handle's statements use, locked.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        let readers = &self.inner.readers;
        if !self.read || readers.is_empty() {
            return self.inner.conn.lock();
        }
        if let Some(free) = readers.iter().find_map(|r| r.try_lock()) {
            return free;
        }
        let i = self
            .inner
            .next_reader
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        readers[i % readers.len()].lock()
    }

    /// Changes whenever a row of `tracks` is inserted, updated or deleted
    /// (rolled-back changes included), whoever made it: what an in-memory
    /// copy of track rows checks to know it is still current.
    pub fn tracks_generation(&self) -> u64 {
        self.inner
            .tracks_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Record that a `tracks` mutation moving `tracks_generation` from
    /// `from_gen` to `to_gen` touched only `refs`. When `to_gen - from_gen`
    /// exceeds `refs.len()` (meaning a concurrent writer bumped the generation
    /// in between), skip recording so `dirty_tracks_since` safely falls back
    /// to a full cache clear instead of attributing another writer's change.
    pub fn note_dirty_tracks(&self, from_gen: u64, to_gen: u64, refs: Vec<crate::api::TrackRef>) {
        if to_gen <= from_gen || refs.is_empty() || (to_gen - from_gen) > refs.len() as u64 {
            return;
        }
        let mut q = self.inner.dirty_tracks.lock();
        if q.len() >= 64 {
            q.pop_front();
        }
        q.push_back((from_gen, to_gen, refs));
    }

    /// If `tracks_generation` moved from `from_gen` to `to_gen` solely via
    /// recorded surgical updates, return the affected [`TrackRef`]s; otherwise
    /// `None` (caller must clear its cache).
    pub fn dirty_tracks_since(
        &self,
        from_gen: u64,
        to_gen: u64,
    ) -> Option<Vec<crate::api::TrackRef>> {
        if to_gen <= from_gen {
            return Some(Vec::new());
        }
        let q = self.inner.dirty_tracks.lock();
        let mut cur = from_gen;
        let mut out = Vec::new();
        for (start, end, refs) in q.iter() {
            if *end <= cur {
                continue;
            }
            if *start != cur {
                return None;
            }
            out.extend(refs.iter().cloned());
            cur = *end;
            if cur >= to_gen {
                break;
            }
        }
        (cur == to_gen).then_some(out)
    }

    /// [`tracks_generation`](Self::tracks_generation) for `cache_entries`:
    /// what the stream cache's running byte total checks.
    pub fn cache_generation(&self) -> u64 {
        self.inner
            .cache_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Version of the database inputs to the pin and storage summaries.
    /// Sample before computing on the writer connection. A row change bumps
    /// it even before commit, so a rollback harmlessly forces a refresh.
    pub(crate) fn summary_generation(&self) -> u64 {
        self.cache_generation().wrapping_add(
            self.inner
                .summary_generation
                .load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    pub fn open_report(&self) -> &OpenReport {
        &self.inner.open_report
    }

    /// Per-process seed for `SortOrder::Random` so paging is stable.
    pub fn random_seed(&self) -> i64 {
        self.inner.random_seed
    }

    /// Run a closure against the connection. Serialised.
    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> DbResult<T>) -> DbResult<T> {
        let conn = self.conn_checked()?;
        f(&conn)
    }

    /// Run a closure inside a transaction; commits on `Ok`, rolls back on `Err`.
    pub fn with_tx<T>(&self, f: impl FnOnce(&Transaction) -> DbResult<T>) -> DbResult<T> {
        let mut conn = self.conn_checked()?;
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Raw guard for callers that need multiple statements without a transaction.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn()
    }

    // -- saved_state --------------------------------------------------------

    /// JSON document by key (session doc, saved queues, shortcuts, cursors...).
    pub fn saved_state_get<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> DbResult<Option<T>> {
        self.with_conn(|c| {
            let json: Option<String> = c
                .query_row("SELECT json FROM saved_state WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?;
            match json {
                Some(j) => Ok(Some(serde_json::from_str(&j)?)),
                None => Ok(None),
            }
        })
    }

    pub fn saved_state_get_raw(&self, key: &str) -> DbResult<Option<String>> {
        self.with_conn(|c| {
            Ok(
                c.query_row("SELECT json FROM saved_state WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?,
            )
        })
    }

    pub fn saved_state_set<T: serde::Serialize>(
        &self,
        key: &str,
        value: &T,
        clock: &dyn Clock,
    ) -> DbResult<()> {
        let json = serde_json::to_string(value)?;
        self.saved_state_set_raw(key, &json, clock)
    }

    pub fn saved_state_set_raw(&self, key: &str, json: &str, clock: &dyn Clock) -> DbResult<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO saved_state(key, json, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
                rusqlite::params![key, json, clock.now_ms()],
            )?;
            Ok(())
        })
    }

    pub fn saved_state_delete(&self, key: &str) -> DbResult<bool> {
        self.with_conn(|c| Ok(c.execute("DELETE FROM saved_state WHERE key = ?1", [key])? > 0))
    }

    /// Keys with a prefix (e.g. `lyricsOffset:`).
    pub fn saved_state_keys(&self, prefix: &str) -> DbResult<Vec<String>> {
        self.with_conn(|c| {
            let mut st =
                c.prepare("SELECT key FROM saved_state WHERE key LIKE ?1 || '%' ORDER BY key")?;
            let rows = st.query_map([prefix], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Anonymous YouTube Music signed in to Google: the session's state
    /// (the queue document, its position, the stash and plays
    /// awaiting a scrobble verdict) moves from
    /// scope `from` to `to`, in one transaction, replacing what `to` held.
    /// What belongs to `from`'s room (its sync base, its play-log marks)
    /// is dropped: `to` is another room.
    pub fn move_session_state(&self, from: &str, to: &str, now: f64) -> DbResult<()> {
        const MOVED: &[&str] = &["session", "position", "stash", "pendingScrobbles", "undo"];
        const DROPPED: &[&str] = &["connect", "playLogMarks"];
        self.with_tx(|tx| {
            for prefix in MOVED {
                let old = format!("{prefix}:{from}");
                let json: Option<String> = tx
                    .query_row("SELECT json FROM saved_state WHERE key = ?1", [&old], |r| {
                        r.get(0)
                    })
                    .optional()?;
                let Some(mut json) = json else { continue };
                if *prefix == "session" {
                    // The document names its scope.
                    let mut v: serde_json::Value = serde_json::from_str(&json)?;
                    v["scope"] = serde_json::Value::String(to.to_string());
                    json = v.to_string();
                }
                tx.execute(
                    "INSERT OR REPLACE INTO saved_state(key, json, updated_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![format!("{prefix}:{to}"), json, now],
                )?;
                tx.execute("DELETE FROM saved_state WHERE key = ?1", [&old])?;
            }
            for prefix in DROPPED {
                tx.execute(
                    "DELETE FROM saved_state WHERE key = ?1",
                    [format!("{prefix}:{from}")],
                )?;
            }
            Ok(())
        })
    }

    /// Logout: every table is recreated empty, carrying over only the
    /// settings and this device's own `saved_state` rows
    /// ([`DEVICE_STATE_KEYS`]). Dropping tables is quick however large the
    /// library was; it is one transaction, so a crash leaves the old data
    /// whole. Other connections see the new tables on their next statement.
    ///
    /// Nothing of the account stays behind: the account epoch moves on
    /// (see [`Db::account_scoped`]), the version-10 restore is recorded as
    /// done (its retry and parked state went with the rest), the file is
    /// vacuumed (dropped pages still hold the old rows) and the copies
    /// taken before migrations are deleted.
    pub fn wipe_account_data(&self) -> DbResult<()> {
        let conn = self.inner.conn.lock();
        self.inner
            .account_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Not inside a transaction (it would be a no-op there).
        conn.execute_batch("PRAGMA foreign_keys = OFF")?;
        let result = (|| -> DbResult<()> {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let out = (|| -> DbResult<()> {
                let settings: Vec<(String, String, String, f64)> = {
                    let mut st =
                        conn.prepare("SELECT key, value, scope, updated_at FROM settings")?;
                    let rows =
                        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                    rows.collect::<Result<_, _>>()?
                };
                let state: Vec<(String, String, f64)> = {
                    let mut st = conn.prepare("SELECT key, json, updated_at FROM saved_state")?;
                    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    rows.collect::<Result<Vec<(String, String, f64)>, _>>()?
                        .into_iter()
                        .filter(|(k, _, _)| DEVICE_STATE_KEYS.contains(&k.as_str()))
                        .collect()
                };
                drop_all_tables(&conn)?;
                for (version, _, sql) in MIGRATIONS {
                    conn.execute_batch(sql)?;
                    conn.execute(
                        "INSERT INTO schema_version(version, applied_at) VALUES (?1, ?2)",
                        rusqlite::params![version, now_ms()],
                    )?;
                }
                for (key, value, scope, at) in settings {
                    conn.execute(
                        "INSERT OR REPLACE INTO settings(key, value, scope, updated_at) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![key, value, scope, at],
                    )?;
                }
                for (key, json, at) in state {
                    conn.execute(
                        "INSERT OR REPLACE INTO saved_state(key, json, updated_at) VALUES (?1, ?2, ?3)",
                        rusqlite::params![key, json, at],
                    )?;
                }
                conn.execute(
                    "INSERT OR IGNORE INTO saved_state(key, json, updated_at) VALUES (?1, '{}', ?2)",
                    rusqlite::params![restore_v10::DONE_KEY, now_ms()],
                )?;
                Ok(())
            })();
            match out {
                Ok(()) => conn.execute_batch("COMMIT").map_err(Into::into),
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(e)
                }
            }
        })();
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        if result.is_ok() {
            // The file is small now: rewriting it is quick, and the WAL
            // (which held the old pages too) starts over.
            if let Err(error) = conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);") {
                tracing::warn!(%error, "vacuum after logout");
            }
            if let Some(dir) = &self.inner.backup_dir {
                remove_backups(dir);
            }
        }
        // No row hook fires for a dropped table.
        self.inner
            .tracks_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner
            .cache_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        result
    }

    /// Drop every mirror table's rows for a server (server removed / forced re-sync).
    pub fn clear_mirror(&self, server_id: &str) -> DbResult<()> {
        self.with_tx(|tx| {
            for t in MIRROR_TABLES {
                tx.execute(
                    &format!("DELETE FROM {t} WHERE server_id = ?1"),
                    [server_id],
                )?;
            }
            Ok(())
        })
    }

    /// Checkpoint WAL pages passively and run SQLite's query planner optimiser
    /// so the WAL stays bounded and query plans stay fresh without blocking
    /// concurrent readers.
    pub fn checkpoint_and_optimize(&self) -> DbResult<()> {
        self.with_conn(|c| {
            c.execute_batch("PRAGMA wal_checkpoint(PASSIVE); PRAGMA optimize;")?;
            Ok(())
        })
    }

    /// `VACUUM INTO` a copy of the whole database (used for backups and diagnostics).
    pub fn backup_to(&self, dest: &Path) -> DbResult<()> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        self.with_conn(|c| {
            c.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
            Ok(())
        })
    }

    pub fn schema_version(&self) -> DbResult<u32> {
        self.with_conn(|c| Ok(current_version(c)?))
    }
}

use rusqlite::OptionalExtension;

fn configure(conn: &Connection) -> DbResult<()> {
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", -16_000)?; // 16 MB
    Ok(())
}

/// A read connection to the (already migrated) database at `path`.
fn open_reader(path: &Path) -> DbResult<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.pragma_update(None, "query_only", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", -8_000)?; // 8 MB
    Ok(conn)
}

fn current_version(conn: &Connection) -> rusqlite::Result<u32> {
    let has_table: bool = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_version'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)?;
    if !has_table {
        return Ok(0);
    }
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v as u32)
}

fn apply_migration(conn: &Connection, version: u32, sql: &str) -> Result<(), rusqlite::Error> {
    // One transaction per migration so a failure leaves the previous version intact.
    conn.execute_batch("BEGIN")?;
    let result = conn.execute_batch(sql).and_then(|_| {
        conn.execute(
            "INSERT INTO schema_version(version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![version, now_ms()],
        )
        .map(|_| ())
    });
    match result {
        Ok(()) => conn.execute_batch("COMMIT"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Apply pending migrations. Backs up the file first when upgrading an
/// existing database; on failure, drops the mirror tables (they are a cache)
/// and retries once, and only then gives up.
fn migrate(
    conn: &Connection,
    path: Option<&Path>,
    backup_dir: Option<&Path>,
) -> DbResult<OpenReport> {
    let from = current_version(conn)?;
    let mut report = OpenReport {
        from_version: from,
        to_version: from,
        ..Default::default()
    };
    if from > SCHEMA_VERSION {
        return Err(DbError::TooNew {
            found: from,
            supported: SCHEMA_VERSION,
        });
    }
    let pending: Vec<_> = MIGRATIONS.iter().filter(|(v, _, _)| *v > from).collect();
    if pending.is_empty() {
        if path.is_some() {
            report.restore = after_open_restore(conn);
        }
        return Ok(report);
    }
    if from > 0 {
        if let (Some(path), Some(dir)) = (path, backup_dir) {
            std::fs::create_dir_all(dir)?;
            let name = format!(
                "{}.v{}.{}.bak",
                path.file_name()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default(),
                from,
                now_ms() as i64
            );
            let dest = dir.join(name);
            conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
            tracing::info!(?dest, from, "backed up database before migration");
            report.backup_path = Some(dest);
        }
    }
    if from > 0 && from < MIGRATIONS[0].0 {
        // Older than the squashed schema: nothing to migrate from. The
        // backup above keeps the old file; start over and restore what the
        // server can't give back from the first version-10 backup (the copy
        // taken before any interrupted attempt), all in one transaction.
        tracing::warn!(from, "database predates the squashed schema; recreating it");
        report.mirror_rebuilt = true;
        let backup = if from == restore_v10::FROM_VERSION {
            path.zip(backup_dir)
                .and_then(|(p, d)| restore_v10::first_backup(d, p))
                .or_else(|| report.backup_path.clone())
        } else {
            tracing::info!(from, "no restore from a version-{from} database");
            None
        };
        report.restore = recreate(conn, backup.as_deref())?;
        report.to_version = MIGRATIONS[0].0;
        // Then the migrations on top of the squashed schema.
        for (version, name, sql) in MIGRATIONS.iter().skip(1) {
            apply_migration(conn, *version, sql).map_err(|source| DbError::Migration {
                version: *version,
                source,
            })?;
            tracing::info!(version, name, "applied migration");
            report.to_version = *version;
        }
    } else {
        for (version, name, sql) in pending {
            match apply_migration(conn, *version, sql) {
                Ok(()) => tracing::info!(version, name, "applied migration"),
                Err(first) => {
                    tracing::warn!(version, name, error = %first, "migration failed; rebuilding mirror tables");
                    drop_mirror_tables(conn)?;
                    report.mirror_rebuilt = true;
                    apply_migration(conn, *version, sql).map_err(|source| DbError::Migration {
                        version: *version,
                        source,
                    })?;
                }
            }
            report.to_version = *version;
        }
    }
    if report.restore.is_none() && path.is_some() {
        report.restore = after_open_restore(conn);
    }
    Ok(report)
}

/// [`restore_v10::after_open`] on a database at the current version: a
/// version-10 backup may name several accounts, and an install keeps one
/// (migration 20's rule, applied again to what was restored).
fn after_open_restore(conn: &Connection) -> Option<restore_v10::RestoreReport> {
    let report = restore_v10::after_open(conn)?;
    let sql = MIGRATIONS
        .iter()
        .find(|(v, _, _)| *v == 20)
        .map(|(_, _, sql)| *sql)
        .unwrap_or_default();
    if let Err(e) = conn.execute_batch(&format!("BEGIN; {sql} COMMIT;")) {
        let _ = conn.execute_batch("ROLLBACK");
        tracing::warn!(error = %e, "keeping one restored account");
    }
    Some(report)
}

/// Drop everything and apply the current schema, then restore from
/// `backup`, in one transaction: a crash leaves the old database whole. A
/// restore SQLite rolled back takes the recreation with it; the recreation
/// is then redone without it, recording in the same transaction that the
/// next open retries the restore (`restore_v10::after_open`).
fn recreate(
    conn: &Connection,
    backup: Option<&Path>,
) -> DbResult<Option<restore_v10::RestoreReport>> {
    // Not inside a transaction (it would be a no-op there): dropping a
    // parent table before its children must not trip foreign keys.
    conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    let result = match recreate_once(conn, backup, None) {
        Ok(Err(aborted)) => recreate_once(conn, None, backup).map(|_| Some(aborted)),
        other => other.map(|r| r.ok().flatten()),
    };
    conn.execute_batch("PRAGMA foreign_keys = ON")?;
    result
}

/// `Ok(Err(report))`: the restore was aborted and nothing was committed.
/// `retry_from`: no restore now, the next open restores from that backup.
#[allow(clippy::type_complexity)]
fn recreate_once(
    conn: &Connection,
    backup: Option<&Path>,
    retry_from: Option<&Path>,
) -> DbResult<Result<Option<restore_v10::RestoreReport>, restore_v10::RestoreReport>> {
    let (version, _, sql) = MIGRATIONS[0];
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let out = drop_all_tables(conn)
        .and_then(|()| {
            conn.execute_batch(sql)
                .and_then(|()| {
                    conn.execute(
                        "INSERT INTO schema_version(version, applied_at) VALUES (?1, ?2)",
                        rusqlite::params![version, now_ms()],
                    )
                })
                .and_then(|_| match retry_from {
                    Some(b) => restore_v10::mark_retry(conn, b),
                    None => Ok(()),
                })
                .map_err(|source| DbError::Migration { version, source })
        })
        .map(|_| match backup {
            Some(b) => restore_v10::restore_in(conn, b, false)
                .map(Some)
                .map_err(|restore_v10::Aborted(r)| r),
            None => Ok(None),
        });
    match out {
        Ok(Ok(restored)) => match conn.execute_batch("COMMIT") {
            Ok(()) => Ok(Ok(restored)),
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.into())
            }
        },
        Ok(Err(aborted)) => {
            if !conn.is_autocommit() {
                let _ = conn.execute_batch("ROLLBACK");
            }
            Ok(Err(aborted))
        }
        Err(e) => {
            if !conn.is_autocommit() {
                let _ = conn.execute_batch("ROLLBACK");
            }
            Err(e)
        }
    }
}

/// Delete the copies `migrate` took into `dir` (`*.bak`).
fn remove_backups(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "bak") {
            if let Err(error) = std::fs::remove_file(&path) {
                tracing::warn!(%error, ?path, "deleting a database backup after logout");
            }
        }
    }
}

fn drop_all_tables(conn: &Connection) -> DbResult<()> {
    let names: Vec<(String, String)> = {
        let mut st = conn.prepare(
            "SELECT type, name FROM sqlite_master WHERE type IN ('table', 'trigger', 'index')
             AND name NOT LIKE 'sqlite_%' ORDER BY type = 'table'",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (kind, name) in names {
        // FTS shadow tables vanish with their virtual table.
        let kind = kind.to_uppercase();
        conn.execute_batch(&format!("DROP {kind} IF EXISTS \"{name}\""))?;
    }
    Ok(())
}

fn drop_mirror_tables(conn: &Connection) -> DbResult<()> {
    // Triggers/FTS shadow tables go with their content tables.
    for t in MIRROR_TABLES {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS {t}_fts; DROP TABLE IF EXISTS {t};"
        ))?;
    }
    conn.execute_batch("DELETE FROM saved_state WHERE key LIKE 'sync:%'")
        .ok();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::WallClock;

    fn file_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(
            &dir.path().join("hocket.sqlite"),
            &dir.path().join("backups"),
        )
        .unwrap();
        (dir, db)
    }

    #[test]
    fn a_logout_leaves_no_way_back_to_the_account() {
        let (dir, db) = file_db();
        let backups = dir.path().join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        let bak = backups.join("hocket.sqlite.v10.1.bak");
        std::fs::write(&bak, b"old account").unwrap();
        for key in [restore_v10::RETRY_KEY, restore_v10::PENDING_KEY, "volume"] {
            db.saved_state_set_raw(key, "\"x\"", &WallClock).unwrap();
        }
        let scoped = db.account_scoped();
        let scoped_reader = scoped.reader();
        scoped.saved_state_set_raw("k", "1", &WallClock).unwrap();
        db.wipe_account_data().unwrap();
        assert!(!bak.exists(), "the backups go");
        assert!(db
            .saved_state_get_raw(restore_v10::RETRY_KEY)
            .unwrap()
            .is_none());
        assert!(db
            .saved_state_get_raw(restore_v10::PENDING_KEY)
            .unwrap()
            .is_none());
        assert!(db
            .saved_state_get_raw(restore_v10::DONE_KEY)
            .unwrap()
            .is_some());
        assert!(db.saved_state_get_raw("volume").unwrap().is_some());
        // Work begun for the old account writes (and reads) nothing now.
        assert!(matches!(
            scoped.saved_state_set_raw("k", "2", &WallClock),
            Err(DbError::AccountChanged)
        ));
        assert!(matches!(
            scoped_reader.saved_state_get_raw("volume"),
            Err(DbError::AccountChanged)
        ));
        assert!(db.saved_state_get_raw("k").unwrap().is_none());
        db.account_scoped()
            .saved_state_set_raw("k", "3", &WallClock)
            .unwrap();
        // Reopened, nothing is restored.
        drop((db, scoped, scoped_reader));
        let db = Db::open(&dir.path().join("hocket.sqlite"), &backups).unwrap();
        assert!(db.open_report().restore.is_none());
    }

    #[test]
    fn session_state_moves_to_the_google_account() {
        let db = Db::open_in_memory().unwrap();
        let doc = serde_json::json!({ "scope": "ytm|anon", "items": [] }).to_string();
        db.saved_state_set_raw("session:ytm|anon", &doc, &WallClock)
            .unwrap();
        for key in ["stash:ytm|anon", "position:ytm|anon", "connect:ytm|anon"] {
            db.saved_state_set_raw(key, "{}", &WallClock).unwrap();
        }
        db.move_session_state("ytm|anon", "ytm|UCme", 1.0).unwrap();
        let moved: serde_json::Value =
            serde_json::from_str(&db.saved_state_get_raw("session:ytm|UCme").unwrap().unwrap())
                .unwrap();
        assert_eq!(moved["scope"], "ytm|UCme");
        assert!(db.saved_state_get_raw("stash:ytm|UCme").unwrap().is_some());
        assert!(db
            .saved_state_get_raw("position:ytm|UCme")
            .unwrap()
            .is_some());
        assert!(db
            .saved_state_keys("")
            .unwrap()
            .iter()
            .all(|k| !k.ends_with("ytm|anon")));
        assert!(
            db.saved_state_get_raw("connect:ytm|UCme")
                .unwrap()
                .is_none(),
            "the old room's sync base stays behind"
        );
    }

    #[test]
    fn a_reader_answers_while_the_writer_is_busy() {
        let (_dir, db) = file_db();
        db.saved_state_set_raw("k", "1", &WallClock).unwrap();
        // A long write holds the writer (and its open transaction).
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let writer = {
            let db = db.clone();
            std::thread::spawn(move || {
                db.with_tx(|tx| {
                    tx.execute("UPDATE saved_state SET json = '2' WHERE key = 'k'", [])?;
                    held_tx.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(1_500));
                    Ok(())
                })
                .unwrap();
            })
        };
        held_rx.recv().unwrap();
        let started = std::time::Instant::now();
        let seen = db.reader().saved_state_get_raw("k").unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "the read waited for the writer: {:?}",
            started.elapsed()
        );
        assert_eq!(seen.as_deref(), Some("1"), "the last committed state");
        writer.join().unwrap();
        assert_eq!(
            db.reader().saved_state_get_raw("k").unwrap().as_deref(),
            Some("2"),
            "a commit is visible to the next read"
        );
    }

    #[test]
    fn a_reader_cannot_write() {
        let (_dir, db) = file_db();
        assert!(db
            .reader()
            .saved_state_set_raw("k", "1", &WallClock)
            .is_err());
        assert!(db.saved_state_get_raw("k").unwrap().is_none());
        // In memory there is only the writer: the reader handle is it.
        let mem = Db::open_in_memory().unwrap();
        mem.reader()
            .saved_state_set_raw("k", "1", &WallClock)
            .unwrap();
        assert_eq!(mem.saved_state_get_raw("k").unwrap().as_deref(), Some("1"));
    }

    #[test]
    fn cache_generation_moves_with_cache_entries_only() {
        let db = Db::open_in_memory().unwrap();
        let g0 = db.cache_generation();
        let s0 = db.summary_generation();
        db.saved_state_set_raw("k", "1", &WallClock).unwrap();
        assert_eq!(db.cache_generation(), g0);
        assert_eq!(db.summary_generation(), s0);
        db.with_conn(|c| {
            c.execute_batch(
                "BEGIN;
                 INSERT INTO lyrics_cache(server_id, track_id, source, json, fetched_at, last_used_at)
                 VALUES ('s', 't', 'server', '', 0, 0);
                 ROLLBACK;",
            )?;
            Ok(())
        })
        .unwrap();
        let s1 = db.summary_generation();
        assert!(s1 > s0);
        assert_eq!(db.cache_generation(), g0);
        db.with_conn(|c| {
            c.execute(
                "INSERT INTO cache_entries(server_id, track_id, profile, path, bytes, complete, created_at, last_used_at) VALUES ('s', 't', '', '/x', 10, 0, 0, 0)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(db.cache_generation() > g0);
        assert!(db.summary_generation() > s1);
    }

    #[test]
    fn open_in_memory_applies_schema() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.open_report().from_version, 0);
        let tables: Vec<String> = db
            .with_conn(|c| {
                let mut st =
                    c.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?;
                let rows = st.query_map([], |r| r.get(0))?;
                let names = rows.collect::<Result<Vec<String>, _>>()?;
                Ok(names)
            })
            .unwrap();
        for t in MIRROR_TABLES.iter().chain(DURABLE_TABLES.iter()) {
            assert!(tables.contains(&t.to_string()), "missing {t}");
        }
        assert!(tables.contains(&"tracks_fts".to_string()));
        assert!(tables.contains(&"lyrics_search_fts".to_string()));
    }

    #[test]
    fn open_on_disk_is_idempotent_and_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            let db = Db::open(&path, &dir.path().join("backups")).unwrap();
            let mode: String = db
                .with_conn(|c| Ok(c.pragma_query_value(None, "journal_mode", |r| r.get(0))?))
                .unwrap();
            assert_eq!(mode.to_lowercase(), "wal");
            db.saved_state_set("k", &serde_json::json!({"a": 1}), &WallClock)
                .unwrap();
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.open_report().from_version, SCHEMA_VERSION);
        assert!(
            db.open_report().backup_path.is_none(),
            "no migration, no backup"
        );
        let v: serde_json::Value = db.saved_state_get("k").unwrap().unwrap();
        assert_eq!(v["a"], 1);
    }

    #[test]
    fn migration_from_older_version_backs_up_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            // Fake an older database: schema_version table with version 0 rows and a durable table.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version(version INTEGER NOT NULL, applied_at REAL NOT NULL);
                 INSERT INTO schema_version VALUES (0, 0);",
            )
            .unwrap();
        }
        // version 0 counts as "fresh" (nothing applied) → no backup expected, migrations apply.
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(db.open_report().backup_path.is_none());
        drop(db);
        // Now simulate a future upgrade path by calling migrate with a pending list: emulate by
        // rewinding the recorded version to a pretend "0.5" (we record 1 → pretend from=1 and add a
        // synthetic migration). Since MIGRATIONS is static, exercise the backup helper directly.
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        let dest = dir.path().join("backups").join("manual.bak");
        db.backup_to(&dest).unwrap();
        assert!(dest.exists());
        let copy = Connection::open(&dest).unwrap();
        let v: i64 = copy
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v as u32, SCHEMA_VERSION);
    }

    #[test]
    fn database_older_than_the_squashed_schema_is_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            // A pre-squash database (version 10, `servers` table).
            let db = Db::open(&path, &dir.path().join("backups")).unwrap();
            db.with_conn(|c| {
                c.execute_batch(
                    "DROP TABLE accounts;
                     CREATE TABLE servers (id TEXT PRIMARY KEY);
                     DELETE FROM schema_version;
                     INSERT INTO schema_version(version, applied_at) VALUES (10, 0);
                     INSERT INTO tracks(id, server_id, title) VALUES ('t', 's', 'T');",
                )?;
                Ok(())
            })
            .unwrap();
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(db.open_report().backup_path.is_some());
        let (servers, tracks): (i64, i64) = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT count(*) FROM sqlite_master WHERE name = 'servers'), (SELECT count(*) FROM tracks)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!((servers, tracks), (0, 0));
        assert!(db.account().unwrap().is_none());
    }

    #[test]
    fn version_19_drops_the_identity_library_and_keeps_its_saved_songs_locally() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            // A version-18 database: dedup links, a Mixed playlist, and a
            // Hocket library with one starred song, one added song, a
            // tombstone and a link record.
            let db = Db::open(&path, &dir.path().join("backups")).unwrap();
            db.with_conn(|c| {
                c.execute_batch(
                    r#"DROP TABLE local_saved;
                     CREATE TABLE links (kind TEXT NOT NULL, source TEXT NOT NULL, id TEXT NOT NULL, group_id TEXT NOT NULL, rep INTEGER NOT NULL DEFAULT 0, manual INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (kind, source, id));
                     INSERT INTO links VALUES ('track', 'a', '1', 'g', 1, 0);
                     ALTER TABLE playlist_tracks ADD COLUMN track_source TEXT;
                     INSERT INTO playlists(id, server_id, name) VALUES ('mix', 'hocket', 'Mix'), ('p', 'a', 'Mine');
                     INSERT INTO playlist_tracks VALUES ('hocket', 'mix', 0, 'v1', 'ytm'), ('a', 'p', 0, '1', NULL);
                     DELETE FROM schema_version WHERE version >= 19;"#,
                )?;
                Ok(())
            })
            .unwrap();
            let snapshot = serde_json::to_value(crate::api::Track {
                id: "v1".into(),
                server_id: "ytm".into(),
                title: "Song One".into(),
                ..Default::default()
            })
            .unwrap();
            let records = serde_json::json!([
                {"key": "saved:v1", "updatedAt": 5.0, "removed": false, "body": {"type": "saved", "data": {
                    "track": {"source": "ytm", "id": "v1"}, "starred": true, "added": false,
                    "snapshot": snapshot}}},
                {"key": "saved:v2", "updatedAt": 6.0, "removed": false, "body": {"type": "saved", "data": {
                    "track": {"source": "ytm", "id": "v2"}, "added": true}}},
                {"key": "saved:v3", "updatedAt": 7.0, "removed": true, "body": {"type": "saved", "data": {
                    "track": {"source": "ytm", "id": "v3"}}}},
                {"key": "link:x", "updatedAt": 8.0, "removed": false, "body": {"type": "link", "data": {
                    "a": {"source": "a", "id": "1"}, "b": {"source": "ytm", "id": "v1"}, "same": true}}},
            ]);
            db.saved_state_set_raw(
                "library:scope",
                &records.to_string(),
                &crate::util::WallClock,
            )
            .unwrap();
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let saved = db.local_saved().unwrap();
        assert_eq!(saved.len(), 2, "{saved:?}");
        assert_eq!(saved[0].track, crate::api::TrackRef::new("ytm", "v1"));
        assert!(saved[0].starred && !saved[0].added);
        assert_eq!(
            saved[0].snapshot.as_ref().map(|t| t.title.as_str()),
            Some("Song One")
        );
        assert!(!saved[1].starred && saved[1].added);
        assert!(saved[1].snapshot.is_none());
        assert!(db.saved_state_keys("library:").unwrap().is_empty());
        let (links, mixed, kept): (i64, i64, i64) = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT count(*) FROM sqlite_master WHERE name = 'links'),
                            (SELECT count(*) FROM playlists WHERE server_id = 'hocket') + (SELECT count(*) FROM playlist_tracks WHERE server_id = 'hocket'),
                            (SELECT count(*) FROM playlist_tracks WHERE server_id = 'a')",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?)
            })
            .unwrap();
        assert_eq!((links, mixed, kept), (0, 0, 1));
    }

    #[test]
    fn version_20_keeps_the_navidrome_account_first_in_priority_and_drops_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            // A version-19 database with three accounts: YouTube Music
            // first in priority, then two Navidrome servers.
            let db = Db::open(&path, &dir.path().join("backups")).unwrap();
            db.with_conn(|c| {
                c.execute_batch(
                    r#"INSERT INTO accounts(id, kind, url, username, name, priority, created_at) VALUES
                         ('UCyt', 'youtubeMusic', 'https://music.youtube.com', 'me', 'YTM', 0, 1),
                         ('nd-b', 'navidrome', 'https://b', 'bob', 'B', 2, 2),
                         ('nd-a', 'navidrome', 'https://a', 'alice', 'A', 1, 3);
                     INSERT INTO capabilities(server_id, name, enabled) VALUES ('nd-a', 'nativeApi', 1), ('nd-b', 'nativeApi', 1);
                     INSERT INTO tracks(id, server_id, title) VALUES ('1', 'nd-a', 'Kept'), ('2', 'nd-b', 'Gone'), ('v', 'ytm', 'Gone too');
                     INSERT INTO play_history(server_id, track_id, played_at, device_id) VALUES ('nd-a', '1', 1, 'd'), ('nd-b', '2', 2, 'd');
                     INSERT INTO play_relays(history_id, log_id) SELECT id, 'L' FROM play_history;
                     INSERT INTO outbox(id, server_id, mutation, created_at) VALUES ('o1', 'nd-a', '{}', 1), ('o2', 'ytm', '{}', 1);
                     INSERT INTO pins(server_id, target_kind, target_id, label, created_at) VALUES ('nd-a', 'album', 'al', 'Kept', 1), ('nd-b', 'album', 'al', 'Gone', 1);
                     INSERT INTO jobs(id, kind, label, state, payload, created_at, updated_at) VALUES
                         ('j1', 'download', 'Kept', 'queued', '{"serverId":"nd-a"}', 1, 1),
                         ('j2', 'download', 'Gone', 'queued', '{"serverId":"nd-b"}', 1, 1),
                         ('j3', 'librarySync', 'Gone', 'queued', '{"accountId":"UCyt"}', 1, 1),
                         ('j4', 'outboxFlush', 'Kept', 'queued', '{}', 1, 1);
                     INSERT INTO image_cache(server_id, image_id, size, path, bytes, fetched_at, last_used_at) VALUES ('', 'x', 1, '/x', 1, 1, 1);
                     DELETE FROM schema_version WHERE version >= 20;"#,
                )?;
                Ok(())
            })
            .unwrap();
            for key in ["sync:nd-a", "sync:nd-b", "sync:UCyt", "session:ident"] {
                db.saved_state_set_raw(key, "{}", &crate::util::WallClock)
                    .unwrap();
            }
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.account().unwrap().unwrap().id, "nd-a");
        let n = |sql: &str| -> i64 {
            db.with_conn(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
                .unwrap()
        };
        assert_eq!(n("SELECT count(*) FROM accounts"), 1);
        assert_eq!(
            n("SELECT count(*) FROM capabilities WHERE server_id != 'nd-a'"),
            0
        );
        assert_eq!(n("SELECT count(*) FROM tracks"), 1);
        assert_eq!(
            n("SELECT count(*) FROM tracks_fts"),
            1,
            "the index followed"
        );
        assert_eq!(n("SELECT count(*) FROM play_history"), 1);
        assert_eq!(n("SELECT count(*) FROM play_relays"), 1);
        assert_eq!(n("SELECT count(*) FROM outbox"), 1);
        assert_eq!(n("SELECT count(*) FROM pins WHERE server_id = 'nd-a'"), 1);
        assert_eq!(n("SELECT count(*) FROM pins"), 1);
        let jobs: String = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT group_concat(id) FROM (SELECT id FROM jobs ORDER BY id)",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(jobs, "j1,j4");
        assert_eq!(
            n("SELECT count(*) FROM image_cache WHERE server_id = ''"),
            1,
            "rows of no account stay"
        );
        assert!(db.saved_state_get_raw("sync:nd-a").unwrap().is_some());
        assert!(db.saved_state_get_raw("sync:nd-b").unwrap().is_none());
        assert!(db.saved_state_get_raw("sync:UCyt").unwrap().is_none());
        assert!(db.saved_state_get_raw("session:ident").unwrap().is_some());
    }

    #[test]
    fn a_version_16_database_upgrades() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            // A version-16 database with the old list form: dropped on upgrade.
            let db = Db::open(&path, &dir.path().join("backups")).unwrap();
            db.with_conn(|c| {
                c.execute_batch(
                    r#"DROP TABLE album_resumes;
                     ALTER TABLE pin_tracks DROP COLUMN source_tag;
                     ALTER TABLE pin_tracks DROP COLUMN refresh;
                     ALTER TABLE pin_tracks DROP COLUMN missing_since;
                     ALTER TABLE pin_tracks DROP COLUMN missing_syncs;
                     DROP TABLE local_saved;
                     ALTER TABLE playlist_tracks ADD COLUMN track_source TEXT;
                     DELETE FROM schema_version WHERE version >= 17;
                     INSERT INTO saved_state VALUES ('album-resume:sc', '[]', 0);"#,
                )?;
                Ok(())
            })
            .unwrap();
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(db.saved_state_keys("album-resume:").unwrap().is_empty());
    }

    #[test]
    fn newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version(version INTEGER NOT NULL, applied_at REAL NOT NULL);
                 INSERT INTO schema_version VALUES (999, 0);",
            )
            .unwrap();
        }
        let e = Db::open(&path, dir.path()).unwrap_err();
        assert!(matches!(e, DbError::TooNew { found: 999, .. }));
    }

    #[test]
    fn deferred_open_leaves_lyrics_repair_until_requested() {
        let (dir, db) = file_db();
        db.with_tx(|tx| {
            for id in 1..=65 {
                tx.execute(
                    "INSERT INTO lyrics_search(server_id, track_id, source, body, lines)
                     VALUES ('s', ?1, 'server', 'orphan', '[]')",
                    [id],
                )?;
                tx.execute(
                    "INSERT INTO lyrics_cache(server_id, track_id, source, json, fetched_at, last_used_at)
                     VALUES ('s', ?1, 'server', '', 0, 0)",
                    [id],
                )?;
            }
            let json = serde_json::json!({
                "trackId": "missing", "source": "server", "tier": "unsynced",
                "agents": [], "offsetMs": 0,
                "lines": [{"text": "recovered", "syllables": [], "background": false}]
            });
            tx.execute(
                "INSERT INTO lyrics_cache(server_id, track_id, source, json, fetched_at, last_used_at)
                 VALUES ('s', 'missing', 'server', ?1, 0, 0)",
                [json.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);

        let path = dir.path().join("hocket.sqlite");
        let db = Db::open_deferred(&path, dir.path()).unwrap();
        let hits = |word: &str| -> i64 {
            db.lock()
                .query_row(
                    "SELECT count(*) FROM lyrics_search_fts WHERE lyrics_search_fts MATCH ?1",
                    [word],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let old = db.account_scoped();
        db.bump_account_epoch();
        assert!(matches!(
            old.repair_lyrics_index(),
            Err(DbError::AccountChanged)
        ));
        assert_eq!(hits("orphan"), 65);
        assert_eq!(hits("recovered"), 0);
        db.account_scoped().repair_lyrics_index().unwrap();
        assert_eq!(hits("orphan"), 0);
        assert_eq!(hits("recovered"), 1);
    }

    /// Downloaded songs' lyrics must last offline: a mirror rebuild keeps
    /// the lyrics and their search index.
    #[test]
    fn a_mirror_rebuild_keeps_lyrics() {
        let db = Db::open_in_memory().unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "INSERT INTO lyrics_cache(server_id, track_id, source, json, fetched_at, last_used_at) VALUES ('s', 't', 'server', '{}', 0, 0);
                 INSERT INTO lyrics_search(server_id, track_id, source, body, lines) VALUES ('s', 't', 'server', 'la la', '[]');",
            )?;
            drop_mirror_tables(c)?;
            Ok(())
        })
        .unwrap();
        let (cached, found): (i64, i64) = db
            .with_conn(|c| {
                Ok((
                    c.query_row("SELECT count(*) FROM lyrics_cache", [], |r| r.get(0))?,
                    c.query_row(
                        "SELECT count(*) FROM lyrics_search_fts WHERE lyrics_search_fts MATCH 'la'",
                        [],
                        |r| r.get(0),
                    )?,
                ))
            })
            .unwrap();
        assert_eq!((cached, found), (1, 1));
        assert!(!MIRROR_TABLES.contains(&"lyrics_cache"));
    }

    #[test]
    fn failed_migration_rebuilds_mirror_and_keeps_durable_rows() {
        // A pre-existing *incompatible* mirror table makes the schema migration fail on first try
        // (CREATE INDEX on a missing column); the mirror is dropped and the migration re-applied.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hocket.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE tracks(id TEXT PRIMARY KEY, server_id TEXT);
                 CREATE TABLE saved_state(key TEXT PRIMARY KEY, json TEXT NOT NULL, updated_at REAL NOT NULL);
                 INSERT INTO saved_state VALUES ('session', '{\"x\":1}', 0);",
            )
            .unwrap();
        }
        let db = Db::open(&path, &dir.path().join("backups")).unwrap();
        assert!(db.open_report().mirror_rebuilt);
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let v: serde_json::Value = db.saved_state_get("session").unwrap().unwrap();
        assert_eq!(v["x"], 1, "durable rows survive a mirror rebuild");
        // the rebuilt tracks table has the full column set
        db.with_conn(|c| {
            c.execute(
                "INSERT INTO tracks(id, server_id, title) VALUES ('t', 's', 'x')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn saved_state_roundtrip_and_keys() {
        let db = Db::open_in_memory().unwrap();
        db.saved_state_set("lyricsOffset:a", &5, &WallClock)
            .unwrap();
        db.saved_state_set("lyricsOffset:b", &-3, &WallClock)
            .unwrap();
        db.saved_state_set("other", &1, &WallClock).unwrap();
        assert_eq!(
            db.saved_state_keys("lyricsOffset:").unwrap(),
            vec!["lyricsOffset:a", "lyricsOffset:b"]
        );
        assert_eq!(
            db.saved_state_get::<i32>("lyricsOffset:b").unwrap(),
            Some(-3)
        );
        assert!(db.saved_state_delete("other").unwrap());
        assert!(!db.saved_state_delete("other").unwrap());
        assert_eq!(db.saved_state_get::<i32>("other").unwrap(), None);
    }

    #[test]
    fn with_tx_rolls_back_on_error() {
        let db = Db::open_in_memory().unwrap();
        let r: DbResult<()> = db.with_tx(|tx| {
            tx.execute("INSERT INTO saved_state VALUES ('a', '1', 0)", [])?;
            Err(DbError::Other("boom".into()))
        });
        assert!(r.is_err());
        assert_eq!(db.saved_state_get_raw("a").unwrap(), None);
    }

    /// The plan SQLite picks for `sql` (one detail line per step).
    fn plan(db: &Db, sql: &str) -> Vec<String> {
        db.with_conn(|c| {
            let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let rows = st.query_map([], |r| r.get::<_, String>(3))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .unwrap()
    }

    #[test]
    fn lookups_by_bare_id_use_an_index() {
        use queries::TRACK_COLUMNS;
        let db = Db::open_in_memory().unwrap();
        // As `Db::track`: by id.
        let track = plan(
            &db,
            &format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE id = 'x' LIMIT 1"),
        );
        assert!(
            track
                .iter()
                .any(|l| l.contains("USING INDEX idx_tracks_id")),
            "{track:?}"
        );
        // As albums_by_ids / artists_by_ids, set_loved / set_rating and the outbox.
        for (table, index) in [
            ("tracks", "idx_tracks_id"),
            ("albums", "idx_albums_id"),
            ("artists", "idx_artists_id"),
        ] {
            let p = plan(&db, &format!("SELECT * FROM {table} WHERE id = 'x'"));
            assert!(p.iter().any(|l| l.contains(index)), "{table}: {p:?}");
            assert!(!p.iter().any(|l| l.starts_with("SCAN")), "{table}: {p:?}");
        }
    }
}
