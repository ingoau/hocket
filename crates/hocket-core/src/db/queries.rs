//! Typed query layer over the mirror, returning `api` types.
//!
//! Track listing accepts an optional raw [`WhereClause`] produced by the
//! filters module (SQL against the `tracks` columns in `schema.sql`), a
//! [`SortOrder`], and a page. Search is FTS5 with prefix matching so it is
//! instant as you type.

use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row, ToSql};

use crate::api::{
    self, Album, Artist, Genre, OfflineState, Page, Playlist, SortOrder, Track, TrackSummary,
};
use crate::lyrics::search::{self, IndexedLyrics};

use super::{Db, DbResult};

/// A raw SQL fragment over `tracks` with positional parameters. Built by the
/// filters module; the query layer only ever wraps it in parentheses and
/// ANDs it with `server_id = ?` (an empty server id: every source).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WhereClause {
    pub sql: String,
    pub params: Vec<Value>,
}

impl WhereClause {
    pub fn new(sql: impl Into<String>, params: Vec<Value>) -> Self {
        WhereClause {
            sql: sql.into(),
            params,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.sql.trim().is_empty()
    }
}

/// Everything needed to list tracks.
#[derive(Debug, Clone, Default)]
pub struct TrackQuery {
    pub server_id: String,
    pub filter: Option<WhereClause>,
    pub sort: SortOrder,
    pub descending: bool,
    pub page: Option<Page>,
}

/// Album listing arguments.
#[derive(Debug, Clone, Default)]
pub struct AlbumQuery {
    pub server_id: String,
    pub artist_id: Option<String>,
    pub genre: Option<String>,
    pub sort: SortOrder,
    pub descending: bool,
    pub page: Option<Page>,
    /// Albums left out (the pins a list shows ahead of the rest).
    pub exclude: Vec<String>,
}

pub fn offline_from_i64(v: i64) -> OfflineState {
    match v {
        1 => OfflineState::Cached,
        2 => OfflineState::Downloaded,
        3 => OfflineState::Downloading,
        _ => OfflineState::None,
    }
}

pub fn offline_to_i64(s: OfflineState) -> i64 {
    match s {
        OfflineState::None => 0,
        OfflineState::Cached => 1,
        OfflineState::Downloaded => 2,
        OfflineState::Downloading => 3,
    }
}

/// Column list for `SELECT ... FROM tracks`, in the order [`track_from_row`] reads.
pub const TRACK_COLUMNS: &str = "id, server_id, title, album_id, album, artist_id, artist, album_artist, track_number, disc_number, year, genre, duration_ms, bit_rate, sample_rate, bit_depth, channels, suffix, content_type, size_bytes, path, cover_art, rating, loved, play_count, last_played, created, rg_track_gain, rg_track_peak, rg_album_gain, rg_album_peak, bpm, key, energy, mood, danceability, valence, offline, music_brainz_id, explicit, comment, artists, isrc";

fn opt_u32(row: &Row, idx: usize) -> rusqlite::Result<Option<u32>> {
    Ok(row.get::<_, Option<i64>>(idx)?.map(|v| v.max(0) as u32))
}

pub fn track_from_row(row: &Row) -> rusqlite::Result<Track> {
    track_from_offset_row(row, 0)
}

/// [`track_from_row`] for track columns starting at column `o`.
pub fn track_from_offset_row(row: &Row, o: usize) -> rusqlite::Result<Track> {
    let rg = api::ReplayGain {
        track_gain_db: row.get(o + 27)?,
        track_peak: row.get(o + 28)?,
        album_gain_db: row.get(o + 29)?,
        album_peak: row.get(o + 30)?,
    };
    let sonic = api::SonicAttributes {
        bpm: row.get(o + 31)?,
        key: row.get(o + 32)?,
        energy: row.get(o + 33)?,
        mood: row.get(o + 34)?,
        danceability: row.get(o + 35)?,
        valence: row.get(o + 36)?,
    };
    let mut t = Track {
        id: row.get(o)?,
        server_id: row.get(o + 1)?,
        title: row.get(o + 2)?,
        album_id: row.get(o + 3)?,
        album: row.get(o + 4)?,
        artist_id: row.get(o + 5)?,
        artist: row.get(o + 6)?,
        album_artist: row.get(o + 7)?,
        track_number: opt_u32(row, o + 8)?,
        disc_number: opt_u32(row, o + 9)?,
        year: opt_u32(row, o + 10)?,
        genre: row.get(o + 11)?,
        duration_ms: row.get::<_, i64>(o + 12)?.max(0) as u32,
        bit_rate: opt_u32(row, o + 13)?,
        sample_rate: opt_u32(row, o + 14)?,
        bit_depth: opt_u32(row, o + 15)?,
        channels: opt_u32(row, o + 16)?,
        suffix: row.get(o + 17)?,
        content_type: row.get(o + 18)?,
        size_bytes: row.get(o + 19)?,
        path: row.get(o + 20)?,
        cover_art: row.get(o + 21)?,
        rating: row.get::<_, i64>(o + 22)?.clamp(0, 5) as u32,
        loved: row.get::<_, i64>(o + 23)? != 0,
        play_count: row.get::<_, i64>(o + 24)?.max(0) as u32,
        last_played: row.get(o + 25)?,
        created: row.get(o + 26)?,
        replay_gain: if rg == api::ReplayGain::default() {
            None
        } else {
            Some(rg)
        },
        sonic: if sonic == api::SonicAttributes::default() {
            None
        } else {
            Some(sonic)
        },
        offline: offline_from_i64(row.get(o + 37)?),
        music_brainz_id: row.get(o + 38)?,
        explicit: row.get::<_, i64>(o + 39)? != 0,
        comment: row.get(o + 40)?,
        artists: Vec::new(),
        isrc: row.get(o + 42)?,
    };
    // As stored (JSON), or for a row from before the column existed the one artist it names.
    t.artists = row
        .get::<_, Option<String>>(o + 41)?
        .and_then(|j| serde_json::from_str(&j).ok())
        .filter(|a: &Vec<api::ArtistRef>| !a.is_empty())
        .unwrap_or_else(|| crate::subsonic::convert::fallback_artists(&t.artist_id, &t.artist));
    Ok(t)
}

pub const ALBUM_COLUMNS: &str = "id, server_id, name, artist_id, artist, year, genre, song_count, duration_ms, cover_art, rating, loved, play_count, created, last_played, is_compilation, music_brainz_id, rg_album_gain, rg_album_peak, offline, release_types";

pub fn album_from_row(row: &Row) -> rusqlite::Result<Album> {
    let gain: Option<f64> = row.get(17)?;
    let peak: Option<f64> = row.get(18)?;
    Ok(Album {
        id: row.get(0)?,
        server_id: row.get(1)?,
        name: row.get(2)?,
        artist_id: row.get(3)?,
        artist: row.get(4)?,
        year: opt_u32(row, 5)?,
        genre: row.get(6)?,
        song_count: row.get::<_, i64>(7)?.max(0) as u32,
        duration_ms: row.get::<_, i64>(8)?.max(0) as u32,
        cover_art: row.get(9)?,
        rating: row.get::<_, i64>(10)?.clamp(0, 5) as u32,
        loved: row.get::<_, i64>(11)? != 0,
        play_count: row.get::<_, i64>(12)?.max(0) as u32,
        created: row.get(13)?,
        last_played: row.get(14)?,
        is_compilation: row.get::<_, i64>(15)? != 0,
        music_brainz_id: row.get(16)?,
        replay_gain: if gain.is_none() && peak.is_none() {
            None
        } else {
            Some(api::ReplayGain {
                album_gain_db: gain,
                album_peak: peak,
                ..Default::default()
            })
        },
        offline: offline_from_i64(row.get(19)?),
        release_types: row
            .get::<_, String>(20)?
            .split(',')
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
    })
}

pub const ARTIST_COLUMNS: &str = "id, server_id, name, album_count, song_count, cover_art, artist_image_url, loved, music_brainz_id, biography";

/// SQL over `tracks t`: the track credits artist `?1`, as its artist or one of its artists.
/// `instr` skips the JSON for the many tracks that can't name them.
const CREDITS_ARTIST: &str = "(t.artist_id = ?1 OR (instr(t.artists, ?1) > 0 AND EXISTS (SELECT 1 FROM json_each(t.artists) j WHERE json_extract(j.value, '$.id') = ?1)))";

pub fn artist_from_row(row: &Row) -> rusqlite::Result<Artist> {
    Ok(Artist {
        id: row.get(0)?,
        server_id: row.get(1)?,
        name: row.get(2)?,
        album_count: row.get::<_, i64>(3)?.max(0) as u32,
        song_count: row.get::<_, i64>(4)?.max(0) as u32,
        cover_art: row.get(5)?,
        artist_image_url: row.get(6)?,
        loved: row.get::<_, i64>(7)? != 0,
        music_brainz_id: row.get(8)?,
        biography: row.get(9)?,
    })
}

pub const PLAYLIST_COLUMNS: &str =
    "id, server_id, name, comment, owner, public, song_count, duration_ms, cover_art, created, changed, is_smart, is_mine, offline";

pub fn playlist_from_row(row: &Row) -> rusqlite::Result<Playlist> {
    Ok(Playlist {
        id: row.get(0)?,
        server_id: row.get(1)?,
        name: row.get(2)?,
        comment: row.get(3)?,
        owner: row.get(4)?,
        public: row.get::<_, i64>(5)? != 0,
        song_count: row.get::<_, i64>(6)?.max(0) as u32,
        duration_ms: row.get::<_, i64>(7)?.max(0) as u32,
        cover_art: row.get(8)?,
        created: row.get(9)?,
        changed: row.get(10)?,
        is_smart: row.get::<_, i64>(11)? != 0,
        is_mine: row.get::<_, i64>(12)? != 0,
        offline: offline_from_i64(row.get(13)?),
    })
}

/// ORDER BY for tracks. Ties break on album/disc/track so paging is stable.
pub fn track_order(sort: SortOrder, descending: bool, seed: i64) -> String {
    let dir = if descending { "DESC" } else { "ASC" };
    let tail = "album COLLATE NOCASE ASC, disc_number ASC, track_number ASC, id ASC";
    match sort {
        SortOrder::Default | SortOrder::AlbumCount | SortOrder::SongCount => {
            format!("album_artist COLLATE NOCASE {dir}, year {dir}, {tail}")
        }
        SortOrder::Title => format!("title COLLATE NOCASE {dir}, id ASC"),
        SortOrder::Artist => format!("artist COLLATE NOCASE {dir}, {tail}"),
        SortOrder::Album => {
            format!("album COLLATE NOCASE {dir}, disc_number {dir}, track_number {dir}, id ASC")
        }
        SortOrder::Year => format!("year {dir}, {tail}"),
        SortOrder::DateAdded => format!("created {dir}, {tail}"),
        SortOrder::Rating => format!("rating {dir}, {tail}"),
        SortOrder::PlayCount => format!("play_count {dir}, {tail}"),
        SortOrder::Duration => format!("duration_ms {dir}, id ASC"),
        SortOrder::Bpm => format!("bpm IS NULL, bpm {dir}, {tail}"),
        SortOrder::Energy => format!("energy IS NULL, energy {dir}, {tail}"),
        // Stable pseudo-random: a hash of the rowid with a per-process seed.
        SortOrder::Random => format!("((rowid * 2654435761 + {seed}) % 2147483647) {dir}, id ASC"),
    }
}

pub fn album_order(sort: SortOrder, descending: bool, seed: i64) -> String {
    let dir = if descending { "DESC" } else { "ASC" };
    match sort {
        SortOrder::Default
        | SortOrder::Album
        | SortOrder::Title
        | SortOrder::AlbumCount
        | SortOrder::SongCount => format!("name COLLATE NOCASE {dir}, id ASC"),
        SortOrder::Artist => {
            format!("artist COLLATE NOCASE {dir}, year ASC, name COLLATE NOCASE ASC, id ASC")
        }
        SortOrder::Year => format!("year {dir}, name COLLATE NOCASE ASC, id ASC"),
        SortOrder::DateAdded => format!("created {dir}, id ASC"),
        SortOrder::Rating => format!("rating {dir}, name COLLATE NOCASE ASC, id ASC"),
        SortOrder::PlayCount => format!("play_count {dir}, name COLLATE NOCASE ASC, id ASC"),
        SortOrder::Duration => format!("duration_ms {dir}, id ASC"),
        SortOrder::Bpm | SortOrder::Energy => format!("name COLLATE NOCASE {dir}, id ASC"),
        SortOrder::Random => format!("((rowid * 2654435761 + {seed}) % 2147483647) {dir}, id ASC"),
    }
}

/// ORDER BY for artists: by name unless asked for counts, plays or when their newest album was
/// added (both summed over the albums they are the album artist of, through
/// `idx_albums_artist_sort`), or a stable shuffle. An artist with nothing to go by (no albums) sorts
/// last either way; ties break on name.
pub fn artist_order(sort: SortOrder, descending: bool, seed: i64) -> String {
    let dir = if descending { "DESC" } else { "ASC" };
    let tail = "name COLLATE NOCASE ASC, id ASC";
    let by_albums = |of: &str| {
        let key = format!(
            "(SELECT {of} FROM albums al WHERE al.server_id = artists.server_id AND al.artist_id = artists.id)"
        );
        format!("{key} IS NULL, {key} {dir}, {tail}")
    };
    match sort {
        SortOrder::AlbumCount => format!("album_count {dir}, {tail}"),
        SortOrder::SongCount => format!("song_count {dir}, {tail}"),
        SortOrder::PlayCount => by_albums("SUM(al.play_count)"),
        SortOrder::DateAdded => by_albums("MAX(al.created)"),
        SortOrder::Random => format!("((rowid * 2654435761 + {seed}) % 2147483647) {dir}, id ASC"),
        _ => format!("name COLLATE NOCASE {dir}, id ASC"),
    }
}

fn page_sql(page: &Option<Page>) -> String {
    match page {
        Some(p) => format!(" LIMIT {} OFFSET {}", p.limit, p.offset),
        None => String::new(),
    }
}

/// Lower is the copy the player shows: higher timing tier first
/// (`syllable < line < unsynced`), then `server < embedded < external`.
fn lyric_hit_rank(tier: Option<&str>, synced_span: bool, source: &str) -> (u8, u8) {
    let tier_order = match tier {
        Some("syllable") => 0,
        Some("line") => 1,
        Some("unsynced") => 2,
        _ if synced_span => 1,
        _ => 2,
    };
    let source_order = match source {
        "server" => 0,
        "embedded" => 1,
        _ => 2,
    };
    (tier_order, source_order)
}

fn upsert_lyrics_row(
    conn: &Connection,
    server_id: &str,
    track_id: &str,
    source: &str,
    doc: &IndexedLyrics,
) -> DbResult<()> {
    conn.execute(
        "INSERT INTO lyrics_search(server_id, track_id, source, body, lines) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(server_id, track_id, source) DO UPDATE SET body = excluded.body, lines = excluded.lines",
        params![server_id, track_id, source, doc.body, doc.lines_json],
    )?;
    Ok(())
}

fn delete_lyrics_row(
    conn: &Connection,
    server_id: &str,
    track_id: &str,
    source: &str,
) -> DbResult<()> {
    conn.execute(
        "DELETE FROM lyrics_search WHERE server_id = ?1 AND track_id = ?2 AND source = ?3",
        params![server_id, track_id, source],
    )?;
    Ok(())
}

/// Index one cached document on `conn`, so a caller can do it in the same
/// transaction as the `lyrics_cache` write.
pub(crate) fn index_lyrics_in(
    conn: &Connection,
    server_id: &str,
    track_id: &str,
    source: &str,
    lyrics: &api::Lyrics,
) -> DbResult<()> {
    match search::index_document(lyrics) {
        Some(doc) => upsert_lyrics_row(conn, server_id, track_id, source, &doc),
        None => delete_lyrics_row(conn, server_id, track_id, source),
    }
}

impl Db {
    /// Walk a cache or index in short pages, releasing the read connection
    /// before parsing documents or taking the writer. Bound the rows examined
    /// per page even in the common case where nothing needs repairing.
    fn lyrics_pages<T: rusqlite::types::FromSql>(
        &self,
        sql: &str,
        mut visit: impl FnMut(Vec<(i64, T)>) -> DbResult<()>,
    ) -> DbResult<()> {
        let reader = self.reader();
        let mut after = i64::MIN;
        loop {
            let page = reader.with_conn(|c| {
                let mut st = c.prepare_cached(sql)?;
                let rows = st.query_map([after, 32], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })?;
            let Some(&(last, _)) = page.last() else {
                return Ok(());
            };
            after = last;
            visit(page)?;
        }
    }

    /// Clean up orphans and backfill missing search documents. Normal cache
    /// writes maintain the index transactionally. Recheck each candidate
    /// under the writer so even a replacement or eviction during a scan wins.
    pub(crate) fn repair_lyrics_index(&self) -> DbResult<()> {
        let start = std::time::Instant::now();
        self.lyrics_pages::<bool>(
            "SELECT s.rowid, c.rowid IS NULL OR c.json = ''
             FROM lyrics_search s LEFT JOIN lyrics_cache c USING(server_id, track_id, source)
             WHERE s.rowid > ?1 ORDER BY s.rowid LIMIT ?2",
            |mut page| {
                page.retain(|&(_, orphan)| orphan);
                if page.is_empty() {
                    return Ok(());
                }
                self.with_tx(|tx| {
                    let mut delete = tx.prepare_cached(
                        "DELETE FROM lyrics_search WHERE rowid = ?1 AND NOT EXISTS (
                            SELECT 1 FROM lyrics_cache c
                            WHERE c.server_id = lyrics_search.server_id
                              AND c.track_id = lyrics_search.track_id
                              AND c.source = lyrics_search.source AND c.json != ''
                         )",
                    )?;
                    for (rowid, _) in page {
                        delete.execute([rowid])?;
                    }
                    Ok(())
                })
            },
        )?;
        self.lyrics_pages::<Option<String>>(
            "SELECT c.rowid, CASE WHEN s.rowid IS NULL THEN c.json END
             FROM lyrics_cache c LEFT JOIN lyrics_search s USING(server_id, track_id, source)
             WHERE c.rowid > ?1 ORDER BY c.rowid LIMIT ?2",
            |page| {
                let docs: Vec<_> = page
                    .into_iter()
                    .filter_map(|(rowid, json)| {
                        let json = json?;
                        let lyrics = crate::lyrics::from_cache_json(&json).ok()??;
                        Some((rowid, json, search::index_document(&lyrics)?))
                    })
                    .collect();
                if docs.is_empty() {
                    return Ok(());
                }
                self.with_tx(|tx| {
                    let mut insert = tx.prepare_cached(
                        "INSERT INTO lyrics_search(server_id, track_id, source, body, lines)
                         SELECT server_id, track_id, source, ?3, ?4 FROM lyrics_cache
                         WHERE rowid = ?1 AND json = ?2
                         ON CONFLICT(server_id, track_id, source) DO NOTHING",
                    )?;
                    for (rowid, json, doc) in docs {
                        insert.execute(params![rowid, json, doc.body, doc.lines_json])?;
                    }
                    Ok(())
                })
            },
        )?;
        tracing::info!(
            elapsed_ms = start.elapsed().as_millis(),
            "startup: lyrics index repair"
        );
        Ok(())
    }
}

/// Build an FTS5 MATCH expression with prefix matching on every term.
/// Returns `None` when the query has no usable terms.
pub fn fts_query(q: &str) -> Option<String> {
    let terms: Vec<String> = q
        .split(|c: char| {
            c.is_whitespace()
                || c == '"'
                || c == '*'
                || c == '('
                || c == ')'
                || c == ':'
                || c == '^'
        })
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

impl Db {
    // -- tracks -------------------------------------------------------------

    pub fn tracks(&self, q: &TrackQuery) -> DbResult<Vec<Track>> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let (where_sql, params) = track_where(&q.server_id, &q.filter);
            let sql = format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE {where_sql} ORDER BY {}{}",
                track_order(q.sort, q.descending, seed),
                page_sql(&q.page)
            );
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params.iter()), track_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn track_page(&self, q: &TrackQuery) -> DbResult<api::TrackPage> {
        let items = self.tracks(q)?;
        let total = self.track_count(&q.server_id, &q.filter)?;
        Ok(api::TrackPage {
            items,
            offset: q.page.as_ref().map(|p| p.offset).unwrap_or(0),
            total,
        })
    }

