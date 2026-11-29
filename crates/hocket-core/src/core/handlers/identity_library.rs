//! The identity's library (see `crate::library`): the actor keeps the record
//! set, persists it under `library:{scope}`, hands every local change to the
//! engine (which syncs it) and applies it to the database: the dedup groups,
//! the Mixed playlists' rows and the Hocket library's stars. Remote copies
//! come back as `Output::LibraryRecordsMerged`.

use crate::api::{
    AccountKind, Event, OfflineState, QueueItem, RatingTarget, SourceId, Track, TrackRef,
    TrackSource,
};
use crate::connect::engine::Input;
use crate::core::actor::Actor;
use crate::core::{ActorMsg, Internal};
use crate::db::links::LinkKind;
use crate::library::{self, links, LibraryRecord, RecordBody};
use crate::session::QueueOp;

impl Actor {
    /// Load the identity's records. Called once its scope is known.
    pub(crate) fn load_library_records(&mut self) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        self.library_records = match self
            .db
            .saved_state_get::<Vec<LibraryRecord>>(&library::state_key(&scope))
        {
            Ok(list) => list.unwrap_or_default(),
            Err(e) => {
                self.log(
                    "warn",
                    format!("library records: unreadable, starting empty: {e}"),
                );
                vec![]
            }
        };
        let now = self.now();
        library::prune(&mut self.library_records, now);
        if !self.library_records.is_empty() {
            self.engine_input(Input::LibraryRecordsChanged(self.library_records.clone()));
        }
        self.apply_library_records();
    }

    fn save_library_records(&mut self) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        let now = self.now();
        library::prune(&mut self.library_records, now);
        if let Err(e) = self.db.saved_state_set(
            &library::state_key(&scope),
            &self.library_records,
            self.clock.as_ref(),
        ) {
            self.log("warn", format!("library records: couldn't save: {e}"));
        }
    }

    /// Put records made here, then save, sync and apply them.
    pub(crate) fn put_library_records(&mut self, records: Vec<LibraryRecord>) {
        let now = self.now();
        for r in records {
            library::put(&mut self.library_records, r, now);
        }
        self.save_library_records();
        self.engine_input(Input::LibraryRecordsChanged(self.library_records.clone()));
        self.apply_library_records();
    }

    pub(crate) fn on_library_records_merged(&mut self, list: Vec<LibraryRecord>) {
        let (mut merged, _) = library::merge(&self.library_records, &list);
        library::prune(&mut merged, self.now());
        if merged != self.library_records {
            self.library_records = merged;
            self.save_library_records();
            self.apply_library_records();
        }
    }

    /// Bring the database in line with the records: groups, Mixed
    /// playlists, Hocket library stars. The stars and the groups are
    /// redone in the background ([`LibraryWork`]).
    pub(crate) fn apply_library_records(&mut self) {
        let playlists = library::playlists(&self.library_records);
        if let Err(e) = self.db.replace_mixed_playlists(&playlists) {
            self.log("warn", format!("mixed playlists: {e}"));
        }
        self.library_work.next_saved = Some(self.saved_plan());
        self.relink();
        self.emit(Event::LibraryChanged {
            server_id: String::new(),
            tables: vec!["playlists".into(), "tracks".into()],
            ids: vec![],
        });
        self.emit_queue();
    }

    /// The account order, as the matcher ranks sources.
    pub(crate) fn source_priority(&self) -> Vec<SourceId> {
        self.accounts
            .iter()
            .map(|a| a.info.source.clone())
            .collect()
    }

    /// Rebuild the dedup groups from the mirror and the manual links, in
    /// the background. Asked for again while one runs, it runs once more
    /// after it, with what is current then (so a burst of merges costs two).
    pub(crate) fn relink(&mut self) {
        self.library_work.next_relink = Some(RelinkPlan {
            manual: library::manual_links(&self.library_records),
            priority: self.source_priority(),
        });
        self.run_library_work();
    }

    /// Start the queued library work, unless some is running.
    fn run_library_work(&mut self) {
        let w = &mut self.library_work;
        if w.running || (w.next_saved.is_none() && w.next_relink.is_none()) {
            return;
        }
        w.running = true;
        let saved = w.next_saved.take();
        let relink = w.next_relink.take();
        let db = self.db.clone();
        let tx = self.tx.clone();
        self.spawn(async move {
            let done = tokio::task::spawn_blocking(move || library_work(&db, saved, relink))
                .await
                .unwrap_or_else(|e| LibraryWorkDone {
                    errors: vec![format!("library work: {e}")],
                    ..Default::default()
                });
            let _ = tx.send(ActorMsg::Internal(Internal::LibraryWorkDone(done)));
        });
    }

    /// `Internal::LibraryWorkDone`: take the new groups in, show what
    /// changed, and start what was asked for meanwhile.
    pub(crate) fn on_library_work_done(&mut self, done: LibraryWorkDone) {
        self.library_work.running = false;
        for e in &done.errors {
            self.log("warn", e.clone());
        }
        if let Some(present) = done.links_present {
            self.cache.links_present = present;
        }
        if done.links_changed > 0 {
            self.cache.alts_checked.clear();
        }
        if done.links_changed > 0 || done.saved_changed > 0 {
            self.emit(Event::LibraryChanged {
                server_id: String::new(),
                tables: vec!["tracks".into(), "albums".into(), "artists".into()],
                ids: vec![],
            });
            self.emit_queue();
            if self.cache.links_present {
                self.offer_alternates();
            }
        }
        self.run_library_work();
    }

    /// Every copy of a song, this one included, representative first.
    pub(crate) fn copies_of(&self, track: &TrackRef) -> Vec<TrackRef> {
        let members = self.db.group_members(track).unwrap_or_default();
        if members.is_empty() {
            return vec![track.clone()];
        }
        members.into_iter().map(|m| m.track).collect()
    }

    /// The copy of a queue item's song to play here: a pinned or cached
    /// copy first, then the highest-priority account that has one, else
    /// the item's own reference (which may be unavailable here).
    pub(crate) fn track_for_item(&self, item: &QueueItem) -> Option<Track> {
        self.best_copy(&item.track, &item.alts)
    }

    /// [`Actor::track_for_item`] for a song and the other copies known for it.
    pub(crate) fn best_copy(&self, track: &TrackRef, alts: &[TrackRef]) -> Option<Track> {
        if !self.cache.links_present && alts.is_empty() {
            return self.track_or_bare(track);
        }
        let mut candidates: Vec<TrackRef> = vec![];
        for r in std::iter::once(track).chain(alts.iter()) {
            for c in self.copies_of(r) {
                if !candidates.contains(&c) {
                    candidates.push(c);
                }
            }
        }
        if candidates.len() < 2 {
            return self.track_or_bare(track);
        }
        let priority = self.source_priority();
        let rank = |t: &Track| {
            priority
                .iter()
                .position(|s| s == &t.server_id)
                .unwrap_or(priority.len())
        };
        let mut playable: Vec<Track> = self
            .db
            .tracks_by_refs(&candidates)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                self.provider_for(&t.server_id).is_some() || t.offline != OfflineState::None
            })
            .collect();
        playable.sort_by_key(|t| {
            (
                !matches!(t.offline, OfflineState::Downloaded | OfflineState::Cached),
                rank(t),
            )
        });
        playable
            .into_iter()
            .next()
            .or_else(|| self.track_or_bare(track))
    }

    /// Note other copies of queue items' songs on the document, so a device
    /// without an item's account can still play it. Each key is looked at
    /// once per set of groups.
    pub(crate) fn offer_alternates(&mut self) {
        if !self.cache.links_present {
            return;
        }
        let Some(doc) = self.doc() else {
            return;
        };
        let items: Vec<QueueItem> = doc
            .history
            .iter()
            .chain(doc.current.iter())
            .chain(doc.upcoming.iter())
            .filter(|i| !self.cache.alts_checked.contains(&i.key))
            .cloned()
            .collect();
        let mut alts = vec![];
        for item in items {
            self.cache.alts_checked.insert(item.key.clone());
            let mut copies: Vec<TrackRef> = self
                .copies_of(&item.track)
                .into_iter()
                .filter(|c| c != &item.track)
                .collect();
            for a in &item.alts {
                if !copies.contains(a) && a != &item.track {
                    copies.push(a.clone());
                }
            }
            if copies != item.alts && !copies.is_empty() {
                alts.push((item.key.clone(), copies));
            }
        }
        if !alts.is_empty() {
            self.local_reduced_op(QueueOp::SetAlternates { alts }, |_| true);
        }
    }

    /// Star or add songs in the Hocket library (`None` leaves that flag).
    pub(crate) fn save_to_hocket_library(
        &mut self,
        tracks: Vec<TrackRef>,
        starred: Option<bool>,
        added: Option<bool>,
    ) {
        let now = self.now();
        let mut records = vec![];
        for t in tracks {
            let mut entry = library::saved_entry(&self.library_records, &t).unwrap_or_else(|| {
                library::SavedTrack {
                    track: t.clone(),
                    ..Default::default()
                }
            });
            if let Some(s) = starred {
                entry.starred = s;
            }
            if let Some(a) = added {
                entry.added = a;
            }
            if entry.snapshot.is_none() {
                entry.snapshot = self.db.track_ref(&t).ok().flatten();
            }
            if let Some(s) = starred {
                let _ = self.db.set_loved_ref(&t, s);
            }
            records.push(LibraryRecord::saved(entry, now));
        }
        self.put_library_records(records);
    }

    /// `Command::SetInLibrary`: adds for accounts that keep no library of
    /// their own go to the Hocket library. Navidrome's library is the
    /// server's files, so there is nothing to add there.
    pub(crate) fn set_in_library(&mut self, tracks: Vec<TrackRef>, added: bool) {
        // An account that keeps its own library (signed-in YouTube Music):
        // a song goes into it by liking it (the outbox writes it back).
        let own: Vec<RatingTarget> = tracks
            .iter()
            .filter(|t| {
                self.accounts
                    .for_source(&t.source)
                    .is_some_and(|a| a.info.features.library_edit)
            })
            .map(|t| RatingTarget::Track {
                id: t.id.clone(),
                source: t.source.clone(),
            })
            .collect();
        if !own.is_empty() {
            self.set_loved(own, added);
        }
        let hocket: Vec<TrackRef> = tracks
            .into_iter()
            .filter(|t| {
                self.accounts.for_source(&t.source).is_some_and(|a| {
                    !a.info.features.library_edit && a.info.kind != AccountKind::Navidrome
                })
            })
            .collect();
        if hocket.is_empty() {
            return;
        }
        let n = hocket.len();
        self.save_to_hocket_library(hocket, None, Some(added));
        let what = if n == 1 {
            "1 song".to_string()
        } else {
            format!("{n} songs")
        };
        self.toast(
            &if added {
                format!("Added {what} to your library")
            } else {
                format!("Removed {what} from your library")
            },
            None,
        );
    }

    /// "Link to…": `track` and `to` are the same song.
    pub(crate) fn link_tracks(&mut self, track: TrackRef, to: TrackRef) {
        if track == to {
            return;
        }
        let now = self.now();
        self.put_library_records(vec![LibraryRecord::link(track, to, true, now)]);
        self.toast("Linked: one song, two sources", None);
    }

    /// "Not the same song": `track` leaves its group, and the matcher won't
    /// put it back with any of the others.
    pub(crate) fn unlink_track(&mut self, track: TrackRef) {
        let others: Vec<TrackRef> = self
            .copies_of(&track)
            .into_iter()
            .filter(|c| c != &track)
            .collect();
        if others.is_empty() {
            return;
        }
        let now = self.now();
        let records = others
            .into_iter()
            .map(|o| LibraryRecord::link(track.clone(), o, false, now))
            .collect();
        self.put_library_records(records);
        self.toast("Unlinked", None);
    }

    /// Every copy of a song, as the track details list its sources.
    pub(crate) fn track_sources(&self, track: &TrackRef) -> Vec<TrackSource> {
        let members = self.db.group_members(track).unwrap_or_default();
        let members: Vec<(TrackRef, bool)> = if members.is_empty() {
            vec![(track.clone(), false)]
        } else {
            members.into_iter().map(|m| (m.track, m.manual)).collect()
        };
        let preferred = self
            .best_copy(track, &[])
            .map(|t| TrackRef::new(t.server_id, t.id));
        members
            .into_iter()
            .map(|(r, manual)| {
                let account = self.accounts.for_source(&r.source);
                TrackSource {
                    track: self.track_or_bare(&r).unwrap_or_default(),
                    account_id: account
                        .map(|a| a.info.id.clone())
                        .unwrap_or_else(|| r.source.clone()),
                    account_name: account.map(|a| a.info.name.clone()).unwrap_or_default(),
                    available: account.is_some(),
                    manual,
                    preferred: preferred.as_ref() == Some(&r),
                }
            })
            .collect()
    }

    /// What the Hocket library asks of the mirror (see
    /// [`Db::apply_saved_tracks`](crate::db::Db::apply_saved_tracks)): a
    /// saved song (starred, added or both) lists, loved when starred, from
    /// its snapshot when the mirror lacks it; one no longer saved is
    /// unloved, and a row only its snapshot put there goes.
    fn saved_plan(&self) -> SavedPlan {
        let saved = library::saved(&self.library_records);
        let kept: std::collections::HashSet<&TrackRef> = saved.iter().map(|s| &s.track).collect();
        // Removed (a tombstone): no longer loved here.
        let unsaved = self
            .library_records
            .iter()
            .filter_map(|r| match (r.removed, &r.body) {
                (true, RecordBody::Saved(s)) if !kept.contains(&s.track) => Some(s.track.clone()),
                _ => None,
            })
            .collect();
        let sources = saved
            .iter()
            .map(|s| s.track.source.clone())
            .filter(|src| self.accounts.for_source(src).is_some())
            .collect();
        SavedPlan {
            saved,
            unsaved,
            sources,
        }
    }
}

