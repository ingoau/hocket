//! List rows the UI names by query ([`ActionTarget::Rows`], [`Command::PlayList`]): select all
//! and ranges over rows a paged list doesn't hold are resolved here, from the list's own
//! filter and sort, so an action covers the whole list rather than what was loaded.

use std::collections::HashSet;

use crate::api::*;
use crate::core::actor::Actor;
use crate::db::queries::{AlbumQuery, TrackQuery};

impl Actor {
    /// Every row of a list, in its order, as (id, target item).
    fn list_rows(&self, list: &ListSource) -> ListRows {
        match list {
            ListSource::Tracks {
                server_id,
                filter,
                sort,
                descending,
            } => {
                let q = TrackQuery {
                    server_id: self.library_scope(server_id.clone()),
                    filter: self.where_for(filter.as_ref()),
                    sort: *sort,
                    descending: *descending,
                    page: None,
                };
                ListRows::Tracks(self.db.track_refs(&q).unwrap_or_default())
            }
            ListSource::PlaylistTracks { id } => {
                let kind = ContextKind::Playlist { id: id.clone() };
                let source = self
                    .source_of_context(&kind)
                    .or_else(|| self.scope_account())
                    .unwrap_or_default();
                ListRows::Tracks(self.resolve_context_tracks(&source, &kind))
            }
            ListSource::Albums {
                server_id,
                artist_id,
                genre,
                sort,
                descending,
                pinned,
            } => {
                let q = AlbumQuery {
                    server_id: self.library_scope(server_id.clone()),
                    artist_id: artist_id.clone(),
                    genre: genre.clone(),
                    sort: *sort,
                    descending: *descending,
                    page: None,
                    exclude: pinned.clone(),
                };
                let rest = self.db.albums(&q).unwrap_or_default();
                ListRows::Albums(pins_then(pinned, rest.into_iter().map(|a| a.id)))
            }
            ListSource::Artists {
                server_id,
                sort,
                descending,
                pinned,
            } => {
                let scope = self.library_scope(server_id.clone());
                let rest = self
                    .db
                    .artists_sorted(&scope, None, *sort, *descending, pinned)
                    .unwrap_or_default();
                ListRows::Artists(pins_then(pinned, rest.into_iter().map(|a| a.id)))
            }
        }
    }

    /// The concrete target a [`ActionTarget::Rows`] stands for; any other target as it is.
    pub(crate) fn resolve_target(&self, target: ActionTarget) -> ActionTarget {
        let ActionTarget::Rows { list, rows } = target else {
            return target;
        };
        self.list_rows(&list).select(&rows)
    }

    /// How many items a target names (a [`ActionTarget::Rows`] by its picked rows).
    pub(crate) fn target_count(&self, target: ActionTarget) -> u32 {
        let n = match &target {
            ActionTarget::Rows { list, rows } => self.list_rows(list).picked(rows).len(),
            ActionTarget::Tracks { tracks } => tracks.len(),
            ActionTarget::QueueItems { keys } => keys.len(),
            ActionTarget::Albums { ids } => ids.len(),
            ActionTarget::Artists { ids } => ids.len(),
            ActionTarget::Playlists { ids } => ids.len(),
            ActionTarget::SavedQueue { .. } => 1,
            ActionTarget::None => 0,
        };
        n as u32
    }

    /// The indices of a list's rows that `rows` picks, in list order.
    pub(crate) fn row_indices(&self, list: &ListSource, rows: &RowSelection) -> Vec<u32> {
        self.list_rows(list).picked(rows)
    }

    /// [`Command::PlaylistMoveRows`]: one row moves as [`Command::PlaylistMove`] does; several
    /// reorder the playlist (one undo step).
    pub(crate) fn playlist_move_rows(
        &mut self,
        playlist_id: PlaylistId,
        indices: Vec<u32>,
        before: u32,
    ) {
        let order = self.db.playlist_track_ids(&playlist_id).unwrap_or_default();
        let mut valid: Vec<u32> = indices
            .into_iter()
            .filter(|&i| (i as usize) < order.len())
            .collect();
        valid.sort_unstable();
        valid.dedup();
        match valid.as_slice() {
            [] => {}
            [from] => {
                // Its index once moved: the rows that stay ahead of the gap.
                let to = (0..before.min(order.len() as u32))
                    .filter(|i| i != from)
                    .count() as u32;
                if to != *from {
                    self.playlist_move(playlist_id, *from, to);
                }
            }
            _ => {
                let wanted = move_rows(&order, &valid, before);
                if wanted != order {
                    self.reorder_playlist(playlist_id, wanted);
                }
            }
        }
    }

