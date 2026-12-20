//! Library: mutations through the outbox (undo tier 2), downloads, filters,
//! lyrics, autoplay's data source and search.

use std::collections::HashMap;
use std::sync::Arc;

use futures::future::BoxFuture;
use rusqlite::OptionalExtension;

use crate::api::*;
use crate::autoplay::{AutoplayError, AutoplaySource, ScoredTrack};
use crate::connect::engine::Input;
use crate::connect::wire::PlaylistEdit;
use crate::core::actor::Actor;
use crate::core::state::PendingCas;
use crate::core::{ActorMsg, Internal};
use crate::db::Db;
use crate::filters::{self, ServerCaps};
use crate::lyrics::{ExternalLyricsProvider, LyricsRequest};
use crate::outbox::{CancelOutcome, CasTarget, LoveTarget, Mutation, Prior};
use crate::subsonic::convert::{summary_of, track_from_child};
use crate::subsonic::SubsonicApi;
use crate::undo::{
    CasMutation, CasOutcome, CasResult, RemoteItem, RemoteTarget, RemoteUndo, RemoteValue,
};

/// How long a search waits for the next keystroke before asking the
/// server: a newer search replaces it, so typing a word sends one server
/// search rather than one per letter.
pub(crate) const SERVER_SEARCH_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

impl Actor {
    /// The HTTP client for lyrics and song-link lookups: the one given, else
    /// one built on first use and kept, so each lookup reuses its pool
    /// (connections, TLS sessions) instead of building a client.
    pub(crate) fn shared_lyrics_http(&mut self) -> Option<Arc<dyn crate::lyrics::LyricsHttp>> {
        if self.lyrics_http.is_none() {
            match crate::lyrics::ReqwestLyricsHttp::new(&self.cfg.app_version) {
                Ok(h) => self.lyrics_http = Some(Arc::new(h)),
                Err(e) => {
                    tracing::debug!(target: "hocket_core", error = %e, "lyrics: no http client")
                }
            }
        }
        self.lyrics_http.clone()
    }

    // -- ratings and loves -----------------------------------------------------------

    /// The account a mutation's target belongs to.
    fn owner_of(&self, mutation: &Mutation) -> Option<String> {
        use crate::outbox::LoveTarget;
        if let Mutation::SetRating {
            target: RatingTarget::Track { source, .. },
            ..
        } = mutation
        {
            if !source.is_empty() {
                return Some(source.clone());
            }
        }
        let kind = match mutation {
            Mutation::SetRating {
                target: RatingTarget::Track { id, .. },
                ..
            }
            | Mutation::SetLoved {
                target: LoveTarget::Track { id },
                ..
            } => return self.db.track(id).ok().flatten().map(|t| t.server_id),
            Mutation::SetRating {
                target: RatingTarget::Album { id },
                ..
            }
            | Mutation::SetLoved {
                target: LoveTarget::Album { id },
                ..
            } => ContextKind::Album { id: id.clone() },
            Mutation::SetLoved {
                target: LoveTarget::Artist { id },
                ..
            } => ContextKind::Artist { id: id.clone() },
            Mutation::PlaylistDelete { playlist_id }
            | Mutation::PlaylistRename { playlist_id, .. }
            | Mutation::PlaylistAdd { playlist_id, .. }
            | Mutation::PlaylistRemove { playlist_id, .. }
            | Mutation::PlaylistMove { playlist_id, .. }
            | Mutation::PlaylistReorder { playlist_id, .. } => ContextKind::Playlist {
                id: playlist_id.clone(),
            },
            _ => return None,
        };
        self.source_of_context(&kind)
    }

    /// Queue a mutation for its target's account (the session's account
    /// when the mirror doesn't know the target).
    fn enqueue(&mut self, mutation: Mutation, prior: Option<Prior>) -> Option<String> {
        let server_id = self.owner_of(&mutation).or_else(|| self.scope_account())?;
        self.enqueue_on(&server_id, mutation, prior)
    }

    fn enqueue_on(
        &mut self,
        server_id: &str,
        mutation: Mutation,
        prior: Option<Prior>,
    ) -> Option<String> {
        let key = mutation.target_key();
        match self.outbox.enqueue(server_id, mutation, prior) {
            Ok(id) => {
                self.outbox_entries.insert(key, id.clone());
                Some(id)
            }
            Err(e) => {
                self.error(ErrorKind::Storage, "queue change", Some(e.to_string()));
                None
            }
        }
    }

    fn after_library_mutation(&mut self, tables: Vec<&str>, ids: Vec<String>) {
        let playlist_shape = tables
            .iter()
            .any(|t| *t == "playlists" || *t == "playlist_tracks");
        let refresh_queue = playlist_shape || ids.is_empty() || self.queue_contains_any(&ids);
        let tables: Vec<String> = tables.into_iter().map(String::from).collect();
        if let Some(sid) = self.account_id() {
            self.emit(Event::LibraryChanged {
                server_id: sid,
                tables,
                ids,
            });
        }
        self.schedule_flush();
        if refresh_queue {
            self.emit_queue();
        }
    }

    /// Whether any of [ids] is in the queue list or the playing context.
    fn queue_contains_any(&self, ids: &[String]) -> bool {
        self.doc().is_some_and(|d| {
            d.current
                .iter()
                .chain(d.upcoming.iter())
                .chain(d.history.iter())
                .any(|i| ids.contains(&i.track.id))
                || d.context
                    .as_ref()
                    .is_some_and(|c| c.tracks.iter().any(|t| ids.contains(&t.id)))
        })
    }

    // -- telling this device's screens and the other devices ---------------------------

    /// An item's rating and love as `server_id`'s mirror holds them now.
    fn item_state(
        &self,
        server_id: &str,
        kind: LibraryItemKind,
        id: &str,
    ) -> Option<LibraryItemState> {
        let (rating, loved) = match kind {
            LibraryItemKind::Track => self
                .db
                .track_ref(&TrackRef::new(server_id, id))
                .ok()
                .flatten()
                .map(|t| (t.rating, t.loved))?,
            // That source's row, not another source's with the id.
            LibraryItemKind::Album => self
                .db
                .with_conn(|c| {
                    Ok(c.query_row(
                        "SELECT rating, loved FROM albums WHERE id = ?1 AND server_id = ?2",
                        [id, server_id],
                        |r| Ok((r.get::<_, i64>(0)?.max(0) as u32, r.get::<_, bool>(1)?)),
                    )
                    .optional()?)
                })
                .ok()
                .flatten()?,
            LibraryItemKind::Artist => (
                0,
                self.db
                    .with_conn(|c| {
                        Ok(c.query_row(
                            "SELECT loved FROM artists WHERE id = ?1 AND server_id = ?2",
                            [id, server_id],
                            |r| r.get::<_, bool>(0),
                        )
                        .optional()?)
                    })
                    .ok()
                    .flatten()?,
            ),
        };
        Some(LibraryItemState {
            kind,
            id: id.to_string(),
            server_id: server_id.to_string(),
            rating,
            loved,
        })
    }

    /// Ratings or loves changed in the mirror: `LibraryItemsChanged` for
    /// the screens here, and the new values to the other devices in the
    /// Connect room (which apply them to their mirrors and tell theirs).
    pub(crate) fn announce_items(&mut self, targets: &[(LibraryItemKind, String)]) {
        let targets: Vec<_> = targets
            .iter()
            .map(|(k, id)| (*k, id.clone(), None))
            .collect();
        self.announce_items_on(&targets);
    }

