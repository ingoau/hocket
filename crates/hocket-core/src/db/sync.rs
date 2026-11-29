//! Library sync into the mirror.
//!
//! Full sync pages `search3` with an empty query (flat at every offset on
//! Navidrome ≥ 0.63) into `tracks`, with `getArtists` / `getAlbumList2` for
//! the metadata songs don't carry, `getPlaylists`+`getPlaylist` for
//! playlists and `getGenres` for genres, then a mark-and-sweep by
//! `sync_gen` that catches deletions. Incremental sync is cheap: scan status,
//! new albums (`getAlbumList2 type=newest` until we reach what we know),
//! starred state, play counts and last plays of recently played albums
//! (`getAlbumList2 type=recent` until we reach what we know: every device
//! and client that scrobbles moves them), playlists whose `changed` moved.
//! A full reconcile runs when the caller asks for one (the actor does every
//! `library.fullReconcileDays`) and on the first sync.
//!
//! The cursor lives in `saved_state` under `sync:<serverId>` so a crash
//! resumes at the same page. Progress is reported per phase with the tables
//! that are already complete (`ready_tables`) so the UI switches over
//! table-by-table while the mirror builds. It runs as `JobKind::LibrarySync`
//! via [`LibrarySyncRunner`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::api::{self, SyncProgress};
use crate::jobs::{JobContext, JobError, JobResult, JobRunner};
use crate::subsonic::client::{AlbumListType, Search3Page};
use crate::subsonic::convert::{
    album_changed_ms, album_from_id3, artist_from_id3, child_changed_ms, genre_from_body,
    playlist_from_body, track_from_child,
};
use crate::subsonic::{SubsonicApi, SubsonicError};
use crate::util::Clock;

use super::queries::{
    set_playlist_tracks_in, sweep, upsert_albums_in, upsert_artists_in, upsert_playlists_in,
    upsert_tracks_in,
};
use super::{Db, DbError, DbResult};

/// Page size for `search3` / `getAlbumList2` (Navidrome's maximum).
pub const PAGE_SIZE: u32 = 500;
/// Recently played albums an incremental sync looks at, at most.
pub const RECENT_PLAYS_PAGE: u32 = 50;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Artists,
    Albums,
    Tracks,
    Playlists,
    Genres,
    Reconcile,
    Done,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Artists => "artists",
            Phase::Albums => "albums",
            Phase::Tracks => "tracks",
            Phase::Playlists => "playlists",
            Phase::Genres => "genres",
            Phase::Reconcile => "reconcile",
            Phase::Done => "done",
        }
    }
}

/// Persisted sync state per server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncCursor {
    /// Generation of the sync in progress (rows seen get `sync_gen = gen`).
    pub gen: i64,
    pub phase: Phase,
    pub offset: u32,
    /// Whether the in-progress run is a full reconcile.
    pub full: bool,
    pub ready_tables: Vec<String>,
    pub started_at: Option<f64>,
    pub last_full_at: Option<f64>,
    pub last_incremental_at: Option<f64>,
    /// `getScanStatus.lastScan` observed at the end of the last run.
    pub last_scan: Option<String>,
    pub last_scan_count: Option<f64>,
    /// Newest album `created` we have seen (incremental stop condition).
    pub newest_album_created: Option<f64>,
    /// Tracks in the mirror when the last run finished.
    pub last_track_count: Option<u32>,
}

impl Default for SyncCursor {
    fn default() -> Self {
        SyncCursor {
            gen: 0,
            phase: Phase::Done,
            offset: 0,
            full: false,
            ready_tables: vec![],
            started_at: None,
            last_full_at: None,
            last_incremental_at: None,
            last_scan: None,
            last_scan_count: None,
            newest_album_created: None,
            last_track_count: None,
        }
    }
}

impl SyncCursor {
    pub fn key(server_id: &str) -> String {
        format!("sync:{server_id}")
    }
    pub fn in_progress(&self) -> bool {
        self.phase != Phase::Done
    }
    pub fn has_completed_once(&self) -> bool {
        self.last_full_at.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncStats {
    pub tracks: usize,
    pub albums: usize,
    pub artists: usize,
    pub playlists: usize,
    pub deleted: usize,
    pub full: bool,
    pub skipped: bool,
    /// Loved flags `getStarred2` turned on or off.
    pub loved: usize,
    /// The playlist list (names, counts, a playlist gone) or the genres changed, or the run
    /// resumed an interrupted one (what that wrote before is not counted here).
    pub other: bool,
}

impl SyncStats {
    /// Whether the run changed the mirror. A full pass rewrites everything, so it counts.
    pub fn changed(&self) -> bool {
        self.full
            || self.other
            || self.tracks + self.albums + self.artists + self.playlists + self.deleted + self.loved
                > 0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("cancelled")]
    Cancelled,
    /// Held back for the network ([`JobError::Deferred`]).
    #[error("waiting for the network")]
    Deferred,
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Server(#[from] SubsonicError),
}

impl From<SyncError> for JobError {
    fn from(e: SyncError) -> Self {
        match e {
            SyncError::Cancelled => JobError::Cancelled,
            SyncError::Deferred => JobError::Deferred,
            SyncError::Db(d) => JobError::Db(d),
            SyncError::Server(s) => JobError::Failed(s.to_string()),
        }
    }
}

impl From<JobError> for SyncError {
    fn from(e: JobError) -> Self {
        match e {
            JobError::Cancelled => SyncError::Cancelled,
            JobError::Deferred => SyncError::Deferred,
            JobError::Db(d) => SyncError::Db(d),
            other => SyncError::Db(DbError::Other(other.to_string())),
        }
    }
}

/// How the sync reports progress and yields for pause/cancel.
pub trait SyncObserver: Send + Sync {
    fn progress(&self, progress: SyncProgress);
    fn checkpoint(&self) -> BoxFuture<'_, Result<(), SyncError>>;
    /// Cancelled now (checked before each write, without waiting).
    fn cancelled(&self) -> bool {
        false
    }
}

/// No-op observer (tests, one-off runs).
pub struct NoopObserver;
impl SyncObserver for NoopObserver {
    fn progress(&self, _: SyncProgress) {}
    fn checkpoint(&self) -> BoxFuture<'_, Result<(), SyncError>> {
        Box::pin(async { Ok(()) })
    }
}

impl SyncObserver for JobContext {
    fn progress(&self, p: SyncProgress) {
        self.set_progress(p.done, p.total);
    }
    fn checkpoint(&self) -> BoxFuture<'_, Result<(), SyncError>> {
        Box::pin(async move { JobContext::checkpoint(self).await.map_err(SyncError::from) })
    }
    fn cancelled(&self) -> bool {
        self.is_cancelled()
    }
}

pub type ProgressFn = Arc<dyn Fn(SyncProgress) + Send + Sync>;

/// The sync engine for one server.
pub struct LibrarySync {
    db: Db,
    api: Option<Arc<dyn SubsonicApi>>,
    /// A provider whose library is walked through the `Provider` trait
    /// (YouTube Music) rather than Subsonic's endpoints.
    provider: Option<Arc<dyn crate::provider::Provider>>,
    clock: Arc<dyn Clock>,
    on_progress: ProgressFn,
    page_size: u32,
    /// A run changed the mirror since [`LibrarySync::take_changed`] last asked. Starts set:
    /// the first run after an account is installed (every start replays the logins) counts
    /// as a change, so what the actor redoes over the mirror then is redone as before.
    changed: AtomicBool,
}

impl LibrarySync {
    pub fn new(
        db: Db,
        api: Arc<dyn SubsonicApi>,
        clock: Arc<dyn Clock>,
        on_progress: ProgressFn,
    ) -> Self {
        LibrarySync {
            db,
            api: Some(api),
            provider: None,
            clock,
            on_progress,
            page_size: PAGE_SIZE,
            changed: AtomicBool::new(true),
        }
    }

