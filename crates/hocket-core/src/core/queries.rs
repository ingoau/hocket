//! `Query` → `QueryResult`, answered from real state. Answers that need the
//! network (artwork fetch, related tracks) are produced by a spawned task
//! that owns the reply channel; the loop never waits. Answers that need
//! only the database run on a read connection off the loop
//! ([`Actor::answer_read`]): a long write never holds up a library page.

use futures::FutureExt;
use tokio::sync::oneshot;

use crate::actions::Surface;
use crate::api::*;
use crate::core::actor::Actor;
use crate::core::handlers::catalogue::CatalogueWant;
use crate::core::handlers::library::DbAutoplaySource;
use crate::core::{ActorMsg, Internal};
use crate::db::queries::{AlbumQuery, TrackQuery, WhereClause};
use crate::stats::StatsOptions;

/// What a query answered off the loop ([`Actor::answer_read`]) found.
pub(crate) enum ReadAnswer {
    Done(QueryResult),
    /// Not in the library: the catalogue's, if `id` is one of its;
    /// otherwise `fallback`.
    Catalogue {
        id: String,
        want: CatalogueWant,
        fallback: QueryResult,
    },
}

impl ReadAnswer {
    fn catalogue(id: String, want: CatalogueWant, fallback: QueryResult) -> ReadAnswer {
        ReadAnswer::Catalogue { id, want, fallback }
    }
}

impl From<QueryResult> for ReadAnswer {
    fn from(answer: QueryResult) -> ReadAnswer {
        ReadAnswer::Done(answer)
    }
}

