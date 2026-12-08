//! Album resume (see `crate::album_resume`): an album's place is its saved queue, or the
//! playing queue while the album is what plays. Nothing is stored or synced here; the saved
//! queues already are.

use crate::album_resume;
use crate::api::*;
use crate::connect::wire::TransportCommand;
use crate::core::actor::Actor;
use crate::settings::keys;

impl Actor {
    /// Tell the UIs the albums they can resume. Sent when the saved queues change, when the
    /// playing album moves on or pauses, and when the setting or the shown count changes.
    pub(crate) fn emit_album_resumes(&mut self) {
        let points = self.resume_points();
        self.emit(Event::AlbumResumesChanged { points });
    }

    /// Every album the shown saved queues (and the playing album) can resume, most recently
    /// left first.
    pub(crate) fn resume_points(&self) -> Vec<AlbumResumePoint> {
        if !self.settings.get_bool(keys::PLAYBACK_RESUME_ALBUMS) {
            return vec![];
        }
        let shown = self.visible_saved_queues();
        let mut points = album_resume::points(&shown, |t| self.track_duration(t));
        // The playing album is read from the playing queue, which is newer than any saved copy
        // of it (even when it has nothing left to resume).
        if let Some(playing) = self.playing_album() {
            points.retain(|p| p.album_id != playing);
            if let Some(live) = self.live_resume_point() {
                points.insert(0, live);
            }
        }
        points
    }

    pub(crate) fn album_resume_point(&self, album_id: &str) -> Option<AlbumResumePoint> {
        if !self.settings.get_bool(keys::PLAYBACK_RESUME_ALBUMS) {
            return None;
        }
        if self.playing_album().as_deref() == Some(album_id) {
            return self.live_resume_point();
        }
        self.resume_queue(album_id)
            .and_then(|q| album_resume::of_saved(&q, |t| self.track_duration(t)))
    }

    /// The album the playing queue is, if it is one.
    fn playing_album(&self) -> Option<AlbumId> {
        self.doc()
            .and_then(|d| d.context.as_ref())
            .and_then(album_resume::album_of)
            .cloned()
    }

    /// The playing queue's point, when it is an album.
    fn live_resume_point(&self) -> Option<AlbumResumePoint> {
        let doc = self.doc()?;
        let (position, duration, _) = self.live_position()?;
        album_resume::of_document(doc, position, duration, self.now())
    }

    /// Whether the playing queue has played out (see [`album_resume::finished`]).
    pub(crate) fn live_queue_finished(&self) -> bool {
        let (Some(doc), Some((position, duration, remote))) = (self.doc(), self.live_position())
        else {
            return false;
        };
        // Another device's stamp projected well past the track's end: that player lapsed
        // (lost its link mid-track) rather than finished, so keep the queue.
        if remote
            && duration > 0
            && position > duration.saturating_add(album_resume::FINISH_BUFFER_MS)
        {
            return false;
        }
        album_resume::document_finished(doc, position, duration)
    }

    /// How far into its current track the playing queue is, that track's length (0 when
    /// unknown) and whether the position is another device's stamp. `None` with nothing
    /// current.
    fn live_position(&self) -> Option<(Ms, Ms, bool)> {
        let doc = self.doc()?;
        let current = doc.current.as_ref()?;
        let here = Some(current.track.clone()) == self.playback.track_ref();
        // Another device plays: its last stamp, when it is for this entry (a new track's commit
        // can land before its stamp). Here: the loaded or dormant position (after a restart,
        // the one restored for this entry). Otherwise the track hasn't started.
        let remote = self
            .engine
            .as_ref()
            .filter(|e| !e.owns_transport() && e.remote_owner().is_some())
            .and_then(|e| e.remote_position_for_current());
        let restored = self
            .playback
            .restore_position
            .as_ref()
            .filter(|(k, _)| *k == current.key)
            .map(|(_, p)| *p);
        let position = match (remote, restored) {
            (Some(p), _) => p,
            _ if here => self.playback.position_now(self.now()),
            (_, Some(p)) => p,
            _ => 0,
        };
        let duration = if here && self.playback.duration_ms() > 0 {
            self.playback.duration_ms()
        } else {
            self.track_duration(&current.track)
        };
        Some((position, duration, remote.is_some()))
    }

    /// The shown saved queue `album_id` resumes from: the most recently left one with
    /// something to resume.
    fn resume_queue(&self, album_id: &str) -> Option<SavedQueue> {
        let shown = self.visible_saved_queues();
        album_resume::saved_of(&shown, album_id)
            .filter(|q| album_resume::of_saved(q, |t| self.track_duration(t)).is_some())
            .max_by(|a, b| a.last_interacted_at.total_cmp(&b.last_interacted_at))
            .cloned()
    }

    /// A track's length from the library, 0 when it isn't there.
    fn track_duration(&self, track: &TrackRef) -> Ms {
        self.db
            .track_ref(track)
            .ok()
            .flatten()
            .map(|t| t.duration_ms)
            .unwrap_or(0)
    }

    /// Forget where `album_id` was left (Start over): delete its saved queues. The playing
    /// queue is left alone; Start over replaces it next.
    pub(crate) fn clear_album_resume(&mut self, album_id: &str) {
        let ids: Vec<String> = self
            .doc()
            .map(|d| {
                album_resume::saved_of(&d.saved_queues, album_id)
                    .map(|q| q.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            self.queue_command(Command::DeleteSavedQueue { id });
        }
    }

    /// Continue `album_id` where it was left: its saved queue restored as it was (edits, shuffle
    /// and position included), or from the start when there is nothing to resume. Already in
    /// that album it just plays on, from wherever the playing queue is.
    pub(crate) fn resume_album(&mut self, album_id: AlbumId) {
        if self.playing_album().as_deref() == Some(album_id.as_str()) {
            self.transport_command(TransportCommand::Play);
            return;
        }
        let enabled = self.settings.get_bool(keys::PLAYBACK_RESUME_ALBUMS);
        if let Some(q) = self.resume_queue(&album_id).filter(|_| enabled) {
            self.restore_saved_queue(q.id);
            return;
        }
        let kind = ContextKind::Album { id: album_id };
        let source = self
            .source_of_context(&kind)
            .or_else(|| self.scope_account())
            .unwrap_or_default();
        self.play_context(PlayContextArgs {
            context: QueueContext {
                source,
                kind,
                label: String::new(),
                sort: SortOrder::Default,
                tracks: vec![],
            },
            start_index: None,
            shuffle: false,
            save_outgoing: true,
            start_position_ms: None,
        });
    }

    /// The playing album moved on, paused or ended: its point changed. Saved queues changing
    /// announce themselves.
    pub(crate) fn album_resume_live_changed(&mut self) {
        if self.playing_album().is_some() {
            self.emit_album_resumes();
        }
    }
}