    pub fn track_count(&self, server_id: &str, filter: &Option<WhereClause>) -> DbResult<u32> {
        self.with_conn(|c| {
            let (where_sql, params) = track_where(server_id, filter);
            let n: i64 = c.query_row(
                &format!("SELECT count(*) FROM tracks WHERE {where_sql}"),
                params_from_iter(params.iter()),
                |r| r.get(0),
            )?;
            Ok(n.max(0) as u32)
        })
    }

    /// Ids matching a filter, in sort order — "select all is a predicate".
    pub fn track_ids(&self, q: &TrackQuery) -> DbResult<Vec<String>> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let (where_sql, params) = track_where(&q.server_id, &q.filter);
            let sql = format!(
                "SELECT id FROM tracks WHERE {where_sql} ORDER BY {}{}",
                track_order(q.sort, q.descending, seed),
                page_sql(&q.page)
            );
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params.iter()), |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// [`Db::track_ids`] with each track's account: the rows of a song list, in its order.
    pub fn track_refs(&self, q: &TrackQuery) -> DbResult<Vec<api::TrackRef>> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let (where_sql, params) = track_where(&q.server_id, &q.filter);
            let sql = format!(
                "SELECT server_id, id FROM tracks WHERE {where_sql} ORDER BY {}{}",
                track_order(q.sort, q.descending, seed),
                page_sql(&q.page)
            );
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params.iter()), |r| {
                Ok(api::TrackRef::new(
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// A track by bare id. Prefer [`Db::track_ref`] wherever the source is
    /// known.
    pub fn track(&self, id: &str) -> DbResult<Option<Track>> {
        self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE id = ?1 LIMIT 1"),
                [id],
                track_from_row,
            )
            .optional()?)
        })
    }

    /// The track a reference names.
    pub fn track_ref(&self, r: &api::TrackRef) -> DbResult<Option<Track>> {
        let found = self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE server_id = ?1 AND id = ?2"),
                [&r.source, &r.id],
                track_from_row,
            )
            .optional()?)
        })?;
        match found {
            Some(t) => Ok(Some(t)),
            // A song outside the library (YouTube Music's catalogue).
            None => self.catalogue_track_ref(&r.source, &r.id),
        }
    }

    /// The reference for a bare id from a UI target: the mirror row's.
    pub fn ref_for_id(&self, id: &str) -> DbResult<Option<api::TrackRef>> {
        Ok(self
            .track(id)?
            .map(|t| api::TrackRef::new(t.server_id, t.id)))
    }

    /// Whether `server_id`'s mirror has this album, artist or playlist.
    pub fn has_entity(&self, table: &str, server_id: &str, id: &str) -> DbResult<bool> {
        debug_assert!(matches!(table, "albums" | "artists" | "playlists"));
        self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT 1 FROM {table} WHERE server_id = ?1 AND id = ?2"),
                [server_id, id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
        })
    }

    /// The source a cover art id belongs to (whose albums, playlists,
    /// artists or tracks use it).
    pub fn cover_source(&self, cover_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|c| {
            for table in ["albums", "playlists", "artists", "tracks"] {
                let found: Option<String> = c
                    .query_row(
                        &format!("SELECT server_id FROM {table} WHERE cover_art = ?1 LIMIT 1"),
                        [cover_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if found.is_some() {
                    return Ok(found);
                }
            }
            Ok(None)
        })
    }

    /// The cover to show and keep for [cover_id]: its album's when it is a
    /// song's cover and the song's album has one, else [cover_id] itself.
    /// Art is per album, so an album's songs share one cached image (a
    /// Navidrome song's `mf-` cover is its album's art under another id).
    pub fn album_cover_for(&self, cover_id: &str) -> String {
        self.with_conn(|c| {
            Ok(c.query_row(
                "SELECT a.cover_art FROM tracks t
                   JOIN albums a ON a.server_id = t.server_id AND a.id = t.album_id
                  WHERE t.cover_art = ?1 AND a.cover_art IS NOT NULL AND a.cover_art != ''
                  LIMIT 1",
                [cover_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
        })
        .ok()
        .flatten()
        .unwrap_or_else(|| cover_id.to_string())
    }

    /// Tracks by reference, in the order requested; missing ones are skipped.
    pub fn tracks_by_refs(&self, refs: &[api::TrackRef]) -> DbResult<Vec<Track>> {
        if refs.is_empty() {
            return Ok(vec![]);
        }
        const CHUNK: usize = 256;
        self.with_conn(|c| {
            let mut found: std::collections::HashMap<(String, String), Track> =
                std::collections::HashMap::with_capacity(refs.len());
            for chunk in refs.chunks(CHUNK) {
                let marks = vec!["?"; chunk.len()].join(",");
                let mut st = c.prepare(&format!(
                    "SELECT {TRACK_COLUMNS} FROM tracks WHERE id IN ({marks})"
                ))?;
                let rows = st.query_map(
                    params_from_iter(chunk.iter().map(|r| &r.id)),
                    track_from_row,
                )?;
                for t in rows {
                    let t = t?;
                    found.insert((t.server_id.clone(), t.id.clone()), t);
                }
            }
            Ok(found)
        })
        .map(|found| {
            refs.iter()
                .filter_map(|r| {
                    found
                        .get(&(r.source.clone(), r.id.clone()))
                        .cloned()
                        .or_else(|| {
                            // Outside the lock: a song outside the library.
                            self.catalogue_track_ref(&r.source, &r.id).ok().flatten()
                        })
                })
                .collect()
        })
    }

    pub fn summaries_by_refs(&self, refs: &[api::TrackRef]) -> DbResult<Vec<TrackSummary>> {
        Ok(self
            .tracks_by_refs(refs)?
            .iter()
            .map(crate::subsonic::convert::summary_of)
            .collect())
    }

    /// Tracks by id, in the order requested; missing ids are skipped.
    pub fn tracks_by_ids(&self, ids: &[String]) -> DbResult<Vec<Track>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        // One statement per chunk rather than one per id: a long queue
        // resolves in a handful of queries.
        const CHUNK: usize = 256;
        self.with_conn(|c| {
            let mut found: std::collections::HashMap<String, Track> =
                std::collections::HashMap::with_capacity(ids.len());
            for chunk in ids.chunks(CHUNK) {
                let marks = vec!["?"; chunk.len()].join(",");
                // Not cached: chunk sizes vary and would churn the cache.
                let mut st = c.prepare(&format!(
                    "SELECT {TRACK_COLUMNS} FROM tracks WHERE id IN ({marks})"
                ))?;
                let rows = st.query_map(params_from_iter(chunk), track_from_row)?;
                for t in rows {
                    let t = t?;
                    found.entry(t.id.clone()).or_insert(t);
                }
            }
            Ok(ids.iter().filter_map(|id| found.get(id).cloned()).collect())
        })
    }

    pub fn summaries_by_ids(&self, ids: &[String]) -> DbResult<Vec<TrackSummary>> {
        Ok(self
            .tracks_by_ids(ids)?
            .iter()
            .map(crate::subsonic::convert::summary_of)
            .collect())
    }

    /// An album's songs.
    pub fn album_tracks(&self, album_id: &str) -> DbResult<Vec<Track>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE album_id = ?1 ORDER BY disc_number ASC, track_number ASC, title COLLATE NOCASE ASC"
            ))?;
            let rows = st.query_map([album_id], track_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// An artist's songs.
    pub fn artist_tracks(&self, artist_id: &str) -> DbResult<Vec<Track>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE artist_id = ?1 ORDER BY year ASC, album COLLATE NOCASE ASC, disc_number ASC, track_number ASC"
            ))?;
            let rows = st.query_map([artist_id], track_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn genre_tracks(&self, server_id: &str, genre: &str) -> DbResult<Vec<Track>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE (?1 = '' OR server_id = ?1) AND genre = ?2 ORDER BY album_artist COLLATE NOCASE, album COLLATE NOCASE, disc_number, track_number"
            ))?;
            let rows = st.query_map([server_id, genre], track_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Insert or update tracks from the server. Local-only columns (`offline`,
    /// `local_play_count`, `local_last_played`, sonic fields the server didn't
    /// send) are preserved. `sync_gen` marks the row seen for mark-and-sweep.
    pub fn upsert_tracks(
        &self,
        tracks: &[Track],
        changed_ms: &[Option<f64>],
        sync_gen: i64,
    ) -> DbResult<usize> {
        self.with_tx(|tx| upsert_tracks_in(tx, tracks, changed_ms, sync_gen))
    }

    pub fn delete_tracks(&self, server_id: &str, ids: &[String]) -> DbResult<usize> {
        self.with_tx(|tx| {
            let mut n = 0;
            let mut st =
                tx.prepare_cached("DELETE FROM tracks WHERE server_id = ?1 AND id = ?2")?;
            for id in ids {
                n += st.execute([server_id, id])?;
            }
            Ok(n)
        })
    }

    /// Local rating/loved updates (optimistic, before the outbox flushes).
    /// Ids are only unique per server: each write names its account.
    pub fn set_track_rating(&self, server_id: &str, id: &str, rating: u32) -> DbResult<bool> {
        self.set_column(server_id, "tracks", "rating", id, rating.min(5) as i64)
    }

    pub fn set_track_loved(&self, server_id: &str, id: &str, loved: bool) -> DbResult<bool> {
        self.set_column(server_id, "tracks", "loved", id, loved as i64)
    }

    pub fn set_album_rating(&self, server_id: &str, id: &str, rating: u32) -> DbResult<bool> {
        self.set_column(server_id, "albums", "rating", id, rating.min(5) as i64)
    }

    pub fn set_album_loved(&self, server_id: &str, id: &str, loved: bool) -> DbResult<bool> {
        self.set_column(server_id, "albums", "loved", id, loved as i64)
    }

    pub fn set_artist_loved(&self, server_id: &str, id: &str, loved: bool) -> DbResult<bool> {
        self.set_column(server_id, "artists", "loved", id, loved as i64)
    }

    /// `UPDATE <table> SET <column> = value` on one account's row (`table`
    /// and `column` are compile-time constants from the setters above).
    fn set_column(
        &self,
        server_id: &str,
        table: &str,
        column: &str,
        id: &str,
        value: i64,
    ) -> DbResult<bool> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "UPDATE {table} SET {column} = ?3 WHERE server_id = ?1 AND id = ?2"
            ))?;
            Ok(st.execute(params![server_id, id, value])? > 0)
        })
    }

    /// Set one account's copy of a track (track ids are only unique per
    /// server; the key is `(server_id, id)`).
    pub fn set_track_offline(
        &self,
        server_id: &str,
        id: &str,
        state: OfflineState,
    ) -> DbResult<bool> {
        let (changed, before_gen, after_gen) = self.with_conn(|c| {
            let before = self.tracks_generation();
            let changed = c.execute(
                "UPDATE tracks SET offline = ?3 WHERE server_id = ?1 AND id = ?2",
                params![server_id, id, offline_to_i64(state)],
            )? > 0;
            Ok((changed, before, self.tracks_generation()))
        })?;
        if changed {
            self.note_dirty_tracks(
                before_gen,
                after_gen,
                vec![api::TrackRef::new(server_id, id)],
            );
        }
        Ok(changed)
    }

    pub fn set_track_has_lyrics(&self, server_id: &str, id: &str, has: bool) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE tracks SET has_lyrics = ?3 WHERE server_id = ?1 AND id = ?2",
                params![server_id, id, has as i64],
            )? > 0)
        })
    }

    /// Sonic attributes from an analysis source (AudioMuse etc.).
    pub fn set_track_sonic(&self, id: &str, sonic: &api::SonicAttributes) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE tracks SET bpm = COALESCE(?2, bpm), key = COALESCE(?3, key), energy = COALESCE(?4, energy), mood = COALESCE(?5, mood), danceability = COALESCE(?6, danceability), valence = COALESCE(?7, valence) WHERE id = ?1",
                params![id, sonic.bpm, sonic.key, sonic.energy, sonic.mood, sonic.danceability, sonic.valence],
            )? > 0)
        })
    }

    // -- albums -------------------------------------------------------------

    pub fn albums(&self, q: &AlbumQuery) -> DbResult<Vec<Album>> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let (where_sql, params) = album_where(q);
            let sql = format!(
                "SELECT {ALBUM_COLUMNS} FROM albums WHERE {where_sql} ORDER BY {}{}",
                album_order(q.sort, q.descending, seed),
                page_sql(&q.page)
            );
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params.iter()), album_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn album_page(&self, q: &AlbumQuery) -> DbResult<api::AlbumPage> {
        let items = self.albums(q)?;
        let total = self.album_count(q)?;
        Ok(api::AlbumPage {
            items,
            offset: q.page.as_ref().map(|p| p.offset).unwrap_or(0),
            total,
        })
    }

    pub fn album_count(&self, q: &AlbumQuery) -> DbResult<u32> {
        self.with_conn(|c| {
            let (where_sql, params) = album_where(q);
            let n: i64 = c.query_row(
                &format!("SELECT count(*) FROM albums WHERE {where_sql}"),
                params_from_iter(params.iter()),
                |r| r.get(0),
            )?;
            Ok(n.max(0) as u32)
        })
    }

    pub fn album(&self, id: &str) -> DbResult<Option<Album>> {
        self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {ALBUM_COLUMNS} FROM albums WHERE id = ?1 LIMIT 1"),
                [id],
                album_from_row,
            )
            .optional()?)
        })
    }

    pub fn albums_by_ids(&self, ids: &[String]) -> DbResult<Vec<Album>> {
        self.with_conn(|c| {
            let mut out = vec![];
            let mut st =
                c.prepare_cached(&format!("SELECT {ALBUM_COLUMNS} FROM albums WHERE id = ?1"))?;
            for id in ids {
                if let Some(a) = st.query_row([id], album_from_row).optional()? {
                    out.push(a);
                }
            }
            Ok(out)
        })
    }

    /// The albums of the tracks `q` matches, in the order of each album's first matching track,
    /// at most `limit` of them (`q.page` is ignored); `total` counts them all. Each album is the
    /// one on its track's account; albums missing from that account's mirror are left out.
    pub fn albums_of_tracks(&self, q: &TrackQuery, limit: u32) -> DbResult<api::AlbumPage> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let (where_sql, params) = track_where(&q.server_id, &q.filter);
            let sql = format!(
                "SELECT server_id, album_id FROM tracks WHERE ({where_sql}) AND album_id IN (SELECT al.id FROM albums al WHERE al.server_id = tracks.server_id) ORDER BY {}",
                track_order(q.sort, q.descending, seed),
            );
            let mut st = c.prepare_cached(&sql)?;
            let mut rows = st.query(params_from_iter(params.iter()))?;
            let mut seen = std::collections::HashSet::new();
            let mut keys = vec![];
            while let Some(row) = rows.next()? {
                let key: (String, String) = (row.get(0)?, row.get(1)?);
                if seen.insert(key.clone()) && keys.len() < limit as usize {
                    keys.push(key);
                }
            }
            let mut album = c.prepare_cached(&format!(
                "SELECT {ALBUM_COLUMNS} FROM albums WHERE server_id = ?1 AND id = ?2"
            ))?;
            let mut items = vec![];
            for (server, id) in &keys {
                if let Some(a) = album
                    .query_row([server.as_str(), id.as_str()], album_from_row)
                    .optional()?
                {
                    items.push(a);
                }
            }
            Ok(api::AlbumPage {
                items,
                offset: 0,
                total: seen.len() as u32,
            })
        })
    }

    pub fn upsert_albums(
        &self,
        albums: &[Album],
        changed_ms: &[Option<f64>],
        sync_gen: i64,
    ) -> DbResult<usize> {
        self.with_tx(|tx| upsert_albums_in(tx, albums, changed_ms, sync_gen))
    }

    // -- artists ------------------------------------------------------------

    pub fn artists(&self, server_id: &str, page: Option<Page>) -> DbResult<Vec<Artist>> {
        self.artists_sorted(server_id, page, SortOrder::Default, false, &[])
    }

    /// Artists in `sort` order, without those in `exclude` (the pins a list shows first).
    pub fn artists_sorted(
        &self,
        server_id: &str,
        page: Option<Page>,
        sort: SortOrder,
        descending: bool,
        exclude: &[String],
    ) -> DbResult<Vec<Artist>> {
        let seed = self.random_seed();
        self.with_conn(|c| {
            let sql = format!(
                "SELECT {ARTIST_COLUMNS} FROM artists WHERE (server_id = ?1 OR ?1 = '') AND {} ORDER BY {}{}",
                not_in_ids(2),
                artist_order(sort, descending, seed),
                page_sql(&page)
            );
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params![server_id, ids_json(exclude)], artist_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn artist_page(&self, server_id: &str, page: Page) -> DbResult<api::ArtistPage> {
        self.artist_page_sorted(server_id, page, SortOrder::Default, false, &[])
    }

    pub fn artist_page_sorted(
        &self,
        server_id: &str,
        page: Page,
        sort: SortOrder,
        descending: bool,
        exclude: &[String],
    ) -> DbResult<api::ArtistPage> {
        let items =
            self.artists_sorted(server_id, Some(page.clone()), sort, descending, exclude)?;
        let total = self.artist_count(server_id, exclude)?;
        Ok(api::ArtistPage {
            items,
            offset: page.offset,
            total,
        })
    }

    pub fn artist_count(&self, server_id: &str, exclude: &[String]) -> DbResult<u32> {
        self.with_conn(|c| {
            let n: i64 = c.query_row(
                &format!(
                    "SELECT count(*) FROM artists WHERE (server_id = ?1 OR ?1 = '') AND {}",
                    not_in_ids(2)
                ),
                params![server_id, ids_json(exclude)],
                |r| r.get(0),
            )?;
            Ok(n.max(0) as u32)
        })
    }

    pub fn artist(&self, id: &str) -> DbResult<Option<Artist>> {
        self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {ARTIST_COLUMNS} FROM artists WHERE id = ?1 LIMIT 1"),
                [id],
                artist_from_row,
            )
            .optional()?)
        })
    }

    /// [`Db::artist`], or for an artist the server lists no row for (Navidrome's `getArtists`
    /// names album artists only, so one who is only ever a track artist, a guest, has none) a
    /// stand-in made from the tracks that credit them: their name and song count. `None` when
    /// no track credits them either. `server_id`: only that account's tracks.
    pub fn artist_or_credited(
        &self,
        id: &str,
        server_id: Option<&str>,
    ) -> DbResult<Option<Artist>> {
        if let Some(a) = self.artist(id)? {
            return Ok(Some(a));
        }
        self.with_conn(|c| {
            let sql = format!(
                "SELECT t.server_id, json_name, CASE WHEN t.artist_id = ?1 THEN t.artist END, count(*) OVER ()
                 FROM (SELECT t.*, (SELECT json_extract(j.value, '$.name') FROM json_each(t.artists) j WHERE json_extract(j.value, '$.id') = ?1) AS json_name
                       FROM tracks t WHERE (?2 IS NULL OR t.server_id = ?2) AND {CREDITS_ARTIST}) t
                 ORDER BY json_name IS NULL LIMIT 1"
            );
            let row = c
                .query_row(&sql, params![id, server_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        // A credit's own name wins over the track's artist string ("A feat. B").
                        r.get::<_, Option<String>>(1)?.or(r.get::<_, Option<String>>(2)?),
                        r.get::<_, i64>(3)?,
                    ))
                })
                .optional()?;
            Ok(row.map(|(server_id, name, songs)| Artist {
                id: id.to_string(),
                server_id,
                name: name.unwrap_or_default(),
                song_count: songs.max(0) as u32,
                ..Default::default()
            }))
        })
    }

    /// The albums an artist is credited on a track of without being the album's artist: guest
    /// spots, compilations. Newest first. `server_id` as for [`Db::artist_or_credited`].
    pub fn artist_appears_on(&self, id: &str, server_id: Option<&str>) -> DbResult<Vec<Album>> {
        self.with_conn(|c| {
            let album_cols = ALBUM_COLUMNS
                .split(", ")
                .map(|col| format!("a.{col}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut st = c.prepare_cached(&format!(
                "SELECT {album_cols} FROM albums a
                 WHERE a.artist_id IS NOT ?1 AND (?2 IS NULL OR a.server_id = ?2)
                   AND (a.server_id, a.id) IN (SELECT t.server_id, t.album_id FROM tracks t WHERE (?2 IS NULL OR t.server_id = ?2) AND {CREDITS_ARTIST})
                 ORDER BY a.year IS NULL, a.year DESC, a.name COLLATE NOCASE ASC"
            ))?;
            let rows = st.query_map(params![id, server_id], album_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn artists_by_ids(&self, ids: &[String]) -> DbResult<Vec<Artist>> {
        self.with_conn(|c| {
            let mut out = vec![];
            let mut st = c.prepare_cached(&format!(
                "SELECT {ARTIST_COLUMNS} FROM artists WHERE id = ?1"
            ))?;
            for id in ids {
                if let Some(a) = st.query_row([id], artist_from_row).optional()? {
                    out.push(a);
                }
            }
            Ok(out)
        })
    }

    pub fn upsert_artists(&self, artists: &[Artist], sync_gen: i64) -> DbResult<usize> {
        self.with_tx(|tx| upsert_artists_in(tx, artists, sync_gen))
    }

    pub fn set_artist_biography(&self, id: &str, bio: Option<&str>) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE artists SET biography = ?2 WHERE id = ?1",
                params![id, bio],
            )? > 0)
        })
    }

    // -- genres -------------------------------------------------------------

    pub fn genres(&self, server_id: &str) -> DbResult<Vec<Genre>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT name, song_count, album_count FROM genres WHERE (?1 = '' OR server_id = ?1) ORDER BY name COLLATE NOCASE ASC",
            )?;
            let rows = st.query_map([server_id], |r| {
                Ok(Genre {
                    name: r.get(0)?,
                    song_count: r.get::<_, i64>(1)?.max(0) as u32,
                    album_count: r.get::<_, i64>(2)?.max(0) as u32,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn replace_genres(&self, server_id: &str, genres: &[Genre], sync_gen: i64) -> DbResult<()> {
        self.with_tx(|tx| replace_genres(tx, server_id, genres, sync_gen))
    }

    // -- playlists ----------------------------------------------------------

    pub fn playlists(&self, server_id: &str) -> DbResult<Vec<Playlist>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {PLAYLIST_COLUMNS} FROM playlists WHERE (?1 = '' OR server_id = ?1) ORDER BY name COLLATE NOCASE ASC, id ASC"
            ))?;
            let rows = st.query_map([server_id], playlist_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn playlist(&self, id: &str) -> DbResult<Option<Playlist>> {
        self.with_conn(|c| {
            Ok(c.query_row(
                &format!("SELECT {PLAYLIST_COLUMNS} FROM playlists WHERE id = ?1 LIMIT 1"),
                [id],
                playlist_from_row,
            )
            .optional()?)
        })
    }

    /// Track ids of a playlist in position order.
    pub fn playlist_track_ids(&self, playlist_id: &str) -> DbResult<Vec<String>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC",
            )?;
            let rows = st.query_map([playlist_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// A playlist's songs in order: every entry, so an index here is an
    /// index into the playlist (what remove and move name). A song the
    /// mirror doesn't have (one swept, one from the catalogue) comes from the catalogue, or as a bare entry with its id.
    /// Track ids of a playlist's songs from `source`, in position order.
    pub fn playlist_track_ids_on(&self, playlist_id: &str, source: &str) -> DbResult<Vec<String>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1 AND server_id = ?2 ORDER BY position ASC",
            )?;
            let rows = st.query_map([playlist_id, source], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn playlist_tracks(&self, playlist_id: &str, page: Option<Page>) -> DbResult<Vec<Track>> {
        let sql = format!(
            "SELECT pt.track_id, pt.server_id, {} FROM playlist_tracks pt LEFT JOIN tracks t ON t.id = pt.track_id AND t.server_id = pt.server_id WHERE pt.playlist_id = ?1 ORDER BY pt.position ASC{}",
            TRACK_COLUMNS
                .split(", ")
                .map(|col| format!("t.{col}"))
                .collect::<Vec<_>>()
                .join(", "),
            page_sql(&page)
        );
        let rows: Vec<(String, String, Option<Track>)> = self.with_conn(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map([playlist_id], |r| {
                let id: String = r.get(0)?;
                let source: String = r.get(1)?;
                let found: Option<String> = r.get(2)?;
                let track = match found {
                    Some(_) => Some(track_from_offset_row(r, 2)?),
                    None => None,
                };
                Ok((id, source, track))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        rows.into_iter()
            .map(|(id, source, track)| match track {
                Some(t) => Ok(t),
                None => Ok(self
                    .catalogue_track_ref(&source, &id)?
                    .unwrap_or_else(|| Track {
                        title: id.clone(),
                        id,
                        server_id: source,
                        ..Default::default()
                    })),
            })
            .collect()
    }

    pub fn playlist_track_page(&self, playlist_id: &str, page: Page) -> DbResult<api::TrackPage> {
        let items = self.playlist_tracks(playlist_id, Some(page.clone()))?;
        let total: u32 = self.with_conn(|c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM playlist_tracks WHERE playlist_id = ?1",
                [playlist_id],
                |r| r.get(0),
            )?;
            Ok(n.max(0) as u32)
        })?;
        Ok(api::TrackPage {
            items,
            offset: page.offset,
            total,
        })
    }

    /// Every playlist of `server_id` (name order) with the indices at which it holds any of
    /// `track_ids`. Indices count the playlist's current order from 0, whatever gaps `position` has.
    pub fn playlist_membership(
        &self,
        server_id: &str,
        tracks: &[(api::TrackRef, String)],
    ) -> DbResult<Vec<api::PlaylistMembership>> {
        let playlists = self.playlists(server_id)?;
        // A song (or a copy of it) as the entry names it: the asked-for id.
        let wanted: HashMap<(&str, &str), &str> = tracks
            .iter()
            .map(|(r, asked)| ((r.source.as_str(), r.id.as_str()), asked.as_str()))
            .collect();
        let mut entries: std::collections::HashMap<String, Vec<api::PlaylistEntryRef>> =
            std::collections::HashMap::new();
        if !wanted.is_empty() {
            self.with_conn(|c| {
                let mut st = c.prepare_cached(
                    "SELECT playlist_id, track_id, ROW_NUMBER() OVER (PARTITION BY playlist_id ORDER BY position) - 1, server_id \
                     FROM playlist_tracks WHERE (?1 = '' OR server_id = ?1)",
                )?;
                let rows = st.query_map([server_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?;
                for row in rows {
                    let (playlist, track, index, source) = row?;
                    if let Some(asked) = wanted.get(&(source.as_str(), track.as_str())) {
                        entries.entry(playlist).or_default().push(api::PlaylistEntryRef {
                            track_id: asked.to_string(),
                            index: index.max(0) as u32,
                        });
                    }
                }
                Ok(())
            })?;
        }
        playlists
            .into_iter()
            .map(|p| {
                let synced = self.playlist_tracks_synced(&p.id)?;
                let mut list = entries.remove(&p.id).unwrap_or_default();
                list.sort_by_key(|e| e.index);
                Ok(api::PlaylistMembership {
                    playlist_id: p.id,
                    entries: list,
                    synced,
                })
            })
            .collect()
    }

    /// Whether the playlist's membership has been synced at least once.
    pub fn playlist_tracks_synced(&self, playlist_id: &str) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.query_row(
                "SELECT tracks_synced FROM playlists WHERE id = ?1",
                [playlist_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|v| v != 0))
        })
    }

    pub fn upsert_playlists(&self, playlists: &[Playlist], sync_gen: i64) -> DbResult<usize> {
        self.with_tx(|tx| upsert_playlists_in(tx, playlists, sync_gen))
    }

    /// Replace a playlist's membership.
    pub fn set_playlist_tracks(
        &self,
        server_id: &str,
        playlist_id: &str,
        track_ids: &[String],
    ) -> DbResult<()> {
        self.with_tx(|tx| set_playlist_tracks_in(tx, server_id, playlist_id, track_ids))
    }

    pub fn set_playlist_rules(
        &self,
        playlist_id: &str,
        rules_json: Option<&str>,
    ) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute("UPDATE playlists SET rules = ?2, is_smart = CASE WHEN ?2 IS NULL THEN is_smart ELSE 1 END WHERE id = ?1", params![playlist_id, rules_json])? > 0)
        })
    }

    pub fn playlist_rules(&self, playlist_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|c| {
            Ok(c.query_row(
                "SELECT rules FROM playlists WHERE id = ?1",
                [playlist_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
        })
    }

    pub fn delete_playlist(&self, playlist_id: &str) -> DbResult<bool> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                [playlist_id],
            )?;
            Ok(tx.execute("DELETE FROM playlists WHERE id = ?1", [playlist_id])? > 0)
        })
    }

    /// Playlists containing a track (for the `InPlaylist` filter and UI).
    pub fn playlists_containing(&self, track_id: &str) -> DbResult<Vec<String>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT DISTINCT playlist_id FROM playlist_tracks WHERE track_id = ?1",
            )?;
            let rows = st.query_map([track_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    // -- search -------------------------------------------------------------

    /// Local-first instant search: FTS5 prefix match over tracks (title,
    /// album, artist), albums (name, artist), artists (name), playlists by
    /// name, and lyrics already cached on this device. Ranked by FTS `bm25`.
    pub fn search(&self, server_id: &str, query: &str, limit: u32) -> DbResult<api::SearchResults> {
        let mut results = api::SearchResults {
            query: query.to_string(),
            ..Default::default()
        };
        let Some(match_expr) = fts_query(query) else {
            results.lyrics = self.lyrics_hits(server_id, query, limit)?;
            return Ok(results);
        };
        let lim = limit.max(1) as i64;
        self.with_conn(|c| {
            let track_cols = TRACK_COLUMNS.split(", ").map(|col| format!("t.{col}")).collect::<Vec<_>>().join(", ");
            let mut st = c.prepare_cached(&format!(
                "SELECT {track_cols} FROM tracks_fts f JOIN tracks t ON t.rowid = f.rowid WHERE tracks_fts MATCH ?1 AND (t.server_id = ?2 OR ?2 = '') ORDER BY bm25(tracks_fts, 3.0, 1.0, 2.0), t.title COLLATE NOCASE LIMIT ?3"
            ))?;
            let rows = st.query_map(params![match_expr, server_id, lim], track_from_row)?;
            results.tracks = rows.collect::<Result<Vec<_>, _>>()?.iter().map(crate::subsonic::convert::summary_of).collect();

            let album_cols = ALBUM_COLUMNS.split(", ").map(|col| format!("a.{col}")).collect::<Vec<_>>().join(", ");
            let mut st = c.prepare_cached(&format!(
                "SELECT {album_cols} FROM albums_fts f JOIN albums a ON a.rowid = f.rowid WHERE albums_fts MATCH ?1 AND (a.server_id = ?2 OR ?2 = '') ORDER BY bm25(albums_fts, 3.0, 1.0), a.name COLLATE NOCASE LIMIT ?3"
            ))?;
            let rows = st.query_map(params![match_expr, server_id, lim], album_from_row)?;
            results.albums = rows.collect::<Result<Vec<_>, _>>()?;

            let artist_cols = ARTIST_COLUMNS.split(", ").map(|col| format!("a.{col}")).collect::<Vec<_>>().join(", ");
            let mut st = c.prepare_cached(&format!(
                "SELECT {artist_cols} FROM artists_fts f JOIN artists a ON a.rowid = f.rowid WHERE artists_fts MATCH ?1 AND (a.server_id = ?2 OR ?2 = '') ORDER BY bm25(artists_fts), a.name COLLATE NOCASE LIMIT ?3"
            ))?;
            let rows = st.query_map(params![match_expr, server_id, lim], artist_from_row)?;
            results.artists = rows.collect::<Result<Vec<_>, _>>()?;

            let mut st = c.prepare_cached(&format!(
                "SELECT {PLAYLIST_COLUMNS} FROM playlists WHERE (?1 = '' OR server_id = ?1) AND (name LIKE '%' || ?2 || '%' ESCAPE '\\' OR REPLACE(name, '\\/', '/') LIKE '%' || ?2 || '%' ESCAPE '\\') ORDER BY name COLLATE NOCASE LIMIT ?3"
            ))?;
            // The unescaped name too, so "AC/DC" finds a playlist named `AC\/DC`
            // ([`crate::playlist_folders`]).
            let like = query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let rows = st.query_map(params![server_id, like, lim], playlist_from_row)?;
            results.playlists = rows.collect::<Result<Vec<_>, _>>()?;
            Ok(())
        })?;
        results.lyrics = self.lyrics_hits(server_id, query, limit)?;
        Ok(results)
    }

    /// Phrase matches in lyrics cached for this server. One hit per track.
    fn lyrics_hits(
        &self,
        server_id: &str,
        query: &str,
        limit: u32,
    ) -> DbResult<Vec<api::LyricHit>> {
        let Some(match_expr) = search::lyrics_match_expr(query) else {
            return Ok(vec![]);
        };
        let lim = (limit.max(1) as i64).saturating_mul(3);
        let track_cols = TRACK_COLUMNS
            .split(", ")
            .map(|col| format!("t.{col}"))
            .collect::<Vec<_>>()
            .join(", ");
        let n_cols = TRACK_COLUMNS.split(", ").count();
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "WITH fts AS MATERIALIZED (
                     SELECT s.server_id, s.track_id, bm25(lyrics_search_fts) AS score
                     FROM lyrics_search_fts f
                     JOIN lyrics_search s ON s.rowid = f.rowid
                     JOIN tracks t ON t.server_id = s.server_id AND t.id = s.track_id
                     WHERE lyrics_search_fts MATCH ?1 AND (?2 = '' OR s.server_id = ?2)
                 ),
                 ranked AS (
                     SELECT server_id, track_id, MIN(score) AS score
                     FROM fts
                     GROUP BY server_id, track_id
                     ORDER BY score
                     LIMIT ?3
                 )
                 SELECT {track_cols}, s.lines, s.source, json_extract(c.json, '$.tier')
                 FROM ranked r
                 JOIN lyrics_search s
                   ON s.server_id = r.server_id AND s.track_id = r.track_id
                 LEFT JOIN lyrics_cache c
                   ON c.server_id = s.server_id AND c.track_id = s.track_id AND c.source = s.source
                 JOIN tracks t ON t.server_id = s.server_id AND t.id = s.track_id
                 ORDER BY r.score, s.server_id, s.track_id"
            ))?;
            let rows = st.query_map(params![match_expr, server_id, lim], |row| {
                let track = track_from_row(row)?;
                let lines: String = row.get(n_cols)?;
                let source: String = row.get(n_cols + 1)?;
                let tier: Option<String> = row.get(n_cols + 2)?;
                Ok((track, lines, source, tier))
            })?;
            // Rows arrive best-match first. A later row for the same song
            // replaces the hit only when it is the copy the player shows
            // (higher timing tier first, then server > embedded > external).
            // Relevance stays the first row's.
            let mut hits: Vec<(api::LyricHit, (u8, u8))> = Vec::new();
            let mut index_of: HashMap<String, usize> = HashMap::new();
            let cap = limit.max(1) as usize;
            for row in rows {
                let (track, lines, source, tier) = row?;
                let Some(span) = search::find_in_stored(&lines, query) else {
                    continue;
                };
                let rank = lyric_hit_rank(tier.as_deref(), span.start_ms.is_some(), &source);
                let hit = api::LyricHit {
                    track: crate::subsonic::convert::summary_of(&track),
                    line: span.line,
                    match_start: span.match_start,
                    match_end: span.match_end,
                    start_ms: span.start_ms,
                };
                if let Some(&at) = index_of.get(&hit.track.id) {
                    if rank < hits[at].1 {
                        hits[at] = (hit, rank);
                    }
                    continue;
                }
                if hits.len() >= cap {
                    continue;
                }
                index_of.insert(hit.track.id.clone(), hits.len());
                hits.push((hit, rank));
            }
            Ok(hits.into_iter().map(|(hit, _)| hit).collect())
        })
    }

    // -- play history -------------------------------------------------------

    /// Record a play locally and bump `local_play_count`/`local_last_played`.
    pub fn record_play(
        &self,
        server_id: &str,
        track_id: &str,
        played_at: f64,
        played_ms: u32,
        scrobbled: bool,
        device_id: &str,
    ) -> DbResult<i64> {
        self.with_tx(|tx| {
            record_play_in(
                tx, server_id, track_id, played_at, played_ms, scrobbled, device_id,
            )
        })
    }

    pub fn mark_scrobbled(&self, history_id: i64) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE play_history SET scrobbled = 1 WHERE id = ?1",
                [history_id],
            )? > 0)
        })
    }

    /// Recent plays, newest first, with resolved track summaries.
    pub fn recently_played(&self, limit: u32) -> DbResult<Vec<api::PlayHistoryEntry>> {
        let rows: Vec<(api::TrackRef, f64, u32, bool, String)> = self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT track_id, played_at, played_ms, scrobbled, device_id, server_id FROM play_history ORDER BY played_at DESC, id DESC LIMIT ?1",
            )?;
            let rows = st.query_map([limit as i64], |r| {
                Ok((
                    api::TrackRef::new(r.get::<_, String>(5)?, r.get::<_, String>(0)?),
                    r.get::<_, f64>(1)?,
                    r.get::<_, i64>(2)?.max(0) as u32,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, String>(4)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let refs: Vec<api::TrackRef> = rows.iter().map(|r| r.0.clone()).collect();
        let tracks = self.tracks_by_refs(&refs)?;
        let mut out = Vec::with_capacity(rows.len());
        for (track, played_at, played_ms, scrobbled, device_id) in rows {
            let track = match tracks
                .iter()
                .find(|t| t.id == track.id && t.server_id == track.source)
            {
                Some(t) => crate::subsonic::convert::summary_of(t),
                None => TrackSummary {
                    id: track.id.clone(),
                    server_id: track.source.clone(),
                    title: track.id.clone(),
                    ..Default::default()
                },
            };
            out.push(api::PlayHistoryEntry {
                track,
                played_at,
                played_ms,
                scrobbled,
                device_id,
            });
        }
        Ok(out)
    }

    // -- accounts -----------------------------------------------------------

    pub fn upsert_account(&self, info: &api::AccountInfo, created_at: f64) -> DbResult<()> {
        let caps = serde_json::to_string(&info.capabilities)?;
        let features = serde_json::to_string(&info.features)?;
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO accounts(id, kind, url, username, name, last_sync, server_capabilities, capabilities, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, url = excluded.url, username = excluded.username,
                   name = excluded.name, last_sync = COALESCE(excluded.last_sync, accounts.last_sync),
                   server_capabilities = excluded.server_capabilities,
                   capabilities = excluded.capabilities",
                params![info.id, info.kind.as_str(), info.url, info.username, info.name, info.last_sync, caps, features, created_at],
            )?;
            tx.execute("DELETE FROM capabilities WHERE server_id = ?1", [&info.id])?;
            let mut st = tx.prepare_cached("INSERT INTO capabilities(server_id, name, enabled) VALUES (?1, ?2, ?3)")?;
            let c = &info.capabilities;
            for (name, enabled) in [
                ("openSubsonic", c.open_subsonic),
                ("transcodeOffset", c.transcode_offset),
                ("formPost", c.form_post),
                ("songLyrics", c.song_lyrics),
                ("sonicSimilarity", c.sonic_similarity),
                ("apiKeyAuthentication", c.api_key_authentication),
                ("transcoding", c.transcoding_extension),
                ("nativeApi", c.native_api),
                ("meetsFloor", c.meets_floor),
            ] {
                st.execute(params![info.id, name, enabled as i64])?;
            }
            Ok(())
        })
    }

    /// The install's account (a version-10 restore may have written
    /// several: the first Navidrome one wins, as migration 20 picks).
    pub fn account(&self) -> DbResult<Option<api::AccountInfo>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT id, kind, url, username, name, last_sync, server_capabilities, capabilities
                 FROM accounts ORDER BY (kind = 'navidrome') DESC, priority ASC, created_at ASC LIMIT 1",
            )?;
            let mut rows = st.query_map([], |r| {
                let kind: String = r.get(1)?;
                let caps: String = r.get(6)?;
                let features: String = r.get(7)?;
                let id: String = r.get(0)?;
                let kind = api::AccountKind::parse(&kind).unwrap_or_default();
                Ok(api::AccountInfo {
                    source: crate::provider::source_of(kind, &id),
                    id,
                    kind,
                    url: r.get(2)?,
                    username: r.get(3)?,
                    name: r.get(4)?,
                    last_sync: r.get(5)?,
                    capabilities: serde_json::from_str(&caps).unwrap_or_default(),
                    features: serde_json::from_str(&features).unwrap_or_default(),
                    last_sync_tracks: None,
                    reachable: false,
                })
            })?;
            Ok(rows.next().transpose()?)
        })
    }

    /// Forget every account row but `account_id`'s (anonymous YouTube
    /// Music signing in to Google: the `ytm` data stays for the new account).
    pub fn keep_only_account(&self, account_id: &str) -> DbResult<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM accounts WHERE id != ?1", [account_id])?;
            tx.execute(
                "DELETE FROM capabilities WHERE server_id != ?1",
                [account_id],
            )?;
            Ok(())
        })
    }

    pub fn set_account_last_sync(&self, account_id: &str, at: f64) -> DbResult<()> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE accounts SET last_sync = ?2 WHERE id = ?1",
                params![account_id, at],
            )?;
            Ok(())
        })
    }
}

