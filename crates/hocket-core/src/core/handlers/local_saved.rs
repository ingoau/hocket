//! The local saved list (see [`crate::db::local_saved`]): stars and adds for
//! accounts that can't keep them (anonymous YouTube Music), kept in this
//! device's database and never synced.

use crate::api::{AccountInfo, AccountKind, Event, RatingTarget, TrackRef};
use crate::core::actor::Actor;
use crate::core::{ActorMsg, Internal};

/// Whether the account keeps its stars and adds itself (Navidrome, YouTube
/// Music signed in to Google) rather than in the local saved list
/// (anonymous YouTube Music). Decided from the saved account, so it holds
/// before the platform signs it in again at launch.
pub(crate) fn keeps_own_saves(info: &AccountInfo) -> bool {
    match info.kind {
        AccountKind::Navidrome => true,
        AccountKind::YoutubeMusic => info.id != crate::ytm::ANON,
    }
}

impl Actor {
    /// Sources whose stars and adds stay in the local saved list: the
    /// account's, when it keeps no library of its own. Navidrome's library
    /// is the server's files, and it keeps stars itself.
    pub(crate) fn local_saved_sources(&self) -> std::collections::HashSet<String> {
        self.account
            .iter()
            .filter(|a| !keeps_own_saves(&a.info))
            .map(|a| a.info.source.clone())
            .collect()
    }

    /// Star or add songs in the local saved list (`None` leaves that flag).
    pub(crate) fn save_locally(
        &mut self,
        tracks: Vec<TrackRef>,
        starred: Option<bool>,
        added: Option<bool>,
    ) {
        let now = self.now();
        let mut changed = 0;
        for t in tracks {
            let snapshot = self.db.track_ref(&t).ok().flatten();
            match self
                .db
                .local_saved_set(&t, starred, added, snapshot.as_ref(), now)
            {
                Ok(n) => changed += n,
                Err(e) => self.log("warn", format!("local saved list: {e}")),
            }
        }
        if changed > 0 {
            self.emit(Event::LibraryChanged {
                server_id: String::new(),
                tables: vec!["tracks".into()],
                ids: vec![],
            });
            self.emit_queue();
        }
    }

    /// `Command::SetInLibrary`: adds for accounts that keep no library of
    /// their own go to the local saved list. Navidrome's library is the
    /// server's files, so there is nothing to add there.
    pub(crate) fn set_in_library(&mut self, tracks: Vec<TrackRef>, added: bool) {
        // An account that keeps its own library (signed-in YouTube Music):
        // a song goes into it by liking it (the outbox writes it back).
        let own: Vec<RatingTarget> = tracks
            .iter()
            .filter(|t| {
                self.account_for(&t.source)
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
        let sources = self.local_saved_sources();
        let local: Vec<TrackRef> = tracks
            .into_iter()
            .filter(|t| sources.contains(&t.source))
            .collect();
        if local.is_empty() {
            return;
        }
        let n = local.len();
        self.save_locally(local, None, Some(added));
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

    /// Put the whole local saved list back on the mirror, off the loop (at
    /// launch, after a sign-in or a mirror change): rows an account's purge
    /// or sync dropped, or that were never listed (an anonymous account's
    /// list carried over by migration 19, with no sync to follow), come
    /// back from their snapshots. A logout meanwhile drops its writes.
    pub(crate) fn apply_local_saved(&mut self) {
        let sources = self.local_saved_sources();
        let db = self.db.account_scoped();
        let tx = self.tx.clone();
        self.spawn(async move {
            let done = tokio::task::spawn_blocking(move || match db.apply_local_saved(&sources) {
                Err(crate::db::DbError::AccountChanged) => Ok(0),
                done => done.map_err(|e| e.to_string()),
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(ActorMsg::Internal(Internal::LocalSavedApplied(done)));
        });
    }

    /// `Internal::LocalSavedApplied`.
    pub(crate) fn on_local_saved_applied(&mut self, done: Result<usize, String>) {
        match done {
            Ok(0) => {}
            Ok(_) => {
                self.emit(Event::LibraryChanged {
                    server_id: String::new(),
                    tables: vec!["tracks".into(), "albums".into(), "artists".into()],
                    ids: vec![],
                });
                self.emit_queue();
            }
            Err(e) => self.log("warn", format!("local saved list: {e}")),
        }
    }
}