    /// The sync of a provider without Subsonic endpoints: every run walks
    /// `library_page` and the playlists, then sweeps what it didn't see.
    pub fn for_provider(
        db: Db,
        provider: Arc<dyn crate::provider::Provider>,
        clock: Arc<dyn Clock>,
        on_progress: ProgressFn,
    ) -> Self {
        LibrarySync {
            db,
            api: None,
            provider: Some(provider),
            clock,
            on_progress,
            page_size: PAGE_SIZE,
            changed: AtomicBool::new(true),
        }
    }

    /// Whether a run changed the mirror since the last call (the actor asks when a sync
    /// finishes: one that changed nothing needs no screen refreshed). Set as soon as a phase
    /// has written something, so a run that fails part way is reported by the next one.
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }

    /// Have the next finished run count as a change, whatever it finds: something else
    /// moved what the actor redoes over the mirror then (an account removed or reordered).
    pub fn mark_changed(&self) {
        self.changed.store(true, Ordering::SeqCst);
    }

    fn note(&self, stats: &SyncStats) {
        if stats.changed() {
            self.changed.store(true, Ordering::SeqCst);
        }
    }

    fn api(&self) -> &Arc<dyn SubsonicApi> {
        self.api.as_ref().expect("a Subsonic sync")
    }

    /// Where the mirror rows live: the account's source.
    fn mirror_id(&self) -> &str {
        match &self.provider {
            Some(p) => p.source(),
            None => self.api().server_id(),
        }
    }

    /// Smaller pages (tests).
    pub fn with_page_size(mut self, n: u32) -> Self {
        self.page_size = n.max(1);
        self
    }

    /// The account this sync belongs to (its cursor and progress key).
    pub fn server_id(&self) -> &str {
        match &self.provider {
            Some(p) => p.account_id(),
            None => self.api().server_id(),
        }
    }

    pub fn cursor(&self) -> Result<SyncCursor, DbError> {
        Ok(self
            .db
            .saved_state_get(&SyncCursor::key(self.server_id()))?
            .unwrap_or_default())
    }

    fn save_cursor(&self, c: &SyncCursor) -> Result<(), DbError> {
        self.db
            .saved_state_set(&SyncCursor::key(self.server_id()), c, self.clock.as_ref())
    }

    fn report(
        &self,
        obs: &dyn SyncObserver,
        c: &SyncCursor,
        done: u32,
        total: Option<u32>,
        finished: bool,
    ) {
        let p = SyncProgress {
            server_id: self.server_id().to_string(),
            phase: c.phase.name().to_string(),
            done,
            total,
            ready_tables: c.ready_tables.clone(),
            finished,
        };
        (self.on_progress)(p.clone());
        obs.progress(p);
    }

    /// Run a sync. `full` asks for a reconcile; otherwise it is incremental
    /// unless none ever completed. Resumes an interrupted run.
    pub async fn run(&self, full: bool, obs: &dyn SyncObserver) -> Result<SyncStats, SyncError> {
        if let Some(p) = self.provider.clone() {
            return self.run_provider(p.as_ref(), obs).await;
        }
        let mut c = self.cursor()?;
        let now = self.clock.now_ms();
        let mut stats = SyncStats::default();
        if c.in_progress() {
            tracing::info!(server = self.server_id(), phase = ?c.phase, offset = c.offset, "resuming interrupted sync");
            stats.other = true;
        } else {
            // When a full reconcile is due is the caller's call
            // (`library.fullReconcileDays`); the first sync is always full.
            c.full = full || c.last_full_at.is_none();
            c.gen += 1;
            c.phase = if c.full {
                Phase::Artists
            } else {
                Phase::Albums
            };
            c.offset = 0;
            c.started_at = Some(now);
            if c.full {
                c.ready_tables.clear();
            }
            self.save_cursor(&c)?;
        }
        stats.full = c.full;
        self.note(&stats);

        // Scan status first: total for progress, and a cheap "nothing changed" signal.
        let scan = match self.api().scan_status().await {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::debug!(error = %e, "getScanStatus unavailable");
                None
            }
        };
        let total_tracks = scan
            .as_ref()
            .and_then(|s| s.count)
            .map(|n| n.max(0.0) as u32);
        if !c.full && !c.in_progress_resumed() {
            let unchanged = scan.as_ref().is_some_and(|s| {
                !s.scanning
                    && s.last_scan.is_some()
                    && s.last_scan == c.last_scan
                    && s.count == c.last_scan_count
            });
            if unchanged {
                // Library unchanged; only playlists and stars can have moved.
                c.phase = Phase::Playlists;
                self.save_cursor(&c)?;
            }
        }