impl Actor {
    pub(crate) fn answer_query(&mut self, query: Query, reply: oneshot::Sender<QueryResult>) {
        let answer = match query {
            Query::Snapshot => QueryResult::SnapshotResult(self.snapshot()),
            Query::Account => QueryResult::Account(self.account_info()),
            Query::SignOutPreview => QueryResult::SignOutPreview(self.sign_out_preview()),
            Query::YtmJsHostScript => QueryResult::Text(crate::ytm::js_host_script()),
            Query::Tracks {
                server_id,
                filter,
                sort,
                descending,
                page,
            } => {
                let q = TrackQuery {
                    server_id: self.library_scope(server_id),
                    filter: self.where_for(filter.as_ref()),
                    sort,
                    descending,
                    page: Some(page.clone()),
                };
                return self.answer_read(reply, move |db| {
                    QueryResult::Tracks(db.track_page(&q).unwrap_or(TrackPage {
                        items: vec![],
                        offset: page.offset,
                        total: 0,
                    }))
                    .into()
                });
            }
            Query::TrackCount { server_id, filter } => {
                let filter = self.where_for(filter.as_ref());
                let server_id = self.library_scope(server_id);
                return self.answer_read(reply, move |db| {
                    QueryResult::Count(db.track_count(&server_id, &filter).unwrap_or(0)).into()
                });
            }
            Query::Track { track } => {
                return self.answer_read(reply, move |db| {
                    QueryResult::TrackDetail(db.track_ref(&track).ok().flatten()).into()
                });
            }
            Query::TracksByIds { tracks } => {
                return self.answer_read(reply, move |db| {
                    let found = db.tracks_by_refs(&tracks).unwrap_or_default();
                    // In the order asked for.
                    let list = tracks
                        .iter()
                        .filter_map(|r| {
                            found
                                .iter()
                                .find(|t| t.server_id == r.source && t.id == r.id)
                                .cloned()
                        })
                        .collect();
                    QueryResult::TrackList(list).into()
                });
            }
            Query::HomeShelves => QueryResult::HomeShelves(self.home_shelves()),
            Query::Albums {
                server_id,
                artist_id,
                genre,
                sort,
                descending,
                page,
                exclude,
            } => {
                let artist = artist_id.clone();
                let q = AlbumQuery {
                    server_id: self.library_scope(server_id),
                    artist_id,
                    genre,
                    sort,
                    descending,
                    page: Some(page.clone()),
                    exclude,
                };
                return self.answer_read(reply, move |db| {
                    let found = db.album_page(&q).unwrap_or(AlbumPage {
                        items: vec![],
                        offset: page.offset,
                        total: 0,
                    });
                    let empty = found.total == 0 && page.offset == 0;
                    let answer = QueryResult::Albums(found);
                    match artist.filter(|_| empty) {
                        // Maybe a catalogue artist's albums (none of them in the library).
                        Some(id) => ReadAnswer::catalogue(id, CatalogueWant::ArtistAlbums, answer),
                        None => answer.into(),
                    }
                });
            }
            Query::AlbumCount {
                server_id,
                artist_id,
                genre,
            } => {
                let q = AlbumQuery {
                    server_id: self.library_scope(server_id),
                    artist_id,
                    genre,
                    ..Default::default()
                };
                return self.answer_read(reply, move |db| {
                    QueryResult::Count(db.album_count(&q).unwrap_or(0)).into()
                });
            }
            Query::Album { id } => {
                return self.answer_read(reply, move |db| match db.album(&id).ok().flatten() {
                    Some(a) => QueryResult::AlbumDetail(Some(a)).into(),
                    None => ReadAnswer::catalogue(
                        id,
                        CatalogueWant::AlbumDetail,
                        QueryResult::AlbumDetail(None),
                    ),
                });
            }
            Query::AlbumTracks { id } => {
                return self.answer_read(reply, move |db| {
                    let tracks = db.album_tracks(&id).unwrap_or_default();
                    if tracks.is_empty() {
                        return ReadAnswer::catalogue(
                            id,
                            CatalogueWant::AlbumTracks,
                            QueryResult::TrackList(tracks),
                        );
                    }
                    QueryResult::TrackList(tracks).into()
                });
            }
            Query::AlbumsOfTracks {
                server_id,
                filter,
                sort,
                descending,
                limit,
            } => {
                let q = TrackQuery {
                    server_id,
                    filter: self.where_for(filter.as_ref()),
                    sort,
                    descending,
                    page: None,
                };
                return self.answer_read(reply, move |db| {
                    QueryResult::Albums(db.albums_of_tracks(&q, limit).unwrap_or(AlbumPage {
                        items: vec![],
                        offset: 0,
                        total: 0,
                    }))
                    .into()
                });
            }
            Query::Artists {
                server_id,
                page,
                sort,
                descending,
                exclude,
            } => {
                let server_id = self.library_scope(server_id);
                return self.answer_read(reply, move |db| {
                    QueryResult::Artists(
                        db.artist_page_sorted(&server_id, page.clone(), sort, descending, &exclude)
                            .unwrap_or(ArtistPage {
                                items: vec![],
                                offset: page.offset,
                                total: 0,
                            }),
                    )
                    .into()
                });
            }
            Query::Artist { id } => {
                return self.answer_read(reply, move |db| {
                    match db.artist_or_credited(&id, None).ok().flatten() {
                        Some(a) => QueryResult::ArtistDetail(Some(a)).into(),
                        None => ReadAnswer::catalogue(
                            id,
                            CatalogueWant::ArtistDetail,
                            QueryResult::ArtistDetail(None),
                        ),
                    }
                });
            }
            Query::ArtistAppearsOn { id } => {
                return self.answer_read(reply, move |db| {
                    let items = db.artist_appears_on(&id, None).unwrap_or_default();
                    QueryResult::Albums(AlbumPage {
                        total: items.len() as u32,
                        items,
                        offset: 0,
                    })
                    .into()
                });
            }
            Query::ArtistTopSongs { id, count } => {
                if self
                    .db
                    .artist_or_credited(&id, None)
                    .ok()
                    .flatten()
                    .is_none()
                    && self.is_catalogue_id(&id)
                {
                    self.catalogue_query(id, CatalogueWant::ArtistTopSongs, count, reply);
                    return;
                }
                self.artist_top_songs(id, count, reply);
                return;
            }
            Query::ArtistInfo { id } => {
                self.external_info(InfoOf::Artist, id, reply);
                return;
            }
            Query::AlbumInfo { id } => {
                self.external_info(InfoOf::Album, id, reply);
                return;
            }
            Query::Genres { server_id } => {
                let server_id = self.library_scope(server_id);
                return self.answer_read(reply, move |db| {
                    QueryResult::Genres(db.genres(&server_id).unwrap_or_default()).into()
                });
            }
            Query::Playlists { server_id } => {
                let server_id = self.library_scope(server_id);
                return self.answer_read(reply, move |db| {
                    QueryResult::Playlists(db.playlists(&server_id).unwrap_or_default()).into()
                });
            }
            Query::Playlist { id } => {
                return self.answer_read(reply, move |db| {
                    QueryResult::PlaylistDetail(db.playlist(&id).ok().flatten()).into()
                });
            }
            Query::PlaylistTracks { id, page } => {
                return self.answer_read(reply, move |db| {
                    QueryResult::Tracks(db.playlist_track_page(&id, page.clone()).unwrap_or(
                        TrackPage {
                            items: vec![],
                            offset: page.offset,
                            total: 0,
                        },
                    ))
                    .into()
                });
            }
            Query::PlaylistMembership { server_id, tracks } => {
                let server_id = self.library_scope(server_id);
                return self.answer_read(reply, move |db| {
                    let wanted: Vec<(TrackRef, String)> =
                        tracks.iter().map(|t| (t.clone(), t.id.clone())).collect();
                    QueryResult::Membership(
                        db.playlist_membership(&server_id, &wanted)
                            .unwrap_or_default(),
                    )
                    .into()
                });
            }
            Query::Search {
                server_id,
                query,
                limit,
                include_server,
                request_id,
            } => QueryResult::Search(self.search(
                self.library_scope(server_id),
                query,
                limit,
                include_server,
                request_id,
            )),
            Query::Queue => QueryResult::Queue(self.queue_view()),
            Query::QueueRange { start, count } => {
                QueryResult::Queue(self.queue_range_view(start, count))
            }
            Query::SavedQueues => QueryResult::SavedQueues(self.visible_saved_queues()),
            Query::Stash => QueryResult::StashItems(self.stash_items()),
            Query::AlbumResume { id } => {
                QueryResult::AlbumResumeState(self.album_resume_point(&id))
            }
            Query::Lyrics { track_id } => {
                let cached = self.cached_lyrics(&track_id);
                if cached.is_none() {
                    self.fetch_lyrics(track_id, false);
                } else {
                    self.refresh_lyrics(track_id);
                }
                QueryResult::LyricsResult(cached)
            }
            Query::Related { track_id, count } => {
                self.related(track_id, count, reply);
                return;
            }
            Query::Stats { period_days } => {
                let now = self.now();
                let since = now - f64::from(period_days.max(1)) * 86_400_000.0;
                let rows = self.play_rows(since);
                let opts = StatsOptions {
                    period_days,
                    ..Default::default()
                };
                QueryResult::Stats(crate::stats::listening_stats(&rows, &opts, now))
            }
            Query::RecentlyPlayed { limit } => {
                return self.answer_read(reply, move |db| {
                    QueryResult::History(db.recently_played(limit).unwrap_or_default()).into()
                });
            }
            Query::Jobs => QueryResult::Jobs(self.jobs.jobs().unwrap_or_default()),
            Query::Problems => QueryResult::Problems(self.jobs.problems().unwrap_or_default()),
            Query::Pins => QueryResult::Pins(self.pins()),
            Query::Storage => QueryResult::Storage(self.storage_summary()),
            Query::Filters => QueryResult::Filters(self.filters()),
            Query::FilterPreview { filter } => QueryResult::Preview(self.filter_preview(&filter)),
            Query::Settings => QueryResult::Settings(self.settings.to_api()),
            Query::Setting { key } => QueryResult::SettingDetail(self.settings.setting(&key)),
            Query::AudioSettings => QueryResult::Audio(self.audio.clone()),
            Query::Transitions => QueryResult::Transitions(self.transition_settings()),
            Query::TrackAnalysis { track_id } => {
                QueryResult::Analysis(self.stored_analysis_record(&self.track_ref_of(&track_id)))
            }
            Query::OutputDevices => QueryResult::OutputDevices(self.output_devices.clone()),
            Query::Connection => QueryResult::Connection(self.connection_state()),
            Query::Devices => QueryResult::Devices(
                self.engine
                    .as_ref()
                    .map(|e| e.devices())
                    .unwrap_or_default(),
            ),
            Query::UndoState => QueryResult::Undo(self.undo.state()),
            Query::Actions { surface, target } => {
                let target = self.resolve_target(target);
                let state = self.state_view_for(&target);
                let list = match Surface::parse(&surface) {
                    Some(s) => self.registry.actions_for(s, &target, &state),
                    None => vec![],
                };
                QueryResult::Actions(list)
            }
            Query::Menu {
                target,
                screen,
                app_items,
                extras,
            } => {
                let target = self.resolve_target(target);
                let state = self.state_view_for(&target);
                let overrides = crate::actions::menu::parse_overrides(
                    &self.settings.get(crate::settings::keys::MENU_OVERRIDES),
                );
                let req = crate::actions::menu::MenuRequest {
                    target: &target,
                    screen,
                    app_items: &app_items,
                    extras,
                    overrides: &overrides,
                };
                QueryResult::Menu(crate::actions::menu::menu_layout(
                    &self.registry,
                    &req,
                    &state,
                ))
            }
            Query::MenuItems => {
                let overrides = crate::actions::menu::parse_overrides(
                    &self.settings.get(crate::settings::keys::MENU_OVERRIDES),
                );
                QueryResult::MenuItems(crate::actions::menu::items_info(&overrides))
            }
            Query::Shortcuts => QueryResult::Shortcuts(self.registry.shortcuts()),
            Query::Artwork { id, size, display } => {
                self.artwork_query(id, size, display, reply);
                return;
            }
            Query::MediaSource { track_id } => {
                let source = self
                    .track_or_bare(&self.track_ref_of(&track_id))
                    .and_then(|t| self.media_source_for("query", &t));
                QueryResult::Source(source)
            }
            Query::Diagnostics => QueryResult::Text(self.diagnostics()),
            Query::DiagnosticsSource {
                request_id,
                source_id,
            } => QueryResult::Text(
                self.diagnostics_source(&request_id, &source_id)
                    .unwrap_or_default(),
            ),
            Query::RoomDiagnostics => {
                self.room_diagnostics_query(reply);
                return;
            }
            Query::ConfigDocument { include_secrets } => {
                QueryResult::Text(self.config_document(include_secrets))
            }
            Query::SetupSettings => QueryResult::Text(
                serde_json::Value::Object(self.settings.setup_settings()).to_string(),
            ),
            Query::ResolveTarget { target } => QueryResult::Target(self.resolve_target(target)),
            Query::TargetCount { target } => QueryResult::Count(self.target_count(target)),
            Query::RowIndices { list, rows } => {
                QueryResult::Indices(self.row_indices(&list, &rows))
            }
            Query::ShareLinks {
                target,
                whole_albums,
                service,
            } => {
                let target = self.resolve_target(target);
                self.share_links_query(target, whole_albums, service, reply);
                return;
            }
            Query::Shares => {
                self.shares_query(None, reply);
                return;
            }
            Query::UpdateShare {
                id,
                description,
                expires,
            } => {
                let update = crate::subsonic::ShareUpdate {
                    description,
                    expires_ms: expires,
                };
                self.shares_query(Some(ShareChange::Update(id, update)), reply);
                return;
            }
            Query::DeleteShare { id } => {
                self.shares_query(Some(ShareChange::Delete(id)), reply);
                return;
            }
            Query::RevokeUnopenedShares { ids } => {
                self.shares_query(Some(ShareChange::RevokeUnopened(ids)), reply);
                return;
            }
            Query::ExportAudio { track_id } => {
                self.export_audio_query(track_id, reply);
                return;
            }
        };
        let _ = reply.send(answer);
    }