    /// [`Command::PlayList`]: the whole list from a row, as the queue's context.
    pub(crate) fn play_list(&mut self, list: ListSource, start_index: Option<u32>, shuffle: bool) {
        // A playlist plays as itself (its context), as opening it and pressing play does.
        if let ListSource::PlaylistTracks { id } = &list {
            let kind = ContextKind::Playlist { id: id.clone() };
            let source = self
                .source_of_context(&kind)
                .or_else(|| self.scope_account())
                .unwrap_or_default();
            let context = QueueContext {
                label: self.context_label(&source, &kind),
                tracks: self.resolve_context_tracks(&source, &kind),
                source,
                kind,
                sort: SortOrder::Default,
            };
            self.handle_command(Command::PlayContext {
                args: PlayContextArgs {
                    context,
                    start_index,
                    shuffle,
                    save_outgoing: true,
                    start_position_ms: None,
                },
            });
            return;
        }
        let label = match &list {
            ListSource::Albums { .. } => "Albums",
            ListSource::Artists { .. } => "Artists",
            _ => "Songs",
        };
        let rows = self.list_rows(&list);
        let state = self.state_view();
        let resolver = crate::core::handlers::session::DbResolver { actor: self };
        // `start_index` names a row; an album or artist row starts at its first song, after
        // every song of the rows ahead of it.
        let start = start_index.map(|row| match &rows {
            ListRows::Tracks(_) => row,
            ListRows::Albums(ids) => {
                let ahead = ActionTarget::Albums {
                    ids: ids[..(row as usize).min(ids.len())].to_vec(),
                };
                crate::actions::track_refs_of(&ahead, &state, &resolver).len() as u32
            }
            ListRows::Artists(ids) => {
                let ahead = ActionTarget::Artists {
                    ids: ids[..(row as usize).min(ids.len())].to_vec(),
                };
                crate::actions::track_refs_of(&ahead, &state, &resolver).len() as u32
            }
        });
        let target = rows.select(&RowSelection::every());
        let tracks = crate::actions::track_refs_of(&target, &state, &resolver);
        if tracks.is_empty() {
            return;
        }
        let start = start.map(|s| s.min(tracks.len() as u32 - 1));
        // The whole list as an ad-hoc context; with no row chosen a shuffle starts anywhere in
        // it (and a list over the queue's cap plays a sample of all of it, see `play_context`).
        self.handle_command(Command::PlayContext {
            args: PlayContextArgs {
                context: QueueContext {
                    source: tracks[0].source.clone(),
                    kind: ContextKind::AdHoc {
                        label: label.into(),
                    },
                    label: label.into(),
                    sort: SortOrder::Default,
                    tracks,
                },
                start_index: start,
                shuffle,
                save_outgoing: true,
                start_position_ms: None,
            },
        });
    }
}

/// `order` with the rows at `indices` moved together (in their order) to the gap before the row
/// at `before` (`order.len()` for the end). Indices out of range are ignored.
pub(crate) fn move_rows<T: Clone>(order: &[T], indices: &[u32], before: u32) -> Vec<T> {
    let moving: std::collections::BTreeSet<usize> = indices
        .iter()
        .map(|&i| i as usize)
        .filter(|&i| i < order.len())
        .collect();
    let before = (before as usize).min(order.len());
    // Where the block lands among the rows that stay: after those ahead of the gap.
    let at = (0..before).filter(|i| !moving.contains(i)).count();
    let mut rest: Vec<T> = order
        .iter()
        .enumerate()
        .filter(|(i, _)| !moving.contains(i))
        .map(|(_, x)| x.clone())
        .collect();
    let block: Vec<T> = moving.iter().map(|&i| order[i].clone()).collect();
    rest.splice(at..at, block);
    rest
}

/// A list's rows, in order.
/// A list's rows: its pins first, in their order, then the query's rows (which leave them out).
fn pins_then(pinned: &[String], rest: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    pinned
        .iter()
        .cloned()
        .chain(rest)
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

enum ListRows {
    Tracks(Vec<TrackRef>),
    Albums(Vec<AlbumId>),
    Artists(Vec<ArtistId>),
}

/// Which of `ids` (a list's rows, in order) `rows` picks, as indices. As
/// `RowSelection::contains`, with the id lists as sets (select all over a big library with many
/// rows deselected).
fn picked_indices<'a>(ids: impl Iterator<Item = &'a str>, rows: &RowSelection) -> Vec<u32> {
    let include: HashSet<&str> = rows.include.iter().map(String::as_str).collect();
    let exclude: HashSet<&str> = rows.exclude.iter().map(String::as_str).collect();
    let keep = |i: u32, id: &str| {
        !exclude.contains(id)
            && (rows.all
                || rows.ranges.iter().any(|r| r.start <= i && i < r.end)
                || include.contains(id))
    };
    ids.enumerate()
        .filter(|(i, id)| keep(*i as u32, id))
        .map(|(i, _)| i as u32)
        .collect()
}

