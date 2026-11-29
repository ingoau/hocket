//! The `links` table (dedup groups) and the Mixed playlists' rows.

use rusqlite::{params, OptionalExtension};

use super::queries::{album_from_row, fts_query, track_from_row, ALBUM_COLUMNS, TRACK_COLUMNS};
use super::{Db, DbResult};
use crate::api::{Album, Track};
use crate::api::{SourceId, TrackRef};
use crate::library::links::{EntityFacts, EntityGroup, Group, SongFacts};
use crate::library::{MixedPlaylist, SavedTrack, HOCKET_SOURCE};
use std::collections::{HashMap, HashSet};

/// The `sync_gen` of a row listed from a Hocket library record's snapshot
/// (the account's mirror doesn't have the song): no sync ever writes it, so
/// such rows can be told apart and dropped when the record goes.
pub const SNAPSHOT_GEN: i64 = -1;

/// What a dedup group is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Track,
    Album,
    Artist,
}

impl LinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::Track => "track",
            LinkKind::Album => "album",
            LinkKind::Artist => "artist",
        }
    }
}

/// One member of a song's group, as `Db::group_members` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedCopy {
    pub track: TrackRef,
    pub manual: bool,
}

/// SQL that is true for a row the unified library leaves out: a member of a
/// group that isn't its representative. `{alias}` names the row's table.
pub fn hidden_copy(kind: LinkKind, alias: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM links l WHERE l.kind = '{}' AND l.source = {alias}.server_id AND l.id = {alias}.id AND l.rep = 0)",
        kind.as_str()
    )
}