    /// Answer from the database alone, off the actor loop: `read` runs on
    /// the blocking pool against a read connection, so neither the loop nor
    /// a writer holds it up. What this loop committed before the query is
    /// what it sees. A miss that may be the live catalogue's comes back to
    /// the loop ([`ReadAnswer::Catalogue`]).
    fn answer_read(
        &self,
        reply: oneshot::Sender<QueryResult>,
        read: impl FnOnce(&crate::db::Db) -> ReadAnswer + Send + 'static,
    ) {
        let db = self.db.reader();
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || match read(&db) {
            ReadAnswer::Done(answer) => {
                let _ = reply.send(answer);
            }
            ReadAnswer::Catalogue { id, want, fallback } => {
                let _ = tx.send(ActorMsg::Internal(Internal::CatalogueFallback {
                    id,
                    want,
                    fallback,
                    reply,
                }));
            }
        });
    }

    /// `Internal::CatalogueFallback`: the library has no such album or
    /// artist; ask the catalogue when the id is one of its.
    pub(crate) fn on_catalogue_fallback(
        &mut self,
        id: String,
        want: CatalogueWant,
        fallback: QueryResult,
        reply: oneshot::Sender<QueryResult>,
    ) {
        if self.is_catalogue_id(&id) {
            self.catalogue_query(id, want, 0, reply);
        } else {
            let _ = reply.send(fallback);
        }
    }

    pub(crate) fn where_for(&self, node: Option<&FilterNode>) -> Option<WhereClause> {
        let node = node?;
        match crate::filters::where_clause(node, self.now()) {
            Ok(w) => Some(WhereClause::new(w.sql, w.params)),
            Err(e) => {
                tracing::debug!(target: "hocket_core", error = %e, "filter rejected");
                Some(WhereClause::new("0=1", vec![]))
            }
        }
    }

    /// `Query::Shares`, after `change` when there is one. No answer offline, signed out, or
    /// when the server refuses: the platform shows the list as not loaded.
    fn shares_query(&mut self, change: Option<ShareChange>, reply: oneshot::Sender<QueryResult>) {
        let api = if self.is_offline() {
            None
        } else {
            self.account_source().and_then(|s| self.subsonic_for(&s))
        };
        let Some(api) = api else {
            return;
        };
        self.spawn(async move {
            let changed = match change {
                None => Ok(()),
                Some(ShareChange::Update(id, update)) => api.update_share(&id, update).await,
                Some(ShareChange::Delete(id)) => api.delete_share(&id).await,
                Some(ShareChange::RevokeUnopened(ids)) => {
                    async {
                        // A link may have been opened or created since the confirmation was shown.
                        let mut confirmed: std::collections::HashSet<_> = ids.into_iter().collect();
                        for share in api.shares().await? {
                            if share.visit_count == 0 && confirmed.remove(&share.id) {
                                api.delete_share(&share.id).await?;
                            }
                        }
                        Ok(())
                    }
                    .await
                }
            };
            if let Err(e) = changed {
                tracing::debug!(target: "hocket_core", error = %e, "share change failed");
                return;
            }
            match api.shares().await {
                Ok(shares) => {
                    let _ = reply.send(QueryResult::Shares(public_shares(shares)));
                }
                Err(e) => tracing::debug!(target: "hocket_core", error = %e, "getShares failed"),
            }
        });
    }

    fn share_links_query(
        &mut self,
        target: ActionTarget,
        whole_albums: bool,
        service: ShareService,
        reply: oneshot::Sender<QueryResult>,
    ) {
        let items = self.share_items(&target, whole_albums);
        match service {
            ShareService::Navidrome => {
                let jobs: Vec<_> = items
                    .into_iter()
                    .map(|item| {
                        let api = item.source.as_deref().and_then(|s| self.subsonic_for(s));
                        share_link(item, api)
                    })
                    .collect();
                self.spawn(async move {
                    use futures::StreamExt;
                    // A few at a time: a stash can be hundreds of songs.
                    let links = futures::stream::iter(jobs)
                        .buffered(4)
                        .collect::<Vec<_>>()
                        .await;
                    let _ = reply.send(QueryResult::ShareLinks(links));
                });
            }
            ShareService::Squigly => {
                let http = if self.is_offline() {
                    None
                } else {
                    self.shared_lyrics_http().map(|h| {
                        std::sync::Arc::new(crate::songlink::Paced::new(h))
                            as std::sync::Arc<dyn crate::lyrics::LyricsHttp>
                    })
                };
                let jobs: Vec<_> = items
                    .into_iter()
                    .map(|item| {
                        let want = http.as_ref().and_then(|_| match item.kind {
                            ShareKind::Song => self.squigly_song(&item.id),
                            ShareKind::Album => self.squigly_album(&item.id),
                            ShareKind::Artist | ShareKind::Playlist => None,
                        });
                        let api = want.as_ref().and_then(|w| self.squigly_api(w));
                        squigly_link(item, want, http.clone(), api)
                    })
                    .collect();
                self.spawn(async move {
                    use futures::StreamExt;
                    // Two at a time, their requests paced to Deezer's limit.
                    let lookup = futures::stream::iter(jobs).buffered(2).collect::<Vec<_>>();
                    let mut reply = reply;
                    let links = tokio::select! {
                        _ = reply.closed() => return,
                        links = lookup => links,
                    };
                    let _ = reply.send(QueryResult::ShareLinks(links));
                });
            }
        }
    }

    /// What finds a track's Squigly link: its facts, and where to ask for its ISRC.
    fn squigly_song(&self, id: &str) -> Option<SquiglyWant> {
        let t = self.db.track(id).ok().flatten()?;
        let facts = crate::songlink::SongFacts {
            title: t.title.clone(),
            artist: t.artist.clone().or(t.album_artist.clone()),
            duration_ms: Some(t.duration_ms as u64).filter(|d| *d > 0),
            isrc: vec![],
        };
        Some(SquiglyWant::Song(facts, Some((t.server_id, t.id))))
    }

    /// What finds an album's Squigly link: its name and artist.
    fn squigly_album(&self, id: &str) -> Option<SquiglyWant> {
        let a = self.db.album(id).ok().flatten()?;
        Some(SquiglyWant::Album(a.name, a.artist))
    }

    /// The server to ask for a song's ISRC.
    fn squigly_api(
        &self,
        want: &SquiglyWant,
    ) -> Option<std::sync::Arc<dyn crate::subsonic::SubsonicApi>> {
        match want {
            SquiglyWant::Song(_, Some((sid, _))) => self.subsonic_for(sid),
            _ => None,
        }
    }

    /// What [`Query::ShareLinks`] makes a link to, in order, once each.
    pub(crate) fn share_items(&self, target: &ActionTarget, whole_albums: bool) -> Vec<ShareItem> {
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        let mut push = |item: ShareItem, items: &mut Vec<ShareItem>| {
            if !item.id.is_empty() && seen.insert((item.kind, item.id.clone())) {
                items.push(item);
            }
        };
        let tracks: Vec<TrackRef> = match target {
            ActionTarget::Tracks { tracks } => tracks.clone(),
            ActionTarget::QueueItems { keys } => {
                use crate::actions::Resolver;
                let resolver = crate::core::handlers::session::DbResolver { actor: self };
                keys.iter()
                    .filter_map(|k| resolver.track_for_key(k))
                    .collect()
            }
            ActionTarget::Albums { ids } => {
                for id in ids {
                    push(self.album_share_item(id), &mut items);
                }
                return items;
            }
            ActionTarget::Artists { ids } => {
                for id in ids {
                    // A guest artist has no row of their own, only credits.
                    let artist = self.db.artist_or_credited(id, None).ok().flatten();
                    push(
                        ShareItem {
                            kind: ShareKind::Artist,
                            id: id.clone(),
                            label: artist.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                            source: artist.map(|a| a.server_id),
                        },
                        &mut items,
                    );
                }
                return items;
            }
            ActionTarget::Playlists { ids } => {
                for id in ids {
                    let playlist = self.db.playlist(id).ok().flatten();
                    push(
                        ShareItem {
                            kind: ShareKind::Playlist,
                            id: id.clone(),
                            label: playlist
                                .as_ref()
                                .map(|p| self.playlist_display_name(&p.name))
                                .unwrap_or_default(),
                            source: playlist.map(|p| p.server_id),
                        },
                        &mut items,
                    );
                }
                return items;
            }
            // Rows are resolved before (`Actor::resolve_target`).
            ActionTarget::None | ActionTarget::SavedQueue { .. } | ActionTarget::Rows { .. } => {
                return items
            }
        };
        let known: Vec<(TrackRef, Option<Track>)> = tracks
            .into_iter()
            .map(|t| {
                let track = self.db.track(&t.id).ok().flatten();
                (t, track)
            })
            .collect();
        // The albums every one of whose songs is here (two songs or more).
        let whole: std::collections::HashSet<String> = if whole_albums {
            let ids: std::collections::HashSet<&str> =
                known.iter().map(|(t, _)| t.id.as_str()).collect();
            let mut albums: Vec<&str> = known
                .iter()
                .filter_map(|(_, t)| t.as_ref()?.album_id.as_deref())
                .collect();
            albums.sort_unstable();
            albums.dedup();
            albums
                .into_iter()
                .filter(|album| {
                    // Only an album the library has: its link needs its account.
                    let Some(count) = self
                        .db
                        .album(album)
                        .ok()
                        .flatten()
                        .map(|a| a.song_count as usize)
                    else {
                        return false;
                    };
                    let songs = self.db.album_tracks(album).unwrap_or_default();
                    songs.len() >= 2
                        && songs.len() >= count
                        && songs.iter().all(|s| ids.contains(s.id.as_str()))
                })
                .map(str::to_owned)
                .collect()
        } else {
            Default::default()
        };
        for (tref, track) in known {
            if let Some(album) = track
                .as_ref()
                .and_then(|t| t.album_id.as_ref())
                .filter(|a| whole.contains(a.as_str()))
            {
                push(self.album_share_item(album), &mut items);
                continue;
            }
            let label = track
                .as_ref()
                .map(|t| titled(&t.title, t.artist.as_deref()))
                .unwrap_or_default();
            push(
                ShareItem {
                    kind: ShareKind::Song,
                    id: tref.id,
                    label,
                    source: Some(tref.source)
                        .filter(|s| !s.is_empty())
                        .or_else(|| track.map(|t| t.server_id)),
                },
                &mut items,
            );
        }
        items
    }

    fn album_share_item(&self, id: &str) -> ShareItem {
        let album = self.db.album(id).ok().flatten();
        ShareItem {
            kind: ShareKind::Album,
            id: id.to_owned(),
            label: album
                .as_ref()
                .map(|a| titled(&a.name, a.artist.as_deref()))
                .unwrap_or_default(),
            source: album
                .map(|a| a.server_id)
                .or_else(|| self.source_of_any_id(id)),
        }
    }

    fn export_audio_query(&mut self, track_id: String, reply: oneshot::Sender<QueryResult>) {
        let track_ref = self.track_ref_of(&track_id);
        let Some(track) = self.db.track_ref(&track_ref).ok().flatten() else {
            let _ = reply.send(QueryResult::AudioFile(None));
            return;
        };
        let file_name = export_file_name(&track);
        let content_type = track
            .content_type
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "application/octet-stream".into());
        // A transcoded pin is a different file (opus for a flac). Share the original only.
        if let Ok(Some(path)) = self.downloads.downloaded_path(&track.server_id, &track.id) {
            if pin_matches_original(&path, track.suffix.as_deref()) {
                let _ = reply.send(QueryResult::AudioFile(Some(ExportedAudio {
                    path: path.to_string_lossy().into_owned(),
                    file_name,
                    content_type,
                })));
                return;
            }
        }
        let Some(api) = self.provider_for(&track.server_id) else {
            let _ = reply.send(QueryResult::AudioFile(None));
            return;
        };
        let mut dest = std::path::PathBuf::from(&self.cfg.cache_dir);
        dest.push("share");
        let ext = track
            .suffix
            .as_deref()
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("bin");
        dest.push(format!("{}.{}", export_cache_stem(&track.id), ext));
        if share_cache_fresh(&dest, track.size_bytes) {
            let _ = reply.send(QueryResult::AudioFile(Some(ExportedAudio {
                path: dest.to_string_lossy().into_owned(),
                file_name,
                content_type,
            })));
            return;
        }
        // Not when the server can't answer now (or failed moments ago): no file, at once.
        let fetch_key = format!("export/{}", dest.display());
        if self.server_unreachable(&track.server_id) || self.net_fetches.failed_recently(&fetch_key)
        {
            let _ = reply.send(QueryResult::AudioFile(None));
            return;
        }
        let id = track.id.clone();
        // Two exports of one track share the download (they would write the same file).
        let fetch = self.net_fetches.join(&fetch_key, move || {
            async move {
                if let Some(parent) = dest.parent() {
                    tokio::fs::create_dir_all(parent).await.ok()?;
                }
                let url = api.download_url(&id)?;
                let stream = crate::provider::ResolvedStream {
                    url,
                    headers: Default::default(),
                    expires_at: None,
                    container: None,
                    codec: None,
                    gain_db: None,
                    range_capable: true,
                    transcoded: false,
                    max_range: None,
                    content_length: None,
                    variant: String::new(),
                    follow_redirects: false,
                };
                api.download_to_file(&stream, &dest).await.ok()?;
                Some(QueryResult::Path(Some(dest.to_string_lossy().into_owned())))
            }
            .boxed()
        });
        let mut reply = reply;
        self.spawn(async move {
            let path = tokio::select! {
                _ = reply.closed() => return,
                answer = fetch => answer,
            };
            let path = match path {
                Some(QueryResult::Path(p)) => p,
                _ => None,
            };
            let _ = reply.send(QueryResult::AudioFile(path.map(|path| ExportedAudio {
                path,
                file_name,
                content_type,
            })));
        });
    }

    fn artwork_query(
        &mut self,
        id: String,
        size: u32,
        display: bool,
        reply: oneshot::Sender<QueryResult>,
    ) {
        // A song's cover is its album's: one image per album, fetched and
        // kept once, whichever of its songs asks.
        let id = self.reader.album_cover_for(&id);
        // Cover ids are an account's: the one whose library uses it.
        let sid = self
            .db
            .cover_source(&id)
            .ok()
            .flatten()
            .or_else(|| self.scope_account());
        let Some(sid) = sid else {
            let _ = reply.send(QueryResult::Path(None));
            return;
        };
        let cached = if self.data_saver_active() {
            // Data saver: a larger copy already here does instead of a fetch.
            self.caches.artwork_cached_larger(&sid, &id, size, u32::MAX)
        } else if display {
            // Shown scaled to the size: a copy a little larger looks the same.
            self.caches
                .artwork_cached_larger(&sid, &id, size, crate::cache::DISPLAY_LARGER_MAX)
        } else {
            self.caches.artwork_cached(&sid, &id, size)
        };
        if let Ok(Some(p)) = cached {
            let _ = reply.send(QueryResult::Path(Some(p.to_string_lossy().into_owned())));
            return;
        }
        // No server to ask: the nearest size cached (a download's cover is
        // kept at a few), or nothing, at once rather than after a timeout.
        // The shell asks again on a network change.
        if self.server_unreachable(&sid) {
            let p = self
                .caches
                .artwork_cached_any(&sid, &id, size)
                .ok()
                .flatten();
            let _ = reply.send(QueryResult::Path(
                p.map(|p| p.to_string_lossy().into_owned()),
            ));
            return;
        }
        let Some(api) = self.provider_for(&sid) else {
            let _ = reply.send(QueryResult::Path(None));
            return;
        };
        let caches = self.caches.clone();
        let mut reply = reply;
        self.spawn(async move {
            // A failed fetch answers "no file" like a missing image; the
            // shell asks again (a later attempt, a network change). An asker
            // that leaves (a row scrolled away) drops its share of the fetch,
            // which stops once no one waits for it.
            let fetch = caches.artwork_path(api, &id, size);
            let path = tokio::select! {
                r = fetch => match r {
                    Ok(p) => p.map(|p| p.to_string_lossy().into_owned()),
                    Err(e) => {
                        tracing::debug!(target: "hocket_core", id = %id, size, error = %e, "artwork fetch failed");
                        None
                    }
                },
                _ = reply.closed() => return,
            };
            let _ = reply.send(QueryResult::Path(path));
        });
    }

    fn related(&mut self, track_id: String, count: u32, reply: oneshot::Sender<QueryResult>) {
        // Autoplay stays within the seed's account.
        let seed = self.track_ref_of(&track_id);
        // Similar songs are the server's: none at once when it can't answer now.
        if self.server_unreachable(&seed.source) {
            let _ = reply.send(QueryResult::Related(vec![]));
            return;
        }
        let api = self.subsonic_for(&seed.source);
        let Some(provider) = self.provider_for(&seed.source) else {
            let _ = reply.send(QueryResult::Related(vec![]));
            return;
        };
        let track = self.summary_or_bare(&seed);
        let source = DbAutoplaySource {
            api,
            provider,
            // Logged out meanwhile: what it fetches writes nothing.
            db: self.db.account_scoped(),
            server_id: seed.source.clone(),
            now: self.now(),
            filters: self.filters(),
        };
        self.spawn(async move {
            let mut reply = reply;
            // Nobody waiting any more (the screen went): stop asking.
            let list = tokio::select! {
                _ = reply.closed() => return,
                list = crate::autoplay::related(&source, &track, count) => list,
            };
            let _ = reply.send(QueryResult::Related(list));
        });
    }

    /// Top songs are served from the cache whenever it holds an answer, so
    /// the artist page renders at once; a stale answer is refreshed in the
    /// background and a `LibraryChanged` (table `artistTopSongs`) tells UIs
    /// to refetch when the list changed. Only a first visit waits for the
    /// server. Offline with nothing cached: the artist's most played tracks
    /// from the mirror.
    fn artist_top_songs(&mut self, id: String, count: u32, reply: oneshot::Sender<QueryResult>) {
        let Some(artist) = self.db.artist_or_credited(&id, None).ok().flatten() else {
            let _ = reply.send(QueryResult::TrackList(vec![]));
            return;
        };
        let sid = artist.server_id.clone();
        let api = self.subsonic_for(&sid);
        let cached = match self.caches.top_songs_get(&sid, &id, count) {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(target: "hocket_core", error = %e, "top songs cache");
                None
            }
        };
        if let Some(cached) = cached {
            let tracks = with_mirror_state(&self.db, cached.tracks.clone());
            let _ = reply.send(QueryResult::TrackList(tracks));
            if let Some(api) = api {
                if cached.is_stale(self.now())
                    && !self.server_unreachable(&sid)
                    && self.top_songs_refreshing.insert(id.clone())
                {
                    // Logged out meanwhile: the answer isn't kept.
                    let caches = self.caches.account_scoped();
                    let tx = self.tx.clone();
                    let requested = cached.requested.max(count);
                    self.spawn(async move {
                        let changed = match api.top_songs(&artist.name, requested).await {
                            Ok(children) => {
                                let tracks = tracks_of(&sid, &children);
                                caches
                                    .top_songs_put(&sid, &id, requested, &tracks)
                                    .unwrap_or(false)
                            }
                            Err(e) => {
                                tracing::debug!(target: "hocket_core", error = %e, "top songs refresh");
                                false
                            }
                        };
                        let _ = tx.send(ActorMsg::Internal(Internal::TopSongsRefreshed {
                            server_id: sid,
                            artist_id: id,
                            changed,
                        }));
                    });
                }
            }
            return;
        }
        // A first visit asks the server, unless it can't answer now (offline, unreachable, or
        // it failed moments ago): the most played tracks at once then.
        let fetch_key = format!("topSongs/{sid}/{id}/{count}");
        let api = api.filter(|_| {
            !self.server_unreachable(&sid) && !self.net_fetches.failed_recently(&fetch_key)
        });
        let Some(api) = api else {
            let _ = reply.send(QueryResult::TrackList(most_played(&self.db, &id, count)));
            return;
        };
        // Logged out meanwhile: the answer isn't kept.
        let caches = self.caches.account_scoped();
        let artist_id = id.clone();
        let fetch = self.net_fetches.join(&fetch_key, move || {
            async move {
                match api.top_songs(&artist.name, count).await {
                    Ok(children) => {
                        let tracks = tracks_of(&sid, &children);
                        if let Err(e) = caches.top_songs_put(&sid, &artist_id, count, &tracks) {
                            tracing::debug!(target: "hocket_core", error = %e, "top songs cache");
                        }
                        Some(QueryResult::TrackList(tracks))
                    }
                    // Not cached, so a visit after the failure memory asks again.
                    Err(e) => {
                        tracing::debug!(target: "hocket_core", error = %e, "top songs");
                        None
                    }
                }
            }
            .boxed()
        });
        let db = self.db.clone();
        let mut reply = reply;
        self.spawn(async move {
            let answer = tokio::select! {
                _ = reply.closed() => return,
                answer = fetch => answer,
            };
            let list = match answer {
                Some(QueryResult::TrackList(tracks)) => with_mirror_state(&db, tracks),
                _ => most_played(&db, &id, count),
            };
            let _ = reply.send(QueryResult::TrackList(list));
        });
    }

    /// [`Query::ArtistInfo`] / [`Query::AlbumInfo`]: a cached answer at once, fresh or not; a
    /// stale one is refreshed in the background and a `LibraryChanged` (table `externalInfo`, the
    /// artist's or album's id) tells UIs when it changed. Only a first ask waits for the server,
    /// and not when it can't answer now (offline, unreachable, or it failed moments ago): that is
    /// `None` at once. Askers of the same notes share one fetch. An empty answer is cached too
    /// (most servers without a Last.fm key), for a day.
    fn external_info(&mut self, of: InfoOf, id: String, reply: oneshot::Sender<QueryResult>) {
        let owner = match of {
            InfoOf::Artist => self
                .db
                .artist_or_credited(&id, None)
                .ok()
                .flatten()
                .map(|a| a.server_id),
            InfoOf::Album => self.db.album(&id).ok().flatten().map(|a| a.server_id),
        };
        let Some(sid) = owner.or_else(|| self.scope_account()) else {
            let _ = reply.send(QueryResult::ExternalInfo(None));
            return;
        };
        let key = match of {
            InfoOf::Artist => format!("artistInfo:{id}"),
            InfoOf::Album => format!("albumInfo:{id}"),
        };
        // One read: the entry is kept long past its freshness (see [`CachedExternalInfo`]) so an
        // older answer is still there to fall back on offline.
        let cached = self
            .caches
            .meta_get_stale::<CachedExternalInfo>(&sid, &key)
            .ok()
            .flatten();
        let fresh = cached
            .as_ref()
            .is_some_and(|(entry, fetched_at)| fetched_at + entry.fresh_ms > self.now());
        let stale = cached.map(|(entry, _)| entry.info);
        let mut reply = Some(reply);
        if let Some(info) = &stale {
            if let Some(r) = reply.take() {
                let _ = r.send(QueryResult::ExternalInfo(info.clone()));
            }
            if fresh {
                return;
            }
        }
        let fetch_key = format!("{sid}/{key}");
        let api = self.subsonic_for(&sid);
        let Some(api) = api.filter(|_| {
            !self.server_unreachable(&sid) && !self.net_fetches.failed_recently(&fetch_key)
        }) else {
            if let Some(r) = reply {
                let _ = r.send(QueryResult::ExternalInfo(None));
            }
            return;
        };
        // Logged out meanwhile: the answer isn't kept.
        let db = self.db.account_scoped();
        let caches = self.caches.account_scoped();
        let info_id = id.clone();
        let server_id = sid.clone();
        let fetch = self.net_fetches.join(&fetch_key, move || {
            async move {
                let fetched = match of {
                    InfoOf::Artist => api
                        .artist_info2(&info_id, 10, false)
                        .await
                        .map(|a| artist_info(&db, &a)),
                    InfoOf::Album => api.album_info2(&info_id).await.map(|a| album_info(&a)),
                };
                match fetched {
                    Ok(info) => {
                        let info = (!info.is_empty()).then_some(info);
                        if let (InfoOf::Artist, Some(text)) =
                            (of, info.as_ref().and_then(|i| i.text.as_deref()))
                        {
                            let _ = db.set_artist_biography(&info_id, Some(text));
                        }
                        let fresh_ms = if info.is_some() {
                            EXTERNAL_INFO_TTL_MS
                        } else {
                            crate::cache::DEFAULT_META_TTL_MS
                        };
                        let entry = CachedExternalInfo {
                            info: info.clone(),
                            fresh_ms,
                        };
                        if let Err(e) =
                            caches.meta_put(&sid, &key, &entry, Some(EXTERNAL_INFO_KEEP_MS))
                        {
                            tracing::debug!(target: "hocket_core", error = %e, "external info cache");
                        }
                        Some(QueryResult::ExternalInfo(info))
                    }
                    Err(e) => {
                        tracing::debug!(target: "hocket_core", error = %e, "external info");
                        None
                    }
                }
            }
            .boxed()
        });
        match (stale, reply) {
            // Answered already: the refresh runs to its end whoever waits, and says when the
            // notes changed.
            (Some(old), _) => {
                let tx = self.tx.clone();
                self.spawn(async move {
                    if let Some(QueryResult::ExternalInfo(new)) = fetch.await {
                        if new != old {
                            let _ = tx.send(ActorMsg::Internal(Internal::ExternalInfoRefreshed {
                                server_id,
                                id,
                            }));
                        }
                    }
                });
            }
            (None, None) => {}
            (None, Some(mut reply)) => {
                self.spawn(async move {
                    // Nobody waiting any more (the page went): drop our share of the fetch.
                    let answer = tokio::select! {
                        _ = reply.closed() => return,
                        answer = fetch => answer,
                    };
                    let _ = reply.send(answer.unwrap_or(QueryResult::ExternalInfo(None)));
                });
            }
        }
    }

    pub(crate) fn on_external_info_refreshed(&mut self, server_id: ServerId, id: String) {
        self.emit(Event::LibraryChanged {
            server_id,
            tables: vec![EXTERNAL_INFO_TABLE.into()],
            ids: vec![id],
        });
    }

    pub(crate) fn on_top_songs_refreshed(
        &mut self,
        server_id: ServerId,
        artist_id: ArtistId,
        changed: bool,
    ) {
        self.top_songs_refreshing.remove(&artist_id);
        if changed {
            self.emit(Event::LibraryChanged {
                server_id,
                tables: vec![TOP_SONGS_TABLE.into()],
                ids: vec![artist_id],
            });
        }
    }

    pub(crate) fn diagnostics(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Hocket core {} (api schema {})\n",
            env!("CARGO_PKG_VERSION"),
            API_SCHEMA_VERSION
        ));
        out.push_str(&format!(
            "device: {} ({}) platform {:?} app {}\n",
            self.cfg.device_name, self.cfg.device_id, self.cfg.platform, self.cfg.app_version
        ));
        out.push_str(&format!(
            "audio: {:?} backend={} gapless={} device={:?}\n",
            self.cfg.audio,
            self.backend.name(),
            self.audio.gapless,
            self.audio.output_device
        ));
        out.push_str(&format!(
            "developer mode: {} (detailed logging {})\n",
            self.settings
                .get_bool(crate::settings::keys::DEVELOPER_MODE),
            crate::devlog::is_detailed()
        ));
        out.push_str(&format!(
            "data: {} cache: {}\n",
            self.cfg.data_dir, self.cfg.cache_dir
        ));
        out.push_str(&format!(
            "db: schema {} (from {}) backup={:?} mirror_rebuilt={}\n",
            self.open_report.to_version,
            self.open_report.from_version,
            self.open_report.backup_path,
            self.open_report.mirror_rebuilt
        ));
        if let Some(r) = &self.open_report.restore {
            out.push_str(&format!(
                "db restore from v10: restored={:?} skipped={:?} errors={:?}\n",
                r.restored, r.skipped, r.errors
            ));
        }
        if let Some(s) = self.account_info() {
            out.push_str(&format!(
                "server: {} {} user={} reachable={} version={:?} extensions={:?} floor={}\n",
                s.name,
                s.url,
                s.username,
                s.reachable,
                s.capabilities.server_version,
                s.capabilities.extensions,
                s.capabilities.meets_floor
            ));
        }
        let c = self.connection_state();
        out.push_str(&format!(
            "connect: tier={:?} connected={} peers={} offset={:.0}ms rtt={:?} error={:?}\n",
            c.tier, c.connected, c.peer_count, c.clock_offset_ms, c.round_trip_ms, c.error
        ));
        if let Some(e) = &self.engine {
            out.push_str(&format!(
                "session: rev={} owns={} detached={} lease={:?}\n",
                e.document().revision,
                e.owns_transport(),
                e.is_detached(),
                e.lease()
            ));
        }
        out.push_str(&format!(
            "playback: key={:?} playing={} pos={} loaded={}\n",
            self.playback.doc_key,
            self.playback.playing,
            self.playback.position_now(self.now()),
            self.playback.loaded
        ));
        out.push_str(&format!(
            "jobs: {} problems: {} outbox pending: {}\n",
            self.jobs.jobs().map(|j| j.len()).unwrap_or(0),
            self.jobs.problems().map(|p| p.len()).unwrap_or(0),
            self.outbox.pending_count().unwrap_or(0)
        ));
        if let Some(p) = &self.sync_progress {
            out.push_str(&format!(
                "sync: phase={} {}/{:?} ready={:?} finished={}\n",
                p.phase, p.done, p.total, p.ready_tables, p.finished
            ));
        }
        out.push_str("startup durations (ms):");
        for (name, duration) in self
            .db
            .open_report()
            .timings_ms
            .iter()
            .chain(&self.startup.timings)
        {
            out.push_str(&format!(" {name}={duration}"));
        }
        out.push('\n');
        if self.cfg.platform == Platform::Android {
            out.push_str(&format!(
                "startup summaries: computed={} reused={}\n",
                self.startup.computed, self.startup.reused
            ));
        }
        out.push_str("recent log:\n");
        for l in &self.log_ring {
            out.push_str("  ");
            out.push_str(l);
            out.push('\n');
        }
        out
    }
}