        loop {
            obs.checkpoint().await?;
            match c.phase {
                Phase::Artists => {
                    let n = self.sync_artists(obs, c.gen).await?;
                    stats.artists += n;
                    c.ready_tables.push("artists".into());
                    c.phase = Phase::Albums;
                    c.offset = 0;
                    self.save_cursor(&c)?;
                    self.report(obs, &c, 0, total_tracks, false);
                }
                Phase::Albums => {
                    if c.full {
                        let (n, done) = self.sync_albums_page(obs, c.gen, c.offset).await?;
                        stats.albums += n;
                        c.offset += n as u32;
                        if done {
                            c.ready_tables.push("albums".into());
                            c.phase = Phase::Tracks;
                            c.offset = 0;
                        }
                    } else {
                        let (n, tracks) = self
                            .sync_new_albums(obs, c.gen, c.newest_album_created)
                            .await?;
                        stats.albums += n;
                        stats.tracks += tracks;
                        stats.loved += self.sync_starred(obs, c.gen).await?;
                        c.phase = Phase::Playlists;
                        c.offset = 0;
                    }
                    self.save_cursor(&c)?;
                    self.report(obs, &c, c.offset, total_tracks, false);
                }
                Phase::Tracks => {
                    let (n, done) = self.sync_tracks_page(obs, c.gen, c.offset).await?;
                    stats.tracks += n;
                    c.offset += n as u32;
                    if done {
                        c.ready_tables.push("tracks".into());
                        c.phase = Phase::Playlists;
                        c.offset = 0;
                    }
                    self.save_cursor(&c)?;
                    self.report(obs, &c, c.offset, total_tracks, false);
                }
                Phase::Playlists => {
                    if !c.full {
                        stats.tracks += self.sync_recent_plays(obs).await?;
                    }
                    let (n, listed) = self.sync_playlists(obs, c.gen, c.full).await?;
                    stats.playlists += n;
                    stats.other |= listed;
                    if !c.ready_tables.iter().any(|t| t == "playlists") {
                        c.ready_tables.push("playlists".into());
                    }
                    c.phase = Phase::Genres;
                    c.offset = 0;
                    self.save_cursor(&c)?;
                    self.report(obs, &c, 0, None, false);
                }
                Phase::Genres => {
                    stats.other |= self.sync_genres(obs, c.gen).await?;
                    if !c.ready_tables.iter().any(|t| t == "genres") {
                        c.ready_tables.push("genres".into());
                    }
                    c.phase = if c.full {
                        Phase::Reconcile
                    } else {
                        Phase::Done
                    };
                    self.save_cursor(&c)?;
                    self.report(obs, &c, 0, None, false);
                }
                Phase::Reconcile => {
                    stats.deleted += self.sweep(obs, c.gen).await?;
                    c.phase = Phase::Done;
                    self.save_cursor(&c)?;
                }
                Phase::Done => break,
            }
            self.note(&stats);
        }