/// Replace `server_id`'s genres with `genres` (one sync's, `sync_gen`).
pub(crate) fn replace_genres(
    tx: &rusqlite::Transaction,
    server_id: &str,
    genres: &[Genre],
    sync_gen: i64,
) -> DbResult<()> {
    let mut st = tx.prepare_cached(
        "INSERT INTO genres(server_id, name, song_count, album_count, sync_gen) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(server_id, name) DO UPDATE SET song_count = excluded.song_count, album_count = excluded.album_count, sync_gen = excluded.sync_gen",
    )?;
    for g in genres {
        st.execute(params![
            server_id,
            g.name,
            g.song_count,
            g.album_count,
            sync_gen
        ])?;
    }
    tx.execute(
        "DELETE FROM genres WHERE server_id = ?1 AND sync_gen < ?2",
        params![server_id, sync_gen],
    )?;
    Ok(())
}

fn track_where(server_id: &str, filter: &Option<WhereClause>) -> (String, Vec<Value>) {
    let mut params = vec![Value::Text(server_id.to_string())];
    let mut sql = "(server_id = ?1 OR ?1 = '')".to_string();
    if let Some(f) = filter {
        if !f.is_empty() {
            // Renumber: filter params are appended after server_id, so its `?` must be positional-unnumbered.
            sql.push_str(" AND (");
            sql.push_str(&f.sql);
            sql.push(')');
            params.extend(f.params.iter().cloned());
        }
    }
    (sql, params)
}