/// The Hocket library's stars and the dedup groups, redone off the actor
/// (`Actor::relink`, `Actor::apply_library_records`): reading the whole
/// mirror and grouping it takes long on a big library. One runs at a time;
/// what is asked for meanwhile waits in `next_*` (newest wins).
#[derive(Default)]
pub(crate) struct LibraryWork {
    running: bool,
    next_saved: Option<SavedPlan>,
    next_relink: Option<RelinkPlan>,
}

struct SavedPlan {
    saved: Vec<library::SavedTrack>,
    unsaved: Vec<TrackRef>,
    /// Sources this device has an account for.
    sources: std::collections::HashSet<String>,
}

struct RelinkPlan {
    manual: Vec<links::ManualLink>,
    priority: Vec<SourceId>,
}

/// What a round of [`LibraryWork`] did.
#[derive(Debug, Default)]
pub struct LibraryWorkDone {
    /// Whether any song group exists now (`None`: no relink ran, or it failed).
    links_present: Option<bool>,
    /// `links` rows written or deleted.
    links_changed: usize,
    /// Track rows the Hocket library's stars changed.
    saved_changed: usize,
    errors: Vec<String>,
}

fn library_work(
    db: &crate::db::Db,
    saved: Option<SavedPlan>,
    relink: Option<RelinkPlan>,
) -> LibraryWorkDone {
    let mut done = LibraryWorkDone::default();
    if let Some(p) = saved {
        match db.apply_saved_tracks(&p.saved, &p.unsaved, &p.sources) {
            Ok(n) => done.saved_changed = n,
            Err(e) => done.errors.push(format!("hocket library: {e}")),
        }
    }
    if let Some(p) = relink {
        match relink_in(db, &p) {
            Ok((present, changed)) => {
                done.links_present = Some(present);
                done.links_changed = changed;
            }
            Err(e) => done.errors.push(format!("dedup: {e}")),
        }
    }
    done
}