/// The `LibraryChanged.tables` entry for a refreshed top songs list.
pub(crate) const TOP_SONGS_TABLE: &str = "artistTopSongs";
/// The `LibraryChanged.tables` entry for refreshed artist or album notes (the ids are the
/// artists' and albums').
pub(crate) const EXTERNAL_INFO_TABLE: &str = "externalInfo";

#[derive(Clone, Copy)]
enum InfoOf {
    Artist,
    Album,
}

/// A week: biographies and album notes rarely change.
const EXTERNAL_INFO_TTL_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;
/// How long an artist or album info entry stays stored (for offline) after it stops being fresh.
const EXTERNAL_INFO_KEEP_MS: f64 = 180.0 * 24.0 * 3600.0 * 1000.0;

/// An artist or album info answer as cached: the answer (None = the server had nothing) and how
/// long after fetching it counts as fresh. Stored with a much longer expiry than that, so a stale
/// answer survives housekeeping to stand in when the server can't be reached.
#[derive(serde::Serialize, serde::Deserialize)]
struct CachedExternalInfo {
    info: Option<ExternalInfo>,
    fresh_ms: f64,
}

fn artist_info(db: &crate::db::Db, a: &crate::subsonic::types::ArtistInfo2) -> ExternalInfo {
    ExternalInfo {
        text: a.biography.as_deref().and_then(plain_text),
        music_brainz_id: non_empty(&a.music_brainz_id),
        last_fm_url: non_empty(&a.last_fm_url),
        image_url: non_empty(&a.large_image_url)
            .or_else(|| non_empty(&a.medium_image_url))
            .or_else(|| non_empty(&a.small_image_url)),
        similar_artists: a
            .similar_artist
            .iter()
            .filter_map(|s| db.artist(&s.id).ok().flatten())
            .collect(),
    }
}