fn album_where(q: &AlbumQuery) -> (String, Vec<Value>) {
    let mut params = vec![Value::Text(q.server_id.clone())];
    let mut sql = "(server_id = ?1 OR ?1 = '')".to_string();
    if let Some(a) = &q.artist_id {
        params.push(Value::Text(a.clone()));
        sql.push_str(&format!(" AND artist_id = ?{}", params.len()));
    }
    if let Some(g) = &q.genre {
        params.push(Value::Text(g.clone()));
        sql.push_str(&format!(" AND genre = ?{}", params.len()));
    }
    if !q.exclude.is_empty() {
        params.push(Value::Text(ids_json(&q.exclude)));
        sql.push_str(&format!(" AND {}", not_in_ids(params.len())));
    }
    (sql, params)
}

/// `ids` as a JSON array, the parameter [`not_in_ids`] reads.
fn ids_json(ids: &[String]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".into())
}

/// A row whose `id` isn't in the JSON array of ids bound at `?{param}`.
fn not_in_ids(param: usize) -> String {
    format!("id NOT IN (SELECT value FROM json_each(?{param}))")
}

pub(crate) fn upsert_tracks_in(
    tx: &Connection,
    tracks: &[Track],
    changed_ms: &[Option<f64>],
    sync_gen: i64,
) -> DbResult<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO tracks(id, server_id, title, album_id, album, artist_id, artist, album_artist, track_number, disc_number, year, genre, duration_ms, bit_rate, sample_rate, bit_depth, channels, suffix, content_type, size_bytes, path, cover_art, rating, loved, play_count, last_played, created, changed, rg_track_gain, rg_track_peak, rg_album_gain, rg_album_peak, bpm, mood, music_brainz_id, explicit, comment, is_compilation, sync_gen, artists, isrc, offline)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, COALESCE((SELECT is_compilation FROM albums WHERE albums.server_id = ?2 AND albums.id = ?4), 0), ?38, ?39, ?40,
           -- A new row learns what is already on the device (pins and the
           -- stream cache outlive the mirror): `Downloads::refresh_offline`'s
           -- order, codes as in `offline_to_i64`.
           CASE
             WHEN EXISTS (SELECT 1 FROM pin_tracks p WHERE p.server_id = ?2 AND p.track_id = ?1 AND p.state = 'done') THEN 2
             WHEN EXISTS (SELECT 1 FROM pin_tracks p WHERE p.server_id = ?2 AND p.track_id = ?1 AND p.state IN ('wanted', 'downloading')) THEN 3
             WHEN EXISTS (SELECT 1 FROM cache_entries c WHERE c.server_id = ?2 AND c.track_id = ?1 AND c.complete = 1) THEN 1
             ELSE 0
           END)
         ON CONFLICT(server_id, id) DO UPDATE SET
           title = excluded.title, album_id = excluded.album_id, album = excluded.album, artist_id = excluded.artist_id, artist = excluded.artist, album_artist = excluded.album_artist,
           track_number = excluded.track_number, disc_number = excluded.disc_number, year = excluded.year, genre = excluded.genre, duration_ms = excluded.duration_ms,
           bit_rate = excluded.bit_rate, sample_rate = excluded.sample_rate, bit_depth = excluded.bit_depth, channels = excluded.channels, suffix = excluded.suffix,
           content_type = excluded.content_type, size_bytes = excluded.size_bytes, path = excluded.path, cover_art = excluded.cover_art,
           rating = excluded.rating, loved = excluded.loved, play_count = excluded.play_count, last_played = excluded.last_played, created = excluded.created, changed = excluded.changed,
           rg_track_gain = excluded.rg_track_gain, rg_track_peak = excluded.rg_track_peak, rg_album_gain = excluded.rg_album_gain, rg_album_peak = excluded.rg_album_peak,
           bpm = COALESCE(excluded.bpm, tracks.bpm), mood = COALESCE(excluded.mood, tracks.mood),
           music_brainz_id = excluded.music_brainz_id, explicit = excluded.explicit, comment = excluded.comment,
           is_compilation = excluded.is_compilation, sync_gen = excluded.sync_gen, artists = excluded.artists, isrc = excluded.isrc",
    )?;
    let mut n = 0;
    for (i, t) in tracks.iter().enumerate() {
        let rg = t.replay_gain.clone().unwrap_or_default();
        let sonic = t.sonic.clone().unwrap_or_default();
        let changed = changed_ms.get(i).copied().flatten();
        let artists = if t.artists.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&t.artists)?)
        };
        n += st.execute(params![
            t.id,
            t.server_id,
            t.title,
            t.album_id,
            t.album,
            t.artist_id,
            t.artist,
            t.album_artist,
            t.track_number,
            t.disc_number,
            t.year,
            t.genre,
            t.duration_ms,
            t.bit_rate,
            t.sample_rate,
            t.bit_depth,
            t.channels,
            t.suffix,
            t.content_type,
            t.size_bytes,
            t.path,
            t.cover_art,
            t.rating.min(5),
            t.loved as i64,
            t.play_count,
            t.last_played,
            t.created,
            changed,
            rg.track_gain_db,
            rg.track_peak,
            rg.album_gain_db,
            rg.album_peak,
            sonic.bpm,
            sonic.mood,
            t.music_brainz_id,
            t.explicit as i64,
            t.comment,
            sync_gen,
            artists,
            t.isrc,
        ])?;
    }
    Ok(n)
}