impl ListRows {
    /// The indices of the rows `rows` picks.
    fn picked(&self, rows: &RowSelection) -> Vec<u32> {
        match self {
            ListRows::Tracks(t) => picked_indices(t.iter().map(|r| r.id.as_str()), rows),
            ListRows::Albums(ids) | ListRows::Artists(ids) => {
                picked_indices(ids.iter().map(String::as_str), rows)
            }
        }
    }

    /// The rows `rows` picks, as a concrete target.
    fn select(self, rows: &RowSelection) -> ActionTarget {
        fn pick<T>(items: Vec<T>, rows: &RowSelection, id: impl Fn(&T) -> &str) -> Vec<T> {
            let keep: HashSet<u32> = picked_indices(items.iter().map(&id), rows)
                .into_iter()
                .collect();
            items
                .into_iter()
                .enumerate()
                .filter(|(i, _)| keep.contains(&(*i as u32)))
                .map(|(_, x)| x)
                .collect()
        }
        match self {
            ListRows::Tracks(t) => ActionTarget::Tracks {
                tracks: pick(t, rows, |r| r.id.as_str()),
            },
            ListRows::Albums(ids) => ActionTarget::Albums {
                ids: pick(ids, rows, String::as_str),
            },
            ListRows::Artists(ids) => ActionTarget::Artists {
                ids: pick(ids, rows, String::as_str),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(rows: &RowSelection) -> Vec<String> {
        let all = ListRows::Tracks(
            (0..6)
                .map(|i| TrackRef::new("s", format!("t{i}")))
                .collect(),
        );
        match all.select(rows) {
            ActionTarget::Tracks { tracks } => tracks.into_iter().map(|t| t.id).collect(),
            other => panic!("not tracks: {other:?}"),
        }
    }

    #[test]
    fn every_row_minus_the_excluded_in_list_order() {
        let rows = RowSelection {
            exclude: vec!["t1".into(), "t4".into()],
            ..RowSelection::every()
        };
        assert_eq!(picked(&rows), ["t0", "t2", "t3", "t5"]);
    }

    #[test]
    fn ranges_with_rows_added_and_taken_out() {
        let rows = RowSelection {
            all: false,
            ranges: vec![RowRange { start: 1, end: 3 }, RowRange { start: 4, end: 5 }],
            include: vec!["t5".into()],
            exclude: vec!["t2".into()],
        };
        assert_eq!(picked(&rows), ["t1", "t4", "t5"]);
        assert!(picked(&RowSelection::default()).is_empty());
    }

    #[test]
    fn albums_and_artists_resolve_to_their_own_kinds() {
        let ids = vec!["a".to_string(), "b".to_string()];
        let rows = RowSelection {
            exclude: vec!["a".into()],
            ..RowSelection::every()
        };
        assert_eq!(
            ListRows::Albums(ids.clone()).select(&rows),
            ActionTarget::Albums {
                ids: vec!["b".into()]
            }
        );
        assert_eq!(
            ListRows::Artists(ids).select(&RowSelection::every()),
            ActionTarget::Artists {
                ids: vec!["a".into(), "b".into()]
            }
        );
    }

    #[test]
    fn rows_move_together_to_the_gap() {
        let order = ["a", "b", "c", "d", "e"];
        // b and d to the top.
        assert_eq!(move_rows(&order, &[3, 1], 0), ["b", "d", "a", "c", "e"]);
        // a and c to the end.
        assert_eq!(move_rows(&order, &[0, 2], 5), ["b", "d", "e", "a", "c"]);
        // a and b before e.
        assert_eq!(move_rows(&order, &[0, 1], 4), ["c", "d", "a", "b", "e"]);
        // A gap inside the block leaves it where it is.
        assert_eq!(move_rows(&order, &[1, 2], 2), order);
        // Out-of-range rows are ignored.
        assert_eq!(move_rows(&order, &[9, 4], 0), ["e", "a", "b", "c", "d"]);
    }
}
