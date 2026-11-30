//! The local saved list: songs starred or added on an account that can't keep
//! them itself (anonymous YouTube Music). Local to this device, never synced.
//! A saved song is loved on the mirror when starred; one the mirror lacks is
//! listed from the snapshot taken when it was saved.
//!
//! Also a few per-source mirror reads Home and the queue use.

use rusqlite::{params, OptionalExtension};

use super::queries::{album_from_row, ALBUM_COLUMNS};
use super::{Db, DbResult};
use crate::api::{Album, EpochMs, Track, TrackRef};
use std::collections::HashSet;

/// The `sync_gen` of a row listed from a saved song's snapshot (the
/// account's mirror doesn't have the song): no sync ever writes it, so such
/// rows can be told apart and dropped when the song is no longer saved.
pub const SNAPSHOT_GEN: i64 = -1;

/// A song in the local saved list: starred, added, or both.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalSaved {
    pub track: TrackRef,
    pub starred: bool,
    pub added: bool,
    /// The song's metadata when it was saved.
    pub snapshot: Option<Track>,
}

fn saved_from_row(r: &rusqlite::Row) -> rusqlite::Result<LocalSaved> {
    let snapshot: Option<String> = r.get(4)?;
    Ok(LocalSaved {
        track: TrackRef::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
        starred: r.get::<_, i64>(2)? != 0,
        added: r.get::<_, i64>(3)? != 0,
        snapshot: snapshot.and_then(|s| serde_json::from_str(&s).ok()),
    })
}

const SAVED_COLUMNS: &str = "server_id, id, starred, added, snapshot";

/// Bring one song's mirror row in line with its saved state: loved when
/// starred; listed from the snapshot when saved and the mirror lacks it
/// (and `listable`); a snapshot-only row goes when it is no longer saved.
fn apply_one(
    tx: &rusqlite::Transaction,
    track: &TrackRef,
    saved: Option<&LocalSaved>,
    listable: bool,
) -> DbResult<usize> {
    let has = tx
        .prepare_cached("SELECT 1 FROM tracks WHERE server_id = ?1 AND id = ?2")?
        .exists(params![track.source, track.id])?;
    let starred = saved.is_some_and(|s| s.starred);
    match saved {
        None if has => {
            let gone = tx
                .prepare_cached(
                    "DELETE FROM tracks WHERE server_id = ?1 AND id = ?2 AND sync_gen = ?3",
                )?
                .execute(params![track.source, track.id, SNAPSHOT_GEN])?;
            if gone > 0 {
                return Ok(gone);
            }
        }
        Some(s) if !has => {
            let Some(mut t) = s.snapshot.clone().filter(|_| listable) else {
                return Ok(0);
            };
            t.id = track.id.clone();
            t.server_id = track.source.clone();
            t.loved = starred;
            return super::queries::upsert_tracks_in(tx, &[t], &[None], SNAPSHOT_GEN);
        }
        _ => {}
    }
    Ok(tx
        .prepare_cached(
            "UPDATE tracks SET loved = ?3 WHERE server_id = ?1 AND id = ?2 AND loved IS NOT ?3",
        )?
        .execute(params![track.source, track.id, starred as i64])?)
}

impl Db {
    /// Star or add (`None` leaves that flag) one song in the local saved
    /// list, keeping `snapshot` as its metadata when it has none yet, and
    /// apply it to the mirror. A song neither starred nor added leaves the
    /// list. Returns how many mirror rows changed.
    pub fn local_saved_set(
        &self,
        track: &TrackRef,
        starred: Option<bool>,
        added: Option<bool>,
        snapshot: Option<&Track>,
        now: EpochMs,
    ) -> DbResult<usize> {
        self.with_tx(|tx| {
            let mut entry = tx
                .query_row(
                    &format!(
                        "SELECT {SAVED_COLUMNS} FROM local_saved WHERE server_id = ?1 AND id = ?2"
                    ),
                    params![track.source, track.id],
                    saved_from_row,
                )
                .optional()?
                .unwrap_or_else(|| LocalSaved {
                    track: track.clone(),
                    ..Default::default()
                });
            if let Some(s) = starred {
                entry.starred = s;
            }
            if let Some(a) = added {
                entry.added = a;
            }
            if entry.snapshot.is_none() {
                entry.snapshot = snapshot.cloned();
            }
            let kept = entry.starred || entry.added;
            if kept {
                tx.execute(
                    "INSERT OR REPLACE INTO local_saved(server_id, id, starred, added, snapshot, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        track.source,
                        track.id,
                        entry.starred as i64,
                        entry.added as i64,
                        entry
                            .snapshot
                            .as_ref()
                            .and_then(|t| serde_json::to_string(t).ok()),
                        now
                    ],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM local_saved WHERE server_id = ?1 AND id = ?2",
                    params![track.source, track.id],
                )?;
            }
            apply_one(tx, track, kept.then_some(&entry), true)
        })
    }

    /// Every song in the local saved list.
    pub fn local_saved(&self) -> DbResult<Vec<LocalSaved>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(&format!(
                "SELECT {SAVED_COLUMNS} FROM local_saved ORDER BY updated_at, server_id, id"
            ))?;
            let rows = st.query_map([], saved_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// The whole local saved list on the mirror, in one transaction (after
    /// an account comes or goes): saved songs are loved when starred and
    /// listed from their snapshot when the mirror lacks them and `sources`
    /// (the accounts on this device that keep no stars) has their source;
    /// a snapshot-only row whose song is no longer saved goes, and a loved
    /// song of those sources that isn't starred here is unloved. Writes
    /// only what changes. Returns how many rows changed. The mirror is read
    /// on a read connection, so the write transaction stays short.
    pub fn apply_local_saved(&self, sources: &HashSet<String>) -> DbResult<usize> {
        let reader = self.reader();
        let saved = reader.local_saved()?;
        let kept: HashSet<&TrackRef> = saved.iter().map(|s| &s.track).collect();
        let starred: HashSet<&TrackRef> = saved
            .iter()
            .filter(|s| s.starred)
            .map(|s| &s.track)
            .collect();
        let stale: Vec<TrackRef> = reader.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT server_id, id, sync_gen = ?1 FROM tracks WHERE sync_gen = ?1 OR loved = 1",
            )?;
            let rows = st.query_map([SNAPSHOT_GEN], |r| {
                Ok((
                    TrackRef::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, bool>(2)?,
                ))
            })?;
            Ok(rows
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|(t, snapshot)| {
                    if *snapshot {
                        !kept.contains(t)
                    } else {
                        sources.contains(&t.source) && !starred.contains(t)
                    }
                })
                .map(|(t, _)| t)
                .collect())
        })?;
        self.with_tx(|tx| {
            let mut changed = 0;
            for s in &saved {
                changed += apply_one(tx, &s.track, Some(s), sources.contains(&s.track.source))?;
            }
            for t in &stale {
                changed += apply_one(tx, t, None, false)?;
            }
            Ok(changed)
        })
    }

    /// A playlist's songs as references, in order.
    pub fn playlist_track_refs(&self, playlist_id: &str) -> DbResult<Vec<TrackRef>> {
        self.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT server_id, track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC",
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
}