/// Group the mirror's songs (read on a read connection) and write the
/// groups that changed. With one account and no manual links there is
/// nothing to group. Returns whether any song group exists, and how many
/// `links` rows changed.
fn relink_in(db: &crate::db::Db, p: &RelinkPlan) -> crate::db::DbResult<(bool, usize)> {
    if p.priority.len() < 2 && p.manual.is_empty() {
        let changed = if db.has_links()? {
            db.replace_links(&[], &[], &[])?
        } else {
            0
        };
        return Ok((false, changed));
    }
    let started = std::time::Instant::now();
    let reader = db.reader();
    let songs = reader.song_facts()?;
    let groups = links::group_songs(&songs, &p.manual, &p.priority);
    let (albums, artists) = if p.priority.len() < 2 {
        (vec![], vec![])
    } else {
        (
            links::group_entities(&reader.entity_facts(LinkKind::Album)?, &p.priority),
            links::group_entities(&reader.entity_facts(LinkKind::Artist)?, &p.priority),
        )
    };
    let changed = db.replace_links(&groups, &albums, &artists)?;
    tracing::debug!(
        target: "hocket_core",
        songs = songs.len(),
        groups = groups.len(),
        changed,
        ms = started.elapsed().as_millis() as u64,
        "dedup"
    );
    Ok((!groups.is_empty(), changed))
}