fn album_info(a: &crate::subsonic::types::AlbumInfo) -> ExternalInfo {
    ExternalInfo {
        text: a.notes.as_deref().and_then(plain_text),
        music_brainz_id: non_empty(&a.music_brainz_id),
        last_fm_url: non_empty(&a.last_fm_url),
        image_url: non_empty(&a.large_image_url)
            .or_else(|| non_empty(&a.medium_image_url))
            .or_else(|| non_empty(&a.small_image_url)),
        similar_artists: vec![],
    }
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Last.fm text as the server passes it on: HTML with a closing
/// `<a href="...">Read more on Last.fm</a>`. Drops that link, strips the other tags and decodes
/// the common entities; `None` when nothing is left.
fn plain_text(html: &str) -> Option<String> {
    let cut = html
        .rfind("<a ")
        .filter(|&i| html[i..].contains("Last.fm"))
        .unwrap_or(html.len());
    let mut text = String::with_capacity(cut);
    let mut tag: Option<String> = None;
    for ch in html[..cut].chars() {
        match (&mut tag, ch) {
            (None, '<') => tag = Some(String::new()),
            (Some(name), '>') => {
                // A line break or the end of a block keeps the words apart.
                let n = name
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(n.trim_end_matches('/'), "br" | "p" | "div" | "li") {
                    text.push('\n');
                }
                tag = None;
            }
            (Some(name), c) => name.push(c),
            (None, c) => text.push(c),
        }
    }
    let out = decode_entities(&text);
    let out = out.trim();
    (!out.is_empty()).then(|| out.to_string())
}

/// HTML entities in one pass (so "&amp;lt;" stays "&lt;"): the named ones a biography uses, and
/// numeric ones. Anything else is left as written.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest
            .char_indices()
            .take_while(|&(i, _)| i < 12)
            .find(|&(_, c)| c == ';')
            .map(|(i, _)| i)
        else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = match name {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some(' '),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn tracks_of(server_id: &str, children: &[crate::subsonic::types::Child]) -> Vec<Track> {
    children
        .iter()
        .map(|c| crate::subsonic::convert::track_from_child(server_id, c))
        .collect()
}

/// Cached tracks with the mirror's current copy where it has one (ratings,
/// loves, play counts and offline state move on; the cached copy does not).
fn with_mirror_state(db: &crate::db::Db, tracks: Vec<Track>) -> Vec<Track> {
    let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
    let mut mirror: std::collections::HashMap<String, Track> = db
        .tracks_by_ids(&ids)
        .unwrap_or_default()
        .into_iter()
        .map(|t| (t.id.clone(), t))
        .collect();
    tracks
        .into_iter()
        .map(|t| mirror.remove(&t.id).unwrap_or(t))
        .collect()
}

/// "Artist - Title.flac", with characters filesystems refuse turned into underscores.
fn export_file_name(track: &Track) -> String {
    let stem = match track.artist.as_deref().filter(|s| !s.is_empty()) {
        Some(artist) => format!("{artist} - {}", track.title),
        None => track.title.clone(),
    };
    let stem: String = stem
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(120)
        .collect();
    let stem = stem.trim().trim_matches('.').to_string();
    let stem = if stem.is_empty() {
        "track".to_string()
    } else {
        stem
    };
    match track
        .suffix
        .as_deref()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        Some(suffix) => format!("{stem}.{suffix}"),
        None => stem,
    }
}

fn export_safe_id(id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if safe.is_empty() {
        "track".into()
    } else {
        safe
    }
}

/// Cache file stem. A hash of the whole id keeps `ab/cd` from landing on `ab_cd`.
fn export_cache_stem(id: &str) -> String {
    format!("{}-{:08x}", export_safe_id(id), fnv1a(id.as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in bytes {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// A finished pin is the original when its extension is the library suffix.
fn pin_matches_original(path: &std::path::Path, suffix: Option<&str>) -> bool {
    let Some(want) =
        suffix.filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()))
    else {
        return false;
    };
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|got| want.eq_ignore_ascii_case(got))
}

/// Reuse a cached original only when it is non-empty and, if we know the size, that size.
fn share_cache_fresh(dest: &std::path::Path, size_bytes: Option<f64>) -> bool {
    let Ok(meta) = std::fs::metadata(dest) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    match size_bytes {
        Some(n) if n > 0.0 && n.is_finite() => meta.len() == n as u64,
        _ => true,
    }
}

/// The artist's most played tracks from the mirror (offline answer).
#[cfg(test)]
mod tests {
    #[test]
    fn plain_text_drops_tags_entities_and_the_last_fm_link() {
        assert_eq!(
            super::plain_text(
                "Low Lanterns are a <b>folk</b> trio &amp; friends. <a href=\"https://www.last.fm/music/x\">Read more on Last.fm</a>"
            )
            .as_deref(),
            Some("Low Lanterns are a folk trio & friends.")
        );
        assert_eq!(
            super::plain_text(" <a href=\"u\">Read more on Last.fm</a>"),
            None
        );
        // Line breaks and paragraphs keep words apart; entities decode once, numeric ones too.
        assert_eq!(
            super::plain_text(
                "One<br/>two</p><p>three &amp;lt;b&amp;gt; &#039;x&#x27; &unknown; a & b"
            )
            .as_deref(),
            Some("One\ntwo\n\nthree &lt;b&gt; 'x' &unknown; a & b")
        );
        // Multi-byte text right after an ampersand never splits a character.
        assert_eq!(
            super::plain_text("Café & crème brûlée ünïcödé").as_deref(),
            Some("Café & crème brûlée ünïcödé")
        );
    }

    use super::*;

    fn track(title: &str, artist: Option<&str>, suffix: Option<&str>) -> Track {
        Track {
            id: "id/1".into(),
            title: title.into(),
            artist: artist.map(str::to_string),
            suffix: suffix.map(str::to_string),
            ..Track::default()
        }
    }

    #[test]
    fn export_names_keep_the_artist_and_suffix_and_drop_path_characters() {
        assert_eq!(
            export_file_name(&track("Roygbiv", Some("Boards of Canada"), Some("flac"))),
            "Boards of Canada - Roygbiv.flac"
        );
        assert_eq!(
            export_file_name(&track("a/b:c", None, Some("mp3"))),
            "a_b_c.mp3"
        );
        assert_eq!(export_file_name(&track("..", None, Some("../x"))), "track");
        assert_eq!(export_safe_id("ab/cd"), "ab_cd");
        assert_ne!(export_cache_stem("ab/cd"), export_cache_stem("ab_cd"));
        assert_eq!(export_cache_stem("ab/cd"), export_cache_stem("ab/cd"));
        assert!(pin_matches_original(
            std::path::Path::new("t.flac"),
            Some("FLAC")
        ));
        assert!(!pin_matches_original(
            std::path::Path::new("t.opus"),
            Some("flac")
        ));
        assert!(!pin_matches_original(std::path::Path::new("t.flac"), None));
    }

    /// Navidrome's shapes: an album's link lists the album (a directory), a playlist's its songs,
    /// and a link without a description comes with the contents label instead.
    #[test]
    fn public_shares_read_navidromes_shapes() {
        use crate::api::ShareContents;
        use crate::subsonic::{Child, Share};
        let song = |id: &str, title: &str, album: &str| Child {
            id: id.into(),
            title: title.into(),
            album: Some(format!("Album {album}")),
            album_id: Some(album.into()),
            artist: Some("X".into()),
            cover_art: Some(format!("al-{album}")),
            ..Default::default()
        };
        let album = Child {
            id: "al1".into(),
            is_dir: true,
            title: "Arrivals".into(),
            album: Some("Arrivals".into()),
            artist: Some("Silver Harbour".into()),
            cover_art: Some("al-al1".into()),
            song_count: Some(11),
            ..Default::default()
        };
        let share = |id: &str, created: &str, description: &str, entry: Vec<Child>| Share {
            id: id.into(),
            url: Some(format!("https://music.example/share/{id}")),
            description: Some(description.into()),
            created: Some(created.into()),
            entry,
            ..Default::default()
        };
        let got = super::public_shares(vec![
            share("a", "2026-01-01T00:00:00Z", "Arrivals", vec![album.clone()]),
            share(
                "p",
                "2026-03-01T00:00:00Z",
                "One Song Title, Another Song Ti...",
                vec![
                    song("s1", "One Song Title", "a"),
                    song("s2", "Another Song Title", "b"),
                    song("s3", "Third", "b"),
                ],
            ),
            share(
                "s",
                "2026-02-01T00:00:00Z",
                "For Sam",
                vec![song("s1", "One", "a")],
            ),
            share(
                "w",
                "2025-01-01T00:00:00Z",
                "",
                vec![song("s1", "One", "a"), song("s2", "Two", "a")],
            ),
            Share {
                url: None,
                ..share("gone", "2026-04-01T00:00:00Z", "", vec![])
            },
        ]);
        let ids: Vec<_> = got.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            ["p", "s", "a", "w"],
            "newest first, none without a URL"
        );
        let by = |id: &str| got.iter().find(|s| s.id == id).unwrap();

        let a = by("a");
        assert_eq!(
            (a.contents, a.title.as_str()),
            (ShareContents::Album, "Arrivals")
        );
        assert_eq!((a.song_count, a.others), (11, 0));
        assert_eq!(a.artist.as_deref(), Some("Silver Harbour"));
        assert_eq!(
            a.description, "",
            "the album's name stands in for no description"
        );

        let p = by("p");
        assert_eq!(
            (p.contents, p.title.as_str()),
            (ShareContents::Songs, "One Song Title")
        );
        assert_eq!((p.song_count, p.others), (3, 2));
        assert_eq!(
            p.description, "",
            "a cut-short contents label is no description"
        );

        let s = by("s");
        assert_eq!(
            (s.contents, s.description.as_str()),
            (ShareContents::Song, "For Sam")
        );

        let w = by("w");
        assert_eq!(
            (w.contents, w.title.as_str()),
            (ShareContents::Album, "Album a")
        );
        assert_eq!(w.song_count, 2);
    }
}

fn most_played(db: &crate::db::Db, artist_id: &str, count: u32) -> Vec<Track> {
    let mut tracks = db.artist_tracks(artist_id).unwrap_or_default();
    tracks.sort_by_key(|t| std::cmp::Reverse(t.play_count));
    tracks.truncate(count as usize);
    tracks
}

/// Changes to apply before reading back the list of shares.
enum ShareChange {
    Update(String, crate::subsonic::ShareUpdate),
    Delete(String),
    RevokeUnopened(Vec<String>),
}

/// The server's shares as [`PublicShare`]s, newest first. A share without a URL is left out:
/// there is nothing to copy or open.
pub(crate) fn public_shares(shares: Vec<crate::subsonic::Share>) -> Vec<PublicShare> {
    use crate::subsonic::parse_iso_ms;
    let mut out: Vec<PublicShare> = shares
        .into_iter()
        .filter_map(|s| {
            let url = s.url.filter(|u| !u.is_empty())?;
            let entry = &s.entry;
            let first = entry.first();
            // Songs all from one album share as that album.
            let one_album = entry.len() > 1
                && !entry.iter().any(|e| e.is_dir)
                && first
                    .and_then(|f| f.album_id.as_deref())
                    .is_some_and(|a| entry.iter().all(|e| e.album_id.as_deref() == Some(a)));
            let contents = match entry.as_slice() {
                [e] if e.is_dir => ShareContents::Album,
                [_] => ShareContents::Song,
                _ if one_album => ShareContents::Album,
                _ => ShareContents::Songs,
            };
            // An album entry's title is the album's name, its artist the album's.
            let (title, artist) = match first {
                Some(f) if one_album => (
                    f.album.clone().unwrap_or_default(),
                    f.display_album_artist.clone().or(f.artist.clone()),
                ),
                Some(f) => (f.title.clone(), f.artist.clone()),
                None => (String::new(), None),
            };
            let song_count = entry
                .iter()
                .map(|e| {
                    if e.is_dir {
                        e.song_count.unwrap_or(0)
                    } else {
                        1
                    }
                })
                .sum();
            let others = match contents {
                ShareContents::Songs => entry.len().saturating_sub(1) as u32,
                _ => 0,
            };
            Some(PublicShare {
                id: s.id,
                url,
                description: own_description(s.description.as_deref(), entry),
                contents,
                title,
                artist: artist.filter(|a| !a.trim().is_empty()),
                others,
                song_count,
                cover_art: first
                    .and_then(|f| f.cover_art.clone())
                    .filter(|c| !c.is_empty()),
                created: s.created.as_deref().and_then(parse_iso_ms),
                expires: s.expires.as_deref().and_then(parse_iso_ms),
                last_visited: s.last_visited.as_deref().and_then(parse_iso_ms),
                visit_count: s.visit_count,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.created
            .unwrap_or(0.0)
            .total_cmp(&a.created.unwrap_or(0.0))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// The description someone gave the link. Navidrome sends a link without one its contents
/// label (the items' names joined with ", ", cut to 30 characters and marked with "..."), which
/// is no description.
fn own_description(description: Option<&str>, entry: &[crate::subsonic::Child]) -> String {
    let d = description.unwrap_or_default().trim();
    let label = entry
        .iter()
        .map(|e| e.title.trim())
        .collect::<Vec<_>>()
        .join(", ");
    let cut = d.trim_end_matches("...").trim_end_matches('…').trim_end();
    let is_label = !label.is_empty()
        && (d == label || (cut.len() < d.len() && !cut.is_empty() && label.starts_with(cut)));
    if is_label {
        String::new()
    } else {
        d.to_owned()
    }
}

/// One item [`Query::ShareLinks`] makes a link to, and the account it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShareItem {
    pub kind: ShareKind,
    pub id: String,
    pub label: String,
    pub source: Option<SourceId>,
}

/// `Title – Artist`, or the title alone.
fn titled(title: &str, artist: Option<&str>) -> String {
    match artist.map(str::trim).filter(|a| !a.is_empty()) {
        Some(artist) => format!("{} – {artist}", title.trim()),
        None => title.trim().to_owned(),
    }
}

/// What a Squigly link is looked up from.
pub(crate) enum SquiglyWant {
    /// A song's facts, and its account and id to ask the server for its ISRC.
    Song(crate::songlink::SongFacts, Option<(String, String)>),
    /// An album's name and artist.
    Album(String, Option<String>),
}

/// The Squigly link for `want`. None when Deezer has no match.
async fn squigly_url(
    want: SquiglyWant,
    http: std::sync::Arc<dyn crate::lyrics::LyricsHttp>,
    api: Option<std::sync::Arc<dyn crate::subsonic::SubsonicApi>>,
) -> Option<String> {
    match want {
        SquiglyWant::Song(mut facts, id) => {
            // The mirror keeps no ISRC: ask the server for this one song.
            if let (Some(api), Some((_, id))) = (api, id) {
                match api.song(&id).await {
                    Ok(child) => facts.isrc = child.isrc,
                    Err(e) => {
                        tracing::debug!(target: "hocket_core", error = %e, "squigly: getSong failed")
                    }
                }
            }
            crate::songlink::song_url(http.as_ref(), &facts).await
        }
        SquiglyWant::Album(name, artist) => {
            crate::songlink::album_url(http.as_ref(), &name, artist.as_deref()).await
        }
    }
}

/// [`ShareItem`]'s Squigly link. No link without `want` (an item Deezer can't be asked
/// about, or offline).
async fn squigly_link(
    item: ShareItem,
    want: Option<SquiglyWant>,
    http: Option<std::sync::Arc<dyn crate::lyrics::LyricsHttp>>,
    api: Option<std::sync::Arc<dyn crate::subsonic::SubsonicApi>>,
) -> ShareLink {
    let url = match (want, http) {
        (Some(want), Some(http)) => squigly_url(want, http, api).await,
        _ => None,
    };
    ShareLink {
        kind: item.kind,
        id: item.id,
        label: item.label,
        url,
    }
}

/// [`ShareItem`]'s public link, made on its account's server.
async fn share_link(
    item: ShareItem,
    api: Option<std::sync::Arc<dyn crate::subsonic::SubsonicApi>>,
) -> ShareLink {
    let url = match api {
        Some(api) => match api.create_share(std::slice::from_ref(&item.id)).await {
            Ok(url) if !url.is_empty() => Some(url),
            Ok(_) => None,
            Err(e) => {
                tracing::debug!(error = %e, "createShare failed");
                None
            }
        },
        None => None,
    };
    ShareLink {
        kind: item.kind,
        id: item.id,
        label: item.label,
        url,
    }
}