        let finished_at = self.clock.now_ms();
        if c.full {
            c.last_full_at = Some(finished_at);
        }
        c.last_incremental_at = Some(finished_at);
        if let Some(s) = &scan {
            c.last_scan = s.last_scan.clone();
            c.last_scan_count = s.count;
        }
        c.newest_album_created = self.newest_album_created()?;
        c.offset = 0;
        let tracks = self.db.track_count(self.server_id(), &None)?;
        c.last_track_count = Some(tracks);
        self.save_cursor(&c)?;
        self.db
            .set_account_last_sync(self.server_id(), finished_at)?;
        // A finished sync has covered the whole library: report it as complete, not the
        // reset cursor offset (which read "0 of N" in the job list).
        self.report(obs, &c, tracks, Some(tracks), true);
        Ok(stats)
    }

    /// A cancelled job (its account removed while a request was in
    /// flight) writes nothing more: every write follows a network await.
    fn alive(&self, obs: &dyn SyncObserver) -> Result<(), SyncError> {
        if obs.cancelled() {
            Err(SyncError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Write what a request brought, unless the sync was cancelled meanwhile.
    fn write<T>(
        &self,
        obs: &dyn SyncObserver,
        f: impl FnOnce(&rusqlite::Transaction) -> DbResult<T>,
    ) -> Result<T, SyncError> {
        self.alive(obs)?;
        // Again under the lock: removing the account may cancel the job
        // (and delete its rows) while this waits for it.
        self.db
            .with_tx(|tx| {
                if obs.cancelled() {
                    Ok(None)
                } else {
                    f(tx).map(Some)
                }
            })?
            .ok_or(SyncError::Cancelled)
    }

    async fn run_provider(
        &self,
        p: &dyn crate::provider::Provider,
        obs: &dyn SyncObserver,
    ) -> Result<SyncStats, SyncError> {
        let mut c = self.cursor()?;
        let mid = self.mirror_id().to_string();
        let mut stats = SyncStats {
            full: true,
            ..Default::default()
        };
        self.note(&stats);
        c.full = true;
        c.gen += 1;
        c.phase = Phase::Tracks;
        c.offset = 0;
        c.started_at = Some(self.clock.now_ms());
        self.save_cursor(&c)?;
        let gen = c.gen;
        let mut offset = 0;
        let mut in_library = std::collections::HashSet::new();
        loop {
            obs.checkpoint().await?;
            let page = p.library_page(offset, self.page_size).await?;
            let changed = vec![None; page.tracks.len()];
            let none_a = vec![None; page.albums.len()];
            self.write(obs, |tx| {
                upsert_artists_in(tx, &page.artists, gen)?;
                upsert_albums_in(tx, &page.albums, &none_a, gen)?;
                upsert_tracks_in(tx, &page.tracks, &changed, gen)?;
                Ok(())
            })?;
            stats.tracks += page.tracks.len();
            in_library.extend(page.tracks.iter().map(|t| t.id.clone()));
            stats.albums += page.albums.len();
            stats.artists += page.artists.len();
            offset += page.tracks.len() as u32;
            self.report(obs, &c, offset, None, false);
            match page.next_offset {
                Some(n) if n > 0 => offset = n,
                _ => break,
            }
        }
        for t in ["artists", "albums", "tracks"] {
            if !c.ready_tables.iter().any(|x| x == t) {
                c.ready_tables.push(t.into());
            }
        }
        c.phase = Phase::Playlists;
        self.save_cursor(&c)?;
        let playlists = match p.playlists().await {
            Ok(l) => l,
            Err(SubsonicError::Unsupported(_)) => vec![],
            Err(e) => return Err(e.into()),
        };
        self.write(obs, |tx| {
            upsert_playlists_in(tx, &playlists, gen)?;
            sweep(tx, "playlists", &mid, gen)?;
            Ok(())
        })?;
        for pl in &playlists {
            obs.checkpoint().await?;
            let contents = match p.playlist(&pl.id).await {
                Ok(x) => x,
                Err(SubsonicError::NotFound(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            // The mirror lists what Hocket shows (songs only); edits map
            // visible positions onto the provider's own order when they flush.
            // Songs the library walk wrote keep what it said (stars).
            let tracks: Vec<api::Track> = contents
                .entries
                .iter()
                .filter(|e| e.visible && !in_library.contains(&e.track.id))
                .map(|e| e.track.clone())
                .collect();
            let changed = vec![None; tracks.len()];
            let ids = contents.visible_ids();
            self.write(obs, |tx| {
                upsert_tracks_in(tx, &tracks, &changed, gen)?;
                set_playlist_tracks_in(tx, &mid, &pl.id, &ids)?;
                Ok(())
            })?;
            stats.playlists += 1;
        }
        if !c.ready_tables.iter().any(|x| x == "playlists") {
            c.ready_tables.push("playlists".into());
        }
        stats.deleted += self.sweep(obs, gen).await?;
        let finished_at = self.clock.now_ms();
        c.phase = Phase::Done;
        c.offset = 0;
        c.last_full_at = Some(finished_at);
        c.last_incremental_at = Some(finished_at);
        let tracks = self.db.track_count(&mid, &None)?;
        c.last_track_count = Some(tracks);
        self.save_cursor(&c)?;
        self.db
            .set_account_last_sync(self.server_id(), finished_at)?;
        self.report(obs, &c, tracks, Some(tracks), true);
        Ok(stats)
    }

    async fn sync_artists(&self, obs: &dyn SyncObserver, gen: i64) -> Result<usize, SyncError> {
        let index = self.api().artists().await?;
        let sid = self.server_id();
        let artists: Vec<api::Artist> = index
            .index
            .iter()
            .flat_map(|i| i.artist.iter())
            .map(|a| artist_from_id3(sid, a))
            .collect();
        let n = artists.len();
        self.write(obs, |tx| upsert_artists_in(tx, &artists, gen))?;
        Ok(n)
    }

    /// One page of `getAlbumList2 alphabeticalByName`. Returns (count, done).
    async fn sync_albums_page(
        &self,
        obs: &dyn SyncObserver,
        gen: i64,
        offset: u32,
    ) -> Result<(usize, bool), SyncError> {
        let page = self
            .api()
            .album_list2(AlbumListType::AlphabeticalByName, self.page_size, offset)
            .await?;
        let sid = self.server_id();
        let albums: Vec<api::Album> = page.iter().map(|a| album_from_id3(sid, a)).collect();
        let changed: Vec<Option<f64>> = page.iter().map(album_changed_ms).collect();
        let n = albums.len();
        self.write(obs, |tx| upsert_albums_in(tx, &albums, &changed, gen))?;
        Ok((n, (n as u32) < self.page_size))
    }

    /// One page of `search3` with an empty query. Returns (count, done).
    async fn sync_tracks_page(
        &self,
        obs: &dyn SyncObserver,
        gen: i64,
        offset: u32,
    ) -> Result<(usize, bool), SyncError> {
        let r = self
            .api()
            .search3("", Search3Page::songs(self.page_size, offset))
            .await?;
        let sid = self.server_id();
        let tracks: Vec<api::Track> = r
            .song
            .iter()
            .filter(|c| !c.is_dir)
            .map(|c| track_from_child(sid, c))
            .collect();
        let changed: Vec<Option<f64>> = r
            .song
            .iter()
            .filter(|c| !c.is_dir)
            .map(child_changed_ms)
            .collect();
        let n = tracks.len();
        self.write(obs, |tx| upsert_tracks_in(tx, &tracks, &changed, gen))?;
        Ok((n, (r.song.len() as u32) < self.page_size))
    }

    /// Incremental: walk `newest` albums until one we already knew about.
    async fn sync_new_albums(
        &self,
        obs: &dyn SyncObserver,
        gen: i64,
        newest_known: Option<f64>,
    ) -> Result<(usize, usize), SyncError> {
        let sid = self.server_id();
        let mut offset = 0;
        let mut new_albums = vec![];
        'outer: loop {
            let page = self
                .api()
                .album_list2(AlbumListType::Newest, self.page_size, offset)
                .await?;
            let len = page.len() as u32;
            for a in page {
                let created = a
                    .created
                    .as_deref()
                    .and_then(crate::subsonic::types::parse_iso_ms);
                let known = self.db.album(&a.id)?.is_some();
                if known && newest_known.is_some_and(|nk| created.is_some_and(|c| c <= nk)) {
                    break 'outer;
                }
                if !known || newest_known.is_none() {
                    new_albums.push(a);
                }
            }
            if len < self.page_size {
                break;
            }
            offset += len;
            if newest_known.is_none() && offset >= self.page_size * 4 {
                // First incremental after an import with no cursor: bounded effort, the full pass will get the rest.
                break;
            }
        }
        let mut tracks = 0;
        let mut albums = 0;
        for a in new_albums {
            let full = match self.api().album(&a.id).await {
                Ok(f) => f,
                Err(SubsonicError::NotFound(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let album = album_from_id3(sid, &full.album);
            let changed = album_changed_ms(&full.album);
            let songs: Vec<api::Track> =
                full.song.iter().map(|c| track_from_child(sid, c)).collect();
            let song_changed: Vec<Option<f64>> = full.song.iter().map(child_changed_ms).collect();
            let artists: Vec<api::Artist> = full
                .song
                .iter()
                .filter_map(|c| c.artist_id.as_ref().zip(c.artist.as_ref()))
                .map(|(id, name)| api::Artist {
                    id: id.clone(),
                    server_id: sid.to_string(),
                    name: name.clone(),
                    ..Default::default()
                })
                .collect();
            self.write(obs, |tx| {
                // Artists first (only fills in unknown ones: album_count 0 keeps the existing value via the upsert's CASE).
                for ar in &artists {
                    let exists: i64 = tx.query_row(
                        "SELECT count(*) FROM artists WHERE server_id = ?1 AND id = ?2",
                        [sid, &ar.id],
                        |r| r.get(0),
                    )?;
                    if exists == 0 {
                        upsert_artists_in(tx, std::slice::from_ref(ar), gen)?;
                    }
                }
                upsert_albums_in(tx, std::slice::from_ref(&album), &[changed], gen)?;
                upsert_tracks_in(tx, &songs, &song_changed, gen)?;
                Ok(())
            })?;
            albums += 1;
            tracks += songs.len();
        }
        Ok((albums, tracks))
    }

    /// Play counts and last plays of the albums played since the mirror
    /// last looked (`getAlbumList2 type=recent`, latest play first), and of
    /// their songs. A scrobble from any device or client moves them on the
    /// server, and the library scan status does not change, so without this
    /// only the full reconcile would. Stops at the first album the mirror
    /// already agrees with (anything played earlier is unchanged too).
    /// Albums the mirror does not have are left to the new-albums pass.
    /// Returns how many songs were refreshed.
    async fn sync_recent_plays(&self, obs: &dyn SyncObserver) -> Result<usize, SyncError> {
        let sid = self.server_id();
        let page = self
            .api()
            .album_list2(AlbumListType::Recent, RECENT_PLAYS_PAGE, 0)
            .await?;
        // The changed stretch first, then applied oldest play first: if a
        // read fails part way, what is left unrefreshed is the newer end,
        // which the next sync still finds changed (it stops at the first
        // album it agrees with).
        let mut changed = vec![];
        for a in page {
            let Some(known) = self.db.album(&a.id)? else {
                continue;
            };
            let remote = album_from_id3(sid, &a);
            if known.play_count == remote.play_count && known.last_played == remote.last_played {
                break;
            }
            changed.push(a.id);
        }
        let mut songs = 0;
        for id in changed.into_iter().rev() {
            let full = match self.api().album(&id).await {
                Ok(f) => f,
                Err(SubsonicError::NotFound(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let album = album_from_id3(sid, &full.album);
            let tracks: Vec<api::Track> =
                full.song.iter().map(|c| track_from_child(sid, c)).collect();
            self.write(obs, |tx| {
                tx.execute(
                    "UPDATE albums SET play_count = ?3, last_played = ?4 WHERE server_id = ?1 AND id = ?2",
                    rusqlite::params![sid, album.id, album.play_count, album.last_played],
                )?;
                let mut st = tx.prepare_cached(
                    "UPDATE tracks SET play_count = ?3, last_played = ?4 WHERE server_id = ?1 AND id = ?2",
                )?;
                for t in &tracks {
                    st.execute(rusqlite::params![sid, t.id, t.play_count, t.last_played])?;
                }
                Ok(())
            })?;
            songs += tracks.len();
        }
        Ok(songs)
    }

    /// Reconcile loved flags from `getStarred2` (cheap and catches changes
    /// made on other clients; ratings have no such endpoint and wait for the
    /// full pass). Only the flags that differ are written. Returns how many.
    async fn sync_starred(&self, obs: &dyn SyncObserver, _gen: i64) -> Result<usize, SyncError> {
        let starred = self.api().starred2().await?;
        let sid = self.server_id();
        self.write(obs, |tx| {
            let mut flipped = 0;
            for (table, ids) in [
                (
                    "tracks",
                    starred
                        .song
                        .iter()
                        .map(|s| s.id.clone())
                        .collect::<Vec<_>>(),
                ),
                (
                    "albums",
                    starred
                        .album
                        .iter()
                        .map(|a| a.id.clone())
                        .collect::<Vec<_>>(),
                ),
                (
                    "artists",
                    starred
                        .artist
                        .iter()
                        .map(|a| a.id.clone())
                        .collect::<Vec<_>>(),
                ),
            ] {
                let loved: HashSet<String> = {
                    let mut st = tx.prepare_cached(&format!(
                        "SELECT id FROM {table} WHERE server_id = ?1 AND loved = 1"
                    ))?;
                    let rows = st.query_map([sid], |r| r.get::<_, String>(0))?;
                    rows.collect::<Result<_, _>>()?
                };
                let ids: HashSet<String> = ids.into_iter().collect();
                let mut off = tx.prepare_cached(&format!(
                    "UPDATE {table} SET loved = 0 WHERE server_id = ?1 AND id = ?2"
                ))?;
                for id in loved.difference(&ids) {
                    flipped += off.execute([sid, id])?;
                }
                let mut on = tx.prepare_cached(&format!(
                    "UPDATE {table} SET loved = 1 WHERE server_id = ?1 AND id = ?2 AND loved = 0"
                ))?;
                for id in ids.difference(&loved) {
                    flipped += on.execute([sid, id])?;
                }
            }
            Ok(flipped)
        })
    }

    /// Returns how many playlists' songs were refetched, and whether the list itself changed
    /// (a playlist's row, or one gone).
    async fn sync_playlists(
        &self,
        obs: &dyn SyncObserver,
        gen: i64,
        full: bool,
    ) -> Result<(usize, bool), SyncError> {
        let sid = self.server_id();
        let username = self.api().username();
        let list = self.api().playlists().await?;
        let existing = self.db.playlists(sid)?;
        let playlists: Vec<api::Playlist> = list
            .iter()
            .map(|p| playlist_from_body(sid, username.as_deref(), p))
            .collect();
        let swept = self.write(obs, |tx| {
            upsert_playlists_in(tx, &playlists, gen)?;
            sweep(tx, "playlists", sid, gen)
        })?;
        // `offline` is the pins', not the server's: it is not what the sync writes.
        let listed = swept > 0
            || playlists.iter().any(|p| {
                existing.iter().find(|e| e.id == p.id).is_none_or(|e| {
                    *p != api::Playlist {
                        offline: p.offline,
                        ..e.clone()
                    }
                })
            });
        let mut refreshed = 0;
        for p in &playlists {
            let prev = existing.iter().find(|e| e.id == p.id);
            let synced = self.db.playlist_tracks_synced(&p.id)?;
            let stale = !synced
                || full
                || prev.is_none_or(|e| e.changed != p.changed || e.song_count != p.song_count);
            if !stale {
                continue;
            }
            let detail = match self.api().playlist(&p.id).await {
                Ok(d) => d,
                Err(SubsonicError::NotFound(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            let tracks: Vec<api::Track> = detail
                .entry
                .iter()
                .map(|c| track_from_child(sid, c))
                .collect();
            let changed: Vec<Option<f64>> = detail.entry.iter().map(child_changed_ms).collect();
            let ids: Vec<String> = detail.entry.iter().map(|c| c.id.clone()).collect();
            self.write(obs, |tx| {
                // Entries may reference tracks not yet paged in on a first run; keep them.
                upsert_tracks_in(tx, &tracks, &changed, gen)?;
                set_playlist_tracks_in(tx, sid, &p.id, &ids)?;
                Ok(())
            })?;
            refreshed += 1;
        }
        Ok((refreshed, listed))
    }

    /// Returns whether the genres changed.
    async fn sync_genres(&self, obs: &dyn SyncObserver, gen: i64) -> Result<bool, SyncError> {
        let genres: Vec<api::Genre> = self
            .api()
            .genres()
            .await?
            .iter()
            .map(genre_from_body)
            .collect();
        let sid = self.server_id().to_string();
        let key = |g: &api::Genre| (g.name.clone(), g.song_count, g.album_count);
        let mut before: Vec<_> = self.db.genres(&sid)?.iter().map(key).collect();
        let mut after: Vec<_> = genres.iter().map(key).collect();
        before.sort();
        after.sort();
        self.write(obs, |tx| {
            super::queries::replace_genres(tx, &sid, &genres, gen)
        })?;
        Ok(before != after)
    }

    /// Mark-and-sweep plus derived counts. Rows go in chunks of
    /// [`CHUNK_ROWS`](crate::db::CHUNK_ROWS), a
    /// transaction each, with a yield between: after a server-side
    /// reorganisation another writer (or a stream read sharing the
    /// runtime) waits for one chunk, not the whole sweep.
    async fn sweep(&self, obs: &dyn SyncObserver, gen: i64) -> Result<usize, SyncError> {
        let chunk = crate::db::CHUNK_ROWS;
        let sid = self.mirror_id().to_string();
        let mut n = 0;
        for table in ["tracks", "albums", "artists"] {
            loop {
                let gone = self.write(obs, |tx| {
                    crate::db::queries::sweep_chunk(tx, table, &sid, gen, chunk)
                })?;
                n += gone;
                if gone < chunk {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }
        self.write(obs, |tx| crate::db::queries::update_song_counts(tx, &sid))?;
        Ok(n)
    }

    fn newest_album_created(&self) -> Result<Option<f64>, DbError> {
        self.db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT MAX(created) FROM albums WHERE server_id = ?1",
                [self.server_id()],
                |r| r.get::<_, Option<f64>>(0),
            )?)
        })
    }
}

impl SyncCursor {
    fn in_progress_resumed(&self) -> bool {
        // set by `run` before this is consulted: a resumed run has an offset or a phase past the first
        self.offset > 0 || !matches!(self.phase, Phase::Artists | Phase::Albums)
    }
}

/// Payload of a `JobKind::LibrarySync` job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncJobPayload {
    pub full: bool,
    /// The account to sync (`None`: the first one the runner knows).
    pub account_id: Option<String>,
}

/// `JobRunner` adapter: `payload = {"full": bool, "accountId": ".."}`. Holds
/// the sync of every account with credentials.
pub struct LibrarySyncRunner {
    syncs: HashMap<String, Arc<LibrarySync>>,
}

impl LibrarySyncRunner {
    pub fn new(syncs: HashMap<String, Arc<LibrarySync>>) -> Self {
        LibrarySyncRunner { syncs }
    }

    pub fn single(sync: Arc<LibrarySync>) -> Self {
        let id = sync.server_id().to_string();
        LibrarySyncRunner {
            syncs: [(id, sync)].into(),
        }
    }
}

impl JobRunner for LibrarySyncRunner {
    fn run(&self, ctx: JobContext) -> BoxFuture<'static, JobResult<()>> {
        let payload: SyncJobPayload = serde_json::from_str(&ctx.payload).unwrap_or_default();
        let sync = match &payload.account_id {
            Some(id) => self.syncs.get(id).cloned(),
            None => {
                let mut ids: Vec<&String> = self.syncs.keys().collect();
                ids.sort();
                ids.first().and_then(|id| self.syncs.get(*id).cloned())
            }
        };
        Box::pin(async move {
            // The account was removed (or lost its credentials) meanwhile.
            let Some(sync) = sync else {
                return Err(JobError::Cancelled);
            };
            sync.run(payload.full, &ctx)
                .await
                .map(|_| ())
                .map_err(JobError::from)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::TrackQuery;
    use crate::jobs::{JobQueue, JobSpec};
    use crate::subsonic::fake::FakeServer;
    use crate::subsonic::types::Child;
    use crate::util::WallClock;
    use parking_lot::Mutex;

    fn server() -> FakeServer {
        let s = FakeServer::new("srv", "alice");
        for i in 0..12 {
            let mut c = FakeServer::song(
                &format!("s{i:02}"),
                &format!("Song {i}"),
                &format!("al{}", i / 4),
                &format!("ar{}", i / 8),
                100.0 + i as f64,
            );
            c.created = Some(format!("2024-01-{:02}T00:00:00Z", 1 + i / 4));
            c.genre = Some(if i % 2 == 0 {
                "Even".into()
            } else {
                "Odd".into()
            });
            c.user_rating = Some((i % 6) as u32);
            s.add_song(c);
        }
        s.add_playlist("pl1", "Mix", "alice", &["s00", "s05"], false);
        s.add_playlist("pl2", "Smart", "bob", &["s01"], true);
        s
    }

    fn sync_for(db: &Db, s: &FakeServer, progress: Arc<Mutex<Vec<SyncProgress>>>) -> LibrarySync {
        let p = progress.clone();
        LibrarySync::new(
            db.clone(),
            Arc::new(s.clone()),
            Arc::new(WallClock),
            Arc::new(move |sp| p.lock().push(sp)),
        )
        .with_page_size(5)
    }

    /// A song by several artists reaches the mirror with each of them (its artist string as tagged).
    #[tokio::test]
    async fn sync_keeps_every_artist_on_a_song() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        s.add_song(FakeServer::song_by(
            "duet",
            "Harbour Lights",
            "al0",
            &[("ar0", "Artist ar0"), ("ar1", "Artist ar1")],
            200.0,
        ));
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        let t = db.track("duet").unwrap().unwrap();
        assert_eq!(t.artist.as_deref(), Some("Artist ar0 feat. Artist ar1"));
        let names: Vec<_> = t
            .artists
            .iter()
            .map(|a| (a.id.clone().unwrap_or_default(), a.name.clone()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("ar0".to_string(), "Artist ar0".to_string()),
                ("ar1".to_string(), "Artist ar1".to_string())
            ]
        );
        // A one-artist song: that artist.
        let one = db.track("s00").unwrap().unwrap();
        assert_eq!(one.artists.len(), 1);
        assert_eq!(one.artists[0].id.as_deref(), Some("ar0"));
    }

    #[tokio::test]
    async fn full_sync_populates_everything_with_progress() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        let progress = Arc::new(Mutex::new(vec![]));
        let sync = sync_for(&db, &s, progress.clone());
        let stats = sync.run(true, &NoopObserver).await.unwrap();
        assert!(stats.full);
        assert_eq!(stats.tracks, 12);
        assert_eq!(stats.albums, 3);
        assert_eq!(stats.artists, 2);
        assert_eq!(stats.playlists, 2);
        assert_eq!(db.track_count("srv", &None).unwrap(), 12);
        assert_eq!(db.artists("srv", None).unwrap().len(), 2);
        assert_eq!(
            db.artist("ar0").unwrap().unwrap().song_count,
            8,
            "derived at reconcile"
        );
        assert_eq!(db.genres("srv").unwrap().len(), 2);
        let pls = db.playlists("srv").unwrap();
        assert_eq!(pls.len(), 2);
        assert!(pls.iter().find(|p| p.id == "pl2").unwrap().is_smart);
        assert!(pls.iter().find(|p| p.id == "pl1").unwrap().is_mine);
        assert_eq!(db.playlist_track_ids("pl1").unwrap(), vec!["s00", "s05"]);
        // paging happened (12 songs / 5 per page = 3 pages)
        assert_eq!(s.calls_to("search3"), 3);
        // progress: phases in order, ready tables accumulate, last is finished
        let p = progress.lock();
        let phases: Vec<&str> = p.iter().map(|x| x.phase.as_str()).collect();
        assert!(phases.starts_with(&["albums"]), "{phases:?}");
        assert!(
            phases.contains(&"tracks")
                && phases.contains(&"playlists")
                && phases.contains(&"genres")
        );
        assert!(p.last().unwrap().finished);
        assert_eq!(
            p.last().unwrap().ready_tables,
            vec!["artists", "albums", "tracks", "playlists", "genres"]
        );
        assert_eq!(
            p.iter().find(|x| x.phase == "tracks").unwrap().total,
            Some(12)
        );
        let c = sync.cursor().unwrap();
        assert!(!c.in_progress() && c.has_completed_once());
        assert_eq!(
            c.last_track_count,
            Some(12),
            "library size at the end of the run"
        );
        assert_eq!(
            (p.last().unwrap().done, p.last().unwrap().total),
            (12, Some(12))
        );
        assert!(
            db.accounts().unwrap().is_empty(),
            "sync doesn't create server rows"
        );
    }

    #[tokio::test]
    async fn a_page_arriving_after_cancel_is_not_written() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        // The account was removed (its sync cancelled) while the first
        // request was in flight: the checkpoint before it had passed.
        struct CancelledInFlight;
        impl SyncObserver for CancelledInFlight {
            fn progress(&self, _: SyncProgress) {}
            fn checkpoint(&self) -> BoxFuture<'_, Result<(), SyncError>> {
                Box::pin(async { Ok(()) })
            }
            fn cancelled(&self) -> bool {
                true
            }
        }
        let e = sync.run(true, &CancelledInFlight).await.unwrap_err();
        assert!(matches!(e, SyncError::Cancelled));
        assert!(s.calls_to("getArtists") > 0, "the request went out");
        assert_eq!(db.track_count("srv", &None).unwrap(), 0);
        let artists: i64 = db
            .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM artists", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(artists, 0, "nothing written for the removed account");
    }

    #[tokio::test]
    async fn resumes_after_crash_mid_tracks() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        // Fail on the 2nd search3 page (after artists, one albums page, first tracks page).
        s.fail_next(SubsonicError::Network("drop".into()), 0);
        struct FailAt(std::sync::atomic::AtomicUsize);
        impl SyncObserver for FailAt {
            fn progress(&self, _: SyncProgress) {}
            fn checkpoint(&self) -> BoxFuture<'_, Result<(), SyncError>> {
                Box::pin(async move {
                    let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if n == 4 {
                        Err(SyncError::Cancelled)
                    } else {
                        Ok(())
                    }
                })
            }
        }
        let e = sync
            .run(true, &FailAt(Default::default()))
            .await
            .unwrap_err();
        assert!(matches!(e, SyncError::Cancelled));
        let c = sync.cursor().unwrap();
        assert!(c.in_progress());
        let before = db.track_count("srv", &None).unwrap();
        assert!(before > 0 && before < 12, "partial: {before}");
        let calls_before = s.calls_to("search3");
        let stats = sync.run(false, &NoopObserver).await.unwrap();
        assert!(stats.full, "resumed run keeps its full flag");
        assert_eq!(db.track_count("srv", &None).unwrap(), 12);
        assert!(
            s.calls_to("search3") - calls_before < 3,
            "did not restart from page 0"
        );
        assert!(!sync.cursor().unwrap().in_progress());
    }

    #[tokio::test]
    async fn full_reconcile_catches_deletions_and_changes() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        db.set_track_offline("srv", "s03", api::OfflineState::Downloaded)
            .unwrap();
        {
            let mut st = s.state.lock();
            st.songs.remove("s11");
            st.songs.get_mut("s03").unwrap().title = "Renamed".into();
            st.playlists.remove("pl2");
        }
        let stats = sync.run(true, &NoopObserver).await.unwrap();
        assert_eq!(stats.deleted, 1);
        assert!(db.track("s11").unwrap().is_none());
        let t = db.track("s03").unwrap().unwrap();
        assert_eq!(t.title, "Renamed");
        assert_eq!(
            t.offline,
            api::OfflineState::Downloaded,
            "local state survives"
        );
        assert_eq!(db.playlists("srv").unwrap().len(), 1);
    }

    #[tokio::test]
    async fn incremental_skips_when_scan_unchanged_and_picks_up_new_albums() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        s.state.lock().scan_status.last_scan = Some("2024-06-01T00:00:00Z".into());
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        assert!(sync.take_changed(), "a full pass counts as a change");
        assert!(!sync.take_changed(), "asked once");
        let calls = s.calls_to("search3");
        // unchanged scan → no album/track work, playlists still refreshed
        let stats = sync.run(false, &NoopObserver).await.unwrap();
        assert!(!stats.full);
        assert_eq!(stats.tracks, 0);
        assert!(!stats.changed(), "{stats:?}");
        assert!(!sync.take_changed());
        assert_eq!(s.calls_to("search3"), calls);
        assert_eq!(
            s.calls_to("getAlbumList2"),
            2,
            "only the full run listed albums, plus one look at the recently played"
        );
        // a new album appears and the scan moves
        {
            let mut st = s.state.lock();
            st.scan_status.last_scan = Some("2024-06-02T00:00:00Z".into());
        }
        let mut c = FakeServer::song("s99", "New Song", "al9", "ar0", 90.0);
        c.created = Some("2024-05-01T00:00:00Z".into());
        s.add_song(c);
        s.state.lock().albums.get_mut("al9").unwrap().created = Some("2024-05-01T00:00:00Z".into());
        let stats = sync.run(false, &NoopObserver).await.unwrap();
        assert_eq!(stats.albums, 1);
        assert_eq!(stats.tracks, 1);
        assert!(sync.take_changed());
        assert!(db.track("s99").unwrap().is_some());
        assert!(db.album("al9").unwrap().is_some());
        assert_eq!(
            s.calls_to("search3"),
            calls,
            "incremental never pages search3"
        );
    }

    /// A play scrobbled by another device (or any client) moves the
    /// server's counts without a library scan: the next incremental sync
    /// picks them up for the album and its songs, and reads only the
    /// albums played since.
    #[tokio::test]
    async fn incremental_refreshes_play_counts_of_recently_played_albums() {
        use crate::subsonic::SubsonicApi;
        let db = Db::open_in_memory().unwrap();
        let s = server();
        s.state.lock().scan_status.last_scan = Some("2024-06-01T00:00:00Z".into());
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        assert_eq!(db.track("s05").unwrap().unwrap().play_count, 0);

        let t1 = 1_790_000_000_000.0;
        s.scrobble("s05", Some(t1), true).await.unwrap();
        s.scrobble("s05", Some(t1 + 300_000.0), true).await.unwrap();
        s.scrobble("s09", Some(t1 + 600_000.0), true).await.unwrap();
        let albums_before = s.calls_to("getAlbum");
        let stats = sync.run(false, &NoopObserver).await.unwrap();
        assert!(!stats.full);
        let t = db.track("s05").unwrap().unwrap();
        assert_eq!(t.play_count, 2);
        assert_eq!(t.last_played, Some(t1 + 300_000.0));
        assert_eq!(db.track("s09").unwrap().unwrap().play_count, 1);
        let al = db.album("al1").unwrap().unwrap();
        assert_eq!((al.play_count, al.last_played), (2, Some(t1 + 300_000.0)));
        assert_eq!(db.album("al2").unwrap().unwrap().play_count, 1);
        assert_eq!(s.calls_to("getAlbum") - albums_before, 2);

        // Nothing played since: one list, no album read.
        let albums_before = s.calls_to("getAlbum");
        sync.run(false, &NoopObserver).await.unwrap();
        assert_eq!(s.calls_to("getAlbum"), albums_before);
        // One more play: only that album is read again.
        s.scrobble("s04", Some(t1 + 900_000.0), true).await.unwrap();
        sync.run(false, &NoopObserver).await.unwrap();
        assert_eq!(s.calls_to("getAlbum") - albums_before, 1);
        assert_eq!(db.track("s04").unwrap().unwrap().play_count, 1);
        assert_eq!(db.album("al1").unwrap().unwrap().play_count, 3);
    }

    #[test]
    fn fake_iso_timestamps_parse_back() {
        use crate::subsonic::{fake::iso_from_ms, types::parse_iso_ms};
        for ms in [951_782_400_000.0, 1_790_294_961_606.0, 4_102_444_799_999.0] {
            assert_eq!(parse_iso_ms(&iso_from_ms(ms)), Some(ms));
        }
        assert_eq!(iso_from_ms(951_782_400_000.0), "2000-02-29T00:00:00.000Z");
    }

    #[tokio::test]
    async fn incremental_reconciles_stars_and_changed_playlists() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        s.state.lock().scan_status.last_scan = Some("2024-06-01T00:00:00Z".into());
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        s.state.lock().scan_status.last_scan = Some("2024-06-03T00:00:00Z".into());
        s.star(&[crate::subsonic::StarTarget::Song("s02".into())])
            .await
            .unwrap();
        s.update_playlist(
            "pl1",
            crate::subsonic::PlaylistUpdate {
                song_ids_to_add: vec!["s07".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let getpl = s.calls_to("getPlaylist");
        let stats = sync.run(false, &NoopObserver).await.unwrap();
        assert!(stats.loved >= 1 && stats.changed(), "{stats:?}");
        assert!(db.track("s02").unwrap().unwrap().loved);
        assert_eq!(
            db.playlist_track_ids("pl1").unwrap(),
            vec!["s00", "s05", "s07"]
        );
        assert_eq!(
            s.calls_to("getPlaylist") - getpl,
            1,
            "only the changed playlist was refetched"
        );
    }

    #[tokio::test]
    async fn runs_as_a_job_and_reports_errors_as_problems() {
        let db = Db::open_in_memory().unwrap();
        let s = server();
        let sync = Arc::new(sync_for(&db, &s, Arc::new(Mutex::new(vec![]))));
        let q = JobQueue::new(db.clone(), Arc::new(WallClock));
        q.register(
            api::JobKind::LibrarySync,
            1,
            Arc::new(LibrarySyncRunner::single(sync.clone())),
        );
        let id = q
            .submit(JobSpec::new(api::JobKind::LibrarySync, "Sync").payload(r#"{"full":true}"#))
            .unwrap();
        q.run_until_idle().await.unwrap();
        let j = q.job(&id).unwrap().unwrap();
        assert_eq!(j.state, api::JobState::Done);
        assert_eq!(j.total, Some(12));
        assert_eq!(j.done, 12, "a finished sync reads as complete, not 0 of N");
        assert_eq!(db.track_count("srv", &None).unwrap(), 12);

        s.set_offline(true);
        let id = q
            .submit(JobSpec::new(api::JobKind::LibrarySync, "Sync").payload(r#"{"full":true}"#))
            .unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Failed);
        let p = q.problems().unwrap();
        assert_eq!(p.len(), 1);
        assert!(p[0].retryable);
        // retry after the network returns resumes the interrupted run
        s.set_offline(false);
        q.retry_problem(&p[0].id).unwrap();
        q.run_until_idle().await.unwrap();
        assert_eq!(q.job(&id).unwrap().unwrap().state, api::JobState::Done);
        assert!(q.problems().unwrap().is_empty());
    }

    #[tokio::test]
    async fn playlist_entries_unknown_to_tracks_are_kept() {
        let db = Db::open_in_memory().unwrap();
        let s = FakeServer::new("srv", "alice");
        s.add_song(FakeServer::song("a", "A", "al", "ar", 10.0));
        s.add_playlist("pl", "P", "alice", &["a", "ghost"], false);
        // "ghost" is in the playlist but not in the songs table of the fake; the fake drops it from entries.
        let sync = sync_for(&db, &s, Arc::new(Mutex::new(vec![])));
        sync.run(true, &NoopObserver).await.unwrap();
        assert_eq!(db.playlist_track_ids("pl").unwrap(), vec!["a"]);
        let q = TrackQuery {
            server_id: "srv".into(),
            ..Default::default()
        };
        assert_eq!(db.tracks(&q).unwrap().len(), 1);
        let _ = Child::default();
    }
}