    /// [`announce_items`](Self::announce_items) with each target's source
    /// when known (a song's copy names it); otherwise the source is looked
    /// up per target. One `LibraryItemsChanged` per source.
    pub(crate) fn announce_items_on(
        &mut self,
        targets: &[(LibraryItemKind, String, Option<SourceId>)],
    ) {
        let mut items: Vec<LibraryItemState> = vec![];
        for (kind, id, source) in targets {
            let Some(server_id) = source
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| self.source_of_any_id(id))
                .or_else(|| self.scope_account())
            else {
                continue;
            };
            if items
                .iter()
                .any(|i| i.kind == *kind && &i.id == id && i.server_id == server_id)
            {
                continue;
            }
            if let Some(state) = self.item_state(&server_id, *kind, id) {
                items.push(state);
            }
        }
        if items.is_empty() {
            return;
        }
        self.emit_items_by_source(items.clone(), None);
        self.engine_input(Input::LibraryEdited {
            items,
            playlists: vec![],
        });
    }

    /// `LibraryItemsChanged`, one per source the items are of.
    fn emit_items_by_source(&mut self, items: Vec<LibraryItemState>, from: Option<DeviceId>) {
        let mut groups: Vec<(ServerId, Vec<LibraryItemState>)> = vec![];
        for it in items {
            match groups.iter_mut().find(|(s, _)| *s == it.server_id) {
                Some((_, g)) => g.push(it),
                None => groups.push((it.server_id.clone(), vec![it])),
            }
        }
        for (server_id, items) in groups {
            self.emit(Event::LibraryItemsChanged {
                server_id,
                items,
                from_device: from.clone(),
            });
        }
    }

    /// Playlists changed in the mirror: `PlaylistChanged` for the screens
    /// here and the mirror's row (and, with `with_tracks`, its order) to the
    /// other devices. A playlist the mirror no longer has goes out deleted.
    pub(crate) fn announce_playlists(&mut self, ids: &[PlaylistId], with_tracks: bool) {
        let mut edits: Vec<PlaylistEdit> = vec![];
        for id in ids {
            if edits.iter().any(|e| &e.playlist_id == id) {
                continue;
            }
            let playlist = self.db.playlist(id).ok().flatten();
            let track_ids = match (&playlist, with_tracks) {
                (Some(_), true) => self.db.playlist_track_ids(id).ok(),
                _ => None,
            };
            edits.push(PlaylistEdit {
                playlist_id: id.clone(),
                playlist,
                track_ids,
            });
        }
        for e in &edits {
            let server_id = e
                .playlist
                .as_ref()
                .map(|p| p.server_id.clone())
                .or_else(|| self.scope_account())
                .unwrap_or_default();
            self.emit(Event::PlaylistChanged {
                server_id,
                playlist_id: e.playlist_id.clone(),
                playlist: e.playlist.clone(),
                from_device: None,
            });
        }
        if !edits.is_empty() {
            self.engine_input(Input::LibraryEdited {
                items: vec![],
                playlists: edits,
            });
        }
    }

    /// Another signed-in device changed ratings, loves or playlists (and
    /// queued the server write itself): overwrite the mirror, never the
    /// outbox, and tell the screens here exactly as for a local change.
    pub(crate) fn on_library_edit_received(
        &mut self,
        from: DeviceId,
        items: Vec<LibraryItemState>,
        playlists: Vec<PlaylistEdit>,
    ) {
        let Some(sid) = self.scope_account() else {
            return;
        };
        // Sources are the same on every device: an edit names its source
        // (an item's `serverId`, a playlist's row) and applies only to that
        // source's rows, never another source's copy of the id. (A source,
        // not an account id: YouTube Music's rows are "ytm".)
        let known = self.account_source();
        let items: Vec<LibraryItemState> = items
            .into_iter()
            .filter(|it| known.as_ref() == Some(&it.server_id))
            .collect();
        let applied = self.db.with_tx(|tx| {
            for it in &items {
                let rating = it.rating.min(5);
                match it.kind {
                    LibraryItemKind::Track => tx.execute(
                        "UPDATE tracks SET rating = ?2, loved = ?3 WHERE id = ?1 AND server_id = ?4",
                        rusqlite::params![it.id, rating, it.loved as i64, it.server_id],
                    )?,
                    LibraryItemKind::Album => tx.execute(
                        "UPDATE albums SET rating = ?2, loved = ?3 WHERE id = ?1 AND server_id = ?4",
                        rusqlite::params![it.id, rating, it.loved as i64, it.server_id],
                    )?,
                    LibraryItemKind::Artist => tx.execute(
                        "UPDATE artists SET loved = ?2 WHERE id = ?1 AND server_id = ?3",
                        rusqlite::params![it.id, it.loved as i64, it.server_id],
                    )?,
                };
            }
            for p in &playlists {
                match &p.playlist {
                    None => {
                        tx.execute(
                            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                            [&p.playlist_id],
                        )?;
                        tx.execute("DELETE FROM playlists WHERE id = ?1", [&p.playlist_id])?;
                    }
                    // An account this device doesn't have: nothing to mirror.
                    Some(pl) if known.as_ref() != Some(&pl.server_id) => {}
                    Some(pl) => {
                        let mut pl = pl.clone();
                        pl.id = p.playlist_id.clone();
                        crate::db::queries::upsert_playlists_in(tx, std::slice::from_ref(&pl), 0)?;
                        if let Some(ids) = &p.track_ids {
                            crate::db::queries::set_playlist_tracks_in(
                                tx,
                                &pl.server_id,
                                &pl.id,
                                ids,
                            )?;
                        }
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = applied {
            self.log("warn", format!("library edit from {from}: {e}"));
            return;
        }
        let mut ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        self.emit_items_by_source(items, Some(from.clone()));
        for p in &playlists {
            ids.push(p.playlist_id.clone());
            self.emit(Event::PlaylistChanged {
                server_id: sid.clone(),
                playlist_id: p.playlist_id.clone(),
                playlist: self.db.playlist(&p.playlist_id).ok().flatten(),
                from_device: Some(from.clone()),
            });
        }
        let mut tables = vec!["tracks", "albums", "artists"];
        if !playlists.is_empty() {
            tables.extend(["playlists", "playlist_tracks"]);
        }
        let refresh_queue = !playlists.is_empty() || self.queue_contains_any(&ids);
        self.emit(Event::LibraryChanged {
            server_id: sid,
            tables: tables.into_iter().map(String::from).collect(),
            ids,
        });
        if !playlists.is_empty() {
            self.reconcile_playlist_pins();
        }
        // Now playing, the queue and the OS media session show the new values,
        // but only when a queued row actually changed.
        if refresh_queue {
            self.emit_queue();
        }
    }

    fn push_remote_undo(&mut self, kind: &str, label: String, items: Vec<RemoteItem>) {
        if items.is_empty() {
            return;
        }
        let now = self.now();
        self.undo.push(
            Box::new(RemoteUndo::new(kind, label, items)),
            self.selection.clone(),
            now,
        );
        self.undo_changed();
    }

    pub(crate) fn set_rating(&mut self, targets: Vec<RatingTarget>, rating: u32) {
        let rating = rating.min(5);
        let mut items = vec![];
        let mut ids = vec![];
        let mut love_targets = vec![];
        let threshold =
            self.settings
                .get_i64(crate::settings::keys::RATINGS_LOVE_BRIDGE_THRESHOLD) as u32;
        let bridge = self
            .settings
            .get_bool(crate::settings::keys::RATINGS_LOVE_BRIDGE_ENABLED);
        let mut announced: Vec<(LibraryItemKind, String, Option<SourceId>)> = vec![];
        for t in targets {
            announced.push(announced_target(&t));
            let (prior, target, loved_now) = match &t {
                RatingTarget::Track { id, source } => {
                    let tr = self.track_of_target(id, source);
                    (
                        tr.as_ref().map(|t| t.rating).unwrap_or(0),
                        RemoteTarget::Track { id: id.clone() },
                        tr.map(|t| t.loved).unwrap_or(false),
                    )
                }
                RatingTarget::Album { id } => {
                    let al = self.db.album(id).ok().flatten();
                    (
                        al.as_ref().map(|a| a.rating).unwrap_or(0),
                        RemoteTarget::Album { id: id.clone() },
                        al.map(|a| a.loved).unwrap_or(false),
                    )
                }
            };
            ids.push(match &t {
                RatingTarget::Track { id, .. } | RatingTarget::Album { id } => id.clone(),
            });
            self.enqueue(
                Mutation::SetRating {
                    target: t.clone(),
                    rating,
                },
                Some(Prior::Rating(prior)),
            );
            items.push(RemoteItem {
                target,
                prior: RemoteValue::Rating(prior),
                set: RemoteValue::Rating(rating),
            });
            if let Some(love) = crate::stats::bridge_love(rating, threshold, bridge) {
                if love != loved_now {
                    love_targets.push(t);
                }
            }
        }
        let n = items.len();
        self.push_remote_undo("rate", rate_label(rating, n), items);
        self.announce_items_on(&announced);
        self.after_library_mutation(vec!["tracks", "albums"], ids);
        if !love_targets.is_empty() {
            // Rating → love bridge: one-way, only above the threshold.
            self.set_loved(love_targets, true);
        }
    }

    pub(crate) fn set_loved(&mut self, targets: Vec<RatingTarget>, loved: bool) {
        let targets = self.star_targets(targets, loved);
        let mut items = vec![];
        let mut ids = vec![];
        let mut announced: Vec<(LibraryItemKind, String, Option<SourceId>)> = vec![];
        for t in targets {
            announced.push(announced_target(&t));
            let (prior, target) = match &t {
                RatingTarget::Track { id, source } => (
                    self.track_of_target(id, source)
                        .map(|t| t.loved)
                        .unwrap_or(false),
                    RemoteTarget::Track { id: id.clone() },
                ),
                RatingTarget::Album { id } => (
                    self.db
                        .album(id)
                        .ok()
                        .flatten()
                        .map(|a| a.loved)
                        .unwrap_or(false),
                    RemoteTarget::Album { id: id.clone() },
                ),
            };
            ids.push(match &t {
                RatingTarget::Track { id, .. } | RatingTarget::Album { id } => id.clone(),
            });
            let mutation = Mutation::SetLoved {
                target: LoveTarget::from(t.clone()),
                loved,
            };
            match &t {
                RatingTarget::Track { source, .. } if !source.is_empty() => {
                    self.enqueue_on(source, mutation, Some(Prior::Loved(prior)));
                }
                _ => {
                    self.enqueue(mutation, Some(Prior::Loved(prior)));
                }
            }
            items.push(RemoteItem {
                target,
                prior: RemoteValue::Loved(prior),
                set: RemoteValue::Loved(loved),
            });
        }
        let n = items.len();
        let label = if loved { "Love" } else { "Unlove" };
        self.push_remote_undo(
            "love",
            if n == 1 {
                label.to_string()
            } else {
                format!("{label} {n} items")
            },
            items,
        );
        self.announce_items_on(&announced);
        self.after_library_mutation(vec!["tracks", "albums"], ids);
    }

    /// A rating or love target's song: the copy its source names, or by bare id.
    fn track_of_target(&self, id: &str, source: &str) -> Option<Track> {
        if source.is_empty() {
            self.db.track(id).ok().flatten()
        } else {
            self.db.track_ref(&TrackRef::new(source, id)).ok().flatten()
        }
    }

    /// Songs on an account that keeps stars pass through; one whose account
    /// can't (anonymous YouTube Music) is starred in the local saved list.
    /// Albums pass through.
    fn star_targets(&mut self, targets: Vec<RatingTarget>, loved: bool) -> Vec<RatingTarget> {
        let mut out: Vec<RatingTarget> = vec![];
        let mut saved = vec![];
        for t in targets {
            let RatingTarget::Track { id, source } = &t else {
                out.push(t);
                continue;
            };
            let source = if source.is_empty() {
                self.track_ref_of(id).source
            } else {
                source.clone()
            };
            let track = TrackRef::new(source, id.clone());
            let Some(account) = self.account_for(&track.source) else {
                continue;
            };
            // From the saved account: before the platform signs it in at
            // launch, an anonymous account's stars still stay local.
            if crate::core::handlers::local_saved::keeps_own_saves(&account.info) {
                let target = RatingTarget::Track {
                    id: track.id,
                    source: track.source,
                };
                if !out.contains(&target) {
                    out.push(target);
                }
            } else {
                saved.push(track);
            }
        }
        if !saved.is_empty() {
            self.save_locally(saved, Some(loved), None);
        }
        out
    }

    pub(crate) fn set_artist_loved(&mut self, artist_id: ArtistId, loved: bool) {
        let prior = self
            .db
            .artist(&artist_id)
            .ok()
            .flatten()
            .map(|a| a.loved)
            .unwrap_or(false);
        self.enqueue(
            Mutation::SetLoved {
                target: LoveTarget::Artist {
                    id: artist_id.clone(),
                },
                loved,
            },
            Some(Prior::Loved(prior)),
        );
        self.push_remote_undo(
            "loveArtist",
            if loved {
                "Love artist"
            } else {
                "Unlove artist"
            }
            .to_string(),
            vec![RemoteItem {
                target: RemoteTarget::Artist {
                    id: artist_id.clone(),
                },
                prior: RemoteValue::Loved(prior),
                set: RemoteValue::Loved(loved),
            }],
        );
        self.announce_items(&[(LibraryItemKind::Artist, artist_id.clone())]);
        self.after_library_mutation(vec!["artists"], vec![artist_id]);
    }

    // -- playlists ---------------------------------------------------------------------

    pub(crate) fn create_playlist(&mut self, name: String, tracks: Vec<TrackRef>) {
        // The outbox and the mirror name the account's source.
        let Some(server_id) = self.account_source() else {
            self.toast("Sign in first", None);
            return;
        };
        let Some(track_ids) = self.songs_for_playlist(&server_id, tracks) else {
            return;
        };
        if name.trim().is_empty() {
            self.toast("Give the playlist a name", None);
            return;
        }
        self.enqueue_on(
            &server_id,
            Mutation::PlaylistCreate {
                name,
                track_ids,
                copy_of: None,
            },
            None,
        );
        self.after_library_mutation(vec!["playlists"], vec![]);
    }

    pub(crate) fn delete_playlist(&mut self, playlist_id: PlaylistId) {
        if self.refuse_playlist_edit(&playlist_id, false) {
            return;
        }
        // Confirm-instead: no undo entry (the platform asks first).
        if !matches!(self.selection, ActionTarget::None) {
            let sel = std::mem::replace(&mut self.selection, ActionTarget::None);
            self.undo.remember_cleared_selection(sel);
            self.toast(
                "Selection cleared",
                Some(("Restore".into(), Command::RestoreSelection)),
            );
        }
        self.enqueue(
            Mutation::PlaylistDelete {
                playlist_id: playlist_id.clone(),
            },
            None,
        );
        self.announce_playlists(std::slice::from_ref(&playlist_id), false);
        self.after_library_mutation(vec!["playlists"], vec![playlist_id]);
    }

    pub(crate) fn rename_playlist(
        &mut self,
        playlist_id: PlaylistId,
        name: String,
        comment: Option<String>,
        public: Option<bool>,
    ) {
        self.rename_playlist_inner(playlist_id, name, comment, public, true);
    }

    /// `record_undo == false` is the undo/redo path: the mutation is queued
    /// without touching the undo stack (an inverse is a step back in
    /// history, not a new action).
    fn rename_playlist_inner(
        &mut self,
        playlist_id: PlaylistId,
        name: String,
        comment: Option<String>,
        public: Option<bool>,
        record_undo: bool,
    ) {
        if self.refuse_playlist_edit(&playlist_id, false) {
            return;
        }
        let prior = self
            .db
            .playlist(&playlist_id)
            .ok()
            .flatten()
            .filter(|_| record_undo);
        self.enqueue(
            Mutation::PlaylistRename {
                playlist_id: playlist_id.clone(),
                name: Some(name.clone()),
                comment: comment.clone(),
                public,
            },
            None,
        );
        if let Some(p) = prior {
            self.push_remote_undo(
                "renamePlaylist",
                "Rename playlist".into(),
                vec![RemoteItem {
                    target: RemoteTarget::Playlist {
                        id: playlist_id.clone(),
                    },
                    prior: RemoteValue::Meta {
                        name: p.name,
                        comment: p.comment,
                        public: Some(p.public),
                    },
                    set: RemoteValue::Meta {
                        name,
                        comment,
                        public,
                    },
                }],
            );
        }
        self.announce_playlists(std::slice::from_ref(&playlist_id), false);
        self.after_library_mutation(vec!["playlists"], vec![playlist_id]);
    }

    /// `tracks` that are `source`'s. `Err` counts the others.
    fn songs_on(&self, source: &str, tracks: &[TrackRef]) -> Result<Vec<TrackRef>, usize> {
        let missing = tracks.iter().filter(|t| t.source != source).count();
        if missing == 0 {
            Ok(tracks.to_vec())
        } else {
            Err(missing)
        }
    }

    /// "3 songs are not on Navidrome": a playlist takes its own account's songs only.
    fn toast_not_on(&mut self, source: &str, missing: usize) {
        let account = self
            .account_for(source)
            .map(|a| a.info.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "this account".into());
        let songs = if missing == 1 {
            "1 song is".to_string()
        } else {
            format!("{missing} songs are")
        };
        self.toast(format!("{songs} not on {account}"), None);
    }

    /// The songs `CreatePlaylist` puts in the playlist. `None` when it was
    /// refused (songs of another source).
    fn songs_for_playlist(&mut self, source: &str, tracks: Vec<TrackRef>) -> Option<Vec<String>> {
        match self.songs_on(source, &tracks) {
            Ok(songs) => Some(songs.into_iter().map(|t| t.id).collect()),
            Err(missing) => {
                self.toast_not_on(source, missing);
                None
            }
        }
    }

    fn playlist_order(&self, playlist_id: &str) -> Vec<String> {
        self.db.playlist_track_ids(playlist_id).unwrap_or_default()
    }

    /// Toasts and returns true when the playlist can't be changed: (for its
    /// songs) a smart one, or one a Navidrome account knows is someone else's.
    /// A playlist the mirror doesn't know yet (just created), one without an
    /// owner, and other providers' (whose ownership is a guess) are left to
    /// the server.
    fn refuse_playlist_edit(&mut self, playlist_id: &str, songs: bool) -> bool {
        let Some(p) = self.db.playlist(playlist_id).ok().flatten() else {
            return false;
        };
        let theirs = !p.is_mine && p.owner.is_some() && self.subsonic_for(&p.server_id).is_some();
        if songs && p.is_smart {
            self.toast("Smart playlists are read-only", None);
            true
        } else if theirs {
            self.toast("Only the playlist's owner can change it", None);
            true
        } else {
            false
        }
    }

    pub(crate) fn reorder_playlist(&mut self, playlist_id: PlaylistId, track_ids: Vec<TrackId>) {
        self.reorder_playlist_inner(playlist_id, track_ids, Some("Reorder playlist"));
    }

    /// `undo_label == None` is the undo/redo path.
    fn reorder_playlist_inner(
        &mut self,
        playlist_id: PlaylistId,
        track_ids: Vec<TrackId>,
        undo_label: Option<&str>,
    ) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        let order = self.playlist_order(&playlist_id);
        let wanted = crate::outbox::rebase_order(&track_ids, &order);
        if wanted == order {
            return;
        }
        self.enqueue(
            Mutation::PlaylistReorder {
                playlist_id: playlist_id.clone(),
                track_ids: wanted.clone(),
            },
            Some(Prior::PlaylistOrder(order.clone())),
        );
        if let Some(label) = undo_label {
            self.push_remote_undo(
                "playlistReorder",
                label.into(),
                vec![RemoteItem {
                    target: RemoteTarget::Playlist {
                        id: playlist_id.clone(),
                    },
                    prior: RemoteValue::Order(order),
                    set: RemoteValue::Order(wanted),
                }],
            );
        }
        self.announce_playlists(std::slice::from_ref(&playlist_id), true);
        self.after_library_mutation(vec!["playlists", "playlist_tracks"], vec![playlist_id]);
    }

    /// The playlist's songs, when the mirror has its whole membership; else
    /// toasts and returns `None`.
    fn loaded_playlist_tracks(&mut self, playlist_id: &str) -> Option<Vec<Track>> {
        let synced = self.db.playlist_tracks_synced(playlist_id).unwrap_or(false);
        let tracks = self
            .db
            .playlist_tracks(playlist_id, None)
            .unwrap_or_default();
        if !synced {
            self.toast("This playlist's songs haven't loaded yet", None);
            return None;
        }
        Some(tracks)
    }

    pub(crate) fn sort_playlist(
        &mut self,
        playlist_id: PlaylistId,
        by: PlaylistSort,
        descending: bool,
    ) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        let Some(tracks) = self.loaded_playlist_tracks(&playlist_id) else {
            return;
        };
        let ids = sorted_track_ids(tracks, by, descending);
        self.reorder_playlist_inner(playlist_id, ids, Some("Sort playlist"));
    }

    pub(crate) fn remove_playlist_duplicates(&mut self, playlist_id: PlaylistId) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        if self.loaded_playlist_tracks(&playlist_id).is_none() {
            return;
        }
        let order = self.playlist_order(&playlist_id);
        let mut seen = std::collections::HashSet::new();
        let indices: Vec<u32> = order
            .iter()
            .enumerate()
            .filter(|(_, id)| !seen.insert(id.as_str()))
            .map(|(i, _)| i as u32)
            .collect();
        if indices.is_empty() {
            self.toast("No songs are in this playlist twice", None);
            return;
        }
        let n = indices.len();
        self.playlist_remove_inner(playlist_id, indices, true);
        self.toast(
            if n == 1 {
                "Removed 1 duplicate".to_string()
            } else {
                format!("Removed {n} duplicates")
            },
            Some(("Undo".into(), Command::Undo)),
        );
    }

    pub(crate) fn duplicate_playlist(&mut self, playlist_id: PlaylistId) {
        let Some(p) = self.db.playlist(&playlist_id).ok().flatten() else {
            return;
        };
        let name = format!("{} copy", p.name.trim_end());
        let track_ids = self.playlist_order(&playlist_id);
        self.enqueue_on(
            &p.server_id,
            Mutation::PlaylistCreate {
                name: name.clone(),
                track_ids,
                copy_of: Some(playlist_id),
            },
            None,
        );
        let shown = self.playlist_display_name(&name);
        self.toast(format!("Made \u{201c}{shown}\u{201d}"), None);
        self.after_library_mutation(vec!["playlists"], vec![]);
    }

    /// Renames for the folder tools, as one undo step: `(playlist, new name)`.
    fn rename_playlists(&mut self, label: String, renames: Vec<(Playlist, String)>) {
        let renames: Vec<(Playlist, String)> = renames
            .into_iter()
            .filter(|(p, name)| p.is_mine && p.name != *name)
            .collect();
        if renames.is_empty() {
            return;
        }
        let mut items = vec![];
        let mut ids = vec![];
        for (p, name) in renames {
            self.enqueue(
                Mutation::PlaylistRename {
                    playlist_id: p.id.clone(),
                    name: Some(name.clone()),
                    comment: None,
                    public: None,
                },
                None,
            );
            items.push(RemoteItem {
                target: RemoteTarget::Playlist { id: p.id.clone() },
                prior: RemoteValue::Meta {
                    name: p.name,
                    comment: None,
                    public: None,
                },
                set: RemoteValue::Meta {
                    name,
                    comment: None,
                    public: None,
                },
            });
            ids.push(p.id);
        }
        self.push_remote_undo("renamePlaylists", label, items);
        self.announce_playlists(&ids, false);
        self.after_library_mutation(vec!["playlists"], ids);
    }

    /// The account's playlists of yours inside the folder `folder`.
    fn playlists_in_folder(&self, folder: &[String]) -> Vec<(Playlist, Vec<String>)> {
        let Some(source) = self.account_source() else {
            return vec![];
        };
        self.db
            .playlists(&source)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.is_mine)
            .filter_map(|p| {
                let path = crate::playlist_folders::segments(&p.name);
                (path.len() > folder.len() && path[..folder.len()] == *folder).then_some((p, path))
            })
            .collect()
    }

    pub(crate) fn move_playlists_to_folder(
        &mut self,
        playlist_ids: Vec<PlaylistId>,
        folder: Vec<String>,
    ) {
        let folder: Vec<String> = folder
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let mut renames = vec![];
        for id in &playlist_ids {
            if self.refuse_playlist_edit(id, false) {
                return;
            }
            let Some(p) = self.db.playlist(id).ok().flatten() else {
                continue;
            };
            if let Some(name) =
                crate::playlist_folders::with_folders(&p.name, |_| Some(folder.clone()))
            {
                renames.push((p, name));
            }
        }
        let label = match renames.len() {
            1 => "Move playlist".to_string(),
            n => format!("Move {n} playlists"),
        };
        self.rename_playlists(label, renames);
    }

    pub(crate) fn rename_playlist_folder(&mut self, folder: Vec<String>, name: String) {
        let name = name.trim().to_string();
        if folder.is_empty() {
            return;
        }
        if name.is_empty() {
            self.toast("Give the folder a name", None);
            return;
        }
        let at = folder.len() - 1;
        let renames = self
            .playlists_in_folder(&folder)
            .into_iter()
            .map(|(p, mut path)| {
                path[at] = name.clone();
                let n = crate::playlist_folders::join(&path);
                (p, n)
            })
            .collect();
        self.rename_playlists("Rename folder".into(), renames);
    }

    pub(crate) fn ungroup_playlist_folder(&mut self, folder: Vec<String>) {
        if folder.is_empty() {
            return;
        }
        let at = folder.len() - 1;
        let renames = self
            .playlists_in_folder(&folder)
            .into_iter()
            .map(|(p, mut path)| {
                path.remove(at);
                let n = crate::playlist_folders::join(&path);
                (p, n)
            })
            .collect();
        self.rename_playlists("Ungroup folder".into(), renames);
    }

    pub(crate) fn set_playlist_cover(&mut self, playlist_id: PlaylistId, path: Option<String>) {
        if self.refuse_playlist_edit(&playlist_id, false) {
            return;
        }
        let Some(p) = self.db.playlist(&playlist_id).ok().flatten() else {
            return;
        };
        let Some(api) = self.subsonic_for(&p.server_id) else {
            self.toast("This account can't change playlist covers", None);
            return;
        };
        if !self.server_caps().native_api {
            self.toast("This server can't change playlist covers", None);
            return;
        }
        let tx = self.tx.clone();
        let server_id = p.server_id.clone();
        self.spawn(async move {
            let fail = |message: String| {
                let _ = tx.send(ActorMsg::Internal(Internal::Toast {
                    message,
                    kind: ToastKind::Error,
                }));
            };
            // An image it won't take is turned down, not a failure.
            let refuse = |message: String| {
                let _ = tx.send(ActorMsg::Internal(Internal::Toast {
                    message,
                    kind: ToastKind::Info,
                }));
            };
            if let Some(path) = &path {
                match tokio::fs::metadata(path).await {
                    Ok(m) if m.len() > MAX_COVER_BYTES as u64 => {
                        return refuse("That image is too big (10 MB at most)".into())
                    }
                    Ok(_) => {}
                    Err(e) => return fail(format!("Couldn't read the image: {e}")),
                }
            }
            let image = match &path {
                Some(path) => match tokio::fs::read(path).await {
                    Ok(b) if b.len() > MAX_COVER_BYTES => {
                        return refuse("That image is too big (10 MB at most)".into())
                    }
                    Ok(b) if crate::subsonic::native::sniff_image(&b).is_none() => {
                        return refuse("Use a JPEG, PNG, GIF or WebP image".into())
                    }
                    Ok(b) => Some(b),
                    Err(e) => return fail(format!("Couldn't read the image: {e}")),
                },
                None => None,
            };
            if let Err(e) = api.native_set_playlist_image(&playlist_id, image).await {
                return fail(format!("Couldn't change the cover: {e}"));
            }
            // The new cover id (a content hash on Navidrome 0.64+) is worked
            // out in the background: read the playlist now and once more soon.
            for wait_ms in [0u64, 3_000] {
                if wait_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                }
                if let Ok(body) = api.playlist(&playlist_id).await {
                    let playlist = crate::subsonic::convert::playlist_from_body(
                        &server_id,
                        api.username().as_deref(),
                        &body.playlist,
                    );
                    let _ = tx.send(ActorMsg::Internal(Internal::PlaylistRefreshed { playlist }));
                }
            }
        });
    }

    pub(crate) fn edit_playlists(&mut self, edits: Vec<Command>) {
        let mut before = std::collections::BTreeMap::new();
        for edit in &edits {
            let id = match edit {
                Command::PlaylistAdd { playlist_id, .. }
                | Command::PlaylistRemove { playlist_id, .. } => playlist_id,
                _ => return,
            };
            before
                .entry(id.clone())
                .or_insert_with(|| self.playlist_order(id));
        }
        for edit in edits {
            match edit {
                Command::PlaylistAdd {
                    playlist_id,
                    tracks,
                    at_index,
                } => self.add_playlist_tracks(playlist_id, tracks, at_index, false),
                Command::PlaylistRemove {
                    playlist_id,
                    indices,
                } => self.playlist_remove_inner(playlist_id, indices, false),
                _ => unreachable!(),
            }
        }
        let items: Vec<_> = before
            .into_iter()
            .filter_map(|(id, prior)| {
                let set = self.playlist_order(&id);
                (prior != set).then_some(RemoteItem {
                    target: RemoteTarget::Playlist { id },
                    prior: RemoteValue::Order(prior),
                    set: RemoteValue::Order(set),
                })
            })
            .collect();
        let label = if items.len() == 1 {
            "Edit playlist".into()
        } else {
            format!("Edit {} playlists", items.len())
        };
        self.push_remote_undo("editPlaylists", label, items);
    }

    pub(crate) fn playlist_add(
        &mut self,
        playlist_id: PlaylistId,
        tracks: Vec<TrackRef>,
        at_index: Option<u32>,
    ) {
        self.add_playlist_tracks(playlist_id, tracks, at_index, true);
    }

    fn add_playlist_tracks(
        &mut self,
        playlist_id: PlaylistId,
        tracks: Vec<TrackRef>,
        at_index: Option<u32>,
        record_undo: bool,
    ) {
        let Some(source) = self
            .db
            .playlist(&playlist_id)
            .ok()
            .flatten()
            .map(|p| p.server_id)
        else {
            return;
        };
        // Only this account's songs go in. No source (an undo) is this
        // account's own song.
        let tracks: Vec<TrackRef> = tracks
            .into_iter()
            .map(|t| {
                if t.source.is_empty() {
                    TrackRef::new(source.clone(), t.id)
                } else {
                    t
                }
            })
            .collect();
        match self.songs_on(&source, &tracks) {
            Ok(copies) => {
                let track_ids = copies.into_iter().map(|t| t.id).collect();
                self.playlist_add_inner(playlist_id, track_ids, at_index, record_undo);
            }
            Err(missing) => self.toast_not_on(&source, missing),
        }
    }

    fn playlist_add_inner(
        &mut self,
        playlist_id: PlaylistId,
        track_ids: Vec<TrackId>,
        at_index: Option<u32>,
        record_undo: bool,
    ) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        let order = self.playlist_order(&playlist_id);
        // Where the tracks land in the current order (an append has a
        // concrete index too, so the undo can remove exactly these).
        let at = at_index
            .map(|a| a as usize)
            .unwrap_or(order.len())
            .min(order.len());
        self.enqueue(
            Mutation::PlaylistAdd {
                playlist_id: playlist_id.clone(),
                track_ids: track_ids.clone(),
                at_index,
            },
            Some(Prior::PlaylistOrder(order)),
        );
        if record_undo {
            let items = track_ids
                .iter()
                .enumerate()
                .map(|(i, t)| RemoteItem {
                    target: RemoteTarget::PlaylistTrack {
                        playlist_id: playlist_id.clone(),
                        track_id: t.clone(),
                    },
                    prior: RemoteValue::Member {
                        present: false,
                        index: None,
                    },
                    set: RemoteValue::Member {
                        present: true,
                        index: Some((at + i) as u32),
                    },
                })
                .collect();
            self.push_remote_undo(
                "playlistAdd",
                format!("Add to playlist ({})", track_ids.len()),
                items,
            );
        }
        self.announce_playlists(std::slice::from_ref(&playlist_id), true);
        self.after_library_mutation(vec!["playlists", "playlist_tracks"], vec![playlist_id]);
    }

    pub(crate) fn playlist_remove(&mut self, playlist_id: PlaylistId, indices: Vec<u32>) {
        self.playlist_remove_inner(playlist_id, indices, true);
    }

    fn playlist_remove_inner(
        &mut self,
        playlist_id: PlaylistId,
        indices: Vec<u32>,
        record_undo: bool,
    ) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        let order = self.playlist_order(&playlist_id);
        let track_ids: Vec<String> = indices
            .iter()
            .filter_map(|i| order.get(*i as usize).cloned())
            .collect();
        if track_ids.is_empty() {
            return;
        }
        self.enqueue(
            Mutation::PlaylistRemove {
                playlist_id: playlist_id.clone(),
                track_ids: track_ids.clone(),
                indices: indices.clone(),
            },
            Some(Prior::PlaylistOrder(order)),
        );
        if record_undo {
            let items = track_ids
                .iter()
                .zip(indices.iter())
                .map(|(t, i)| RemoteItem {
                    target: RemoteTarget::PlaylistTrack {
                        playlist_id: playlist_id.clone(),
                        track_id: t.clone(),
                    },
                    prior: RemoteValue::Member {
                        present: true,
                        index: Some(*i),
                    },
                    set: RemoteValue::Member {
                        present: false,
                        index: None,
                    },
                })
                .collect();
            self.push_remote_undo(
                "playlistRemove",
                format!("Remove from playlist ({})", track_ids.len()),
                items,
            );
        }
        self.announce_playlists(std::slice::from_ref(&playlist_id), true);
        self.after_library_mutation(vec!["playlists", "playlist_tracks"], vec![playlist_id]);
    }

    pub(crate) fn playlist_move(
        &mut self,
        playlist_id: PlaylistId,
        from_index: u32,
        to_index: u32,
    ) {
        self.playlist_move_inner(playlist_id, from_index, to_index, true);
    }

    fn playlist_move_inner(
        &mut self,
        playlist_id: PlaylistId,
        from_index: u32,
        to_index: u32,
        record_undo: bool,
    ) {
        if self.refuse_playlist_edit(&playlist_id, true) {
            return;
        }
        let order = self.playlist_order(&playlist_id);
        let Some(track_id) = order.get(from_index as usize).cloned() else {
            return;
        };
        self.enqueue(
            Mutation::PlaylistMove {
                playlist_id: playlist_id.clone(),
                track_id: track_id.clone(),
                from_index,
                to_index,
            },
            Some(Prior::PlaylistOrder(order)),
        );
        if record_undo {
            self.push_remote_undo(
                "playlistMove",
                "Move in playlist".into(),
                vec![RemoteItem {
                    target: RemoteTarget::PlaylistTrack {
                        playlist_id: playlist_id.clone(),
                        track_id,
                    },
                    prior: RemoteValue::Position(from_index),
                    set: RemoteValue::Position(to_index),
                }],
            );
        }
        self.announce_playlists(std::slice::from_ref(&playlist_id), true);
        self.after_library_mutation(vec!["playlists", "playlist_tracks"], vec![playlist_id]);
    }

    /// Compare-and-swap for a playlist inverse: the mirror's current order
    /// (kept in step with the outbox) must still show `expect` for the
    /// target, else the item was changed elsewhere and is left alone. The
    /// mutation runs through the internal path, never the public handler,
    /// so no new undo entry is pushed and the redo stack survives.
    fn apply_playlist_cas(&mut self, m: &CasMutation) -> CasResult {
        use RemoteTarget as T;
        use RemoteValue as V;
        match (&m.target, &m.expect, &m.command) {
            (
                T::PlaylistTrack {
                    playlist_id,
                    track_id,
                },
                V::Member { present, index },
                cmd,
            ) => {
                let order = self.playlist_order(playlist_id);
                let hinted = index
                    .map(|i| i as usize)
                    .filter(|i| order.get(*i) == Some(track_id));
                let found = hinted.or_else(|| order.iter().position(|t| t == track_id));
                if found.is_some() != *present {
                    return CasResult::Skipped;
                }
                match cmd {
                    Command::PlaylistRemove { playlist_id, .. } => {
                        let Some(i) = found else {
                            return CasResult::Skipped;
                        };
                        self.playlist_remove_inner(playlist_id.clone(), vec![i as u32], false);
                    }
                    Command::PlaylistAdd {
                        playlist_id,
                        tracks,
                        at_index,
                    } => {
                        self.playlist_add_inner(
                            playlist_id.clone(),
                            tracks.iter().map(|t| t.id.clone()).collect(),
                            *at_index,
                            false,
                        );
                    }
                    _ => return CasResult::Failed,
                }
                CasResult::Applied
            }
            (
                T::PlaylistTrack {
                    playlist_id,
                    track_id,
                },
                V::Position(expect_at),
                Command::PlaylistMove {
                    playlist_id: pl,
                    to_index,
                    ..
                },
            ) => {
                let order = self.playlist_order(playlist_id);
                if order.get(*expect_at as usize) != Some(track_id) {
                    return CasResult::Skipped;
                }
                self.playlist_move_inner(pl.clone(), *expect_at, *to_index, false);
                CasResult::Applied
            }
            (
                T::Playlist { id },
                V::Meta {
                    name,
                    comment,
                    public,
                },
                Command::RenamePlaylist {
                    playlist_id,
                    name: new_name,
                    comment: new_comment,
                    public: new_public,
                },
            ) => {
                let Some(p) = self.db.playlist(id).ok().flatten() else {
                    return CasResult::Skipped;
                };
                let same = p.name == *name
                    && comment
                        .as_ref()
                        .is_none_or(|c| p.comment.as_ref() == Some(c))
                    && public.is_none_or(|b| p.public == b);
                if !same {
                    return CasResult::Skipped;
                }
                self.rename_playlist_inner(
                    playlist_id.clone(),
                    new_name.clone(),
                    new_comment.clone(),
                    *new_public,
                    false,
                );
                CasResult::Applied
            }
            (
                T::Playlist { id },
                V::Order(expect),
                Command::ReorderPlaylist {
                    playlist_id,
                    track_ids,
                },
            ) => {
                let live = self.playlist_order(id);
                let rebased;
                let track_ids = if live == *expect {
                    track_ids
                } else {
                    let Some(order) = rebase_membership(expect, track_ids, &live) else {
                        return CasResult::Skipped;
                    };
                    rebased = order;
                    &rebased
                };
                // A picker edit can change multiplicities. Reconcile those first, then
                // restore order, since a pure reorder deliberately preserves membership.
                let mut counts = std::collections::HashMap::new();
                for id in track_ids {
                    *counts.entry(id).or_insert(0usize) += 1;
                }
                let mut remove = Vec::new();
                for (i, id) in live.iter().enumerate() {
                    match counts.get_mut(id) {
                        Some(n) if *n > 0 => *n -= 1,
                        _ => remove.push(i as u32),
                    }
                }
                let mut add = Vec::new();
                for id in track_ids {
                    if let Some(n) = counts.get_mut(id).filter(|n| **n > 0) {
                        *n -= 1;
                        add.push(id.clone());
                    }
                }
                if !remove.is_empty() {
                    remove.reverse();
                    self.playlist_remove_inner(playlist_id.clone(), remove, false);
                }
                if !add.is_empty() {
                    self.playlist_add_inner(playlist_id.clone(), add, None, false);
                }
                self.reorder_playlist_inner(playlist_id.clone(), track_ids.clone(), None);
                if self.playlist_order(id) != *track_ids {
                    return CasResult::Failed;
                }
                CasResult::Applied
            }
            _ => CasResult::Failed,
        }
    }

    // -- undo tier 2: compare-and-swap ---------------------------------------------------

    pub(crate) fn run_cas(
        &mut self,
        entry_id: &str,
        label: &str,
        mutations: Vec<CasMutation>,
        redo: bool,
    ) {
        let total = mutations.len();
        let items = mutations
            .iter()
            .filter_map(|m| announced_item(&m.target))
            .collect();
        self.undo.pending = true;
        self.pending_cas.insert(
            entry_id.to_string(),
            PendingCas {
                outcome: CasOutcome::new(total),
                label: label.to_string(),
                redo,
                items,
            },
        );
        if total == 0 {
            self.finish_cas(entry_id);
            return;
        }
        for m in mutations {
            if let RemoteTarget::Download { source, target } = &m.target {
                let result = self.apply_download_change(source, target, &m);
                self.record_cas(entry_id, result);
                continue;
            }
            // The account the target belongs to answers the CAS.
            let api = self
                .remote_target_owner(&m.target)
                .and_then(|sid| self.subsonic_for(&sid));
            // Still in the outbox: cancel is the exact inverse.
            let key = cas_target_key(&m);
            if let Some(id) = key
                .as_ref()
                .and_then(|k| self.outbox_entries.get(k).cloned())
            {
                match self.outbox.cancel_if_unsent(&id) {
                    Ok(CancelOutcome::Cancelled) => {
                        self.outbox_entries.remove(key.as_ref().unwrap());
                        self.record_cas(entry_id, CasResult::Applied);
                        continue;
                    }
                    Ok(_) => {}
                    Err(e) => self.log("warn", format!("cancel outbox entry: {e}")),
                }
            }
            match (cas_target(&m), &m.expect, cas_new(&m), api) {
                (Some(target), RemoteValue::Rating(exp), Some(Prior::Rating(new)), Some(api)) => {
                    self.spawn_cas(
                        entry_id,
                        api,
                        target,
                        Prior::Rating(*exp),
                        Prior::Rating(new),
                    );
                }
                (Some(target), RemoteValue::Loved(exp), Some(Prior::Loved(new)), Some(api)) => {
                    self.spawn_cas(entry_id, api, target, Prior::Loved(*exp), Prior::Loved(new));
                }
                _ => {
                    // Playlist inverses: CAS against the mirror's current
                    // order, then queue through the internal path (the
                    // outbox rebases on the server's order when it flushes).
                    let result = self.apply_playlist_cas(&m);
                    self.record_cas(entry_id, result);
                }
            }
        }
        self.finish_cas(entry_id);
    }

    fn spawn_cas(
        &mut self,
        entry_id: &str,
        api: Arc<dyn SubsonicApi>,
        target: CasTarget,
        expected: Prior,
        new: Prior,
    ) {
        let outbox = self.outbox.clone();
        let tx = self.tx.clone();
        let entry_id = entry_id.to_string();
        self.spawn(async move {
            let result = match outbox
                .execute_cas(api.as_ref(), target, expected, new)
                .await
            {
                // `execute_cas` already updated that account's mirror row.
                Ok(crate::outbox::CasOutcome::Applied) => CasResult::Applied,
                Ok(crate::outbox::CasOutcome::Skipped { .. }) => CasResult::Skipped,
                Err(e) => {
                    tracing::warn!(target: "hocket_core", error = %e, "cas failed");
                    CasResult::Failed
                }
            };
            let _ = tx.send(ActorMsg::Internal(Internal::CasResult { entry_id, result }));
        });
    }

    fn record_cas(&mut self, entry_id: &str, result: CasResult) {
        if let Some(p) = self.pending_cas.get_mut(entry_id) {
            p.outcome.record(result);
        }
    }

    pub(crate) fn on_cas_result(&mut self, entry_id: String, result: CasResult) {
        self.record_cas(&entry_id, result);
        self.finish_cas(&entry_id);
        if !self.undo.pending {
            if let Some((next, target)) = self.resume_undo.take() {
                if self.undo.next_undo_through(&target).as_ref() == Some(&next) {
                    self.undo_to(target);
                }
            }
        }
        if let Some(sid) = self.account_id() {
            self.emit(Event::LibraryChanged {
                server_id: sid,
                tables: vec!["tracks".into(), "albums".into(), "artists".into()],
                ids: vec![],
            });
        }
        self.emit_queue();
    }

    fn finish_cas(&mut self, entry_id: &str) {
        let done = self
            .pending_cas
            .get(entry_id)
            .is_some_and(|p| p.outcome.is_complete());
        if !done {
            return;
        }
        let Some(p) = self.pending_cas.remove(entry_id) else {
            return;
        };
        self.undo.pending = !self.pending_cas.is_empty();
        // Undone (or skipped: the mirror may have learnt the server's value).
        self.announce_items(&p.items);
        let note = p.outcome.note();
        self.undo.set_note(entry_id, note.clone());
        let verb = if p.redo { "Redid" } else { "Undid" };
        let message = match note {
            Some(n) => format!("{verb} {}: {n}", p.label),
            None => format!("{verb} {}", p.label),
        };
        let action = if p.redo {
            ("Undo".to_string(), Command::Undo)
        } else {
            ("Redo".to_string(), Command::Redo)
        };
        self.toast_for(message, Some(action), Some(entry_id.to_string()));
        self.undo_changed();
    }

    // -- downloads -----------------------------------------------------------------------

    /// The account's pins (kept by its source: a YouTube Music song's pin
    /// is the `ytm` source's).
    pub(crate) fn pins(&self) -> Vec<Pin> {
        let mut out: Vec<Pin> = self
            .account_source()
            .map(|sid| self.downloads.pins(&sid).unwrap_or_default())
            .unwrap_or_default();
        let hold = self.jobs.hold(JobKind::Download);
        for p in &mut out {
            p.settle_state(hold);
        }
        out
    }

    /// The sources a pin of `target` is kept under: its owner's.
    pub(crate) fn pin_sources(&self, target: &PinTarget) -> Vec<String> {
        self.pin_owner(target)
            .or_else(|| self.scope_account())
            .into_iter()
            .collect()
    }

    /// The account a pin target belongs to (a song or album a provider
    /// answered live is known from the catalogue only).
    fn pin_owner(&self, target: &PinTarget) -> Option<String> {
        match target {
            PinTarget::Track { id } => self
                .db
                .track(id)
                .ok()
                .flatten()
                .or_else(|| self.db.catalogue_track(id).ok().flatten())
                .map(|t| t.server_id),
            PinTarget::Album { id } => self
                .source_of_context(&ContextKind::Album { id: id.clone() })
                .or_else(|| {
                    self.db
                        .catalogue_album(id)
                        .ok()
                        .flatten()
                        .map(|c| c.album.server_id)
                }),
            PinTarget::Playlist { id } => {
                self.source_of_context(&ContextKind::Playlist { id: id.clone() })
            }
        }
    }

    /// The account an undo target belongs to.
    fn remote_target_owner(&self, target: &RemoteTarget) -> Option<String> {
        match target {
            RemoteTarget::Download { source, .. } => Some(source.clone()),
            RemoteTarget::Track { id } => self.db.track(id).ok().flatten().map(|t| t.server_id),
            RemoteTarget::Album { id } => {
                self.source_of_context(&ContextKind::Album { id: id.clone() })
            }
            RemoteTarget::Artist { id } => {
                self.source_of_context(&ContextKind::Artist { id: id.clone() })
            }
            RemoteTarget::Playlist { id }
            | RemoteTarget::PlaylistTrack {
                playlist_id: id, ..
            } => self.source_of_context(&ContextKind::Playlist { id: id.clone() }),
        }
    }

    pub(crate) fn storage_summary(&self) -> StorageSummary {
        let images = self.caches.images_bytes().unwrap_or(0.0);
        let mut summary = self.downloads.storage_summary(images).unwrap_or_default();
        summary.lyrics_bytes = self.caches.lyrics_bytes().ok();
        summary
    }

    pub(crate) fn pin(&mut self, target: PinTarget, transcode: bool) {
        let sources = self.pin_sources(&target);
        if sources.is_empty() {
            self.toast("Add a server first", None);
            return;
        }
        let transcode = transcode
            || self
                .settings
                .get_bool(crate::settings::keys::DOWNLOADS_TRANSCODE);
        for sid in sources {
            self.change_download(sid, target.clone(), Some(transcode));
        }
    }

    fn change_download(&mut self, source: String, target: PinTarget, desired: Option<bool>) {
        let prior = self.downloads.pin_transcoded(&source, &target).ok();
        if !self.set_download(&source, &target, desired) {
            return;
        }
        if let (Some(before), Some(after)) =
            (prior, self.downloads.pin_transcoded(&source, &target).ok())
        {
            if before != after {
                let label = if after.is_some() {
                    "Download"
                } else {
                    "Remove download"
                };
                self.push_remote_undo(
                    "download",
                    label.into(),
                    vec![RemoteItem {
                        target: RemoteTarget::Download { source, target },
                        prior: RemoteValue::Download(before),
                        set: RemoteValue::Download(after),
                    }],
                );
            }
        }
    }

    fn apply_download_change(
        &mut self,
        sid: &str,
        target: &PinTarget,
        m: &CasMutation,
    ) -> CasResult {
        let Some(current) = self.downloads.pin_transcoded(sid, target).ok() else {
            return CasResult::Failed;
        };
        if RemoteValue::Download(current) != m.expect {
            return CasResult::Skipped;
        }
        let desired = match &m.command {
            Command::Pin { transcode, .. } => Some(*transcode),
            Command::Unpin { .. } => None,
            _ => return CasResult::Failed,
        };
        if self.set_download(sid, target, desired) {
            CasResult::Applied
        } else {
            CasResult::Failed
        }
    }

    fn set_download(&mut self, sid: &str, target: &PinTarget, desired: Option<bool>) -> bool {
        let Some(transcode) = desired else {
            return self.remove_download(sid, target);
        };

        // The user's pin (or retry) tries every track again, and the
        // core's own retries do too from now on.
        if let Err(e) = self.downloads.reset_failures(sid, target) {
            self.log("warn", format!("resetting download failures: {e}"));
        }
        // A paused download of it carries on (a retry of a paused pin).
        for job in self
            .downloads
            .unfinished_jobs(sid, target)
            .unwrap_or_default()
        {
            let _ = self.jobs.resume(&job);
        }
        match self.downloads.pin(sid, target, transcode) {
            Ok(Some(spec)) => {
                if let Err(e) = self.jobs.submit(spec) {
                    self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                }
            }
            Ok(None) => {}
            Err(e) => {
                self.toast_error(format!("Couldn't pin: {e}"));
                return false;
            }
        }
        let pins = self.pins();
        self.emit(Event::PinsChanged { pins });
        let storage = self.storage_summary();
        if self.downloads.over_warn_threshold().unwrap_or(false) {
            self.toast("Downloads are past your storage warning threshold", None);
        }
        self.emit(Event::StorageChanged { storage });
        true
    }

    pub(crate) fn unpin(&mut self, target: PinTarget) {
        // The account's source holds the pin (the mirror may have dropped
        // the item), else the item's owner.
        let held = self.account_source().filter(|sid| {
            self.downloads
                .pins(sid)
                .unwrap_or_default()
                .iter()
                .any(|p| p.target == target)
        });
        let Some(sid) = held.or_else(|| self.pin_owner(&target)) else {
            return;
        };
        self.change_download(sid, target, None);
    }

    fn remove_download(&mut self, sid: &str, target: &PinTarget) -> bool {
        // A paused job would otherwise outlive its pin and keep holding its
        // tracks from a later pin of the same target.
        for job in self
            .downloads
            .unfinished_jobs(sid, target)
            .unwrap_or_default()
        {
            let _ = self.jobs.cancel(&job);
        }
        if let Err(e) = self.downloads.unpin(sid, target) {
            self.toast_error(format!("Couldn't remove the download: {e}"));
            return false;
        }
        let pins = self.pins();
        self.emit(Event::PinsChanged { pins });
        let storage = self.storage_summary();
        self.emit(Event::StorageChanged { storage });
        self.emit(Event::LibraryChanged {
            server_id: sid.to_owned(),
            tables: vec!["tracks".into()],
            ids: vec![],
        });
        true
    }

    /// Files the player is reading (or has loaded) are removed once
    /// released; everything else goes now.
    pub(crate) fn clear_stream_cache(&mut self) {
        if let Err(e) = self.downloads.clear_stream_cache() {
            self.toast_error(format!("Couldn't clear the cache: {e}"));
        }
        let storage = self.storage_summary();
        self.emit(Event::StorageChanged { storage });
        if let Some(server_id) = self.account_id() {
            self.emit(Event::LibraryChanged {
                server_id,
                tables: vec!["tracks".into()],
                ids: vec![],
            });
        }
    }

    // -- filters --------------------------------------------------------------------------

    /// Saved filters (built-ins first, overridden by a saved one of the same id).
    pub(crate) fn filters(&self) -> Vec<Filter> {
        let saved: Vec<Filter> = self
            .db
            .with_conn(|c| {
                let mut st =
                    c.prepare_cached("SELECT json FROM filters ORDER BY created_at ASC")?;
                let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows
                    .collect::<Result<Vec<_>, _>>()?
                    .iter()
                    .filter_map(|j| serde_json::from_str(j).ok())
                    .collect())
            })
            .unwrap_or_default();
        let mut out: Vec<Filter> = filters::default_filters()
            .into_iter()
            .filter(|d| !saved.iter().any(|s| s.id == d.id))
            .collect();
        out.extend(saved);
        out
    }

    pub(crate) fn save_filter(&mut self, mut filter: Filter) {
        if let Err(e) = filters::validate_filter(&filter) {
            self.toast_error(format!("That filter isn't valid: {e}"));
            return;
        }
        if filter.id.is_empty() {
            filter.id = crate::util::new_id();
        }
        let now = self.now();
        let json = match serde_json::to_string(&filter) {
            Ok(j) => j,
            Err(e) => {
                self.error(ErrorKind::Internal, "filter", Some(e.to_string()));
                return;
            }
        };
        let r = self.db.with_conn(|c| {
            c.execute(
                "INSERT INTO filters(id, name, json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, json = excluded.json, updated_at = excluded.updated_at",
                rusqlite::params![filter.id, filter.name, json, now],
            )?;
            Ok(())
        });
        if let Err(e) = r {
            self.error(ErrorKind::Storage, "save filter", Some(e.to_string()));
            return;
        }
        let filters = self.filters();
        self.emit(Event::FiltersChanged { filters });
    }

    pub(crate) fn delete_filter(&mut self, id: FilterId) {
        let r = self.db.with_conn(|c| {
            c.execute("DELETE FROM filters WHERE id = ?1", [&id])?;
            Ok(())
        });
        if let Err(e) = r {
            self.error(ErrorKind::Storage, "delete filter", Some(e.to_string()));
        }
        let filters = self.filters();
        self.emit(Event::FiltersChanged { filters });
    }

    /// The session account's Navidrome capabilities: filters and smart
    /// playlists are Navidrome features, scoped to it.
    pub(crate) fn server_caps(&self) -> ServerCaps {
        let caps = self
            .account
            .as_ref()
            .filter(|s| s.info.kind == AccountKind::Navidrome)
            .map(|s| s.info.capabilities.clone())
            .unwrap_or_default();
        ServerCaps {
            sonic_attributes: caps.sonic_similarity,
            native_api: caps.native_api,
        }
    }

    pub(crate) fn filter_track_ids(&self, filter: &Filter, server_id: &str) -> Vec<TrackId> {
        let Ok(q) = filters::select_for_filter(filter, server_id, "tracks.id", self.now()) else {
            return vec![];
        };
        self.db
            .with_conn(|c| {
                let mut st = c.prepare(&q.sql)?;
                let rows = st.query_map(rusqlite::params_from_iter(q.params.iter()), |r| {
                    r.get::<_, String>(0)
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap_or_default()
    }

    pub(crate) fn filter_preview(&self, filter: &Filter) -> FilterPreview {
        let capability = filters::capability(filter, self.server_caps());
        let server_id = self.scope_account().unwrap_or_default();
        let now = self.now();
        let count: u32 =
            filters::count_for_node(Some(&filter.root), &server_id, now)
                .ok()
                .and_then(|q| {
                    self.db
                        .with_conn(|c| {
                            Ok(c.query_row(
                                &q.sql,
                                rusqlite::params_from_iter(q.params.iter()),
                                |r| r.get::<_, i64>(0),
                            )?)
                        })
                        .ok()
                })
                .unwrap_or(0)
                .max(0) as u32;
        let sample = filters::select_for_node(
            Some(&filter.root),
            filter.sort,
            filter.descending,
            Some(10),
            None,
            &server_id,
            "tracks.id",
            now,
        )
        .ok()
        .and_then(|q| {
            self.db
                .with_conn(|c| {
                    let mut st = c.prepare(&q.sql)?;
                    let rows = st.query_map(rusqlite::params_from_iter(q.params.iter()), |r| {
                        r.get::<_, String>(0)
                    })?;
                    Ok(rows.collect::<Result<Vec<_>, _>>()?)
                })
                .ok()
        })
        .map(|ids| {
            let refs: Vec<TrackRef> = ids
                .into_iter()
                .map(|id| TrackRef::new(server_id.clone(), id))
                .collect();
            let map = self.summaries(&refs);
            refs.iter().filter_map(|i| map.get(i).cloned()).collect()
        })
        .unwrap_or_default();
        FilterPreview {
            count,
            capability,
            sample,
        }
    }

    pub(crate) fn create_static_playlist(
        &mut self,
        server_id: ServerId,
        filter: Filter,
        name: String,
    ) {
        // A playlist lives on the account.
        let server_id = if server_id.is_empty() {
            self.account_source().unwrap_or_default()
        } else {
            server_id
        };
        let ids = self.filter_track_ids(&filter, &server_id);
        if ids.is_empty() {
            self.toast("The filter matches nothing right now", None);
            return;
        }
        let tracks = ids
            .into_iter()
            .map(|id| TrackRef::new(server_id.clone(), id))
            .collect();
        self.create_playlist(name, tracks);
    }

    pub(crate) fn create_smart_playlist(
        &mut self,
        server_id: ServerId,
        filter: Filter,
        name: String,
    ) {
        let server_id = if server_id.is_empty() {
            self.scope_account().unwrap_or_default()
        } else {
            server_id
        };
        let Some(api) = self.subsonic_for(&server_id) else {
            self.toast("Add a server first", None);
            return;
        };
        if !self.server_caps().native_api {
            self.toast(
                "This server doesn't expose the native API needed for smart playlists",
                None,
            );
            return;
        }
        let nsp = match filters::to_nsp(&filter, self.server_caps()) {
            Ok(n) => n,
            Err(e) => {
                self.toast_error(format!("That filter can't be a smart playlist: {e}"));
                return;
            }
        };
        let rules: serde_json::Value = match serde_json::from_str(&nsp) {
            Ok(v) => v,
            Err(e) => {
                self.error(ErrorKind::Internal, "nsp", Some(e.to_string()));
                return;
            }
        };
        let update = crate::subsonic::NativePlaylistUpdate {
            name: Some(name),
            comment: None,
            public: None,
            owner_id: None,
            rules: Some(rules),
            sync: None,
        };
        let tx = self.tx.clone();
        self.spawn(async move {
            match api.native_create_playlist(update).await {
                Ok(_) => {
                    let _ = tx.send(ActorMsg::Internal(Internal::PlaylistCreated { server_id }));
                }
                Err(e) => {
                    let _ = tx.send(ActorMsg::Internal(Internal::Toast {
                        message: format!("Couldn't create the smart playlist: {e}"),
                        kind: ToastKind::Error,
                    }));
                }
            }
        });
    }

    pub(crate) fn export_nsp(&mut self, filter: Filter, path: Option<String>) {
        let document = match filters::to_nsp(&filter, self.server_caps()) {
            Ok(d) => d,
            Err(e) => {
                self.toast_error(format!("That filter can't be exported: {e}"));
                return;
            }
        };
        let filter_id = filter.id.clone();
        match path {
            Some(p) => {
                if let Err(e) = validate_nsp_export_path(&p) {
                    self.toast_error(format!("Couldn't export there: {e}"));
                    return;
                }
                let tx = self.tx.clone();
                self.spawn(async move {
                    let error = tokio::fs::write(&p, document.as_bytes())
                        .await
                        .err()
                        .map(|e| e.to_string());
                    let _ = tx.send(ActorMsg::Internal(Internal::NspWritten {
                        filter_id,
                        document,
                        path: Some(p),
                        error,
                    }));
                });
            }
            None => self.emit(Event::NspExported {
                filter_id,
                document,
                path: None,
            }),
        }
    }

    // -- lyrics ----------------------------------------------------------------------------

    fn lyrics_offset(&self, track_id: &str) -> i32 {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Off {
            offset_ms: i32,
        }
        self.db
            .saved_state_get::<Off>(&crate::lyrics::offset_state_key(track_id))
            .ok()
            .flatten()
            .map(|o| o.offset_ms)
            .unwrap_or_else(|| {
                self.settings
                    .get_i64(crate::settings::keys::LYRICS_DEFAULT_OFFSET_MS) as i32
            })
    }

    /// Cached lyrics with the user's offset applied.
    /// The source a bare track id from the UI is played from: the playing
    /// track's when it is that one, else the mirror row's.
    pub(crate) fn source_for_track(&self, track_id: &str) -> Option<String> {
        if let Some(t) = self.playback.track.as_ref().filter(|t| t.id == track_id) {
            return Some(t.server_id.clone());
        }
        self.db
            .ref_for_id(track_id)
            .ok()
            .flatten()
            .map(|r| r.source)
            .or_else(|| self.scope_account())
    }

    pub(crate) fn cached_lyrics(&self, track_id: &str) -> Option<Lyrics> {
        let sid = self.source_for_track(track_id)?;
        let mut l = self.caches.lyrics_get_any(&sid, track_id).ok().flatten()?;
        crate::lyrics::set_user_offset(&mut l, self.lyrics_offset(track_id));
        Some(l)
    }

    pub(crate) fn set_lyrics_offset(&mut self, track_id: TrackId, offset_ms: i32) {
        let key = crate::lyrics::offset_state_key(&track_id);
        let v = serde_json::json!({ "offsetMs": offset_ms });
        if let Err(e) = self.db.saved_state_set(&key, &v, self.clock.as_ref()) {
            self.error(ErrorKind::Storage, "lyrics offset", Some(e.to_string()));
        }
        let lyrics = self.cached_lyrics(&track_id);
        self.emit(Event::LyricsChanged { track_id, lyrics });
    }

    /// Server first; external only when opted in; everything cached.
    pub(crate) fn fetch_lyrics(&mut self, track_id: TrackId, force: bool) {
        self.fetch_lyrics_with(track_id, force, true, true);
    }

    /// Lyrics the caller already has from the cache: refreshed in the
    /// background if stale, and announced only if they change.
    pub(crate) fn refresh_lyrics(&mut self, track_id: TrackId) {
        self.fetch_lyrics_with(track_id, false, true, false);
    }

    /// Warm the cache for a track without announcing it (the next item).
    pub(crate) fn prefetch_lyrics(&mut self, track_id: TrackId) {
        let Some(sid) = self.source_for_track(&track_id) else {
            return;
        };
        // Known to have none: asked again when it plays, not ahead of it.
        let none = self
            .caches
            .lyrics_get_any(&sid, &track_id)
            .ok()
            .flatten()
            .is_none()
            && matches!(
                self.caches
                    .lyrics_get(&sid, &track_id, LyricsSource::Server),
                Ok(Some(None))
            );
        // A cached copy is refreshed ahead if stale, so the newer one is in
        // place before the track plays.
        if !none {
            self.fetch_lyrics_with(track_id, false, false, false);
        }
    }

    /// Lyrics for whatever is now playing (cache → server → external),
    /// announced through `LyricsChanged`; the derived next item is prefetched.
    pub(crate) fn lyrics_for_now_playing(&mut self, queue: &QueueView) {
        let current = queue.current.as_ref().map(|e| e.track.id.clone());
        if current == self.lyrics_for {
            return;
        }
        self.lyrics_for = current.clone();
        // Data saver: only what plays (the next may never be heard).
        let next = (!self.data_saver_active())
            .then(|| queue.upcoming().find(|e| !e.item.unavailable))
            .flatten()
            .map(|e| e.track.id.clone());
        // Fetches for tracks skipped past stop: on a bad link they would
        // otherwise hold the HTTP slots the new track's fetch needs.
        let keep = [current.as_ref(), next.as_ref()];
        self.lyrics_inflight.retain(|(_, track), f| {
            let wanted = keep.contains(&Some(track));
            if !wanted {
                f.task.abort();
            }
            wanted
        });
        let Some(id) = current else { return };
        self.fetch_lyrics(id, false);
        if let Some(next_id) = next {
            self.prefetch_lyrics(next_id);
        }
    }

    /// Cached lyrics are shown at once; stale ones
    /// ([`lyrics_stale`]) are then asked for again in the background and
    /// announced only if they changed. `force` asks past the cache, "none"
    /// answers and the retry backoff. `show_cached`: a cache hit is announced
    /// too (with `announce`).
    fn fetch_lyrics_with(
        &mut self,
        track_id: TrackId,
        force: bool,
        mut announce: bool,
        show_cached: bool,
    ) {
        let Some(sid) = self.source_for_track(&track_id) else {
            return;
        };
        let Some(api) = self.provider_for(&sid) else {
            return;
        };
        let now = self.now();
        let external_enabled = self
            .settings
            .get_bool(crate::settings::keys::LYRICS_EXTERNAL_ENABLED);
        // What a background refresh compares its answer with.
        let mut shown: Option<Lyrics> = None;
        let mut stale = false;
        let mut server_fresh = false;
        if !force {
            if let Some((l, fetched_at)) =
                self.caches.lyrics_entry_any(&sid, &track_id).ok().flatten()
            {
                if announce && show_cached {
                    let mut with_offset = l.clone();
                    crate::lyrics::set_user_offset(&mut with_offset, self.lyrics_offset(&track_id));
                    self.emit(Event::LyricsChanged {
                        track_id: track_id.clone(),
                        lyrics: Some(with_offset),
                    });
                }
                let display_stale = lyrics_stale(&l, fetched_at, now);
                // When showing an external copy, still honour the server's own
                // refresh window so newly added native synced/syllable lyrics
                // are picked up instead of waiting out the 30-day external TTL.
                // A non-expired negative server entry keeps its 7-day TTL.
                let server_stale = l.source == LyricsSource::External
                    && match self
                        .caches
                        .lyrics_entry(&sid, &track_id, LyricsSource::Server)
                        .ok()
                    {
                        Some(Some(Some((_, srv_at)))) => now - srv_at > LYRICS_SERVER_REFRESH_MS,
                        Some(Some(None)) => false,
                        Some(None) => true,
                        None => false,
                    };
                stale = display_stale || server_stale;
                // Fresh unsynced server/embedded lyrics can still be upgraded
                // to synced ones via LRCLIB if it has not been checked yet.
                let upgrade_external = l.tier == LyricsTier::Unsynced
                    && external_enabled
                    && self
                        .caches
                        .lyrics_entry(&sid, &track_id, LyricsSource::External)
                        .ok()
                        .flatten()
                        .is_none();
                if !stale && !upgrade_external {
                    return;
                }
                server_fresh = !stale && upgrade_external;
                shown = Some(l);
            }
        }
        let refresh = shown.is_some();
        let shown_for_task = if server_fresh { shown.clone() } else { None };
        // What the fetch's answer is compared with: what a refresh showed,
        // or what a forced fetch replaces.
        let before = if force {
            self.caches.lyrics_get_any(&sid, &track_id).ok().flatten()
        } else {
            shown
        };
        let key = (sid.clone(), track_id.clone());
        if let Some(f) = self.lyrics_inflight.get_mut(&key) {
            if !force {
                // One fetch per track: its result is announced if any asker
                // wants it.
                f.announce |= announce;
                return;
            }
            // The one running may skip what this one asks again: it is
            // replaced (its answer, by generation, is ignored).
            announce |= f.announce;
            f.task.abort();
        }
        self.lyrics_failed.retain(|_, until| *until > now);
        // A server that didn't answer its last probe would only make the
        // fetch wait out its timeouts and retries. Asked for (`force`), it
        // is asked anyway.
        let server_unreachable = !force
            && self
                .account_for(&sid)
                .is_some_and(|a| !a.info.reachable && !a.probing);
        let recently_failed = !force && self.lyrics_failed.contains_key(&key);
        if self.is_offline()
            || recently_failed
            || (server_unreachable && (stale || !external_enabled))
        {
            if force {
                // Nothing was tried: turned down, not failed.
                self.toast("Couldn't refetch the lyrics: you're offline", None);
            }
            // Nothing to ask; the view keeps what the cache has (a refresh
            // already showed it).
            if announce && !refresh {
                self.lyrics_inflight.remove(&key);
                let lyrics = self.cached_lyrics(&track_id);
                self.emit(Event::LyricsChanged { track_id, lyrics });
            }
            return;
        }
        let track = self.track_or_bare(&TrackRef::new(sid.clone(), track_id.clone()));
        let caches = self.caches.clone();
        let tx = self.tx.clone();
        let http = self.shared_lyrics_http();
        let server_negative = matches!(
            caches.lyrics_get(&sid, &track_id, LyricsSource::Server),
            Ok(Some(None))
        ) && !force;
        let external_flag = self.external_lyrics_enabled.clone();
        // External lyrics fetched before this are asked for again by a refresh.
        let external_stale_before = now - LYRICS_EXTERNAL_REFRESH_MS;
        self.lyrics_generation += 1;
        let generation = self.lyrics_generation;
        let task = self.spawn_abortable(async move {
            let mut found: Option<Lyrics> = None;
            let mut server_failed = false;
            let mut external_failed = false;
            let mut checked_external = false;
            if server_fresh {
                found = shown_for_task;
            } else if server_unreachable {
                server_failed = true;
            } else if !server_negative {
                match api.lyrics(&track_id).await {
                    Ok(entries) => {
                        // A conversion failure is our bug, not "no lyrics":
                        // log it and do not negative-cache, or the track would
                        // stay lyric-less after the bug is fixed.
                        let raw: Result<Vec<crate::lyrics::raw::StructuredLyrics>, _> =
                            serde_json::to_value(&entries).and_then(serde_json::from_value);
                        match raw {
                            Err(e) => {
                                server_failed = true;
                                tracing::warn!(target: "hocket_core", error = %e, "server lyrics could not be adapted");
                            }
                            Ok(raw) => match crate::lyrics::adapt_list(&track_id, &raw, LyricsSource::Server) {
                                Some(l) => {
                                    let _ = caches.lyrics_put(&sid, &track_id, &l);
                                    found = Some(l);
                                }
                                None => {
                                    let _ = caches.lyrics_put_none(&sid, &track_id, LyricsSource::Server);
                                }
                            },
                        }
                    }
                    Err(e) => {
                        server_failed = true;
                        tracing::debug!(target: "hocket_core", error = %e, "server lyrics");
                    }
                }
            }
            // A stale refresh the server failed keeps what is shown: no fallback.
            // Re-check live consent right after awaiting the server so turning
            // external lyrics off mid-fetch never sends metadata to LRCLIB, and
            // turning it on mid-fetch picks up the upgrade in the same pass.
            let external_now = external_flag.load(std::sync::atomic::Ordering::Acquire);
            let needs_external = found
                .as_ref()
                .is_none_or(|l| l.tier == LyricsTier::Unsynced);
            if needs_external && external_now && !(stale && server_failed) {
                checked_external = true;
                let cached_external = caches.lyrics_entry(&sid, &track_id, LyricsSource::External);
                match cached_external {
                    Ok(Some(Some((l, at))))
                        if !force && !(refresh && at < external_stale_before) =>
                    {
                        if found.as_ref().is_none_or(|f| {
                            crate::lyrics::tier_rank(l.tier) > crate::lyrics::tier_rank(f.tier)
                        }) {
                            found = Some(l);
                        }
                    }
                    Ok(Some(None)) if !force => {}
                    _ => {
                        if let Some(t) = &track {
                            if external_flag.load(std::sync::atomic::Ordering::Acquire) {
                                let req = LyricsRequest {
                                    track_id: track_id.clone(),
                                    title: t.title.clone(),
                                    artist: t.artist.clone(),
                                    album: t.album.clone(),
                                    duration_ms: Some(t.duration_ms).filter(|d| *d > 0),
                                };
                                let result = match http {
                                    Some(h) => {
                                        let p = crate::lyrics::LrclibProvider::new(SharedHttp(h));
                                        p.fetch(&req).await
                                    }
                                    None => Err(crate::lyrics::LyricsError::Network(
                                        "no http client".into(),
                                    )),
                                };
                                // Drop the answer if consent was revoked while
                                // the request was in flight.
                                if external_flag.load(std::sync::atomic::Ordering::Acquire) {
                                    match result {
                                        Ok(Some(l)) => {
                                            let _ = caches.lyrics_put(&sid, &track_id, &l);
                                            if found.as_ref().is_none_or(|f| {
                                                crate::lyrics::tier_rank(l.tier)
                                                    > crate::lyrics::tier_rank(f.tier)
                                            }) {
                                                found = Some(l);
                                            }
                                        }
                                        Ok(None) => {
                                            let _ = caches.lyrics_put_none(
                                                &sid,
                                                &track_id,
                                                LyricsSource::External,
                                            );
                                        }
                                        Err(e) => {
                                            external_failed = true;
                                            tracing::debug!(target: "hocket_core", error = %e, "external lyrics");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // What the cache now serves, which the next ask is answered
            // with too (a failed ask left it as it was; an older copy of
            // another source may outrank or outlive what was found).
            let found_none = found.is_none();
            let lyrics = caches
                .lyrics_get_any(&sid, &track_id)
                .ok()
                .flatten()
                .or(found);
            let same = lyrics == before;
            // On a forced refetch, if the server delivered updated lyrics and
            // only LRCLIB failed, do not report failure or poison the server
            // retry backoff. When nothing changed (or nothing was found), report
            // the external failure rather than claiming "Lyrics are up to date".
            let failed = (server_failed && found_none)
                || (external_failed && (!force || same || found_none));
            if !failed && lyrics.is_none() {
                // Answered: it has none (any more).
                let _ = caches.set_has_lyrics(&sid, &track_id, false);
            }
            let _ = tx.send(ActorMsg::Internal(Internal::LyricsFetched {
                same,
                refresh,
                forced: force,
                failed,
                checked_external,
                server_id: sid,
                track_id,
                lyrics,
                announce,
                generation,
            }));
        });
        self.lyrics_inflight.insert(
            key,
            crate::core::actor::LyricsInflight {
                announce,
                generation,
                external_only: server_fresh,
                task,
            },
        );
    }

    pub(crate) fn on_lyrics_fetched(
        &mut self,
        server_id: ServerId,
        track_id: TrackId,
        lyrics: Option<Lyrics>,
        outcome: LyricsOutcome,
        generation: u64,
    ) {
        // Sent before the cache was cleared: what it found is gone.
        if self.lyrics_cleared_at.is_some_and(|g| generation <= g) {
            return;
        }
        let key = (server_id.clone(), track_id.clone());
        let announce = match self.lyrics_inflight.get(&key) {
            // A fetch since stopped (it had sent this before it was
            // aborted) whose track is fetched again: the newer one answers,
            // and its entry (and whoever asked it to announce) stays.
            Some(f) if f.generation != generation => return,
            Some(_) => match self.lyrics_inflight.remove(&key) {
                Some(f) => f.announce || outcome.announce,
                None => outcome.announce,
            },
            None => outcome.announce,
        };
        let external_enabled = self
            .settings
            .get_bool(crate::settings::keys::LYRICS_EXTERNAL_ENABLED);
        // Never emit external lyrics if consent was revoked just before this
        // message landed.
        let lyrics = if !external_enabled
            && lyrics
                .as_ref()
                .is_some_and(|l| l.source == LyricsSource::External)
        {
            self.caches
                .lyrics_get_any(&server_id, &track_id)
                .ok()
                .flatten()
        } else {
            lyrics
        };
        if outcome.failed {
            self.lyrics_failed
                .insert(key, self.now() + LYRICS_RETRY_AFTER_MS);
            if outcome.forced {
                self.toast_error("Couldn't refetch the lyrics");
            }
        } else if outcome.forced {
            if lyrics.is_none() {
                self.toast("No lyrics found for this track", None);
            } else if outcome.same {
                self.toast("Lyrics are up to date", None);
            }
        }
        let should_upgrade = !outcome.checked_external
            && !outcome.failed
            && external_enabled
            && lyrics
                .as_ref()
                .is_none_or(|l| l.tier == LyricsTier::Unsynced)
            && self.lyrics_for.as_ref() == Some(&track_id);
        // A refresh that found what is shown has nothing to say.
        if announce && !(outcome.refresh && outcome.same) {
            let lyrics = lyrics.map(|mut l| {
                crate::lyrics::set_user_offset(&mut l, self.lyrics_offset(&track_id));
                l
            });
            self.emit(Event::LyricsChanged {
                track_id: track_id.clone(),
                lyrics,
            });
        }
        if should_upgrade {
            self.refresh_lyrics(track_id);
        }
    }

    /// Every cached lyric goes, downloads' included (they are fetched again
    /// in the background); the playing track's are fetched again now.
    pub(crate) fn clear_lyrics_cache(&mut self) {
        for (_, f) in self.lyrics_inflight.drain() {
            f.task.abort();
        }
        self.lyrics_failed.clear();
        self.lyrics_cleared_at = Some(self.lyrics_generation);
        if let Err(e) = self.caches.clear_lyrics() {
            self.toast_error(format!("Couldn't clear the lyrics: {e}"));
            return;
        }
        self.toast("Cleared cached lyrics", None);
        self.emit(Event::LyricsCacheCleared);
        self.lyrics_for = None;
        let queue = self.queue_view();
        self.lyrics_for_now_playing(&queue);
        self.keep_download_covers();
    }

    // -- search ------------------------------------------------------------------------------

    /// Local batch now; when `include_server` is set, exactly one server
    /// batch (`from_server`) follows as an event, asked for once
    /// [`SERVER_SEARCH_DELAY`] passes without a newer search. It is empty when the
    /// server was not asked (offline, setting off, local results already
    /// full, no provider) or every provider failed, so the caller can stop
    /// waiting.
    pub(crate) fn search(
        &mut self,
        server_id: ServerId,
        query: String,
        limit: u32,
        include_server: bool,
        request_id: String,
    ) -> SearchResults {
        // A newer search replaces the one still asking the server (one per
        // keystroke), whether or not it asks it itself: the old one stops
        // and its caller gets its one server batch, empty. Unless this
        // search reuses its request id and asks the server too: two
        // batches for one id would read as the answer twice.
        if let Some((_, old_id, old_query, task)) = self.server_search.take() {
            task.abort();
            if old_id != request_id || !include_server {
                self.emit(Event::SearchResults {
                    results: SearchResults {
                        request_id: old_id,
                        query: old_query,
                        from_server: true,
                        ..Default::default()
                    },
                });
            }
        }
        // On a read connection: typing never waits behind a write.
        let mut local = self
            .db
            .reader()
            .search(&server_id, &query, limit)
            .unwrap_or_else(|_| SearchResults {
                query: query.clone(),
                ..Default::default()
            });
        local.request_id = request_id.clone();
        local.from_server = false;
        // The index stores each line's own timestamp. A positive offset shows
        // lyrics later, so the audio position of that line is later by the same amount.
        for hit in &mut local.lyrics {
            if let Some(ms) = hit.start_ms {
                hit.start_ms = Some(crate::lyrics::search::seek_position(
                    ms,
                    self.lyrics_offset(&hit.track.id),
                ));
            }
        }
        self.emit(Event::SearchResults {
            results: local.clone(),
        });
        let thin = (local.tracks.len() as u32) < limit;
        let wanted = include_server
            && self
                .settings
                .get_bool(crate::settings::keys::SEARCH_INCLUDE_SERVER)
            && !query.trim().is_empty()
            && thin
            && !self.is_offline()
            // The library is mirrored here; on a metered connection with
            // data saver the local results do.
            && !self.data_saver_active();
        let empty_server_batch = || SearchResults {
            request_id: request_id.clone(),
            query: query.clone(),
            from_server: true,
            ..Default::default()
        };
        if wanted {
            // The account's provider (unless the search names another source).
            let provider = self
                .provider()
                .filter(|p| server_id.is_empty() || p.source() == server_id);
            match provider {
                None => self.emit(Event::SearchResults {
                    results: empty_server_batch(),
                }),
                Some(p) => {
                    self.server_search_seq += 1;
                    let seq = self.server_search_seq;
                    let tx = self.tx.clone();
                    // Logged out meanwhile: its results write nothing.
                    let db = self.db.account_scoped();
                    let now = self.now();
                    let pending = (request_id.clone(), query.clone());
                    let task = self.spawn_abortable(async move {
                        // Typing on: the next keystroke's search replaces
                        // (aborts) this one before it has asked anyone.
                        tokio::time::sleep(SERVER_SEARCH_DELAY).await;
                        let mut results = SearchResults {
                            request_id,
                            query: query.clone(),
                            tracks: vec![],
                            albums: vec![],
                            artists: vec![],
                            playlists: vec![],
                            from_server: true,
                            lyrics: vec![],
                            server_answered: true,
                        };
                        match p.search(&query, limit.clamp(1, 100)).await {
                            Ok(r) => {
                                // A live catalogue's results outlive the search: a
                                // song played from them shows without the network.
                                if p.source() == crate::ytm::SOURCE {
                                    let _ = db.catalogue_put_tracks(&r.tracks, now);
                                    let _ = db.catalogue_put_albums(&r.albums, now);
                                }
                                results.tracks.extend(r.tracks.iter().map(summary_of));
                                results.albums.extend(r.albums);
                                results.artists.extend(r.artists);
                            }
                            Err(_) => results.server_answered = false,
                        }
                        // Sent even when the search failed: the caller is
                        // waiting for exactly one server batch.
                        let _ =
                            tx.send(ActorMsg::Internal(Internal::ServerSearch { seq, results }));
                    });
                    self.server_search = Some((seq, pending.0, pending.1, task));
                }
            }
        } else if include_server {
            self.emit(Event::SearchResults {
                results: empty_server_batch(),
            });
        }
        local
    }

    /// A server search's batch, unless a newer search replaced it (and
    /// answered it, empty, then): matched by sequence number, not the
    /// caller's request id, which a newer search may reuse.
    pub(crate) fn on_server_search(&mut self, seq: u64, results: SearchResults) {
        match &self.server_search {
            Some((s, _, _, _)) if *s == seq => self.server_search = None,
            _ => return,
        }
        self.emit(Event::SearchResults { results });
    }

    // -- stats ---------------------------------------------------------------------------------

    pub(crate) fn play_rows(&self, since_ms: f64) -> Vec<crate::stats::PlayRow> {
        let rows: Vec<(TrackRef, f64, u32, bool, String)> = self
            .db
            .with_conn(|c| {
                let mut st = c.prepare_cached(
                    "SELECT track_id, played_at, played_ms, scrobbled, device_id, server_id FROM play_history WHERE played_at >= ?1 ORDER BY played_at DESC",
                )?;
                let rows = st.query_map([since_ms], |r| {
                    Ok((
                        TrackRef::new(r.get::<_, String>(5)?, r.get::<_, String>(0)?),
                        r.get::<_, f64>(1)?,
                        r.get::<_, i64>(2)?.max(0) as u32,
                        r.get::<_, i64>(3)? != 0,
                        r.get::<_, String>(4)?,
                    ))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap_or_default();
        let refs: Vec<TrackRef> = rows.iter().map(|r| r.0.clone()).collect();
        let tracks: HashMap<TrackRef, Track> = self
            .db
            .tracks_by_refs(&refs)
            .unwrap_or_default()
            .into_iter()
            .map(|t| (TrackRef::new(t.server_id.clone(), t.id.clone()), t))
            .collect();
        let album_ids: Vec<String> = tracks.values().filter_map(|t| t.album_id.clone()).collect();
        let artist_ids: Vec<String> = tracks
            .values()
            .filter_map(|t| t.artist_id.clone())
            .collect();
        let albums: HashMap<String, Album> = self
            .db
            .albums_by_ids(&album_ids)
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        let artists: HashMap<String, Artist> = self
            .db
            .artists_by_ids(&artist_ids)
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        rows.into_iter()
            .map(|(track_id, played_at, played_ms, scrobbled, device_id)| {
                let track = tracks.get(&track_id);
                crate::stats::PlayRow {
                    track: track
                        .map(summary_of)
                        .unwrap_or_else(|| crate::core::handlers::session::bare_summary(&track_id)),
                    played_at,
                    played_ms,
                    scrobbled,
                    device_id,
                    album: track
                        .and_then(|t| t.album_id.as_ref())
                        .and_then(|id| albums.get(id).cloned()),
                    artist: track
                        .and_then(|t| t.artist_id.as_ref())
                        .and_then(|id| artists.get(id).cloned()),
                }
            })
            .collect()
    }
}

/// An `Arc<dyn LyricsHttp>` as a provider's HTTP.
struct SharedHttp(Arc<dyn crate::lyrics::LyricsHttp>);

impl crate::lyrics::LyricsHttp for SharedHttp {
    fn get(&self, url: &str) -> BoxFuture<'_, Result<String, crate::lyrics::LyricsError>> {
        self.0.get(url)
    }
}

/// How long a lyrics fetch that failed on the network is not tried again
/// (a network change clears it sooner).
const LYRICS_RETRY_AFTER_MS: f64 = 5.0 * 60_000.0;
/// Server lyrics fetched longer ago than this are asked for again in the
/// background when shown or prefetched. Not on every play: a prefetch and
/// the play right after, or a track on repeat, ask once.
const LYRICS_SERVER_REFRESH_MS: f64 = 60.0 * 60_000.0;
/// External lyrics (LRCLIB, a free community service) are refreshed far
/// less often.
const LYRICS_EXTERNAL_REFRESH_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;

/// Whether cached lyrics fetched at `fetched_at` are due a background refresh.
fn lyrics_stale(l: &Lyrics, fetched_at: f64, now: f64) -> bool {
    let max = match l.source {
        LyricsSource::External => LYRICS_EXTERNAL_REFRESH_MS,
        LyricsSource::Server | LyricsSource::Embedded => LYRICS_SERVER_REFRESH_MS,
    };
    now - fetched_at > max
}

/// How a lyrics fetch ended, for [`Actor::on_lyrics_fetched`].
pub(crate) struct LyricsOutcome {
    /// Emit `LyricsChanged` (false for a silent prefetch).
    pub announce: bool,
    /// Nothing found because a request failed (not "no lyrics").
    pub failed: bool,
    /// A background refresh (announced only if it changed what is shown).
    pub refresh: bool,
    /// The answer is what was shown (a refresh) or cached (a forced fetch).
    pub same: bool,
    /// Asked for (`FetchLyrics`): a failure is reported.
    pub forced: bool,
    /// Whether this fetch checked external lyrics (after consent check).
    pub checked_external: bool,
}

// A picker changes counts, not the relative order of other songs. Preserve
// unrelated server edits and refuse a conflict on any affected song.
fn rebase_membership(
    expected: &[String],
    wanted: &[String],
    live: &[String],
) -> Option<Vec<String>> {
    let mut counts = std::collections::HashMap::new();
    for (i, list) in [expected, wanted, live].into_iter().enumerate() {
        for id in list {
            counts.entry(id).or_insert([0usize; 3])[i] += 1;
        }
    }
    let mut changed = false;
    for &[old, new, current] in counts.values() {
        if old == new {
            continue;
        }
        if old != current {
            return None;
        }
        changed = true;
    }
    if !changed {
        return None;
    } // A pure reorder still needs an exact match.
    let mut seen = std::collections::HashMap::new();
    let mut result: Vec<_> = live
        .iter()
        .filter(|id| {
            let [old, new, _] = counts[*id];
            let n = seen.entry(*id).or_insert(0usize);
            *n += 1;
            new >= old || *n <= new
        })
        .cloned()
        .collect();
    seen.clear();
    for (i, id) in wanted.iter().enumerate() {
        let [old, new, _] = counts[id];
        let n = seen.entry(id).or_insert(0usize);
        *n += 1;
        if new > old && *n > old {
            if i >= expected.len() {
                result.push(id.clone());
            } else {
                result.insert(i.min(result.len()), id.clone());
            }
        }
    }
    Some(result)
}

#[test]
fn membership_rebase_preserves_unrelated_server_edits() {
    let ids = |s: &str| s.chars().map(|c| c.to_string()).collect::<Vec<_>>();
    assert_eq!(
        rebase_membership(&ids("a"), &[], &ids("xya")),
        Some(ids("xy"))
    );
    assert_eq!(
        rebase_membership(&ids("xa"), &ids("x"), &ids("xaz")),
        Some(ids("xz"))
    );
    assert_eq!(rebase_membership(&ids("xa"), &ids("x"), &ids("xaa")), None);
    assert_eq!(rebase_membership(&ids("xa"), &ids("ax"), &ids("xaz")), None);
}

fn rate_label(rating: u32, n: usize) -> String {
    let base = if rating == 0 {
        "Clear rating".to_string()
    } else {
        format!("Rate {rating} star{}", if rating == 1 { "" } else { "s" })
    };
    if n == 1 {
        base
    } else {
        format!("{base} ({n} items)")
    }
}

/// An `.nsp` export path from the UI: absolute, no `..` segments, `.nsp`
/// extension, and not an existing file of another kind (a compromised
/// renderer must not be able to overwrite dotfiles with filter JSON).
pub(crate) fn validate_nsp_export_path(path: &str) -> Result<(), String> {
    use std::path::{Component, Path};
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("the path must be absolute".into());
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("the path must not contain '..'".into());
    }
    if !p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("nsp"))
    {
        return Err("the file name must end in .nsp".into());
    }
    match std::fs::symlink_metadata(p) {
        Ok(m) if !m.is_file() => Err("the path is not a regular file".into()),
        _ => Ok(()),
    }
}

fn cas_target_key(m: &CasMutation) -> Option<String> {
    Some(match (&m.target, &m.expect) {
        (RemoteTarget::Track { id }, RemoteValue::Rating(_)) => format!("rating:track:{id}"),
        (RemoteTarget::Album { id }, RemoteValue::Rating(_)) => format!("rating:album:{id}"),
        (RemoteTarget::Track { id }, RemoteValue::Loved(_)) => format!("loved:track:{id}"),
        (RemoteTarget::Album { id }, RemoteValue::Loved(_)) => format!("loved:album:{id}"),
        (RemoteTarget::Artist { id }, RemoteValue::Loved(_)) => format!("loved:artist:{id}"),
        _ => return None,
    })
}

/// The rated or loved item a remote undo target names (playlists are
/// announced by the playlist paths themselves).
/// What an edit of `t` announces, with the copy's source when it names one.
fn announced_target(t: &RatingTarget) -> (LibraryItemKind, String, Option<SourceId>) {
    match t {
        RatingTarget::Track { id, source } => (
            LibraryItemKind::Track,
            id.clone(),
            Some(source.clone()).filter(|s| !s.is_empty()),
        ),
        RatingTarget::Album { id } => (LibraryItemKind::Album, id.clone(), None),
    }
}

fn announced_item(target: &RemoteTarget) -> Option<(LibraryItemKind, String)> {
    match target {
        RemoteTarget::Track { id } => Some((LibraryItemKind::Track, id.clone())),
        RemoteTarget::Album { id } => Some((LibraryItemKind::Album, id.clone())),
        RemoteTarget::Artist { id } => Some((LibraryItemKind::Artist, id.clone())),
        _ => None,
    }
}

fn cas_target(m: &CasMutation) -> Option<CasTarget> {
    Some(match (&m.target, &m.expect) {
        (RemoteTarget::Track { id }, RemoteValue::Rating(_)) => {
            CasTarget::Rating(RatingTarget::Track {
                id: id.clone(),
                source: String::new(),
            })
        }
        (RemoteTarget::Album { id }, RemoteValue::Rating(_)) => {
            CasTarget::Rating(RatingTarget::Album { id: id.clone() })
        }
        (RemoteTarget::Track { id }, RemoteValue::Loved(_)) => {
            CasTarget::Loved(LoveTarget::Track { id: id.clone() })
        }
        (RemoteTarget::Album { id }, RemoteValue::Loved(_)) => {
            CasTarget::Loved(LoveTarget::Album { id: id.clone() })
        }
        (RemoteTarget::Artist { id }, RemoteValue::Loved(_)) => {
            CasTarget::Loved(LoveTarget::Artist { id: id.clone() })
        }
        _ => return None,
    })
}

fn cas_new(m: &CasMutation) -> Option<Prior> {
    match &m.command {
        Command::SetRating { rating, .. } => Some(Prior::Rating(*rating)),
        Command::SetLoved { loved, .. } => Some(Prior::Loved(*loved)),
        Command::SetArtistLoved { loved, .. } => Some(Prior::Loved(*loved)),
        _ => None,
    }
}

/// The autoplay chain's data source: the Subsonic client plus the mirror
/// for saved filters, or a provider's radio (YouTube Music: autoplay stays
/// within the seed's provider).
pub(crate) struct DbAutoplaySource {
    pub api: Option<Arc<dyn SubsonicApi>>,
    pub provider: Arc<dyn crate::provider::Provider>,
    pub db: Db,
    pub server_id: String,
    pub now: f64,
    pub filters: Vec<Filter>,
}

fn net_err(e: crate::subsonic::SubsonicError) -> AutoplayError {
    match e {
        crate::subsonic::SubsonicError::Unsupported(_)
        | crate::subsonic::SubsonicError::NotFound(_) => AutoplayError::Unsupported,
        crate::subsonic::SubsonicError::Network(m) => AutoplayError::Network(m),
        other => AutoplayError::Server(other.to_string()),
    }
}

impl DbAutoplaySource {
    fn api(&self) -> Result<&Arc<dyn SubsonicApi>, AutoplayError> {
        self.api.as_ref().ok_or(AutoplayError::Unsupported)
    }
}

impl AutoplaySource for DbAutoplaySource {
    fn sonic_similar<'a>(
        &'a self,
        track_id: &'a str,
        count: u32,
    ) -> BoxFuture<'a, Result<Vec<ScoredTrack>, AutoplayError>> {
        Box::pin(async move {
            let api = self.api()?;
            if !api.capabilities().sonic_similarity {
                return Err(AutoplayError::Unsupported);
            }
            let list = api
                .sonic_similar_tracks(track_id, count)
                .await
                .map_err(net_err)?;
            Ok(list
                .into_iter()
                .map(|m| ScoredTrack {
                    track: summary_of(&track_from_child(&self.server_id, &m.entry)),
                    similarity: m.similarity,
                })
                .collect())
        })
    }

    fn similar_songs<'a>(
        &'a self,
        track_id: &'a str,
        count: u32,
    ) -> BoxFuture<'a, Result<Vec<TrackSummary>, AutoplayError>> {
        Box::pin(async move {
            let Some(api) = self.api.as_ref() else {
                // A provider's own radio (YouTube Music).
                let tracks = self
                    .provider
                    .radio(track_id, count)
                    .await
                    .map_err(net_err)?;
                let _ = self.db.catalogue_put_tracks(&tracks, self.now);
                return Ok(tracks.iter().map(summary_of).collect());
            };
            let list = api.similar_songs2(track_id, count).await.map_err(net_err)?;
            Ok(list
                .iter()
                .map(|c| summary_of(&track_from_child(&self.server_id, c)))
                .collect())
        })
    }

    fn top_songs<'a>(
        &'a self,
        artist_name: &'a str,
        _artist_id: Option<&'a str>,
        count: u32,
    ) -> BoxFuture<'a, Result<Vec<TrackSummary>, AutoplayError>> {
        Box::pin(async move {
            let list = self
                .api()?
                .top_songs(artist_name, count)
                .await
                .map_err(net_err)?;
            Ok(list
                .iter()
                .map(|c| summary_of(&track_from_child(&self.server_id, c)))
                .collect())
        })
    }

    fn random_songs<'a>(
        &'a self,
        count: u32,
    ) -> BoxFuture<'a, Result<Vec<TrackSummary>, AutoplayError>> {
        Box::pin(async move {
            let list = self
                .api()?
                .random_songs(count, None, None, None)
                .await
                .map_err(net_err)?;
            Ok(list
                .iter()
                .map(|c| summary_of(&track_from_child(&self.server_id, c)))
                .collect())
        })
    }

    fn filter_tracks<'a>(
        &'a self,
        filter_id: &'a str,
        count: u32,
    ) -> BoxFuture<'a, Result<Vec<TrackSummary>, AutoplayError>> {
        Box::pin(async move {
            let Some(filter) = self.filters.iter().find(|f| f.id == filter_id) else {
                return Err(AutoplayError::Other("unknown filter".into()));
            };
            let q = filters::select_for_node(
                Some(&filter.root),
                SortOrder::Random,
                false,
                Some(count),
                None,
                &self.server_id,
                "tracks.id",
                self.now,
            )
            .map_err(|e| AutoplayError::Other(e.to_string()))?;
            let ids: Vec<String> = self
                .db
                .with_conn(|c| {
                    let mut st = c.prepare(&q.sql)?;
                    let rows = st.query_map(rusqlite::params_from_iter(q.params.iter()), |r| {
                        r.get::<_, String>(0)
                    })?;
                    Ok(rows.collect::<Result<Vec<_>, _>>()?)
                })
                .map_err(|e| AutoplayError::Other(e.to_string()))?;
            self.db
                .summaries_by_ids(&ids)
                .map_err(|e| AutoplayError::Other(e.to_string()))
        })
    }
}

/// Navidrome's default upload limit for a playlist cover.
const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

/// `tracks` (a playlist, in order) sorted by `by`. Ties keep album order,
/// then the playlist's order (the sort is stable).
fn sorted_track_ids(tracks: Vec<Track>, by: PlaylistSort, descending: bool) -> Vec<TrackId> {
    use std::cmp::Ordering;
    let key = |s: &Option<String>| s.as_deref().unwrap_or("").to_lowercase();
    let album_order = |a: &Track, b: &Track| {
        key(&a.album)
            .cmp(&key(&b.album))
            .then(a.disc_number.unwrap_or(0).cmp(&b.disc_number.unwrap_or(0)))
            .then(
                a.track_number
                    .unwrap_or(0)
                    .cmp(&b.track_number.unwrap_or(0)),
            )
    };
    let mut tracks = tracks;
    if by == PlaylistSort::Shuffle {
        use rand::seq::SliceRandom;
        tracks.shuffle(&mut rand::rng());
        return tracks.into_iter().map(|t| t.id).collect();
    }
    tracks.sort_by(|a, b| {
        let primary: Ordering = match by {
            PlaylistSort::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            PlaylistSort::Artist => key(&a.album_artist.clone().or(a.artist.clone()))
                .cmp(&key(&b.album_artist.clone().or(b.artist.clone()))),
            PlaylistSort::Album => Ordering::Equal,
            PlaylistSort::Year => a.year.unwrap_or(0).cmp(&b.year.unwrap_or(0)),
            PlaylistSort::Duration => a.duration_ms.cmp(&b.duration_ms),
            PlaylistSort::DateAdded => a
                .created
                .unwrap_or(0.0)
                .partial_cmp(&b.created.unwrap_or(0.0))
                .unwrap_or(Ordering::Equal),
            PlaylistSort::Shuffle => Ordering::Equal,
        };
        let tie = album_order(a, b);
        let o = if by == PlaylistSort::Album {
            tie
        } else {
            primary.then(tie)
        };
        if descending {
            // Descending flips the chosen key only; album order stays forward.
            if by == PlaylistSort::Album {
                o.reverse()
            } else {
                primary.reverse().then(tie)
            }
        } else {
            o
        }
    });
    tracks.into_iter().map(|t| t.id).collect()
}

#[cfg(test)]
mod path_tests {
    use super::validate_nsp_export_path;

    #[test]
    fn nsp_export_paths_are_absolute_dotdot_free_and_nsp() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("mine.nsp");
        assert!(validate_nsp_export_path(ok.to_str().unwrap()).is_ok());
        let upper = dir.path().join("MINE.NSP");
        assert!(validate_nsp_export_path(upper.to_str().unwrap()).is_ok());
        assert!(validate_nsp_export_path("relative.nsp").is_err());
        let dots = dir.path().join("../escape.nsp");
        assert!(validate_nsp_export_path(dots.to_str().unwrap()).is_err());
        let bashrc = dir.path().join(".bashrc");
        assert!(validate_nsp_export_path(bashrc.to_str().unwrap()).is_err());
        let noext = dir.path().join("mine");
        assert!(validate_nsp_export_path(noext.to_str().unwrap()).is_err());
        // An existing directory or symlink named *.nsp is refused too.
        std::fs::create_dir(dir.path().join("dir.nsp")).unwrap();
        assert!(validate_nsp_export_path(dir.path().join("dir.nsp").to_str().unwrap()).is_err());
        #[cfg(unix)]
        {
            let link = dir.path().join("link.nsp");
            std::os::unix::fs::symlink(&bashrc, &link).unwrap();
            assert!(validate_nsp_export_path(link.to_str().unwrap()).is_err());
        }
    }
}