impl Db {
    /// Every song in the mirror, as the matcher reads it.
    pub fn song_facts(&self) -> DbResult<Vec<SongFacts>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT server_id, id, title, artist, album, duration_ms, explicit, isrc FROM tracks",
            )?;
            let rows = st.query_map([], |r| {
                Ok(SongFacts {
                    track: TrackRef::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    title: r.get(2)?,
                    artist: r.get(3)?,
                    album: r.get(4)?,
                    duration_ms: r.get::<_, i64>(5)?.max(0) as u32,
                    explicit: r.get::<_, i64>(6)? != 0,
                    isrc: r.get(7)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Every album (`Album`) or artist (`Artist`) in the mirror.
    pub fn entity_facts(&self, kind: LinkKind) -> DbResult<Vec<EntityFacts>> {
        let sql = match kind {
            LinkKind::Album => "SELECT server_id, id, name, artist, year FROM albums",
            LinkKind::Artist => "SELECT server_id, id, name, NULL, NULL FROM artists",
            LinkKind::Track => return Ok(vec![]),
        };
        self.with_conn(|c| {
            let mut st = c.prepare_cached(sql)?;
            let rows = st.query_map([], |r| {
                Ok(EntityFacts {
                    source: r.get(0)?,
                    id: r.get(1)?,
                    name: r.get(2)?,
                    artist: r.get(3)?,
                    year: r.get::<_, Option<i64>>(4)?.map(|y| y.max(0) as u32),
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Replace every group with the matcher's answer, writing only the rows
    /// that differ from what the table holds (group ids are stable, so a
    /// relink after a sync usually changes a handful). Returns how many rows
    /// were written or deleted. The table is read on a read connection: the
    /// writer is held only for the changes.
    pub fn replace_links(
        &self,
        songs: &[Group],
        albums: &[EntityGroup],
        artists: &[EntityGroup],
    ) -> DbResult<usize> {
        // (kind, source, id)
        type Key = (String, String, String);
        // (group_id, rep, manual)
        type Row = (String, bool, bool);
        let mut want: HashMap<Key, Row> = HashMap::new();
        for g in songs {
            for (i, m) in g.members.iter().enumerate() {
                want.insert(
                    (
                        LinkKind::Track.as_str().to_string(),
                        m.track.source.clone(),
                        m.track.id.clone(),
                    ),
                    (g.id.clone(), i == 0, m.manual),
                );
            }
        }
        for (kind, groups) in [(LinkKind::Album, albums), (LinkKind::Artist, artists)] {
            for g in groups {
                for (i, (source, id)) in g.members.iter().enumerate() {
                    want.insert(
                        (kind.as_str().to_string(), source.clone(), id.clone()),
                        (g.id.clone(), i == 0, false),
                    );
                }
            }
        }
        let have: HashMap<Key, Row> = self.reader().with_conn(|c| {
            let mut st =
                c.prepare_cached("SELECT kind, source, id, group_id, rep, manual FROM links")?;
            let rows = st.query_map([], |r| {
                Ok((
                    (r.get(0)?, r.get(1)?, r.get(2)?),
                    (
                        r.get(3)?,
                        r.get::<_, i64>(4)? != 0,
                        r.get::<_, i64>(5)? != 0,
                    ),
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let gone: Vec<&Key> = have.keys().filter(|k| !want.contains_key(*k)).collect();
        let put: Vec<(&Key, &Row)> = want
            .iter()
            .filter(|(k, row)| have.get(*k) != Some(*row))
            .collect();
        if gone.is_empty() && put.is_empty() {
            return Ok(0);
        }
        self.with_tx(|tx| {
            let mut del = tx.prepare_cached("DELETE FROM links WHERE kind = ?1 AND source = ?2 AND id = ?3")?;
            for (k, s, i) in &gone {
                del.execute(params![k, s, i])?;
            }
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO links(kind, source, id, group_id, rep, manual) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for ((k, s, i), (g, rep, manual)) in &put {
                ins.execute(params![k, s, i, g, *rep as i64, *manual as i64])?;
            }
            Ok(gone.len() + put.len())
        })
    }

    /// The Hocket library on the mirror, in one transaction: a saved song
    /// with a row is loved when starred; one without is listed from its
    /// snapshot when `sources` (the accounts on this device) has its
    /// source; `unsaved` songs are no longer loved; and a row only a
    /// snapshot put there goes when its song is not saved. Writes only what
    /// changes. Returns how many rows changed.
    pub fn apply_saved_tracks(
        &self,
        saved: &[SavedTrack],
        unsaved: &[TrackRef],
        sources: &HashSet<String>,
    ) -> DbResult<usize> {
        self.with_tx(|tx| {
            let mut has =
                tx.prepare_cached("SELECT 1 FROM tracks WHERE server_id = ?1 AND id = ?2")?;
            let mut love = tx.prepare_cached(
                "UPDATE tracks SET loved = ?3 WHERE server_id = ?1 AND id = ?2 AND loved IS NOT ?3",
            )?;
            let mut changed = 0;
            let mut listed = vec![];
            for s in saved {
                if has.exists(params![s.track.source, s.track.id])? {
                    changed +=
                        love.execute(params![s.track.source, s.track.id, s.starred as i64])?;
                    continue;
                }
                let Some(mut t) = s.snapshot.clone() else {
                    continue;
                };
                if !sources.contains(&s.track.source) {
                    continue;
                }
                t.id = s.track.id.clone();
                t.server_id = s.track.source.clone();
                t.loved = s.starred;
                listed.push(t);
            }
            if !listed.is_empty() {
                changed += super::queries::upsert_tracks_in(
                    tx,
                    &listed,
                    &vec![None; listed.len()],
                    SNAPSHOT_GEN,
                )?;
            }
            for r in unsaved {
                changed += love.execute(params![r.source, r.id, 0])?;
            }
            let kept: HashSet<&TrackRef> = saved.iter().map(|s| &s.track).collect();
            let snapshot_rows: Vec<TrackRef> = {
                let mut st =
                    tx.prepare_cached("SELECT server_id, id FROM tracks WHERE sync_gen = ?1")?;
                let rows = st.query_map([SNAPSHOT_GEN], |r| {
                    Ok(TrackRef::new(
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                    ))
                })?;
                rows.collect::<Result<_, _>>()?
            };
            let mut del = tx.prepare_cached(
                "DELETE FROM tracks WHERE server_id = ?1 AND id = ?2 AND sync_gen = ?3",
            )?;
            for t in snapshot_rows.iter().filter(|t| !kept.contains(t)) {
                changed += del.execute(params![t.source, t.id, SNAPSHOT_GEN])?;
            }
            Ok(changed)
        })
    }

    pub fn has_links(&self) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.query_row("SELECT 1 FROM links LIMIT 1", [], |_| Ok(()))
                .optional()?
                .is_some())
        })
    }

    /// The copies of a song: every member of its group, representative
    /// first. Empty when the song is in no group.
    pub fn group_members(&self, track: &TrackRef) -> DbResult<Vec<LinkedCopy>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT l.source, l.id, l.manual FROM links l
                 WHERE l.kind = 'track' AND l.group_id = (SELECT group_id FROM links WHERE kind = 'track' AND source = ?1 AND id = ?2)
                 ORDER BY l.rep DESC, l.source, l.id",
            )?;
            let rows = st.query_map([&track.source, &track.id], |r| {
                Ok(LinkedCopy {
                    track: TrackRef::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    manual: r.get::<_, i64>(2)? != 0,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// The members of an album's or artist's group (`(source, id)`),
    /// representative first; just the one when it is in no group.
    pub fn entity_members(
        &self,
        kind: LinkKind,
        source: &str,
        id: &str,
    ) -> DbResult<Vec<(SourceId, String)>> {
        let mut out: Vec<(SourceId, String)> = self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT l.source, l.id FROM links l
                 WHERE l.kind = ?1 AND l.group_id = (SELECT group_id FROM links WHERE kind = ?1 AND source = ?2 AND id = ?3)
                 ORDER BY l.rep DESC, l.source, l.id",
            )?;
            let rows = st.query_map(params![kind.as_str(), source, id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        if out.is_empty() {
            out.push((source.to_string(), id.to_string()));
        }
        Ok(out)
    }

    /// Star or unstar one copy of a song.
    pub fn set_loved_ref(&self, track: &TrackRef, loved: bool) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE tracks SET loved = ?3 WHERE server_id = ?1 AND id = ?2",
                params![track.source, track.id, loved as i64],
            )? > 0)
        })
    }

    /// Songs listed only from a Hocket library record's snapshot (rows
    /// [`SNAPSHOT_GEN`] marks).
    pub fn snapshot_track_refs(&self) -> DbResult<Vec<TrackRef>> {
        self.with_conn(|c| {
            let mut st =
                c.prepare_cached("SELECT server_id, id FROM tracks WHERE sync_gen = ?1")?;
            let rows = st.query_map([SNAPSHOT_GEN], |r| {
                Ok(TrackRef::new(
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Whether the mirror has a row for this song (not the catalogue).
    pub fn has_track_row(&self, track: &TrackRef) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.query_row(
                "SELECT 1 FROM tracks WHERE server_id = ?1 AND id = ?2",
                params![track.source, track.id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
        })
    }

    /// Drop a snapshot-only row (never one a sync put there).
    pub fn delete_snapshot_track(&self, track: &TrackRef) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "DELETE FROM tracks WHERE server_id = ?1 AND id = ?2 AND sync_gen = ?3",
                params![track.source, track.id, SNAPSHOT_GEN],
            )? > 0)
        })
    }

    /// Rate one copy of a song.
    pub fn set_rating_ref(&self, track: &TrackRef, rating: u32) -> DbResult<bool> {
        self.with_conn(|c| {
            Ok(c.execute(
                "UPDATE tracks SET rating = ?3 WHERE server_id = ?1 AND id = ?2",
                params![track.source, track.id, rating.min(5)],
            )? > 0)
        })
    }

    /// A playlist's songs as references, in order (a Mixed playlist's name
    /// their own accounts).
    pub fn playlist_track_refs(&self, playlist_id: &str) -> DbResult<Vec<TrackRef>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT COALESCE(track_source, server_id), track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC",
            )?;
            let rows = st.query_map([playlist_id], |r| {
                Ok(TrackRef::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// `source`'s albums played most recently.
    pub fn albums_recently_played(&self, source: &str, limit: u32) -> DbResult<Vec<Album>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {ALBUM_COLUMNS} FROM albums WHERE server_id = ?1 AND last_played IS NOT NULL ORDER BY last_played DESC LIMIT ?2"
            ))?;
            let rows = st.query_map(params![source, limit as i64], album_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// `source`'s songs matching `query` (title, album, artist), best first.
    pub fn search_tracks(&self, source: &str, query: &str, limit: u32) -> DbResult<Vec<Track>> {
        let Some(match_expr) = fts_query(query) else {
            return Ok(vec![]);
        };
        let cols = TRACK_COLUMNS
            .split(", ")
            .map(|col| format!("t.{col}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {cols} FROM tracks_fts f JOIN tracks t ON t.rowid = f.rowid WHERE tracks_fts MATCH ?1 AND t.server_id = ?2 ORDER BY bm25(tracks_fts, 3.0, 1.0, 2.0) LIMIT ?3"
            ))?;
            let rows = st.query_map(params![match_expr, source, limit as i64], track_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Replace the Mixed playlists' rows with `playlists`.
    pub fn replace_mixed_playlists(&self, playlists: &[MixedPlaylist]) -> DbResult<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM playlist_tracks WHERE server_id = ?1", [HOCKET_SOURCE])?;
            tx.execute("DELETE FROM playlists WHERE server_id = ?1", [HOCKET_SOURCE])?;
            let mut pl = tx.prepare_cached(
                "INSERT INTO playlists(id, server_id, name, comment, owner, public, song_count, duration_ms, cover_art, created, changed, is_smart, is_mine, tracks_synced)
                 VALUES (?1, ?2, ?3, ?4, NULL, 0, ?5,
                   (SELECT COALESCE(SUM(t.duration_ms), 0) FROM json_each(?6) j JOIN tracks t ON t.server_id = json_extract(j.value, '$.source') AND t.id = json_extract(j.value, '$.id')),
                   (SELECT t.cover_art FROM json_each(?6) j JOIN tracks t ON t.server_id = json_extract(j.value, '$.source') AND t.id = json_extract(j.value, '$.id') WHERE t.cover_art IS NOT NULL ORDER BY j.key LIMIT 1),
                   ?7, ?7, 0, 1, 1)",
            )?;
            let mut tr = tx.prepare_cached(
                "INSERT INTO playlist_tracks(server_id, playlist_id, position, track_id, track_source) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for p in playlists {
                let refs = serde_json::to_string(&p.tracks)?;
                pl.execute(params![
                    p.id,
                    HOCKET_SOURCE,
                    p.name,
                    p.comment,
                    p.tracks.len() as i64,
                    refs,
                    p.created
                ])?;
                for (i, t) in p.tracks.iter().enumerate() {
                    tr.execute(params![HOCKET_SOURCE, p.id, i as i64, t.id, t.source])?;
                }
            }
            Ok(())
        })
    }
}