pub(crate) fn upsert_albums_in(
    tx: &Connection,
    albums: &[Album],
    changed_ms: &[Option<f64>],
    sync_gen: i64,
) -> DbResult<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO albums(id, server_id, name, artist_id, artist, year, genre, song_count, duration_ms, cover_art, rating, loved, play_count, created, changed, last_played, is_compilation, music_brainz_id, rg_album_gain, rg_album_peak, sync_gen, release_types)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
         ON CONFLICT(server_id, id) DO UPDATE SET
           name = excluded.name, artist_id = excluded.artist_id, artist = excluded.artist, year = excluded.year, genre = excluded.genre,
           song_count = excluded.song_count, duration_ms = excluded.duration_ms, cover_art = excluded.cover_art, rating = excluded.rating, loved = excluded.loved,
           play_count = excluded.play_count, created = excluded.created, changed = excluded.changed, last_played = excluded.last_played, is_compilation = excluded.is_compilation,
           music_brainz_id = excluded.music_brainz_id, rg_album_gain = excluded.rg_album_gain, rg_album_peak = excluded.rg_album_peak, sync_gen = excluded.sync_gen,
           release_types = excluded.release_types",
    )?;
    let mut comp = tx.prepare_cached("UPDATE tracks SET is_compilation = ?3 WHERE server_id = ?1 AND album_id = ?2 AND is_compilation != ?3")?;
    let mut n = 0;
    for (i, a) in albums.iter().enumerate() {
        let rg = a.replay_gain.clone().unwrap_or_default();
        let changed = changed_ms.get(i).copied().flatten();
        n += st.execute(params![
            a.id,
            a.server_id,
            a.name,
            a.artist_id,
            a.artist,
            a.year,
            a.genre,
            a.song_count,
            a.duration_ms,
            a.cover_art,
            a.rating.min(5),
            a.loved as i64,
            a.play_count,
            a.created,
            changed,
            a.last_played,
            a.is_compilation as i64,
            a.music_brainz_id,
            rg.album_gain_db,
            rg.album_peak,
            sync_gen,
            a.release_types.join(","),
        ])?;
        comp.execute(params![a.server_id, a.id, a.is_compilation as i64])?;
    }
    Ok(n)
}

pub(crate) fn upsert_artists_in(
    tx: &Connection,
    artists: &[Artist],
    sync_gen: i64,
) -> DbResult<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO artists(id, server_id, name, album_count, song_count, cover_art, artist_image_url, loved, music_brainz_id, biography, sync_gen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(server_id, id) DO UPDATE SET
           name = excluded.name, album_count = excluded.album_count, song_count = CASE WHEN excluded.song_count > 0 THEN excluded.song_count ELSE artists.song_count END,
           cover_art = excluded.cover_art, artist_image_url = excluded.artist_image_url, loved = excluded.loved, music_brainz_id = excluded.music_brainz_id,
           biography = COALESCE(excluded.biography, artists.biography), sync_gen = excluded.sync_gen",
    )?;
    let mut n = 0;
    for a in artists {
        n += st.execute(params![
            a.id,
            a.server_id,
            a.name,
            a.album_count,
            a.song_count,
            a.cover_art,
            a.artist_image_url,
            a.loved as i64,
            a.music_brainz_id,
            a.biography,
            sync_gen,
        ])?;
    }
    Ok(n)
}

pub(crate) fn upsert_playlists_in(
    tx: &Connection,
    playlists: &[Playlist],
    sync_gen: i64,
) -> DbResult<usize> {
    let mut st = tx.prepare_cached(
        "INSERT INTO playlists(id, server_id, name, comment, owner, public, song_count, duration_ms, cover_art, created, changed, is_smart, is_mine, sync_gen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(server_id, id) DO UPDATE SET
           name = excluded.name, comment = excluded.comment, owner = excluded.owner, public = excluded.public, song_count = excluded.song_count,
           duration_ms = excluded.duration_ms, cover_art = excluded.cover_art, created = excluded.created, changed = excluded.changed,
           is_smart = excluded.is_smart, is_mine = excluded.is_mine, sync_gen = excluded.sync_gen",
    )?;
    let mut n = 0;
    for p in playlists {
        n += st.execute(params![
            p.id,
            p.server_id,
            p.name,
            p.comment,
            p.owner,
            p.public as i64,
            p.song_count,
            p.duration_ms,
            p.cover_art,
            p.created,
            p.changed,
            p.is_smart as i64,
            p.is_mine as i64,
            sync_gen,
        ])?;
    }
    Ok(n)
}

pub(crate) fn set_playlist_tracks_in(
    tx: &Connection,
    server_id: &str,
    playlist_id: &str,
    track_ids: &[String],
) -> DbResult<()> {
    tx.execute(
        "DELETE FROM playlist_tracks WHERE server_id = ?1 AND playlist_id = ?2",
        [server_id, playlist_id],
    )?;
    let mut st = tx.prepare_cached("INSERT INTO playlist_tracks(server_id, playlist_id, position, track_id) VALUES (?1, ?2, ?3, ?4)")?;
    for (i, id) in track_ids.iter().enumerate() {
        st.execute(params![server_id, playlist_id, i as i64, id])?;
    }
    tx.execute(
        "UPDATE playlists SET tracks_synced = 1, song_count = ?3 WHERE server_id = ?1 AND id = ?2",
        params![server_id, playlist_id, track_ids.len() as i64],
    )?;
    Ok(())
}

/// Mark-and-sweep: delete rows of `table` for the server not seen in `gen`.
pub(crate) fn sweep(
    tx: &Connection,
    table: &str,
    server_id: &str,
    sync_gen: i64,
) -> DbResult<usize> {
    let n = tx.execute(
        &format!("DELETE FROM {table} WHERE server_id = ?1 AND sync_gen < ?2"),
        params![server_id, sync_gen],
    )?;
    if table == "playlists" {
        tx.execute(
            "DELETE FROM playlist_tracks WHERE server_id = ?1 AND playlist_id NOT IN (SELECT id FROM playlists WHERE server_id = ?1)",
            [server_id],
        )?;
    }
    Ok(n)
}

/// One chunk of a mark-and-sweep: delete at most `limit` of `server_id`'s
/// rows in `table` that the sync generation `sync_gen` did not see. Returns
/// how many went (fewer than `limit`: the sweep of `table` is done).
pub(crate) fn sweep_chunk(
    tx: &Connection,
    table: &str,
    server_id: &str,
    sync_gen: i64,
    limit: usize,
) -> DbResult<usize> {
    Ok(tx.execute(
        &format!(
            "DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE server_id = ?1 AND sync_gen < ?2 LIMIT ?3)"
        ),
        params![server_id, sync_gen, limit as i64],
    )?)
}

/// Artists' and albums' derived song counts, from one grouped pass over
/// `server_id`'s tracks. Only rows whose count changes are written; an
/// album keeps a count the server gave it.
pub(crate) fn update_song_counts(tx: &Connection, server_id: &str) -> DbResult<()> {
    tx.execute(
        "UPDATE artists SET song_count = c.n
         FROM (SELECT artist_id AS id, count(*) AS n FROM tracks WHERE server_id = ?1 AND artist_id IS NOT NULL GROUP BY artist_id) AS c
         WHERE artists.server_id = ?1 AND artists.id = c.id AND artists.song_count IS NOT c.n",
        [server_id],
    )?;
    tx.execute(
        "UPDATE artists SET song_count = 0
         WHERE server_id = ?1 AND song_count IS NOT 0
           AND id NOT IN (SELECT artist_id FROM tracks WHERE server_id = ?1 AND artist_id IS NOT NULL)",
        [server_id],
    )?;
    tx.execute(
        "UPDATE albums SET song_count = c.n
         FROM (SELECT album_id AS id, count(*) AS n FROM tracks WHERE server_id = ?1 AND album_id IS NOT NULL GROUP BY album_id) AS c
         WHERE albums.server_id = ?1 AND albums.id = c.id AND albums.song_count = 0",
        [server_id],
    )?;
    Ok(())
}

impl From<Vec<Value>> for WhereClause {
    fn from(params: Vec<Value>) -> Self {
        WhereClause {
            sql: String::new(),
            params,
        }
    }
}

#[allow(dead_code)]
fn _assert_tosql(_: &dyn ToSql) {}

/// The `play_history` row already recorded for the play of `track_id`
/// that started at `played_at` (a play's identity), if any.
pub fn recorded_play_in(
    tx: &Connection,
    server_id: &str,
    track_id: &str,
    played_at: f64,
) -> DbResult<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT id FROM play_history WHERE server_id = ?1 AND track_id = ?2 AND played_at = ?3",
            params![server_id, track_id, played_at],
            |r| r.get(0),
        )
        .optional()?)
}

/// [`Db::record_play`] inside the caller's transaction: a `play_history`
/// row (returning its id) and the track's `local_play_count` /
/// `local_last_played` bump. The one place this device's own plays are
/// written ([`import_plays_in`] writes other devices').
///
/// A play is recorded once: when this play (track and start) already has a
/// row (it came back to this device after a handoff and reached its
/// threshold here again, or another device shared it first), that row's id
/// is returned and nothing is counted twice; it is only marked `scrobbled`
/// if this verdict says so, and a shared row becomes this device's own.
pub fn record_play_in(
    tx: &Connection,
    server_id: &str,
    track_id: &str,
    played_at: f64,
    played_ms: u32,
    scrobbled: bool,
    device_id: &str,
) -> DbResult<i64> {
    if let Some(id) = recorded_play_in(tx, server_id, track_id, played_at)? {
        tx.execute(
            "UPDATE play_history SET remote = 0, scrobbled = MAX(scrobbled, ?2) WHERE id = ?1",
            params![id, scrobbled as i64],
        )?;
        return Ok(id);
    }
    tx.execute(
        "INSERT INTO play_history(server_id, track_id, played_at, played_ms, scrobbled, device_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![server_id, track_id, played_at, played_ms, scrobbled as i64, device_id],
    )?;
    let id = tx.last_insert_rowid();
    bump_local_plays(tx, server_id, track_id, played_at)?;
    Ok(id)
}

/// Whether this device recorded the play itself (a row another device
/// shared does not count: this device's verdict on it is still its own).
pub fn recorded_own_play_in(
    tx: &Connection,
    server_id: &str,
    track_id: &str,
    played_at: f64,
) -> DbResult<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM play_history WHERE server_id = ?1 AND track_id = ?2 AND played_at = ?3 AND remote = 0",
            params![server_id, track_id, played_at],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn bump_local_plays(
    tx: &Connection,
    server_id: &str,
    track_id: &str,
    played_at: f64,
) -> DbResult<()> {
    tx.execute(
        "UPDATE tracks SET local_play_count = local_play_count + 1,
             local_last_played = MAX(COALESCE(local_last_played, ?3), ?3)
         WHERE server_id = ?1 AND id = ?2",
        params![server_id, track_id, played_at],
    )?;
    Ok(())
}

/// Plays read from a room's shared log (`log_id`): each one of a source in
/// `sources` (the sources this device has; a play's source is its
/// account id, the same on every device) that this device has no row for is
/// recorded as `remote` (never as scrobbled: whether the server has it is
/// the recording device's business, and a flag here would stop this device
/// from ever submitting the same play itself) and counts toward the track's
/// local stats. Every play recorded, new or not, is noted as held by that
/// log so it is never pushed back. Returns how many were new.
pub fn import_plays_in(
    tx: &Connection,
    plays: &[crate::connect::wire::PlayRecord],
    sources: &[String],
    log_id: &str,
) -> DbResult<usize> {
    let mut added = 0;
    for p in plays {
        let (source, track) = (&p.track_id.source, &p.track_id.id);
        if track.is_empty() || !p.played_at.is_finite() || !sources.contains(source) {
            continue;
        }
        let id = match recorded_play_in(tx, source, track, p.played_at)? {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO play_history(server_id, track_id, played_at, played_ms, scrobbled, device_id, remote) VALUES (?1, ?2, ?3, ?4, 0, ?5, 1)",
                    params![source, track, p.played_at, p.played_ms, p.device_id],
                )?;
                bump_local_plays(tx, source, track, p.played_at)?;
                added += 1;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "INSERT OR IGNORE INTO play_relays(history_id, log_id) VALUES (?1, ?2)",
            params![id, log_id],
        )?;
    }
    Ok(added)
}

/// Plays since `since` (epoch ms), of every source, that the log `log_id`
/// is not known to hold, oldest recorded first, at most `limit`:
/// `(row id, play)`.
pub fn unrelayed_plays_in(
    tx: &Connection,
    log_id: &str,
    since: f64,
    limit: usize,
) -> DbResult<Vec<(i64, crate::connect::wire::PlayRecord)>> {
    let mut st = tx.prepare_cached(
        "SELECT h.id, h.server_id, h.track_id, h.played_at, h.played_ms, h.device_id FROM play_history h
         WHERE h.played_at >= ?2
           AND NOT EXISTS (SELECT 1 FROM play_relays r WHERE r.history_id = h.id AND r.log_id = ?1)
         ORDER BY h.id LIMIT ?3",
    )?;
    let rows = st.query_map(params![log_id, since, limit as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            crate::connect::wire::PlayRecord {
                track_id: api::TrackRef::new(r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                played_at: r.get(3)?,
                played_ms: r.get::<_, i64>(4)?.clamp(0, i64::from(u32::MAX)) as u32,
                device_id: r.get(5)?,
                seq: 0,
            },
        ))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// The log `log_id` holds these plays (the room acknowledged them).
pub fn mark_relayed_in(tx: &Connection, ids: &[i64], log_id: &str) -> DbResult<()> {
    let mut st =
        tx.prepare_cached("INSERT OR IGNORE INTO play_relays(history_id, log_id) VALUES (?1, ?2)")?;
    for id in ids {
        st.execute(params![id, log_id])?;
    }
    Ok(())
}

/// Forget relay notes of plays older than `before` (no room keeps them).
pub fn prune_play_relays_in(tx: &Connection, before: f64) -> DbResult<()> {
    tx.execute(
        "DELETE FROM play_relays WHERE history_id IN (SELECT id FROM play_history WHERE played_at < ?1)",
        [before],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::WallClock;

    fn t(id: &str, title: &str, album: &str, artist: &str) -> Track {
        Track {
            id: id.into(),
            server_id: "s".into(),
            title: title.into(),
            album_id: Some(format!("al-{album}")),
            album: Some(album.into()),
            artist_id: Some(format!("ar-{artist}")),
            artist: Some(artist.into()),
            album_artist: Some(artist.into()),
            duration_ms: 1000,
            created: Some(1.0),
            ..Default::default()
        }
    }

    #[test]
    fn a_new_track_row_learns_what_is_already_on_the_device() {
        // Pins and the stream cache outlive a mirror rebuild (or a restore):
        // the first sync's rows say what's downloaded, wanted and cached.
        let db = Db::open_in_memory().unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "INSERT INTO pin_tracks(server_id, target_kind, target_id, track_id, state) VALUES
                   ('s', 'album', 'al', 'done', 'done'), ('s', 'album', 'al', 'wanted', 'wanted'),
                   ('s', 'album', 'al', 'both', 'done'), ('other', 'album', 'al', 'elsewhere', 'done');
                 INSERT INTO cache_entries(server_id, track_id, path, created_at, last_used_at, complete) VALUES
                   ('s', 'cached', '/c', 1, 1, 1), ('s', 'partial', '/p', 1, 1, 0), ('s', 'both', '/b', 1, 1, 1);",
            )?;
            Ok(())
        })
        .unwrap();
        let ids = [
            "done",
            "wanted",
            "both",
            "cached",
            "partial",
            "elsewhere",
            "none",
        ];
        let tracks: Vec<Track> = ids.iter().map(|id| t(id, id, "A", "B")).collect();
        db.upsert_tracks(&tracks, &[], 1).unwrap();
        let offline = |id: &str| db.track(id).unwrap().unwrap().offline;
        assert_eq!(offline("done"), OfflineState::Downloaded);
        assert_eq!(offline("both"), OfflineState::Downloaded);
        assert_eq!(offline("wanted"), OfflineState::Downloading);
        assert_eq!(offline("cached"), OfflineState::Cached);
        assert_eq!(offline("partial"), OfflineState::None);
        assert_eq!(
            offline("elsewhere"),
            OfflineState::None,
            "another account's pin"
        );
        assert_eq!(offline("none"), OfflineState::None);
        // An update leaves the column to the downloads layer.
        db.set_track_offline("s", "none", OfflineState::Cached)
            .unwrap();
        db.upsert_tracks(&tracks, &[], 2).unwrap();
        assert_eq!(offline("none"), OfflineState::Cached);
    }

    /// Track ids are only unique per server: offline and lyrics flags are
    /// written to one account's row, never to another account's song that
    /// happens to share the id.
    #[test]
    fn offline_and_lyrics_flags_are_per_account() {
        let db = Db::open_in_memory().unwrap();
        let a = t("same", "Song", "A", "B");
        let mut b = a.clone();
        b.server_id = "other".into();
        db.upsert_tracks(&[a], &[], 1).unwrap();
        db.upsert_tracks(&[b], &[], 1).unwrap();
        assert!(db
            .set_track_offline("s", "same", OfflineState::Downloaded)
            .unwrap());
        assert!(db.set_track_has_lyrics("other", "same", true).unwrap());
        assert!(!db
            .set_track_offline("nobody", "same", OfflineState::Cached)
            .unwrap());
        let row = |sid: &str| -> (i64, i64) {
            db.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT offline, has_lyrics FROM tracks WHERE server_id = ?1 AND id = 'same'",
                    [sid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap()
        };
        assert_eq!(row("s"), (offline_to_i64(OfflineState::Downloaded), 0));
        assert_eq!(row("other"), (offline_to_i64(OfflineState::None), 1));
    }

    #[test]
    fn ratings_and_loves_are_per_account() {
        let db = Db::open_in_memory().unwrap();
        let a = t("same", "Song", "A", "B");
        let mut b = a.clone();
        b.server_id = "other".into();
        db.upsert_tracks(&[a], &[], 1).unwrap();
        db.upsert_tracks(&[b], &[], 1).unwrap();
        assert!(db.set_track_rating("s", "same", 4).unwrap());
        assert!(db.set_track_loved("other", "same", true).unwrap());
        assert!(!db.set_track_rating("nobody", "same", 1).unwrap());
        let row = |sid: &str| {
            let t = db
                .track_ref(&api::TrackRef::new(sid, "same"))
                .unwrap()
                .unwrap();
            (t.rating, t.loved)
        };
        assert_eq!(row("s"), (4, false));
        assert_eq!(row("other"), (0, true));
    }

    #[test]
    fn a_tracks_artists_round_trip_through_the_mirror() {
        let db = Db::open_in_memory().unwrap();
        let mut a = t("1", "Harbour Lights", "Night Ferries", "Marlowe Reed");
        a.artist = Some("Marlowe Reed feat. Juno".into());
        a.artists = vec![
            api::ArtistRef {
                id: Some("ar7".into()),
                name: "Marlowe Reed".into(),
            },
            api::ArtistRef {
                id: Some("ar8".into()),
                name: "Juno".into(),
            },
        ];
        db.upsert_tracks(std::slice::from_ref(&a), &[None], 1)
            .unwrap();
        let back = db.track("1").unwrap().unwrap();
        assert_eq!(back.artists, a.artists);
        assert_eq!(back.artist.as_deref(), Some("Marlowe Reed feat. Juno"));
        // A later sync without the list (a plain Subsonic server): the one artist it names.
        let mut plain = a.clone();
        plain.artists.clear();
        db.upsert_tracks(&[plain], &[None], 2).unwrap();
        let back = db.track("1").unwrap().unwrap();
        assert_eq!(back.artists.len(), 1);
        assert_eq!(back.artists[0].name, "Marlowe Reed feat. Juno");
    }

    /// A guest the server lists no artist row for still has a page: their name and songs from
    /// the tracks that credit them, and the albums they are on as "Featured on". Their own
    /// album's artist is not featured on it; a later plain sync (no artist list) keeps the
    /// primary artist credited.
    #[test]
    fn a_guest_without_an_artist_row_is_found_through_their_credits() {
        let db = Db::open_in_memory().unwrap();
        let album = |id: &str, artist: &str, year: u32| Album {
            id: id.into(),
            server_id: "s".into(),
            name: id.into(),
            artist_id: Some(artist.into()),
            year: Some(year),
            ..Default::default()
        };
        db.upsert_albums(
            &[
                album("al-Night", "ar-Marlowe", 2019),
                album("al-Later", "ar-Marlowe", 2023),
                album("al-Own", "ar-Juno", 2021),
            ],
            &[None, None, None],
            1,
        )
        .unwrap();
        let credits = |id: &str, album: &str| {
            let mut x = t(id, id, album, "Marlowe");
            x.artists = vec![
                api::ArtistRef {
                    id: Some("ar-Marlowe".into()),
                    name: "Marlowe".into(),
                },
                api::ArtistRef {
                    id: Some("ar-Juno".into()),
                    name: "Juno".into(),
                },
            ];
            x
        };
        let solo = t("3", "Solo", "Night", "Marlowe");
        // Their own song names them only in its artist string: the credits' name wins.
        let mut own = t("4", "Own", "Own", "Juno");
        own.artist = Some("Juno feat. Marlowe".into());
        db.upsert_tracks(
            &[credits("1", "Night"), credits("2", "Later"), solo, own],
            &[None; 4],
            1,
        )
        .unwrap();
        // The same library mirrored from a second server stays out of the first's answers.
        let mut twin = credits("1", "Night");
        twin.server_id = "s2".into();
        db.upsert_tracks(&[twin], &[None], 1).unwrap();
        db.upsert_albums(
            &[Album {
                server_id: "s2".into(),
                ..album("al-Night", "ar-Marlowe", 2019)
            }],
            &[None],
            1,
        )
        .unwrap();
        // Only Juno's own album gives them an artist row on a real server; here neither has one.
        let juno = db
            .artist_or_credited("ar-Juno", Some("s"))
            .unwrap()
            .unwrap();
        assert_eq!(juno.name, "Juno");
        assert_eq!(juno.server_id, "s");
        assert_eq!(juno.song_count, 3);
        let ids = |v: Vec<Album>| v.into_iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(
            ids(db.artist_appears_on("ar-Juno", Some("s")).unwrap()),
            vec!["al-Later", "al-Night"]
        );
        assert!(db.artist_appears_on("ar-Marlowe", None).unwrap().is_empty());
        assert_eq!(
            db.artist_or_credited("ar-Marlowe", None)
                .unwrap()
                .unwrap()
                .name,
            "Marlowe"
        );
        assert!(db.artist_or_credited("ar-Nobody", None).unwrap().is_none());
        // A row from the server wins over the stand-in.
        db.upsert_artists(
            &[Artist {
                id: "ar-Juno".into(),
                server_id: "s".into(),
                name: "JUNO".into(),
                album_count: 1,
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        assert_eq!(
            db.artist_or_credited("ar-Juno", Some("s"))
                .unwrap()
                .unwrap()
                .name,
            "JUNO"
        );
    }

    /// Artists by plays and by newest album go by the albums they are the album artist of; one
    /// with no albums sorts last in both directions; the shuffle pages consistently.
    #[test]
    fn artists_sort_by_their_albums_with_album_less_artists_last() {
        let db = Db::open_in_memory().unwrap();
        let album = |id: &str, artist: &str, created: f64, plays: u32| Album {
            id: id.into(),
            server_id: "s".into(),
            name: id.into(),
            artist_id: Some(artist.into()),
            created: Some(created),
            play_count: plays,
            ..Default::default()
        };
        db.upsert_albums(
            &[
                album("a1", "ar-old", 100.0, 5),
                album("a2", "ar-new", 300.0, 1),
                album("a3", "ar-new", 200.0, 1),
            ],
            &[None, None, None],
            1,
        )
        .unwrap();
        let artist = |id: &str, name: &str| Artist {
            id: id.into(),
            server_id: "s".into(),
            name: name.into(),
            ..Default::default()
        };
        db.upsert_artists(
            &[
                artist("ar-old", "Old"),
                artist("ar-new", "New"),
                artist("ar-none", "Albumless"),
            ],
            1,
        )
        .unwrap();
        let all = Page {
            offset: 0,
            limit: 10,
        };
        let ids = |sort, desc| -> Vec<String> {
            db.artist_page_sorted("s", all.clone(), sort, desc, &[])
                .unwrap()
                .items
                .into_iter()
                .map(|a| a.id)
                .collect()
        };
        assert_eq!(
            ids(SortOrder::PlayCount, true),
            ["ar-old", "ar-new", "ar-none"]
        );
        assert_eq!(
            ids(SortOrder::PlayCount, false),
            ["ar-new", "ar-old", "ar-none"]
        );
        assert_eq!(
            ids(SortOrder::DateAdded, true),
            ["ar-new", "ar-old", "ar-none"]
        );
        assert_eq!(
            ids(SortOrder::DateAdded, false),
            ["ar-old", "ar-new", "ar-none"]
        );
        // The shuffle is the same order page by page as in one go.
        let whole = ids(SortOrder::Random, false);
        let paged: Vec<String> = (0..3)
            .flat_map(|offset| {
                db.artist_page_sorted(
                    "s",
                    Page { offset, limit: 1 },
                    SortOrder::Random,
                    false,
                    &[],
                )
                .unwrap()
                .items
            })
            .map(|a| a.id)
            .collect();
        assert_eq!(paged, whole);
    }

    fn seeded() -> Db {
        let db = Db::open_in_memory().unwrap();
        let mut a = t("1", "Roygbiv", "Music Has the Right", "Boards of Canada");
        a.rating = 5;
        a.year = Some(1998);
        a.play_count = 10;
        a.sonic = Some(api::SonicAttributes {
            bpm: Some(81.0),
            ..Default::default()
        });
        let mut b = t("2", "Aquarius", "Music Has the Right", "Boards of Canada");
        b.rating = 3;
        b.year = Some(1998);
        b.loved = true;
        let mut c = t("3", "Smooth Operator", "Diamond Life", "Sade");
        c.year = Some(1984);
        c.genre = Some("Soul".into());
        db.upsert_tracks(&[a, b, c], &[None, None, Some(5.0)], 1)
            .unwrap();
        db.upsert_albums(
            &[
                Album {
                    id: "al-Music Has the Right".into(),
                    server_id: "s".into(),
                    name: "Music Has the Right".into(),
                    artist: Some("Boards of Canada".into()),
                    artist_id: Some("ar-Boards of Canada".into()),
                    year: Some(1998),
                    release_types: vec!["ep".into(), "live".into()],
                    ..Default::default()
                },
                Album {
                    id: "al-Diamond Life".into(),
                    server_id: "s".into(),
                    name: "Diamond Life".into(),
                    artist: Some("Sade".into()),
                    artist_id: Some("ar-Sade".into()),
                    year: Some(1984),
                    genre: Some("Soul".into()),
                    is_compilation: true,
                    ..Default::default()
                },
            ],
            &[None, None],
            1,
        )
        .unwrap();
        db.upsert_artists(
            &[
                Artist {
                    id: "ar-Boards of Canada".into(),
                    server_id: "s".into(),
                    name: "Boards of Canada".into(),
                    album_count: 1,
                    ..Default::default()
                },
                Artist {
                    id: "ar-Sade".into(),
                    server_id: "s".into(),
                    name: "Sade".into(),
                    album_count: 1,
                    ..Default::default()
                },
            ],
            1,
        )
        .unwrap();
        db.upsert_playlists(
            &[Playlist {
                id: "pl".into(),
                server_id: "s".into(),
                name: "Evening Mix".into(),
                is_mine: true,
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        db.set_playlist_tracks("s", "pl", &["3".into(), "1".into()])
            .unwrap();
        db
    }

    #[test]
    fn upsert_roundtrips_every_column() {
        let db = Db::open_in_memory().unwrap();
        let full = Track {
            id: "x".into(),
            server_id: "s".into(),
            title: "T".into(),
            album_id: Some("a".into()),
            album: Some("A".into()),
            artist_id: Some("r".into()),
            artist: Some("R".into()),
            album_artist: Some("AR".into()),
            track_number: Some(3),
            disc_number: Some(2),
            year: Some(2001),
            genre: Some("G".into()),
            duration_ms: 123_456,
            bit_rate: Some(320),
            sample_rate: Some(48000),
            bit_depth: Some(24),
            channels: Some(2),
            suffix: Some("flac".into()),
            content_type: Some("audio/flac".into()),
            size_bytes: Some(9.5e6),
            path: Some("p/q.flac".into()),
            cover_art: Some("ca".into()),
            rating: 4,
            loved: true,
            play_count: 9,
            last_played: Some(1.5e12),
            created: Some(1.4e12),
            replay_gain: Some(api::ReplayGain {
                track_gain_db: Some(-1.0),
                track_peak: Some(0.9),
                album_gain_db: Some(-2.0),
                album_peak: Some(0.8),
            }),
            sonic: Some(api::SonicAttributes {
                bpm: Some(120.0),
                mood: Some("happy".into()),
                ..Default::default()
            }),
            offline: OfflineState::None,
            music_brainz_id: Some("mb".into()),
            explicit: true,
            comment: Some("c".into()),
            isrc: Some("USRC17607839".into()),
            artists: vec![
                api::ArtistRef {
                    id: Some("ar".into()),
                    name: "A".into(),
                },
                api::ArtistRef {
                    id: None,
                    name: "B".into(),
                },
            ],
        };
        db.upsert_tracks(std::slice::from_ref(&full), &[Some(7.0)], 1)
            .unwrap();
        let back = db.track("x").unwrap().unwrap();
        assert_eq!(back, full);
        // local columns survive a re-upsert
        db.set_track_offline("s", "x", OfflineState::Downloaded)
            .unwrap();
        db.set_track_sonic(
            "x",
            &api::SonicAttributes {
                energy: Some(0.7),
                key: Some("Am".into()),
                ..Default::default()
            },
        )
        .unwrap();
        db.record_play("s", "x", 2.0e12, 100_000, false, "dev")
            .unwrap();
        let mut again = full.clone();
        again.title = "T2".into();
        again.sonic = None;
        db.upsert_tracks(&[again], &[None], 2).unwrap();
        let back = db.track("x").unwrap().unwrap();
        assert_eq!(back.title, "T2");
        assert_eq!(back.offline, OfflineState::Downloaded);
        let sonic = back.sonic.unwrap();
        assert_eq!(sonic.bpm, Some(120.0), "server sent no bpm this time; keep");
        assert_eq!(sonic.energy, Some(0.7));
        assert_eq!(sonic.key.as_deref(), Some("Am"));
        let (lpc, llp): (i64, Option<f64>) = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT local_play_count, local_last_played FROM tracks WHERE id='x'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(lpc, 1);
        assert_eq!(llp, Some(2.0e12));
    }

    #[test]
    fn listing_sorting_paging_and_counting() {
        let db = seeded();
        let q = TrackQuery {
            server_id: "s".into(),
            sort: SortOrder::Title,
            ..Default::default()
        };
        let titles: Vec<String> = db
            .tracks(&q)
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(titles, vec!["Aquarius", "Roygbiv", "Smooth Operator"]);
        let q = TrackQuery {
            server_id: "s".into(),
            sort: SortOrder::Rating,
            descending: true,
            page: Some(Page {
                offset: 0,
                limit: 2,
            }),
            ..Default::default()
        };
        let page = db.track_page(&q).unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].id, "1");
        assert_eq!(page.items[1].id, "2");
        let q = TrackQuery {
            server_id: "s".into(),
            sort: SortOrder::Year,
            ..Default::default()
        };
        assert_eq!(db.tracks(&q).unwrap()[0].id, "3");
        let q = TrackQuery {
            server_id: "s".into(),
            sort: SortOrder::Bpm,
            descending: true,
            ..Default::default()
        };
        assert_eq!(
            db.tracks(&q).unwrap()[0].id,
            "1",
            "nulls last even when descending"
        );
        let q = TrackQuery {
            server_id: "other".into(),
            ..Default::default()
        };
        assert!(db.tracks(&q).unwrap().is_empty());
        assert_eq!(db.track_count("s", &None).unwrap(), 3);
    }

    #[test]
    fn random_sort_is_stable_across_pages() {
        let db = seeded();
        let all = TrackQuery {
            server_id: "s".into(),
            sort: SortOrder::Random,
            ..Default::default()
        };
        let full = db.track_ids(&all).unwrap();
        let p1 = db
            .track_ids(&TrackQuery {
                page: Some(Page {
                    offset: 0,
                    limit: 2,
                }),
                ..all.clone()
            })
            .unwrap();
        let p2 = db
            .track_ids(&TrackQuery {
                page: Some(Page {
                    offset: 2,
                    limit: 2,
                }),
                ..all.clone()
            })
            .unwrap();
        assert_eq!([p1, p2].concat(), full);
    }

    #[test]
    fn raw_where_clause_from_filters_module() {
        let db = seeded();
        let filter = WhereClause::new(
            "rating >= ? AND (genre IS NULL OR genre != ?)",
            vec![Value::Integer(3), Value::Text("Soul".into())],
        );
        let q = TrackQuery {
            server_id: "s".into(),
            filter: Some(filter.clone()),
            sort: SortOrder::Title,
            ..Default::default()
        };
        let ids = db.track_ids(&q).unwrap();
        assert_eq!(ids, vec!["2", "1"]);
        assert_eq!(db.track_count("s", &Some(filter)).unwrap(), 2);
        // local-only fields are queryable too
        db.record_play("s", "3", 1.0, 10, false, "d").unwrap();
        let f = WhereClause::new("local_play_count > ?", vec![Value::Integer(0)]);
        assert_eq!(
            db.track_ids(&TrackQuery {
                server_id: "s".into(),
                filter: Some(f),
                ..Default::default()
            })
            .unwrap(),
            vec!["3"]
        );
        let f = WhereClause::new("is_compilation = 1", vec![]);
        assert_eq!(
            db.track_ids(&TrackQuery {
                server_id: "s".into(),
                filter: Some(f),
                ..Default::default()
            })
            .unwrap(),
            vec!["3"],
            "denormalised from album"
        );
        let f = WhereClause::new(
            "id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)",
            vec![Value::Text("pl".into())],
        );
        let mut ids = db
            .track_ids(&TrackQuery {
                server_id: "s".into(),
                filter: Some(f),
                ..Default::default()
            })
            .unwrap();
        ids.sort();
        assert_eq!(ids, vec!["1", "3"]);
    }

    #[test]
    fn by_ids_preserves_order_and_skips_missing() {
        let db = seeded();
        let ids: Vec<String> = ["3", "nope", "1"].iter().map(|s| s.to_string()).collect();
        let got: Vec<String> = db
            .tracks_by_ids(&ids)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(got, vec!["3", "1"]);
        assert_eq!(db.summaries_by_ids(&ids).unwrap().len(), 2);
        // Repeats are kept, across chunk boundaries too.
        let many: Vec<String> = (0..600)
            .map(|i| ["1", "2", "x"][i % 3].to_string())
            .collect();
        let got = db.tracks_by_ids(&many).unwrap();
        assert_eq!(got.len(), 400);
        assert_eq!(got[0].id, "1");
        assert_eq!(got[399].id, "2");
    }

    #[test]
    fn the_tracks_generation_moves_on_any_track_row_change() {
        let db = seeded();
        let g0 = db.tracks_generation();
        db.saved_state_set_raw("k", "{}", &WallClock).unwrap();
        assert_eq!(db.tracks_generation(), g0, "other tables do not count");
        db.set_track_offline("s", "1", OfflineState::Downloaded)
            .unwrap();
        let g1 = db.tracks_generation();
        assert!(g1 > g0);
        db.with_conn(|c| Ok(c.execute("DELETE FROM tracks WHERE id = '2'", [])?))
            .unwrap();
        assert!(db.tracks_generation() > g1);
    }

    #[test]
    fn playlist_membership_lists_every_copy_by_index() {
        let db = seeded();
        db.upsert_playlists(
            &[Playlist {
                id: "pl2".into(),
                server_id: "s".into(),
                name: "Another".into(),
                is_mine: true,
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        db.set_playlist_tracks("s", "pl2", &["1".into(), "2".into(), "1".into()])
            .unwrap();
        // A gap in the stored positions (a local edit) doesn't skew the indices.
        db.with_conn(|c| {
            c.execute(
                "UPDATE playlist_tracks SET position = position * 5 WHERE playlist_id = 'pl2'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let m = db
            .playlist_membership("s", &[(api::TrackRef::new("s", "1"), "1".into())])
            .unwrap();
        let by = |id: &str| m.iter().find(|p| p.playlist_id == id).unwrap();
        assert_eq!(m.len(), 2, "every playlist, holding the track or not");
        let idx = |id: &str| by(id).entries.iter().map(|e| e.index).collect::<Vec<_>>();
        assert_eq!(idx("pl"), vec![1]);
        assert_eq!(idx("pl2"), vec![0, 2], "twice: both copies, by index");
        assert!(by("pl2").synced);
        let none = db
            .playlist_membership("s", &[(api::TrackRef::new("s", "9"), "9".into())])
            .unwrap();
        assert!(none.iter().all(|p| p.entries.is_empty()));
    }

    #[test]
    fn playlist_search_matches_an_escaped_slash_as_a_slash() {
        let db = seeded();
        db.upsert_playlists(
            &[Playlist {
                id: "acdc".into(),
                server_id: "s".into(),
                name: r"Rock/AC\/DC".into(),
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        let ids = |q: &str| {
            db.search("s", q, 10)
                .unwrap()
                .playlists
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("AC/DC"), ["acdc"]);
        assert_eq!(ids(r"AC\/DC"), ["acdc"]);
        assert_eq!(ids("Rock/AC"), ["acdc"]);
        assert!(ids("DC/AC").is_empty());
    }

    /// Every entry lists, in place, even one the mirror lacks (another
    /// account's song, one swept): what remove and move index.
    #[test]
    fn playlist_tracks_list_every_entry_in_place() {
        let db = seeded();
        db.upsert_playlists(
            &[Playlist {
                id: "pl3".into(),
                server_id: "s".into(),
                name: "Gaps".into(),
                is_mine: true,
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        db.set_playlist_tracks("s", "pl3", &["1".into(), "gone".into(), "2".into()])
            .unwrap();
        let ids: Vec<String> = db
            .playlist_tracks("pl3", None)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, ["1", "gone", "2"]);
        let page = db
            .playlist_track_page(
                "pl3",
                Page {
                    offset: 1,
                    limit: 2,
                },
            )
            .unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.items[0].id, "gone");
        assert_eq!(page.items[0].server_id, "s");
        assert_eq!(page.items[1].id, "2");
    }

    #[test]
    fn albums_artists_genres_playlists() {
        let db = seeded();
        let q = AlbumQuery {
            server_id: "s".into(),
            sort: SortOrder::Year,
            ..Default::default()
        };
        let page = db
            .album_page(&AlbumQuery {
                page: Some(Page {
                    offset: 0,
                    limit: 10,
                }),
                ..q.clone()
            })
            .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].name, "Diamond Life");
        let q = AlbumQuery {
            server_id: "s".into(),
            artist_id: Some("ar-Sade".into()),
            ..Default::default()
        };
        assert_eq!(db.album_count(&q).unwrap(), 1);
        let q = AlbumQuery {
            server_id: "s".into(),
            genre: Some("Soul".into()),
            ..Default::default()
        };
        assert_eq!(db.albums(&q).unwrap()[0].id, "al-Diamond Life");
        assert!(db.album("al-Diamond Life").unwrap().unwrap().is_compilation);
        let ep = db.album("al-Music Has the Right").unwrap().unwrap();
        assert_eq!(ep.release_types, vec!["ep".to_string(), "live".to_string()]);
        assert_eq!(ep.release_kind(), crate::api::ReleaseKind::Ep);
        assert_eq!(
            db.album("al-Diamond Life").unwrap().unwrap().release_kind(),
            crate::api::ReleaseKind::Compilation
        );
        assert_eq!(db.album_tracks("al-Music Has the Right").unwrap().len(), 2);
        assert_eq!(db.artist_tracks("ar-Sade").unwrap().len(), 1);

        let artists = db
            .artist_page(
                "s",
                Page {
                    offset: 0,
                    limit: 1,
                },
            )
            .unwrap();
        assert_eq!(artists.total, 2);
        assert_eq!(artists.items[0].name, "Boards of Canada");
        // Sorted by name and counts (plays, dates and the shuffle have a test of their own). Each
        // case puts the alphabetically later Sade first one way, so none passes on the name
        // tie-break alone: Sade has fewer albums but more songs.
        db.with_conn(|c| {
            c.execute_batch(
                "UPDATE artists SET album_count = 2, song_count = 5 WHERE id = 'ar-Boards of Canada';
                 UPDATE artists SET album_count = 1, song_count = 9 WHERE id = 'ar-Sade';",
            )?;
            Ok(())
        })
        .unwrap();
        let all = Page {
            offset: 0,
            limit: 10,
        };
        let names = |sort, desc| -> Vec<String> {
            db.artist_page_sorted("s", all.clone(), sort, desc, &[])
                .unwrap()
                .items
                .into_iter()
                .map(|a| a.name)
                .collect()
        };
        let (boc, sade) = ("Boards of Canada", "Sade");
        assert_eq!(names(SortOrder::Default, false), vec![boc, sade]);
        assert_eq!(names(SortOrder::Default, true), vec![sade, boc]);
        assert_eq!(names(SortOrder::AlbumCount, true), vec![boc, sade]);
        assert_eq!(names(SortOrder::AlbumCount, false), vec![sade, boc]);
        assert_eq!(names(SortOrder::SongCount, true), vec![sade, boc]);
        assert_eq!(names(SortOrder::SongCount, false), vec![boc, sade]);
        // An order artists don't have is by name.
        assert_eq!(names(SortOrder::Bpm, true), vec![sade, boc]);
        db.set_artist_biography("ar-Sade", Some("bio")).unwrap();
        assert_eq!(
            db.artist("ar-Sade").unwrap().unwrap().biography.as_deref(),
            Some("bio")
        );

        db.replace_genres(
            "s",
            &[
                Genre {
                    name: "Soul".into(),
                    song_count: 1,
                    album_count: 1,
                },
                Genre {
                    name: "IDM".into(),
                    song_count: 2,
                    album_count: 1,
                },
            ],
            1,
        )
        .unwrap();
        let g = db.genres("s").unwrap();
        assert_eq!(
            g.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec!["IDM", "Soul"]
        );
        db.replace_genres(
            "s",
            &[Genre {
                name: "Soul".into(),
                song_count: 1,
                album_count: 1,
            }],
            2,
        )
        .unwrap();
        assert_eq!(db.genres("s").unwrap().len(), 1);
        assert_eq!(db.genre_tracks("s", "Soul").unwrap().len(), 1);

        let pls = db.playlists("s").unwrap();
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].song_count, 2, "set_playlist_tracks updates count");
        assert_eq!(db.playlist_track_ids("pl").unwrap(), vec!["3", "1"]);
        let pt = db
            .playlist_track_page(
                "pl",
                Page {
                    offset: 1,
                    limit: 5,
                },
            )
            .unwrap();
        assert_eq!(pt.total, 2);
        assert_eq!(pt.items[0].id, "1");
        assert!(db.playlist_tracks_synced("pl").unwrap());
        assert_eq!(db.playlists_containing("3").unwrap(), vec!["pl"]);
        db.set_playlist_rules("pl", Some(r#"{"all":[]}"#)).unwrap();
        assert!(db.playlist("pl").unwrap().unwrap().is_smart);
        assert_eq!(
            db.playlist_rules("pl").unwrap().as_deref(),
            Some(r#"{"all":[]}"#)
        );
        assert!(db.delete_playlist("pl").unwrap());
        assert!(db.playlist_track_ids("pl").unwrap().is_empty());
    }

    #[test]
    fn fts_search_prefix_and_ranking() {
        let db = seeded();
        assert_eq!(fts_query("  "), None);
        assert_eq!(
            fts_query("boards can\"ada"),
            Some("\"boards\"* \"can\"* \"ada\"*".into())
        );
        let r = db.search("s", "roy", 10).unwrap();
        assert_eq!(r.tracks.len(), 1);
        assert_eq!(r.tracks[0].title, "Roygbiv");
        let r = db.search("s", "boards", 10).unwrap();
        assert_eq!(r.tracks.len(), 2, "artist column is indexed");
        assert_eq!(r.albums.len(), 1);
        assert_eq!(r.artists.len(), 1);
        let r = db.search("s", "music right", 10).unwrap();
        assert_eq!(r.albums.len(), 1, "all terms must match, any order");
        let r = db.search("s", "even", 10).unwrap();
        assert_eq!(r.playlists.len(), 1);
        let r = db.search("s", "zzz", 10).unwrap();
        assert!(
            r.tracks.is_empty()
                && r.albums.is_empty()
                && r.artists.is_empty()
                && r.playlists.is_empty()
        );
        let r = db.search("s", "sm", 1).unwrap();
        assert_eq!(r.tracks.len(), 1);
        // updates keep the index in step
        db.with_conn(|c| {
            c.execute(
                "UPDATE tracks SET title = 'Renamed Song' WHERE id = '1'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(db.search("s", "roy", 10).unwrap().tracks.is_empty());
        assert_eq!(db.search("s", "renamed", 10).unwrap().tracks.len(), 1);
        db.delete_tracks("s", &["1".into()]).unwrap();
        assert!(db.search("s", "renamed", 10).unwrap().tracks.is_empty());
        // odd characters never break the MATCH expression
        for q in ["\"", "a:b", "(", "^x", "*", "foo OR bar", "NEAR(a b)"] {
            db.search("s", q, 5).unwrap();
        }
    }

    #[test]
    fn a_strong_embedded_match_outranks_a_weak_server_match() {
        use std::sync::Arc;

        use crate::api::{LyricLine, Lyrics, LyricsSource, LyricsTier};
        use crate::cache::Caches;

        let db = seeded();
        let dir = tempfile::tempdir().unwrap();
        let caches = Caches::new(db.clone(), Arc::new(WallClock), dir.path());
        let lyric = |id: &str, text: &str, source: LyricsSource| Lyrics {
            track_id: id.into(),
            tier: LyricsTier::Line,
            lang: None,
            display_artist: None,
            display_title: None,
            agents: vec![],
            lines: vec![LyricLine {
                start_ms: Some(1_000),
                end_ms: None,
                text: text.into(),
                syllables: vec![],
                agent: None,
                background: false,
                translation: None,
            }],
            source,
            offset_ms: 0,
        };
        let filler = "la ".repeat(40);
        caches
            .lyrics_put(
                "s",
                "1",
                &lyric(
                    "1",
                    &format!("{filler}harbour lights {filler}"),
                    LyricsSource::Server,
                ),
            )
            .unwrap();
        caches
            .lyrics_put(
                "s",
                "2",
                &lyric("2", "harbour lights", LyricsSource::Embedded),
            )
            .unwrap();
        let hits = db.search("s", "harbour lights", 10).unwrap().lyrics;
        assert_eq!(
            hits.iter().map(|h| h.track.id.as_str()).collect::<Vec<_>>(),
            vec!["2", "1"],
            "the short embedded match ranks ahead of a long server match on another song"
        );

        caches
            .lyrics_put(
                "s",
                "2",
                &lyric(
                    "2",
                    &format!("harbour lights {filler}"),
                    LyricsSource::Server,
                ),
            )
            .unwrap();
        let hits = db.search("s", "harbour lights", 10).unwrap().lyrics;
        assert_eq!(hits[0].track.id, "2");
        assert!(
            hits[0].line.contains("la la"),
            "the same song still shows its server copy"
        );
    }

    #[test]
    fn lyrics_search_follows_the_cache() {
        use std::sync::Arc;

        use crate::api::{LyricLine, Lyrics, LyricsSource, LyricsTier};
        use crate::cache::Caches;

        struct Tick(std::sync::Mutex<f64>);
        impl crate::util::Clock for Tick {
            fn now_ms(&self) -> f64 {
                *self.0.lock().unwrap()
            }
        }
        let db = seeded();
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(Tick(std::sync::Mutex::new(1_000.0)));
        let caches = Caches::new(db.clone(), clock.clone(), dir.path());
        let bump = || {
            *clock.0.lock().unwrap() += 10.0;
        };
        let doc = |id: &str, lines: Vec<LyricLine>, source: LyricsSource| Lyrics {
            track_id: id.into(),
            tier: LyricsTier::Line,
            lang: None,
            display_artist: None,
            display_title: None,
            agents: vec![],
            lines,
            source,
            offset_ms: 0,
        };
        let line = |text: &str, start: Option<u32>| LyricLine {
            start_ms: start,
            end_ms: None,
            text: text.into(),
            syllables: vec![],
            agent: None,
            background: false,
            translation: None,
        };

        caches
            .lyrics_put(
                "s",
                "1",
                &doc(
                    "1",
                    vec![
                        line("And the night,", Some(12_000)),
                        line("was young.", Some(15_000)),
                    ],
                    LyricsSource::Server,
                ),
            )
            .unwrap();
        bump();
        caches
            .lyrics_put(
                "s",
                "3",
                &doc(
                    "3",
                    vec![line("Don't you café, tonight?", Some(4_000))],
                    LyricsSource::External,
                ),
            )
            .unwrap();
        // Cached lyrics for a track the mirror does not have are not offered.
        bump();
        caches
            .lyrics_put(
                "s",
                "missing",
                &doc(
                    "missing",
                    vec![line("And the night was", Some(1))],
                    LyricsSource::Server,
                ),
            )
            .unwrap();

        let night = db.search("s", "night was", 10).unwrap();
        assert_eq!(night.lyrics.len(), 1, "one hit per track");
        assert_eq!(night.lyrics[0].track.id, "1");
        assert_eq!(night.lyrics[0].track.title, "Roygbiv");
        assert!(night.lyrics[0].line.contains('\n'));
        assert_eq!(night.lyrics[0].start_ms, Some(12_000));
        let marked: String = night.lyrics[0]
            .line
            .chars()
            .skip(night.lyrics[0].match_start as usize)
            .take((night.lyrics[0].match_end - night.lyrics[0].match_start) as usize)
            .collect();
        assert_eq!(marked, "night,\nwas");
        assert!(db
            .search("other", "night was", 10)
            .unwrap()
            .lyrics
            .is_empty());

        let cafe = db.search("s", "dont you cafe", 10).unwrap();
        assert_eq!(cafe.lyrics.len(), 1);
        assert_eq!(cafe.lyrics[0].track.id, "3");
        assert_eq!(cafe.lyrics[0].start_ms, Some(4_000));

        // A second source for the same song does not produce a second hit.
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &doc(
                    "1",
                    vec![line("And the night, was young.", Some(12_000))],
                    LyricsSource::External,
                ),
            )
            .unwrap();
        let night = db.search("s", "night was", 10).unwrap();
        assert_eq!(night.lyrics.len(), 1);
        assert!(
            night.lyrics[0].line.contains('\n'),
            "the server copy is the one the player shows"
        );

        // Replacing the lyric drops the old phrase. The server copy still matches.
        bump();
        caches
            .lyrics_put(
                "s",
                "3",
                &doc(
                    "3",
                    vec![line("entirely different words", None)],
                    LyricsSource::External,
                ),
            )
            .unwrap();
        assert!(db
            .search("s", "dont you cafe", 10)
            .unwrap()
            .lyrics
            .is_empty());
        assert_eq!(
            db.search("s", "different words", 10).unwrap().lyrics[0].start_ms,
            None,
            "unsynced lines do not seek"
        );

        caches
            .lyrics_put_none("s", "3", LyricsSource::External)
            .unwrap();
        assert!(db
            .search("s", "different words", 10)
            .unwrap()
            .lyrics
            .is_empty());

        // Eviction and an explicit invalidate take the phrase out of the index.
        caches.set_lyrics_max_entries(1);
        bump();
        caches
            .lyrics_put(
                "s",
                "2",
                &doc(
                    "2",
                    vec![line("brand new chorus line", Some(9))],
                    LyricsSource::Server,
                ),
            )
            .unwrap();
        assert!(
            db.search("s", "night was", 10).unwrap().lyrics.is_empty(),
            "the older lyric was evicted"
        );
        assert_eq!(
            db.search("s", "brand new", 10).unwrap().lyrics[0].track.id,
            "2"
        );
        assert_eq!(caches.lyrics_invalidate("s", "2").unwrap(), 1);
        assert!(db.search("s", "brand new", 10).unwrap().lyrics.is_empty());

        // A cache row written without the index (an upgrade) is picked up on sync.
        caches.set_lyrics_max_entries(10);
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &doc(
                    "1",
                    vec![line("remember this chorus", Some(3))],
                    LyricsSource::Server,
                ),
            )
            .unwrap();
        db.with_conn(|c| {
            c.execute("DELETE FROM lyrics_search", [])?;
            assert!(db_search_empty(c));
            Ok(())
        })
        .unwrap();
        db.repair_lyrics_index().unwrap();
        assert_eq!(
            db.search("s", "remember this", 10).unwrap().lyrics[0]
                .track
                .id,
            "1"
        );

        // Two sources cached for the same track: synced external outranks
        // unsynced server in search results (matching player display), while
        // same-tier ties still prefer server.
        let make_doc = |lines: Vec<LyricLine>, source: LyricsSource, tier: LyricsTier| Lyrics {
            track_id: "1".into(),
            tier,
            lang: None,
            display_artist: None,
            display_title: None,
            agents: vec![],
            lines,
            source,
            offset_ms: 0,
        };
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &make_doc(
                    vec![line("golden horizon line", None)],
                    LyricsSource::Server,
                    LyricsTier::Unsynced,
                ),
            )
            .unwrap();
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &make_doc(
                    vec![line("golden horizon line", Some(42_000))],
                    LyricsSource::External,
                    LyricsTier::Line,
                ),
            )
            .unwrap();
        let hits = db.search("s", "golden horizon", 10).unwrap().lyrics;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].start_ms,
            Some(42_000),
            "synced external beats unsynced server"
        );

        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &make_doc(
                    vec![line("golden horizon line", Some(12_000))],
                    LyricsSource::Server,
                    LyricsTier::Line,
                ),
            )
            .unwrap();
        let hits = db.search("s", "golden horizon", 10).unwrap().lyrics;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].start_ms,
            Some(12_000),
            "same-tier tie prefers server"
        );

        // Even when competing tracks push a synced external copy's BM25 rank
        // past `3 * limit` (e.g. longer lyrics with lower BM25 score), selecting
        // candidate tracks first still retrieves and prefers the synced copy.
        caches.set_lyrics_max_entries(20);
        let filler: String = (0..60)
            .map(|i| format!("filler{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        for id in ["2", "3"] {
            bump();
            caches
                .lyrics_put(
                    "s",
                    id,
                    &Lyrics {
                        track_id: id.into(),
                        tier: LyricsTier::Unsynced,
                        lang: None,
                        display_artist: None,
                        display_title: None,
                        agents: vec![],
                        lines: vec![line("starlight echo", None)],
                        source: LyricsSource::Server,
                        offset_ms: 0,
                    },
                )
                .unwrap();
        }
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &make_doc(
                    vec![line("starlight echo starlight echo", None)],
                    LyricsSource::Server,
                    LyricsTier::Unsynced,
                ),
            )
            .unwrap();
        bump();
        caches
            .lyrics_put(
                "s",
                "1",
                &make_doc(
                    vec![
                        line(&filler, Some(1_000)),
                        line("starlight echo", Some(99_000)),
                    ],
                    LyricsSource::External,
                    LyricsTier::Line,
                ),
            )
            .unwrap();
        // With limit = 1 (3 * limit = 3 raw FTS rows), the 3 short unsynced
        // server rows ("1", "2", "3") all beat the long synced external row for
        // "1" by BM25; track-level selection must still surface start_ms 99_000.
        let hits = db.search("s", "starlight echo", 1).unwrap().lyrics;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track.id, "1");
        assert_eq!(
            hits[0].start_ms,
            Some(99_000),
            "synced copy outside 3*limit raw BM25 window still wins"
        );
    }

    fn db_search_empty(c: &Connection) -> bool {
        c.query_row("SELECT count(*) FROM lyrics_search", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
            == 0
    }

    #[test]
    fn play_history_and_recently_played() {
        let db = seeded();
        let id = db
            .record_play("s", "1", 100.0, 60_000, false, "dev")
            .unwrap();
        db.record_play("s", "3", 200.0, 30_000, true, "dev")
            .unwrap();
        db.record_play("s", "gone", 300.0, 30_000, true, "dev")
            .unwrap();
        assert!(db.mark_scrobbled(id).unwrap());
        let h = db.recently_played(10).unwrap();
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].track.id, "gone");
        assert_eq!(h[0].track.title, "gone", "unknown track degrades to its id");
        assert_eq!(h[1].track.title, "Smooth Operator");
        assert!(h[2].scrobbled);
        assert_eq!(h[2].played_ms, 60_000);
        assert_eq!(db.recently_played(1).unwrap().len(), 1);
    }

    /// Plays from a room's log are recorded once, count toward local stats
    /// without moving `local_last_played` back, are never pushed back to
    /// that log, and are pushed to any other until it acknowledges them.
    #[test]
    fn shared_plays_import_once_and_relay_per_log() {
        use crate::connect::wire::PlayRecord;
        let db = seeded();
        let p = |track: &str, at: f64| PlayRecord {
            track_id: api::TrackRef::new("s", track),
            played_at: at,
            played_ms: 50_000,
            device_id: "other".into(),
            seq: 0,
        };
        let own = db
            .record_play("s", "1", 300.0, 60_000, false, "me")
            .unwrap();
        let src = vec!["s".to_string()];
        let added = db
            .with_tx(|tx| {
                import_plays_in(
                    tx,
                    &[p("1", 100.0), p("1", 300.0), p("3", 200.0)],
                    &src,
                    "L1",
                )
            })
            .unwrap();
        assert_eq!(added, 2, "the play at 300 is this device's own");
        let again = db
            .with_tx(|tx| import_plays_in(tx, &[p("1", 100.0)], &src, "L1"))
            .unwrap();
        assert_eq!(again, 0);
        let elsewhere = PlayRecord {
            track_id: api::TrackRef::new("not-here", "1"),
            ..p("1", 400.0)
        };
        assert_eq!(
            db.with_tx(|tx| import_plays_in(tx, &[elsewhere], &src, "L1"))
                .unwrap(),
            0,
            "a play of an account this device does not have is not kept"
        );
        let h = db.recently_played(10).unwrap();
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].device_id, "me");
        assert_eq!(h[1].device_id, "other");
        assert!(h.iter().all(|e| !e.scrobbled));
        let (lpc, llp): (i64, f64) = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT local_play_count, local_last_played FROM tracks WHERE id = '1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(
            (lpc, llp),
            (2, 300.0),
            "an older shared play keeps the newer last-played"
        );

        // L1 holds all three now; L2 holds none until it acknowledges.
        let to = |log: &str| {
            db.with_tx(|tx| unrelayed_plays_in(tx, log, 0.0, 10))
                .unwrap()
        };
        assert!(to("L1").is_empty());
        let pending = to("L2");
        assert_eq!(pending.len(), 3);
        assert_eq!(pending[0].0, own, "oldest recorded first");
        assert_eq!(pending[0].1.device_id, "me");
        let first: Vec<i64> = pending.iter().take(2).map(|r| r.0).collect();
        db.with_tx(|tx| mark_relayed_in(tx, &first, "L2")).unwrap();
        assert_eq!(to("L2").len(), 1);
        assert_eq!(
            db.with_tx(|tx| unrelayed_plays_in(tx, "L3", 250.0, 10))
                .unwrap()
                .len(),
            1,
            "only plays since the cut-off"
        );
        db.with_tx(|tx| prune_play_relays_in(tx, 250.0)).unwrap();
        assert_eq!(to("L1").len(), 2, "relay notes of old plays are forgotten");

        db.wipe_account_data().unwrap();
        let left: i64 = db
            .with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM play_relays", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn accounts_roundtrip() {
        let db = seeded();
        let info = api::AccountInfo {
            id: "s".into(),
            url: "https://x".into(),
            username: "alice".into(),
            name: "Home".into(),
            capabilities: api::ServerCapabilities {
                sonic_similarity: true,
                native_api: true,
                ..Default::default()
            },
            last_sync: None,
            reachable: true,
            ..Default::default()
        };
        db.upsert_account(&info, 1.0).unwrap();
        db.set_account_last_sync("s", 42.0).unwrap();
        let s = db.account().unwrap().unwrap();
        assert!(s.capabilities.sonic_similarity && s.capabilities.native_api);
        assert_eq!(s.last_sync, Some(42.0));
        assert!(!s.reachable, "reachability is runtime state, not stored");
        let n: i64 = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM capabilities WHERE server_id='s' AND enabled=1",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(n, 2);
        // A second account row (anonymous YouTube Music before its Google
        // sign-in) goes once the new one is the install's.
        db.upsert_account(
            &api::AccountInfo {
                id: "t".into(),
                ..info.clone()
            },
            2.0,
        )
        .unwrap();
        db.keep_only_account("t").unwrap();
        assert_eq!(db.account().unwrap().unwrap().id, "t");
        db.wipe_account_data().unwrap();
        assert!(db.account().unwrap().is_none());
        assert_eq!(db.track_count("s", &None).unwrap(), 0);
    }

    #[test]
    fn mirror_clear_and_saved_state_clock() {
        let db = seeded();
        db.saved_state_set("session", &serde_json::json!({"rev": 3}), &WallClock)
            .unwrap();
        db.clear_mirror("s").unwrap();
        assert_eq!(db.track_count("s", &None).unwrap(), 0);
        assert!(db
            .albums(&AlbumQuery {
                server_id: "s".into(),
                ..Default::default()
            })
            .unwrap()
            .is_empty());
        let v: serde_json::Value = db.saved_state_get("session").unwrap().unwrap();
        assert_eq!(v["rev"], 3, "durable state untouched by mirror clear");
    }

    /// Albums of the matching tracks, placed by each one's best track, each once, up to the limit;
    /// tracks without an album, and albums missing from the mirror, are left out.
    #[test]
    fn albums_of_tracks_go_by_their_best_track() {
        let db = Db::open_in_memory().unwrap();
        let rated = |id: &str, album: &str, rating: u32| Track {
            rating,
            ..t(id, id, album, "A")
        };
        let mut loose = rated("5", "x", 5);
        loose.album_id = None;
        let tracks = [
            rated("1", "low", 2),
            rated("2", "high", 5),
            rated("3", "low", 4),
            rated("4", "high", 3),
            rated("6", "gone", 5),
            loose,
        ];
        db.upsert_tracks(&tracks, &[None; 6], 1).unwrap();
        let album = |id: &str| Album {
            id: id.into(),
            server_id: "s".into(),
            name: id.into(),
            ..Default::default()
        };
        db.upsert_albums(&[album("al-low"), album("al-high")], &[None, None], 1)
            .unwrap();
        // The same id on another server is not this server's album.
        let elsewhere = Album {
            server_id: "t".into(),
            ..album("al-gone")
        };
        db.upsert_albums(&[elsewhere], &[None], 1).unwrap();
        let q = TrackQuery {
            server_id: "s".into(),
            filter: None,
            sort: SortOrder::Rating,
            descending: true,
            page: None,
        };
        let page = db.albums_of_tracks(&q, 10).unwrap();
        let ids: Vec<_> = page.items.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["al-high", "al-low"]);
        assert_eq!(page.total, 2);
        // No source filter: every source's albums, by the source each track is on.
        let all = db
            .albums_of_tracks(
                &TrackQuery {
                    server_id: String::new(),
                    ..q.clone()
                },
                10,
            )
            .unwrap();
        let keys: Vec<_> = all
            .items
            .iter()
            .map(|a| (a.server_id.as_str(), a.id.as_str()))
            .collect();
        assert_eq!(keys, [("s", "al-high"), ("s", "al-low")]);
        let one = db.albums_of_tracks(&q, 1).unwrap();
        assert_eq!(one.items.len(), 1);
        assert_eq!(one.total, 2);
    }

    // -- chunked writes (sweep, account purge), the local saved list --

    use crate::api::TrackRef;

    fn count(db: &Db, sql: &str) -> i64 {
        db.with_conn(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn the_sweep_goes_in_chunks_and_recounts_songs_in_one_pass() {
        let db = Db::open_in_memory().unwrap();
        let stale: Vec<Track> = (0..super::super::CHUNK_ROWS * 2 + 200)
            .map(|i| t(&format!("old{i}"), "Old", "Gone", "A"))
            .collect();
        db.upsert_tracks(&stale, &[], 1).unwrap();
        let kept: Vec<Track> = (0..3)
            .map(|i| t(&format!("new{i}"), "New", "Kept", "A"))
            .collect();
        db.upsert_tracks(&kept, &[], 2).unwrap();
        let artist = |id: &str| Artist {
            id: id.into(),
            server_id: "s".into(),
            name: id.into(),
            song_count: 99,
            ..Default::default()
        };
        db.upsert_artists(&[artist("ar-A"), artist("ar-Nobody")], 2)
            .unwrap();
        let mut chunks = vec![];
        loop {
            let n = db
                .with_tx(|tx| sweep_chunk(tx, "tracks", "s", 2, super::super::CHUNK_ROWS))
                .unwrap();
            chunks.push(n);
            if n < super::super::CHUNK_ROWS {
                break;
            }
        }
        assert_eq!(chunks, vec![500, 500, 200]);
        assert_eq!(db.track_count("s", &None).unwrap(), 3);
        assert_eq!(
            count(&db, "SELECT count(*) FROM tracks_fts"),
            3,
            "the index followed"
        );
        db.with_tx(|tx| update_song_counts(tx, "s")).unwrap();
        assert_eq!(db.artist("ar-A").unwrap().unwrap().song_count, 3);
        assert_eq!(db.artist("ar-Nobody").unwrap().unwrap().song_count, 0);
    }

    #[test]
    fn logout_empties_every_table_but_keeps_settings_and_device_state() {
        let db = seeded();
        db.record_play("s", "1", 1.0, 1000, false, "dev").unwrap();
        db.with_conn(|c| {
            c.execute(
                "INSERT INTO play_relays(history_id, log_id) SELECT id, 'L' FROM play_history",
                [],
            )?;
            c.execute(
                "INSERT INTO lyrics_cache(server_id, track_id, source, json, fetched_at, last_used_at) VALUES ('s', '1', 'server', '', 0, 0)",
                [],
            )?;
            c.execute(
                "INSERT INTO settings(key, value, scope, updated_at) VALUES ('ui.theme', '\"dark\"', 'deviceLocal', 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        for key in ["settings", "volumeSlider", "session:ident", "sync:s"] {
            db.saved_state_set_raw(key, "1", &WallClock).unwrap();
        }
        db.wipe_account_data().unwrap();
        for table in [
            "tracks",
            "tracks_fts",
            "albums",
            "artists",
            "play_history",
            "play_relays",
            "lyrics_cache",
        ] {
            assert_eq!(
                count(&db, &format!("SELECT count(*) FROM {table}")),
                0,
                "{table}"
            );
        }
        assert_eq!(db.track_count("s", &None).unwrap(), 0);
        assert_eq!(
            count(&db, "SELECT count(*) FROM settings WHERE key = 'ui.theme'"),
            1
        );
        assert!(db.saved_state_get_raw("settings").unwrap().is_some());
        assert!(db.saved_state_get_raw("volumeSlider").unwrap().is_some());
        assert!(db.saved_state_get_raw("session:ident").unwrap().is_none());
        assert!(db.saved_state_get_raw("sync:s").unwrap().is_none());
        assert_eq!(db.schema_version().unwrap(), super::super::SCHEMA_VERSION);
        // Usable as before.
        db.upsert_tracks(&[t("2", "Again", "Al", "Ar")], &[], 1)
            .unwrap();
        assert_eq!(db.track_count("s", &None).unwrap(), 1);
    }

    #[test]
    fn the_local_saved_list_lives_on_the_mirror() {
        let db = seeded();
        let r = |id: &str| TrackRef::new("s", id);
        let sources: std::collections::HashSet<String> = ["s".to_string()].into();
        let snap = t("9", "Snapshot Only", "Somewhere", "Someone");
        // Starred: loved on its row. Added, without a row: listed from its snapshot.
        assert_eq!(
            db.local_saved_set(&r("1"), Some(true), None, None, 1.0)
                .unwrap(),
            1
        );
        assert!(db.track("1").unwrap().unwrap().loved);
        db.local_saved_set(&r("9"), None, Some(true), Some(&snap), 2.0)
            .unwrap();
        let listed = db.track("9").unwrap().unwrap();
        assert_eq!(listed.title, "Snapshot Only");
        assert!(!listed.loved);
        assert_eq!(db.local_saved().unwrap().len(), 2);
        // Applying the whole list again changes nothing, except unloving
        // a loved song of a local source that isn't starred here ("2").
        db.with_conn(|c| {
            c.execute("UPDATE tracks SET loved = 1 WHERE id = '2'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.apply_local_saved(&sources).unwrap(), 1);
        assert!(!db.track("2").unwrap().unwrap().loved);
        assert_eq!(db.apply_local_saved(&sources).unwrap(), 0);
        // No longer added: the row only its snapshot put there goes.
        db.local_saved_set(&r("9"), None, Some(false), None, 3.0)
            .unwrap();
        assert!(db.track("9").unwrap().is_none());
        assert_eq!(db.local_saved().unwrap().len(), 1);
        // Unstarred: unloved, and out of the list.
        db.local_saved_set(&r("1"), Some(false), None, None, 4.0)
            .unwrap();
        assert!(!db.track("1").unwrap().unwrap().loved);
        assert!(db.local_saved().unwrap().is_empty());
    }
}
