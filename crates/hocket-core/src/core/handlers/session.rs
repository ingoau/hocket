//! Session: the Connect engine owns the document; every queue mutation is a
//! `SessionOp` submitted through it. The actor computes the reducer's
//! effects for its own ops (same reducer, same document), acts on them once
//! the engine reports `DocumentChanged`, and diffs documents for changes that
//! arrive from peers.

use std::collections::{HashMap, HashSet};

use crate::actions::{Resolver, StateView};
use crate::api::*;
use crate::connect::engine::{
    DocChange, Engine, EngineConfig, Input, Output, PersistedConnectState,
};
use crate::connect::session_adapter::RealReducer;
use crate::connect::wire::{SessionOp, TransportCommand};
use crate::core::actor::{Actor, AUTOPLAY_BATCH};
use crate::core::state::SavedPosition;
use crate::session::reducer::{
    derive_range, derive_window, reduce, QueueOp, ReduceCtx, QUEUE_VIEW_AFTER, QUEUE_VIEW_BEFORE,
};
use crate::session::{saved, Effect};
use crate::undo::{SessionUndo, UndoAction, UndoTier};

/// Resolver over the mirror for the action registry.
pub(crate) struct DbResolver<'a> {
    pub actor: &'a Actor,
}

impl Resolver for DbResolver<'_> {
    fn track_for_key(&self, key: &QueueKey) -> Option<TrackRef> {
        let doc = self.actor.engine.as_ref()?.document();
        doc.history
            .iter()
            .chain(doc.current.iter())
            .chain(doc.upcoming.iter())
            .find(|i| &i.key == key)
            .map(|i| i.track.clone())
    }

    fn track_ref(&self, id: &TrackId, fallback: &str) -> TrackRef {
        self.actor.ref_for_id(id, fallback)
    }

    fn source_of(&self, kind: &ContextKind) -> Option<SourceId> {
        self.actor.source_of_context(kind)
    }

    fn is_upcoming(&self, key: &QueueKey) -> bool {
        let Some(e) = self.actor.engine.as_ref() else {
            return false;
        };
        let doc = e.document();
        doc.upcoming.iter().any(|i| &i.key == key)
    }

    fn context_tracks(&self, server_id: &str, kind: &ContextKind) -> Vec<TrackRef> {
        self.actor.resolve_context_tracks(server_id, kind)
    }

    fn context_label(&self, server_id: &str, kind: &ContextKind) -> String {
        self.actor.context_label(server_id, kind)
    }
}

// A skip or natural advance moves the pointer without creating a history
// entry. Preserve that movement when the restored list still has the song.
fn keep_playback_pointer(doc: &mut SessionDocument, live: &SessionDocument) {
    let Some(key) = live.current.as_ref().map(|item| &item.key) else {
        return;
    };
    if doc.current.as_ref().is_some_and(|item| &item.key == key) {
        return;
    }
    let Some(index) = doc
        .history
        .iter()
        .chain(&doc.current)
        .chain(&doc.upcoming)
        .position(|item| &item.key == key)
    else {
        return;
    };
    doc.history.extend(doc.current.take());
    doc.history.append(&mut doc.upcoming);
    doc.upcoming = doc.history.split_off(index + 1);
    doc.current = doc.history.pop();
}

impl Actor {
    // -- session setup ----------------------------------------------------------

    /// Open (or create) the session for the account's scope and build the
    /// Connect engine around it.
    pub(crate) fn open_session(&mut self) {
        self.flush_persistence(true);
        let scope = self.session_scope();
        let doc = match self.db.saved_state_get_raw(&format!("session:{scope}")) {
            Ok(Some(json)) => match crate::session::load(&json) {
                Ok(d) if crate::session::validate(&d).is_ok() && d.scope == scope => d,
                Ok(_) => {
                    self.log("warn", "stored session document invalid; starting fresh");
                    crate::session::new_document(&scope, crate::util::new_id(), self.now())
                }
                Err(e) => {
                    self.log("warn", format!("session document unreadable: {e}"));
                    crate::session::new_document(&scope, crate::util::new_id(), self.now())
                }
            },
            _ => crate::session::new_document(&scope, crate::util::new_id(), self.now()),
        };
        self.undo = self
            .db
            .saved_state_get::<(String, crate::undo::UndoStack)>(&format!("undo:{scope}"))
            .ok()
            .flatten()
            .filter(|(session, stack)| {
                session == &doc.session_id && stack.belongs_to(&self.cfg.device_id)
            })
            .map(|(_, stack)| stack)
            .unwrap_or_else(|| {
                crate::undo::UndoStack::new(
                    self.cfg.device_id.clone(),
                    crate::undo::DEFAULT_MAX_BYTES,
                )
            });
        self.undo_dirty = false;
        let persisted = self
            .db
            .saved_state_get::<PersistedConnectState>(&format!("connect:{scope}"))
            .ok()
            .flatten();
        let (sync_base, known_scrobbled) = match persisted {
            Some(s) => (s.sync_base, s.known_scrobbled),
            None => (None, vec![]),
        };
        let device = DeviceInfo {
            id: self.cfg.device_id.clone(),
            name: self.cfg.device_name.clone(),
            platform: self.cfg.platform,
            app_version: self.cfg.app_version.clone(),
            playing: false,
            ready: false,
            last_seen: self.now(),
            is_self: true,
        };
        let mut cfg = EngineConfig::new(device, scope.clone());
        // Rooms admit devices of this account only (connect/mod.rs rule 7).
        cfg.auth = self.connect_auth();
        cfg.allow_insecure_coordinator = self
            .settings
            .get_bool(crate::settings::keys::CONNECT_ALLOW_INSECURE_COORDINATOR);
        cfg.coordinator_url = self
            .settings
            .get_string(crate::settings::keys::CONNECT_COORDINATOR_URL);
        cfg.lan_enabled = self
            .settings
            .get_bool(crate::settings::keys::CONNECT_LAN_DISCOVERY)
            && self.cfg.coordinator_listen.is_none();
        cfg.slow_sync = self.battery_saver.has(crate::api::SaverFeature::SlowSync);
        cfg.network_online = !self.is_offline();
        let reducer = self
            .reducer_override
            .clone()
            .unwrap_or_else(RealReducer::shared);
        let mut engine = Engine::new(cfg, self.clock.clone(), reducer, doc.clone(), sync_base);
        // The scrobble dedupe log survives restarts (review connect #16).
        engine.restore_known_scrobbled(known_scrobbled);
        engine.continue_connect_ids(self.connect_ids_used);
        self.last_saved_queues = doc.saved_queues.clone();
        self.last_saved_deletions = doc.saved_queue_deletions.clone();
        self.last_doc = Some(doc.clone());
        self.engine = Some(engine);
        self.scope = Some(scope.clone());
        // Saved queues and synced settings ride the engine's LWW sets.
        if !doc.saved_queues.is_empty() || doc.saved_queue_deletions != Default::default() {
            self.engine_input(Input::SavedQueuesChanged {
                queues: doc.saved_queues.clone(),
                deletions: doc.saved_queue_deletions.clone(),
            });
        }
        // Defaults standing in for an unreadable settings document are never
        // broadcast: they would win last-write-wins on every other device.
        if self.settings_corrupt.is_none() {
            for s in self.settings.synced_settings() {
                self.engine_input(Input::SettingChanged(s));
            }
        }
        // Peers already seen (a reopened session's engine starts blind).
        let adverts: Vec<_> = self.lan_adverts.values().cloned().collect();
        for a in adverts {
            self.engine_input(Input::PeerDiscovered(a));
        }
        self.load_stash();
        // Restore the resume point: the last known item and position, dormant
        // (never auto-resume on start).
        if let Ok(Some(pos)) = self
            .db
            .saved_state_get::<SavedPosition>(&format!("position:{scope}"))
        {
            if let (Some(key), Some(cur)) = (pos.key, doc.current.as_ref()) {
                if key == cur.key {
                    self.playback.restore_position = Some((key, pos.position_ms));
                    self.playback.position_ms = pos.position_ms;
                }
            }
        }
        if let Some(cur) = doc.current.as_ref() {
            self.playback.doc_key = Some(cur.key.clone());
            self.playback.track = self.track_or_bare(&cur.track);
        }
        // Plays still waiting for a scrobble verdict when the app stopped.
        self.resume_pending_scrobbles(&scope);
        self.resume_undo = None;
        self.emit(Event::UndoChanged {
            state: self.undo.state(),
        });
        // Albums resume from this session's saved queues (a rescope opens another's).
        self.emit_album_resumes();
    }

    // -- engine plumbing ----------------------------------------------------------

    /// Feed the engine and act on its outputs, including inputs the
    /// reactions queue.
    pub(crate) fn engine_input(&mut self, input: Input) {
        self.queued_inputs.push_back(input);
        let base_before = self.engine.as_ref().and_then(|e| e.sync_base().cloned());
        let mut guard = 0;
        while let Some(input) = self.queued_inputs.pop_front() {
            let outs = match &mut self.engine {
                Some(e) => e.handle(input),
                None => return,
            };
            for o in outs {
                self.react(o);
            }
            guard += 1;
            if guard > 10_000 {
                self.log("error", "engine reaction loop did not converge");
                self.queued_inputs.clear();
                break;
            }
        }
        // An ack for our own op moves the sync point without changing the
        // document: save it too, or after a restart the next fast-forward
        // misses and ops made before rejoining are filed and replaced.
        if let Some(e) = &self.engine {
            if e.sync_base() != base_before.as_ref() {
                self.mark_doc_dirty();
            }
        }
    }

    pub(crate) fn queue_input(&mut self, input: Input) {
        self.queued_inputs.push_back(input);
    }

    pub(crate) fn doc(&self) -> Option<&SessionDocument> {
        self.engine.as_ref().map(|e| e.document())
    }

    pub(crate) fn owns_transport(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| e.owns_transport())
    }

    /// Submit a local op. Effects the reducer reports are acted on when the
    /// engine hands back the changed document.
    pub(crate) fn local_op(&mut self, op: SessionOp) -> bool {
        self.local_op_with(op, true)
    }

    /// [`Self::local_op`] for an op the core made up itself: one that no
    /// longer applies is dropped without telling the user.
    pub(crate) fn local_op_quiet(&mut self, op: SessionOp) -> bool {
        self.local_op_with(op, false)
    }

    fn local_op_with(&mut self, op: SessionOp, toast: bool) -> bool {
        if self.engine.is_none() {
            if toast {
                self.toast("Add a server first", None);
            }
            return false;
        }
        let is_replace = matches!(op, SessionOp::Replace { .. });
        let base_before = self.engine.as_ref().and_then(|e| e.sync_base().cloned());
        let (outs, effects) = match &mut self.engine {
            Some(e) => {
                let outs = e.handle(Input::LocalOp { op });
                let effects = e.take_local_effects();
                (outs, effects)
            }
            None => return false,
        };
        if effects.is_none() && !is_replace {
            if toast {
                self.toast("That doesn't apply right now", None);
            }
            return false;
        }
        let ended = effects.as_ref().is_some_and(|fx| {
            fx.iter()
                .any(|e| matches!(e, Effect::Stopped | Effect::NeedsAutoplay))
        });
        self.pending_effects = effects;
        for o in outs {
            self.react(o);
        }
        self.pending_effects = None;
        // Drain any follow-up inputs queued while reacting to the op.
        if !self.queued_inputs.is_empty() {
            let mut guard = 0;
            while let Some(input) = self.queued_inputs.pop_front() {
                let outs = match &mut self.engine {
                    Some(e) => e.handle(input),
                    None => break,
                };
                for o in outs {
                    self.react(o);
                }
                guard += 1;
                if guard > 10_000 {
                    self.log("error", "engine reaction loop did not converge");
                    self.queued_inputs.clear();
                    break;
                }
            }
        }
        if let Some(e) = &self.engine {
            if e.sync_base() != base_before.as_ref() {
                self.mark_doc_dirty();
            }
        }
        // Ending the queue often leaves the document where it was (the last track stays
        // current), so no document change says the playing album is finished.
        if ended {
            self.album_resume_live_changed();
        }
        true
    }

    /// A local-only reducer op (one the wire does not carry): reduced here
    /// against the engine's document and submitted as a whole-document
    /// `Replace`, which every peer, older builds included, adopts. Not
    /// undoable on its own. `false` when it did not apply or changed nothing.
    pub(crate) fn local_reduced_op(&mut self, op: QueueOp, keep: impl Fn(&Effect) -> bool) -> bool {
        let Some(engine) = &self.engine else {
            return false;
        };
        let before = engine.document().clone();
        let ctx = ReduceCtx {
            now: engine.now_session_ms(),
            position_ms: self.playback.position_now(self.now()),
            entropy: self.entropy.as_ref(),
        };
        let (document, effects) = match reduce(&before, op, &ctx) {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(target: "hocket_core", "local op not applicable: {e}");
                return false;
            }
        };
        if crate::connect::same_session_state(&before, &document) {
            return false;
        }
        self.pending_effects = Some(effects.into_iter().filter(|e| keep(e)).collect());
        self.engine_input(Input::LocalOp {
            op: SessionOp::Replace {
                document,
                start_position_ms: 0,
            },
        });
        self.pending_effects = None;
        true
    }

    /// Back online: items skipped only because this device was offline
    /// play again (a real load failure keeps its mark). Synced to peers; no
    /// undo entry, and an undo that restores the marks is cleared again.
    pub(crate) fn clear_offline_skips(&mut self) {
        self.run_offline_clear(true);
    }

    /// The clear is a whole-document `Replace`, which a remote room refuses
    /// as stale when a peer's op landed first; `retry` arms one more run
    /// against the room's document (see [`Actor::on_offline_clear_refused`]).
    pub(crate) fn run_offline_clear(&mut self, retry: bool) {
        self.cache.offline_clear_sent = None;
        if self.is_offline() {
            return;
        }
        let marks = self
            .doc()
            .map(crate::session::offline_skipped)
            .unwrap_or_default();
        if !marks.is_empty() && self.local_reduced_op(QueueOp::ClearOfflineSkips, |_| true) {
            self.cache.offline_skips = 0;
            self.cache.offline_notice = false;
            let awaiting_room = self.engine.as_ref().is_some_and(|e| e.pending_count() > 0);
            if retry && awaiting_room {
                self.cache.offline_clear_sent = Some(marks);
            }
        }
    }

    /// A remote change or rollback arrived while a clear awaited the
    /// room's verdict. Marks it cleared still standing mean the room took
    /// another op instead (ours was refused as stale, or abandoned): clear
    /// again, once, on the next turn of the loop. Marks it never saw (a
    /// peer skipping offline since) are left alone.
    fn on_offline_clear_refused(&mut self, document: &SessionDocument) {
        let Some(sent) = self.cache.offline_clear_sent.take() else {
            return;
        };
        if !crate::session::offline_skipped(document).is_disjoint(&sent) {
            let _ = self.tx.send(crate::core::ActorMsg::Internal(
                crate::core::Internal::RetryOfflineClear,
            ));
        }
    }

    /// The saved queues the UIs show: pinned ones and as many recent
    /// unpinned ones as the `queue.savedCap` setting says (the document
    /// keeps up to the protocol's [`saved::MAX_CAP`]).
    pub(crate) fn visible_saved_queues(&self) -> Vec<SavedQueue> {
        self.doc()
            .map(|d| self.visible_of(&d.saved_queues))
            .unwrap_or_default()
    }

    pub(crate) fn visible_of(&self, list: &[SavedQueue]) -> Vec<SavedQueue> {
        let cap = self
            .settings
            .get_i64(crate::settings::keys::QUEUE_SAVED_CAP)
            .clamp(0, i64::from(saved::MAX_CAP)) as u32;
        saved::visible(list, cap)
    }

    pub(crate) fn visible_count(&self, list: &[SavedQueue]) -> usize {
        let cap = self
            .settings
            .get_i64(crate::settings::keys::QUEUE_SAVED_CAP)
            .clamp(0, i64::from(saved::MAX_CAP)) as u32;
        saved::visible_count(list, cap)
    }

    /// A public queue command: undo snapshot around the op.
    pub(crate) fn queue_command(&mut self, cmd: Command) {
        let Some(mut op) = SessionOp::from_command(&cmd) else {
            return;
        };
        // Whether Play Next starts or joins the "Next in queue" group is the
        // Queue section setting's call, made here so every replica agrees.
        if let SessionOp::PlayNext { queued, .. } = &mut op {
            *queued = self.settings.get_bool(crate::settings::keys::QUEUE_SECTION);
        }
        if matches!(op, SessionOp::Next | SessionOp::Previous) {
            self.playback.want_playing = true;
            self.skip_op = true;
            self.local_op(op);
            self.skip_op = false;
            return;
        }
        let label = command_label(&cmd);
        self.undoable_op(op, &label, command_kind(&cmd));
    }

    /// The current item's position, for an undo snapshot. While another device
    /// plays, this one has nothing loaded and its own position is stale: use
    /// that device's last report for this item, or the start when it hasn't
    /// reported one (it just moved on) or it ran past the end (a lapsed player).
    /// Otherwise the local one, which also holds a dormant resume point.
    fn position_for_undo(&self) -> Ms {
        if let Some(e) = self
            .engine
            .as_ref()
            .filter(|e| !e.owns_transport() && e.remote_owner().is_some())
        {
            let pos = e.remote_position_for_current().unwrap_or(0);
            let duration = self.playback.duration_ms();
            return if duration > 0 && pos >= duration {
                0
            } else {
                pos
            };
        }
        self.playback.position_now(self.now())
    }

    pub(crate) fn undoable_op(&mut self, mut op: SessionOp, label: &str, kind: &str) {
        let Some(mut before) = self.doc().cloned() else {
            self.toast("Add a server first", None);
            return;
        };
        // A queue that has played out isn't kept when something replaces it: this device
        // knows how far in it is, so it decides for every replica.
        if op.replaces_context() {
            op.set_outgoing_finished(self.live_queue_finished());
        }
        let before_revision = before.revision;
        // Undo of an accidental replacement lands on the outgoing track at
        // the position it was at. `same_session_state` ignores transport, so
        // mutating `before` in place avoids a second full document clone.
        before.transport.position.position_ms = self.position_for_undo();
        before.transport.position.is_playing = self.transport_state().position.is_playing;
        if matches!(
            op,
            SessionOp::PlayContext { .. }
                | SessionOp::PlayTracks { .. }
                | SessionOp::JumpToQueueItem { .. }
                | SessionOp::RestoreSavedQueue { .. }
        ) {
            self.playback.want_playing = true;
        }
        if !self.local_op(op) {
            return;
        }
        let Some(after_ref) = self.doc() else {
            return;
        };
        if crate::connect::same_session_state(&before, after_ref) {
            return;
        }
        let mut after = after_ref.clone();
        if crate::undo::replaces_queue(kind) {
            after.transport.position.is_playing = after.current.is_some()
                && (kind != "clearQueue" || before.transport.position.is_playing);
        }
        let now = self.now();
        let id = self.undo.push(
            Box::new(SessionUndo::new(kind, label, before.clone(), after)),
            self.selection.clone(),
            now,
        );
        if let Some(entry) = self.undo.entries().get(&id).cloned() {
            self.queue_input(Input::UndoEntryCreated {
                entry,
                before_revision,
                before: Some(before),
            });
            self.engine_input(Input::Tick);
        }
        self.undo_changed();
    }

    // -- engine outputs ---------------------------------------------------------

    pub(crate) fn react(&mut self, o: Output) {
        match o {
            Output::WireOut { peer, msg } => {
                if let Some(tx) = self.conns.get(&peer) {
                    let _ = tx.send(msg);
                }
            }
            Output::Connect {
                attempt_id,
                candidates,
            } => self.io_connect(attempt_id, candidates),
            Output::Disconnect { peer } => {
                self.conns.remove(&peer);
            }
            Output::StartListener => self.io_start_listener(),
            Output::StopListener => self.io_stop_listener(),
            Output::Advertise(a) => self.io_advertise(a),
            Output::DocumentChanged {
                document,
                cause,
                start_position_ms,
            } => self.on_document_changed(document, cause, start_position_ms),
            Output::TransportChanged { .. } => {
                self.emit_transport();
                // Another device paused or seeked the playing album: where it would resume moved.
                let paused_elsewhere = self
                    .engine
                    .as_ref()
                    .is_some_and(|e| !e.owns_transport() && !e.transport().position.is_playing);
                if paused_elsewhere {
                    self.album_resume_live_changed();
                }
            }
            Output::LeaseChanged {
                owns,
                detached,
                lease,
            } => self.on_lease_changed(owns, detached, lease),
            Output::ConnectionChanged(state) => self.emit(Event::ConnectionChanged { state }),
            Output::DevicesChanged(devices) => self.emit_devices(devices),
            Output::LoginRejected { message } => self.on_coordinator_login_rejected(message),
            Output::PickerChanged { open, targets } => {
                self.picker_open = open;
                self.picker_targets = targets.clone();
                self.emit(Event::HandoffPickerChanged { open, targets });
            }
            Output::HeadphonePull {
                from,
                from_name,
                was_playing,
            } => {
                // A handoff always lands playing, so moving a paused play back
                // would start it out loud on a device whose headphones left:
                // Undo only when it was playing there.
                let undo = was_playing
                    .then(|| ("Undo".to_string(), Command::HandoffTo { device_id: from }));
                self.toast(format!("Moved from {from_name}"), undo);
            }
            Output::ResumeOffer(draft) => {
                self.resume_offer = draft.map(|d| ResumeOffer {
                    device_name: d.device_name,
                    track: self.summary_or_bare(&d.track_id),
                    position_ms: d.position_ms,
                    last_seen: d.last_seen,
                });
                self.emit(Event::ResumeOfferChanged {
                    offer: self.resume_offer.clone(),
                });
            }
            Output::FilePreviousStateAsSavedQueue { document, reason } => {
                self.log(
                    "info",
                    format!("filing diverged state as a saved queue: {reason}"),
                );
                let now = self.now();
                let position = document.transport.position.position_ms;
                if let Some(mut sq) =
                    saved::snapshot(&document, position, now, crate::util::new_id())
                {
                    sq.updated_at = self.session_now();
                    sq.label = format!("{} (from {})", sq.label, self.cfg.device_name);
                    sq.cover_art = self.context_cover(&sq.context);
                    self.local_op(SessionOp::MergeSavedQueues {
                        remote: vec![sq],
                        deletions: Default::default(),
                    });
                }
            }
            Output::PreBuffer {
                key,
                track_id,
                position_ms,
            } => self.pre_buffer(key, track_id, position_ms),
            Output::DiscardPreBuffer => {
                if let Err(e) = self.backend.discard_pre_buffer() {
                    self.log("debug", format!("discard_pre_buffer: {e}"));
                }
            }
            Output::TakeTransport {
                key,
                track_id,
                position_ms,
                played_ms,
                started_at,
                scrobbled,
                play,
            } => self.take_transport(
                key,
                track_id,
                position_ms,
                played_ms,
                started_at,
                scrobbled,
                play,
            ),
            Output::ReleaseTransport => self.release_transport(),
            Output::TransportCommand(cmd) => self.apply_transport_command(cmd),
            Output::Prime { track_id } => self.prime_here(track_id),
            Output::Scrobble {
                track_id,
                started_at,
                allowed,
            } => self.on_scrobble_verdict(track_id, started_at, allowed),
            Output::SavedQueuesMerged { queues, deletions } => {
                let (ours, buried) = self
                    .doc()
                    .map(|d| (d.saved_queues.clone(), d.saved_queue_deletions.clone()))
                    .unwrap_or_default();
                if !same_saved_set(&ours, &queues) || buried != deletions {
                    self.local_op(SessionOp::MergeSavedQueues {
                        remote: queues,
                        deletions,
                    });
                }
            }
            Output::SettingsMerged(list) => self.on_settings_merged(list),
            Output::StashMerged(list) => self.on_stash_merged(list),
            Output::UndoEntryReceived {
                entry,
                before_revision: _,
                before,
            } => {
                let after = self.doc().cloned();
                if let (Some(before), Some(after)) = (before, after) {
                    let now = self.now();
                    self.undo.push_from(
                        Box::new(SessionUndo::new("peer", entry.label.clone(), before, after)),
                        ActionTarget::None,
                        now,
                        entry.device_id,
                    );
                    self.undo_changed();
                }
            }
            Output::LibraryEditReceived {
                from,
                items,
                playlists,
            } => self.on_library_edit_received(from, items, playlists),
            Output::PlaysSyncReady => self.on_plays_sync_ready(),
            Output::PlaysPushed {
                batch,
                log_id,
                prev_seq,
                last_seq,
            } => self.on_plays_pushed(batch, log_id, prev_seq, last_seq),
            Output::PlaysReceived {
                log_id,
                after,
                plays,
            } => self.on_plays_received(log_id, after, plays),
            Output::DiagnosticsRequested { request_id, from } => {
                self.on_diagnostics_requested(request_id, from)
            }
            Output::DiagnosticsReply(part) => self.on_diagnostics_reply(part),
            Output::ReplicaChanged(_) => {}
            Output::AnalysisStore(available) => self.on_analysis_store(available),
            Output::AnalysisRecords(records) => self.on_analysis_records(records),
            Output::Log { level, message } => self.log(level, message),
        }
    }

    // -- document changes -------------------------------------------------------

    fn on_document_changed(
        &mut self,
        document: SessionDocument,
        cause: DocChange,
        start_position_ms: Ms,
    ) {
        if cause != DocChange::Local {
            self.on_offline_clear_refused(&document);
        }
        let old = self.last_doc.replace(document.clone());
        // A reconnect can adopt edits missed while offline, without receiving
        // their live shared undo entries. Never replay stale snapshots over them.
        if cause != DocChange::Local
            && old.as_ref().is_some_and(|d| {
                d.history != document.history
                    || d.current != document.current
                    || d.upcoming != document.upcoming
                    || d.context != document.context
                    || d.shuffle != document.shuffle
                    || d.repeat != document.repeat
                    || d.autoplay != document.autoplay
            })
            && self.undo.invalidate_queue()
        {
            self.undo_changed();
        }
        let effects = match cause {
            DocChange::Local => self.pending_effects.take().unwrap_or_default(),
            _ => vec![],
        };
        let old_key = old
            .as_ref()
            .and_then(|d| d.current.as_ref().map(|c| c.key.clone()));
        let mut new_key = document.current.as_ref().map(|c| c.key.clone());
        // The room's document can name the item playing here by another key
        // without anyone moving the queue: a room running another build keys
        // context items differently, so adopting its document (a resync, a
        // rollback after a reject) re-keys the current item. Same track, no
        // op asked for a change: keep playing it where it is.
        let rekeyed = matches!(cause, DocChange::Sync | DocChange::Rollback)
            && new_key != old_key
            && old_key.is_some()
            && self.playback.doc_key == old_key
            && old
                .as_ref()
                .and_then(|d| d.current.as_ref())
                .map(|c| &c.track)
                == document.current.as_ref().map(|c| &c.track);
        if rekeyed {
            tracing::debug!(target: "hocket::player", from = ?old_key, to = ?new_key, "the room re-keyed the current item: keeping it playing");
            if let Some((k, _)) = self.playback.restore_position.as_mut() {
                if Some(&*k) == old_key.as_ref() {
                    *k = new_key.clone().unwrap_or_default();
                }
            }
            self.playback.doc_key = new_key.clone();
            new_key = old_key.clone();
        }
        let owns = self.owns_transport();
        // As in `transport_command`: a lease naming this device that it does
        // not hold is no owner, and new music started here claims it.
        let nobody_owns = self
            .engine
            .as_ref()
            .map(|e| e.remote_owner().is_none())
            .unwrap_or(true);

        // The item to load, once the UI has the new state.
        let mut load: Option<(QueueItem, Ms, bool)> = None;
        let mut restart = false;
        let mut stopped = false;
        let mut needs_autoplay = false;
        let mut resolve: Option<QueueContext> = None;
        let mut restore_position: Option<Ms> = None;
        let mut skipped: Vec<QueueKey> = vec![];
        for fx in &effects {
            match fx {
                Effect::RestartCurrent => restart = true,
                Effect::Stopped => stopped = true,
                Effect::NeedsAutoplay => needs_autoplay = true,
                Effect::ResolveContext { context } => resolve = Some(context.clone()),
                Effect::PositionRestore { position_ms } => restore_position = Some(*position_ms),
                Effect::Skipped { key } => skipped.push(key.clone()),
                Effect::CurrentChanged { position_ms, .. } if *position_ms > 0 => {
                    restore_position = Some(*position_ms)
                }
                _ => {}
            }
        }
        // A remote `PlayTracks` carries its start time on the op. The document
        // does not, and a remote change has no reducer effects, so without
        // this the device that owns playback would load at the beginning.
        if restore_position.is_none() && start_position_ms > 0 {
            restore_position = Some(start_position_ms);
        }
        for key in skipped {
            let name = self.track_title_for_key(&document, &key);
            self.player_notice(
                PlayerNoticeCode::CouldNotPlaySkipped,
                format!("Couldn't play {name}, skipped"),
                Some(name),
            );
        }

        let key_changed = new_key != old_key;
        // A resume started on another device carries the position in the op. This device
        // applies that op with no local effects, so the position is handed across here.
        let remote_at = if cause == DocChange::Remote {
            self.engine.as_mut().and_then(|e| e.take_resume_load_ms())
        } else {
            None
        };
        // An album moving on (or starting, or giving way) changes where it would resume.
        let is_album = |d: Option<&SessionDocument>| {
            d.and_then(|d| d.context.as_ref())
                .and_then(crate::album_resume::album_of)
                .is_some()
        };
        let album_moved = (key_changed || stopped || needs_autoplay)
            && (is_album(old.as_ref()) || is_album(Some(&document)));

        if new_key != old_key {
            match document.current.clone() {
                Some(item) => {
                    let position = self
                        .playback
                        .restore_position
                        .take()
                        .filter(|(k, _)| *k == item.key)
                        .map(|(_, p)| p)
                        .or(restore_position)
                        .or(remote_at)
                        .unwrap_or(0);
                    if owns {
                        let keep_playing = match cause {
                            DocChange::Local => self
                                .playback
                                .restore_playing
                                .unwrap_or(self.playback.want_playing || self.playback.playing),
                            _ => self.playback.playing || self.playback.awaiting_transition,
                        };
                        load = Some((item, position, keep_playing));
                    } else if nobody_owns && cause == DocChange::Local && self.playback.want_playing
                    {
                        // Nobody is playing and the user pressed play here.
                        self.playback.doc_key = Some(item.key.clone());
                        self.playback.track = self.track_for_item(&item);
                        self.playback.restore_position = Some((item.key.clone(), position));
                        self.queue_input(Input::ClaimTransport { takeover: false });
                    } else {
                        // Another device plays. Show the position this change asked for
                        // (a resume). The device that holds playback loads it from the
                        // same op, so a seek from here would land on whatever it still
                        // had loaded.
                        self.render_only();
                        self.playback.doc_key = Some(item.key.clone());
                        self.playback.track = self.track_for_item(&item);
                        self.playback.position_ms = position;
                        self.playback.position_at = self.now();
                    }
                }
                None => {
                    self.unload();
                }
            }
        } else if restart && owns {
            self.restart_current();
        } else if stopped && owns {
            self.playback.want_playing = false;
            self.set_playing(false);
        }
        if document.current.is_some() && (new_key == old_key) && owns && self.playback.loaded {
            // Queue edits around the current item: keep the gapless preload right.
            self.refresh_next();
        }
        if rekeyed {
            // Tell the room (and the saved position) the key it knows.
            self.stamp();
            self.save_position();
        }
        // A restored context resolves its tracks with a nested op once this
        // document's bookkeeping is done (below), so it is persisted and
        // announced even when that op does not apply.
        let resolve_tracks = resolve
            .map(|context| self.resolve_context_tracks(&context.source, &context.kind))
            .filter(|tracks| !tracks.is_empty());
        self.cancel_stale_autoplay(&document);
        if needs_autoplay && owns && resolve_tracks.is_none() {
            self.autoplay_advance = true;
            self.autoplay_prefetched = document.current.as_ref().map(|c| c.key.clone());
            if self.autoplay.is_some() {
                self.request_autoplay();
            }
            // Else a batch fetched ahead is in flight: it plays when it lands.
        } else if owns && resolve_tracks.is_none() {
            self.prefetch_autoplay(&document);
        }
        // Saved queues ride the engine's LWW set too.
        let queues_changed = !same_saved_set(&document.saved_queues, &self.last_saved_queues);
        let deletions_changed = document.saved_queue_deletions != self.last_saved_deletions;
        if queues_changed {
            self.last_saved_queues = document.saved_queues.clone();
            self.emit(Event::SavedQueuesChanged {
                queues: self.visible_of(&document.saved_queues),
            });
        }
        if deletions_changed {
            self.last_saved_deletions = document.saved_queue_deletions.clone();
        }
        if queues_changed || deletions_changed {
            let (engine_queues, engine_deletions) = self
                .engine
                .as_ref()
                .map(|e| (e.saved_queues().to_vec(), e.saved_queue_deletions().clone()))
                .unwrap_or_default();
            if !same_saved_set(&engine_queues, &document.saved_queues)
                || engine_deletions != document.saved_queue_deletions
            {
                self.queue_input(Input::SavedQueuesChanged {
                    queues: document.saved_queues.clone(),
                    deletions: document.saved_queue_deletions.clone(),
                });
            }
        }
        self.mark_doc_dirty();
        // What the UIs render goes out before the backend is touched.
        self.emit(Event::SessionChanged { document });
        self.emit_queue_with(load.is_none());
        if let Some((item, position, play)) = load {
            // A skip soon after another is part of a burst: only the item
            // it lands on is loaded (see `defer_load`). A peer's queue jump
            // counts too; an item ending never does (that is a local
            // `TrackEnded`, and it must stay gapless).
            let skip = match cause {
                DocChange::Local => self.skip_op,
                DocChange::Remote => true,
                _ => false,
            };
            let now = self.now();
            let in_burst = skip
                && position == 0
                && (self.playback.pending_load.is_some()
                    || self
                        .last_skip_at
                        .is_some_and(|t| now - t < crate::core::actor::SKIP_SETTLE_MS));
            if skip {
                self.last_skip_at = Some(now);
            }
            if in_burst {
                self.defer_load(&item, position, play);
                self.emit_media_session();
            } else {
                self.load_item(&item, position, play, None);
                // `load_item` emits transport + media session on normal load;
                // only emit here when it bailed early (e.g. unavailable offline).
                if !self.playback.loaded {
                    self.emit_media_session();
                }
            }
        }
        if queues_changed || album_moved {
            self.emit_album_resumes();
        }
        if let Some(tracks) = resolve_tracks {
            self.local_op(SessionOp::SetContextTracks { tracks });
        }
        self.post_order_for_mix();
    }

    pub(crate) fn emit_queue(&mut self) {
        self.emit_queue_with(true);
    }

    /// `media_session: false` when the caller emits it itself, after the
    /// playback state it carries has caught up.
    fn emit_queue_with(&mut self, media_session: bool) {
        self.mark_prefetch_check();
        let queue = self.queue_view();
        self.emit(Event::NowPlayingChanged {
            entry: queue.current.clone(),
        });
        self.lyrics_for_now_playing(&queue);
        self.emit(Event::QueueChanged { queue });
        if media_session {
            self.emit_media_session();
        }
    }

    /// Ask the autoplay chain for a batch; `AppendAutoplay` + `Next` follow.
    /// Fetch autoplay while the last item plays rather than once it has
    /// ended, so its first pick can be preloaded for a gapless start (#13).
    fn prefetch_autoplay(&mut self, doc: &SessionDocument) {
        let Some(current) = doc.current.as_ref() else {
            return;
        };
        let last = doc.autoplay
            && doc.repeat == RepeatMode::Off
            && self.playback.loaded
            && doc.upcoming.is_empty();
        if !last
            || self.autoplay.is_none()
            || self.autoplay_prefetched.as_ref() == Some(&current.key)
        {
            return;
        }
        self.autoplay_prefetched = Some(current.key.clone());
        self.autoplay_advance = false;
        self.request_autoplay();
    }

    pub(crate) fn request_autoplay(&mut self) {
        let Some(engine) = self.autoplay.take() else {
            self.autoplay_wanted = true;
            return;
        };
        let Some(doc) = self.doc().cloned() else {
            self.autoplay = Some(engine);
            return;
        };
        // Autoplay stays within one account: the seed's (what plays now).
        let seed_source = doc
            .current
            .as_ref()
            .map(|c| c.track.source.clone())
            .or_else(|| self.scope_account())
            .unwrap_or_default();
        let api = self.subsonic_for(&seed_source);
        let Some(provider) = self.provider_for(&seed_source) else {
            self.autoplay = Some(engine);
            return;
        };
        self.autoplay_wanted = false;
        self.autoplay_generation += 1;
        let generation = self.autoplay_generation;
        let mut recent_ids: Vec<TrackRef> = vec![];
        if let Some(c) = &doc.current {
            recent_ids.push(c.track.clone());
        }
        recent_ids.extend(doc.history.iter().rev().map(|i| i.track.clone()));
        let recent: Vec<TrackSummary> = recent_ids
            .iter()
            .take(20)
            .map(|id| self.summary_or_bare(id))
            .collect();
        let mut exclude: Vec<TrackRef> = doc
            .context
            .as_ref()
            .map(|c| c.tracks.clone())
            .unwrap_or_default();
        exclude.extend(doc.upcoming.iter().map(|i| i.track.clone()));
        exclude.extend(recent_ids);
        // Picks come from the seed's account: only its ids can collide.
        let exclude: Vec<TrackId> = exclude
            .into_iter()
            .filter(|t| t.source == seed_source)
            .map(|t| t.id)
            .collect();
        let seeds = crate::autoplay::SeedInput {
            recent,
            context: doc
                .context
                .as_ref()
                .map(|c| crate::autoplay::ContextClass::of(&c.kind)),
            exclude,
        };
        if self.is_offline() {
            // Offline: pick from what plays without a network.
            let picks = self.offline_autoplay_picks(
                &seeds,
                &engine.exclusion_ids(),
                AUTOPLAY_BATCH as usize,
            );
            let _ = self.tx.send(crate::core::ActorMsg::Internal(
                crate::core::Internal::Autoplay {
                    engine,
                    picks,
                    generation,
                    offline_top_up: None,
                },
            ));
            return;
        }
        let source = crate::core::handlers::library::DbAutoplaySource {
            api,
            provider,
            // Logged out meanwhile: what it fetches writes nothing.
            db: self.db.account_scoped(),
            server_id: seed_source,
            now: self.now(),
            filters: self.filters(),
        };
        let tx = self.tx.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        self.autoplay_inflight =
            Some((cancel.clone(), doc.current.as_ref().map(|c| c.key.clone())));
        self.spawn(async move {
            let mut engine = engine;
            // Cancelled (the queue moved on): the engine comes back with
            // nothing, under a generation that is no longer current.
            let batch = tokio::select! {
                batch = engine.next_batch(&source, &seeds, AUTOPLAY_BATCH) => batch,
                _ = cancel.cancelled() => Default::default(),
            };
            // Unreachable: top up from what plays offline. Only slow: keep
            // what came, unless nothing did.
            let top_up = batch.unreachable || (batch.timed_out && batch.picks.is_empty());
            let _ = tx.send(crate::core::ActorMsg::Internal(
                crate::core::Internal::Autoplay {
                    engine,
                    picks: batch.picks,
                    generation,
                    offline_top_up: top_up.then_some(seeds),
                },
            ));
        });
    }

    /// The batch in flight was asked for another item than the one now
    /// current (or autoplay went off): stop it rather than let it run to
    /// the end and be dropped. The engine comes back (`on_autoplay_picks`)
    /// and asks again for where the queue is, if it needs to.
    fn cancel_stale_autoplay(&mut self, doc: &SessionDocument) {
        let current = doc.current.as_ref().map(|c| &c.key);
        let stale = self
            .autoplay_inflight
            .as_ref()
            .is_some_and(|(_, asked_at)| !doc.autoplay || asked_at.as_ref() != current);
        if !stale {
            return;
        }
        if let Some((cancel, _)) = self.autoplay_inflight.take() {
            cancel.cancel();
        }
        self.autoplay_generation += 1;
        self.autoplay_advance = false;
        self.autoplay_prefetched = None;
    }

    pub(crate) fn on_autoplay_picks(
        &mut self,
        engine: Box<crate::autoplay::AutoplayEngine>,
        mut picks: Vec<crate::autoplay::AutoplayPick>,
        generation: u32,
        offline_top_up: Option<crate::autoplay::SeedInput>,
    ) {
        if let Some(seeds) = offline_top_up.filter(|_| generation == self.autoplay_generation) {
            // The server could not be reached: fill the rest of the batch
            // from what plays without it, as when offline.
            let short = (AUTOPLAY_BATCH as usize).saturating_sub(picks.len());
            if short > 0 {
                let extra = self.offline_autoplay_picks(&seeds, &engine.exclusion_ids(), short);
                for p in extra {
                    if !picks.iter().any(|q| q.track.id == p.track.id) {
                        picks.push(p);
                    }
                }
            }
        }
        self.autoplay = Some(engine);
        self.autoplay_inflight = None;
        if let Some(a) = &self.autoplay {
            let _ = self.db.saved_state_set(
                "autoplay:exclusion",
                &a.exclusion_ids(),
                self.clock.as_ref(),
            );
        }
        if generation != self.autoplay_generation {
            // Cancelled as stale: ask for where the queue is now. The queue
            // ran out meanwhile (`autoplay_advance`), or its last item may
            // want a batch fetched ahead.
            if self.autoplay_advance && self.owns_transport() {
                self.request_autoplay();
            } else if let Some(doc) = self.doc().cloned().filter(|_| self.owns_transport()) {
                self.prefetch_autoplay(&doc);
            }
            return;
        }
        // Played as soon as it lands only when the queue ran out for it;
        // a batch fetched ahead joins the queue behind the playing item.
        let advance = std::mem::take(&mut self.autoplay_advance);
        // The batch was asked for while `autoplay_prefetched` was current, at
        // the end of the queue or ahead of it. The queue may have moved on
        // since (another album or song played, songs queued, autoplay or
        // Repeat All toggled). Autoplay items go to Playing Next, so a batch
        // kept then would play ahead of the new queue, and the Next that
        // follows one asked for at the end would skip the new current song.
        // Dropped; the end of the queue asks again if it still needs to.
        let wanted = self.doc().is_some_and(|d| {
            d.current.as_ref().map(|c| &c.key) == self.autoplay_prefetched.as_ref()
                && (advance || (d.autoplay && d.repeat == RepeatMode::Off && d.upcoming.is_empty()))
        });
        if !wanted {
            // The engine is back: fetch ahead for whatever is last now.
            self.autoplay_prefetched = None;
            if let Some(doc) = self.doc().cloned().filter(|_| self.owns_transport()) {
                self.prefetch_autoplay(&doc);
            }
            return;
        }
        if picks.is_empty() {
            if !advance {
                // Fetched ahead: the end of the queue asks again, and says so.
                return;
            }
            self.player_notice(
                PlayerNoticeCode::AutoplayFoundNothing,
                "Autoplay found nothing to add",
                None,
            );
            return;
        }
        let items = picks
            .iter()
            .map(|p| crate::connect::wire::AutoplayOpItem {
                track_id: TrackRef::new(p.track.server_id.clone(), p.track.id.clone()),
                provider: p.provider,
                reason: p.reason.clone(),
                score: p.score,
            })
            .collect();
        // Cache the summaries so the queue view can show what the server sent.
        let tracks: Vec<Track> = picks
            .iter()
            .filter(|p| self.db.track(&p.track.id).ok().flatten().is_none())
            .map(|p| track_from_summary(&p.track))
            .collect();
        if !tracks.is_empty() {
            let changed = vec![None; tracks.len()];
            let _ = self.db.upsert_tracks(&tracks, &changed, 0);
        }
        let queue_ran_out = advance && self.doc().map(|d| d.upcoming.is_empty()).unwrap_or(false);
        self.local_op(SessionOp::AppendAutoplay { items });
        if queue_ran_out && self.owns_transport() {
            self.playback.want_playing = true;
            self.local_op(SessionOp::Next);
        }
        if self.autoplay_wanted {
            self.autoplay_wanted = false;
        }
    }

    // -- public queue commands ----------------------------------------------------

    pub(crate) fn play_context(&mut self, mut args: PlayContextArgs) {
        // An album, artist or playlist is its owner's: one named under a
        // source that doesn't hold it plays from the source that does.
        if let Some(owner) = self.owner_of_context(&args.context.source, &args.context.kind) {
            args.context.source = owner;
        }
        // A track named without a source is the context's account's.
        for t in args.context.tracks.iter_mut() {
            if t.source.is_empty() {
                t.source = args.context.source.clone();
            }
        }
        self.fix_refs(&mut args.context.tracks);
        if args.context.tracks.is_empty() && saved::is_id_referenced(&args.context.kind) {
            args.context.tracks =
                self.resolve_context_tracks(&args.context.source, &args.context.kind);
        }
        if args.context.label.is_empty() {
            args.context.label = self.context_label(&args.context.source, &args.context.kind);
        }
        if args.context.tracks.is_empty() {
            self.toast("Nothing to play", None);
            return;
        }
        // A shuffle with no chosen start over a list longer than the queue holds plays a random
        // sample of all of it (in list order; the reducer shuffles it), not the window at its top.
        if args.shuffle
            && args.start_index.is_none()
            && args.context.tracks.len() > crate::session::MAX_QUEUE_LEN
        {
            let seed = self.entropy.next_seed();
            let mut picked = crate::session::shuffle::seeded_order(seed, args.context.tracks.len());
            picked.truncate(crate::session::MAX_QUEUE_LEN);
            picked.sort_unstable();
            let tracks = std::mem::take(&mut args.context.tracks);
            args.context.tracks = picked
                .into_iter()
                .map(|i| tracks[i as usize].clone())
                .collect();
        }
        let label = format!("Play {}", args.context.label);
        self.undoable_op(
            SessionOp::PlayContext {
                args,
                outgoing_finished: false,
            },
            &label,
            "playContext",
        );
    }

    pub(crate) fn restore_saved_queue(&mut self, id: String) {
        let Some(doc) = self.doc() else { return };
        let Some(sq) = doc.saved_queues.iter().find(|q| q.id == id).cloned() else {
            self.toast("That saved queue is gone", None);
            return;
        };
        let tracks = if saved::needs_resolution(&sq) {
            let t = self.resolve_context_tracks(&sq.context.source, &sq.context.kind);
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        } else {
            None
        };
        let label = format!("Restore {}", sq.label);
        self.undoable_op(
            SessionOp::RestoreSavedQueue {
                id,
                tracks,
                outgoing_finished: false,
            },
            &label,
            "restoreSavedQueue",
        );
    }

    pub(crate) fn previous(&mut self) {
        // The track is loaded here, or another device plays it and the
        // room's position stamp says how far in it is. The same test as
        // `transport_command`, which drops the seek when there is no other
        // device to send it to.
        let position = if self.playback.loaded {
            Some(self.playback.position_now(self.now()))
        } else {
            self.engine
                .as_ref()
                .filter(|e| !e.owns_transport() && e.remote_owner().is_some())
                .map(|e| e.position_ms())
        };
        if position.is_some_and(crate::session::previous_should_restart) {
            // Previous after a few seconds restarts the track (Symfonium's behaviour).
            tracing::debug!(target: "hocket::player", ?position, "previous: restarting the track");
            if self.owns_transport() {
                self.seek_to(0);
            } else {
                self.transport_command(TransportCommand::SeekTo { position_ms: 0 });
            }
            return;
        }
        // The queue decides: back a track, or the top of this one at the start.
        tracing::debug!(target: "hocket::player", ?position, "previous: asking the queue");
        self.queue_command(Command::Previous);
    }

    pub(crate) fn touch(&mut self, target: ActionTarget) {
        if let ActionTarget::SavedQueue { id } = target {
            self.local_op(SessionOp::TouchSavedQueue { id });
        }
    }

    pub(crate) fn save_queue_as_playlist(&mut self, saved_queue_id: Option<String>, name: String) {
        let Some(doc) = self.doc().cloned() else {
            return;
        };
        let refs: Vec<TrackRef> = match saved_queue_id {
            Some(id) => {
                let Some(sq) = doc.saved_queues.iter().find(|q| q.id == id) else {
                    self.toast("That saved queue is gone", None);
                    return;
                };
                if crate::session::saved::needs_resolution(sq)
                    || (sq.history.is_empty() && sq.upcoming.is_empty())
                {
                    // Stored without its entries: the context's tracks are the list.
                    let mut tracks = sq.context.tracks.clone();
                    if tracks.is_empty() {
                        tracks = self.resolve_context_tracks(&sq.context.source, &sq.context.kind);
                    }
                    tracks
                } else {
                    sq.history
                        .iter()
                        .chain(sq.current.iter())
                        .chain(sq.upcoming.iter())
                        .map(|i| i.track.clone())
                        .collect()
                }
            }
            None => doc
                .history
                .iter()
                .chain(doc.current.iter())
                .chain(doc.upcoming.iter())
                .map(|i| i.track.clone())
                .collect(),
        };
        // On the account; songs from another source are refused.
        if refs.is_empty() {
            self.toast("Nothing to save", None);
            return;
        }
        self.create_playlist(name, refs);
    }

    // -- undo -------------------------------------------------------------------

    pub(crate) fn undo(&mut self) {
        let Some(result) = self.undo.undo() else {
            return;
        };
        self.perform_undo_action(result, false);
    }

    pub(crate) fn redo(&mut self) {
        let Some(result) = self.undo.redo() else {
            return;
        };
        self.perform_undo_action(result, true);
    }

    pub(crate) fn undo_to(&mut self, id: String) {
        while let Some(next) = self.undo.next_undo_through(&id) {
            if self.undo.pending {
                self.resume_undo = Some((next, id));
                break;
            }
            let Some(r) = self.undo.undo() else { break };
            self.perform_undo_action(r, false);
            if next == id {
                break;
            }
        }
    }

    fn perform_undo_action(&mut self, result: crate::undo::UndoResult, redo: bool) {
        let label = result.label.clone();
        match result.action {
            UndoAction::RestoreDocument(doc, own_deletions) => {
                let mut doc = *doc;
                if let Some(live) = self.doc() {
                    doc.scope.clone_from(&live.scope);
                    if result.preserve_pointer {
                        keep_playback_pointer(&mut doc, live);
                    }
                }
                // An undo's snapshot holds the outgoing track's position
                // (`undoable_op`). It travels on the op too, so the device that
                // plays (maybe not this one) resumes there. A redo's snapshot
                // holds no position of its own (the document's transport is
                // whatever it last adopted), so the redone track starts fresh.
                let start_position_ms = if redo {
                    0
                } else {
                    doc.transport.position.position_ms
                };
                if let (Some(cur), false) = (
                    &doc.current,
                    redo || self.doc().and_then(|d| d.current.as_ref()).map(|i| &i.key)
                        == doc.current.as_ref().map(|i| &i.key),
                ) {
                    self.playback.restore_position = Some((cur.key.clone(), start_position_ms));
                }
                self.playback.restore_playing = result
                    .replaces_queue
                    .then_some(doc.transport.position.is_playing);
                if let Some(live) = self.doc() {
                    doc.transport = live.transport.clone();
                    restore_saved_set(&mut doc, live, &own_deletions, redo, self.session_now());
                }
                self.playback.want_playing = self
                    .playback
                    .restore_playing
                    .unwrap_or(self.playback.playing);
                self.local_op(SessionOp::Replace {
                    document: doc,
                    start_position_ms,
                });
                self.playback.restore_playing = None;
                // A snapshot taken offline carries offline marks.
                self.clear_offline_skips();
            }
            UndoAction::Cas(mutations) => self.run_cas(&result.entry_id, &label, mutations, redo),
            UndoAction::Nothing => {}
        }
        self.selection = result.target;
        let verb = if redo { "Redid" } else { "Undid" };
        let action = if redo {
            ("Undo".to_string(), Command::Undo)
        } else {
            ("Redo".to_string(), Command::Redo)
        };
        if result.tier == UndoTier::SessionState {
            self.toast_for(
                format!("{verb} {label}"),
                Some(action),
                Some(result.entry_id.clone()),
            );
        }
        self.undo_changed();
    }

    pub(crate) fn restore_selection(&mut self) {
        if let Some(t) = self.undo.restore_selection() {
            self.selection = t;
            self.undo_changed();
        }
    }

    // -- views ------------------------------------------------------------------

    /// The queue view every change sends: a window of rows around the
    /// pointer (`QUEUE_VIEW_BEFORE` behind, `QUEUE_VIEW_AFTER` ahead) with
    /// exact totals, so a long history or context costs the same as a short one.
    pub(crate) fn queue_view(&self) -> QueueView {
        let Some(doc) = self.doc() else {
            return QueueView::default();
        };
        self.resolve_view(derive_window(doc, QUEUE_VIEW_BEFORE, QUEUE_VIEW_AFTER))
    }

    /// Rows `start..start + count` of the queue list (`Query::QueueRange`).
    pub(crate) fn queue_range_view(&self, start: u32, count: u32) -> QueueView {
        let Some(doc) = self.doc() else {
            return QueueView::default();
        };
        // One page at a time: a runaway count can't ask for the whole list.
        let count = (count as usize).min(QUEUE_VIEW_BEFORE + QUEUE_VIEW_AFTER + 1);
        self.resolve_view(derive_range(doc, start as usize, count))
    }

    fn resolve_view(&self, derived: crate::session::DerivedQueue) -> QueueView {
        let mut seen: HashSet<&TrackRef> = HashSet::new();
        let mut ids: Vec<TrackRef> = vec![];
        for i in derived
            .entries
            .iter()
            .map(|(i, _)| i)
            .chain(derived.current.iter())
            .chain(derived.wrap_next.iter())
            .chain(derived.previous.iter())
        {
            if seen.insert(&i.track) {
                ids.push(i.track.clone());
            }
        }
        let map = self.summaries(&ids);
        derived.into_view(|id| map.get(id).cloned().unwrap_or_else(|| bare_summary(id)))
    }

    /// The queue as far as the media session reads it (the current entry
    /// and the modes), without resolving every row: it is rebuilt on every
    /// position report and transport change.
    pub(crate) fn queue_head_view(&self) -> QueueView {
        let Some(doc) = self.doc() else {
            return QueueView::default();
        };
        let history_count = doc.history.len() as u32;
        QueueView {
            current: doc.current.as_ref().map(|item| QueueEntry {
                track: self.summary_or_bare(&item.track),
                item: item.clone(),
                in_group: false,
                autoplay: matches!(item.source, QueueSource::Autoplay { .. }),
            }),
            window_start: history_count,
            total: history_count + u32::from(doc.current.is_some()) + doc.upcoming.len() as u32,
            history_count,
            current_index: doc.current.as_ref().map(|_| history_count),
            group_count: if doc.current.is_some() {
                doc.upcoming.iter().take_while(|i| i.queued).count() as u32
            } else {
                0
            },
            total_upcoming: doc.upcoming.len() as u32,
            shuffle: doc.shuffle,
            repeat: doc.repeat,
            autoplay: doc.autoplay,
            ..QueueView::default()
        }
    }

    /// Summaries of `ids` from the mirror. The queue view resolves every
    /// item on each change (a Next on a long playlist): rows read once are
    /// kept until any track row changes, so only new ids hit the database.
    /// Ids the mirror lacks are absent (and asked for again next time).
    pub(crate) fn summaries(&self, ids: &[TrackRef]) -> HashMap<TrackRef, TrackSummary> {
        let mut map = HashMap::with_capacity(ids.len());
        if ids.is_empty() {
            return map;
        }
        let generation = self.db.tracks_generation();
        let mut missing: Vec<TrackRef> = vec![];
        {
            let mut cache = self.summary_cache.lock();
            if cache.generation != generation {
                match self.db.dirty_tracks_since(cache.generation, generation) {
                    Some(dirty) => {
                        for r in dirty {
                            cache.map.remove(&r);
                        }
                    }
                    None => cache.map.clear(),
                }
                cache.generation = generation;
            }
            for id in ids {
                match cache.map.get(id) {
                    Some(s) => {
                        map.insert(id.clone(), s.clone());
                    }
                    None => missing.push(id.clone()),
                }
            }
        }
        if missing.is_empty() {
            return map;
        }
        if let Ok(list) = self.reader.summaries_by_refs(&missing) {
            let mut cache = self.summary_cache.lock();
            // A row changed while we read: keep the answer, not the copy.
            let keep = cache.generation == generation;
            if keep && cache.map.len() + list.len() > crate::core::state::SummaryCache::CAP {
                cache.map.clear();
            }
            for s in list {
                let r = TrackRef::new(s.server_id.clone(), s.id.clone());
                if keep {
                    cache.map.insert(r.clone(), s.clone());
                }
                map.insert(r, s);
            }
        }
        map
    }

    pub(crate) fn summary_or_bare(&self, track: &TrackRef) -> TrackSummary {
        self.summaries(std::slice::from_ref(track))
            .remove(track)
            .unwrap_or_else(|| bare_summary(track))
    }

    /// The song a queue item plays (bare, by id, when no mirror has it).
    pub(crate) fn track_for_item(&self, item: &QueueItem) -> Option<Track> {
        self.track_or_bare(&item.track)
    }

    pub(crate) fn track_or_bare(&self, track: &TrackRef) -> Option<Track> {
        match self.reader.track_ref(track) {
            Ok(Some(t)) => Some(t),
            _ => Some(Track {
                id: track.id.clone(),
                server_id: track.source.clone(),
                title: track.id.clone(),
                ..Default::default()
            }),
        }
    }

    /// A bare track id from a UI target, named by its source: the mirror's
    /// row, else `fallback`.
    pub(crate) fn ref_for_id(&self, id: &str, fallback: &str) -> TrackRef {
        self.db
            .ref_for_id(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| TrackRef::new(fallback, id))
    }

    /// Platforms name a list's tracks by the account's source or none. A
    /// track named without one is the mirror's.
    pub(crate) fn fix_refs(&self, refs: &mut [TrackRef]) {
        if refs.iter().all(|t| !t.source.is_empty()) {
            return;
        }
        let known: HashSet<TrackRef> = self
            .db
            .tracks_by_refs(refs)
            .unwrap_or_default()
            .into_iter()
            .map(|t| TrackRef::new(t.server_id, t.id))
            .collect();
        for t in refs.iter_mut() {
            if !known.contains(t) {
                let found = self.track_ref_of(&t.id);
                if t.source.is_empty() || self.db.track_ref(&found).ok().flatten().is_some() {
                    *t = found;
                }
            }
        }
    }

    /// The library a list query covers: the account named (or every row,
    /// for none).
    pub(crate) fn library_scope(&self, server_id: String) -> String {
        // A YouTube Music account's library lives under its source (`ytm`).
        match self.account_with_id(&server_id) {
            Some(a) => a.info.source.clone(),
            None => server_id,
        }
    }

    /// [`Actor::ref_for_id`] with the session's account as the fallback.
    /// The playing track wins when it has this id: what the UI shows is it.
    pub(crate) fn track_ref_of(&self, id: &str) -> TrackRef {
        if let Some(t) = self.playback.track.as_ref().filter(|t| t.id == id) {
            return TrackRef::new(t.server_id.clone(), id);
        }
        let fallback = self.scope_account().unwrap_or_default();
        self.ref_for_id(id, &fallback)
    }

    /// The account a context's id belongs to, when `source` (what the
    /// platform named) doesn't have it.
    pub(crate) fn owner_of_context(&self, source: &str, kind: &ContextKind) -> Option<SourceId> {
        let (table, id) = match kind {
            ContextKind::Album { id } => ("albums", id),
            ContextKind::Artist { id } => ("artists", id),
            ContextKind::Playlist { id } => ("playlists", id),
            _ => return None,
        };
        if self.db.has_entity(table, source, id).unwrap_or(false) {
            return None;
        }
        self.source_of_context(kind)
    }

    /// The account a bare song, album, playlist or artist id belongs to.
    pub(crate) fn source_of_any_id(&self, id: &str) -> Option<SourceId> {
        if let Ok(Some(t)) = self.db.track(id) {
            return Some(t.server_id);
        }
        [
            ContextKind::Album { id: id.into() },
            ContextKind::Playlist { id: id.into() },
            ContextKind::Artist { id: id.into() },
        ]
        .iter()
        .find_map(|k| self.source_of_context(k))
    }

    /// The account an album, artist or playlist id belongs to.
    pub(crate) fn source_of_context(&self, kind: &ContextKind) -> Option<SourceId> {
        match kind {
            ContextKind::Album { id } => self.db.album(id).ok().flatten().map(|a| a.server_id),
            ContextKind::Artist { id } => self.db.artist(id).ok().flatten().map(|a| a.server_id),
            ContextKind::Playlist { id } => {
                self.db.playlist(id).ok().flatten().map(|p| p.server_id)
            }
            _ => None,
        }
    }

    fn track_title_for_key(&self, doc: &SessionDocument, key: &QueueKey) -> String {
        let id = doc
            .history
            .iter()
            .chain(doc.current.iter())
            .chain(doc.upcoming.iter())
            .find(|i| &i.key == key)
            .map(|i| i.track.clone());
        match id {
            Some(id) => self.summary_or_bare(&id).title,
            None => "a track".into(),
        }
    }

    pub(crate) fn transport_state(&self) -> TransportState {
        let mut t = match &self.engine {
            Some(e) => e.transport(),
            None => TransportState::default(),
        };
        if self.owns_transport() && self.playback.loaded {
            let now = self.now();
            let session_now = self.session_now();
            t.position = PositionStamp {
                position_ms: self.playback.position_now(now),
                taken_at: session_now,
                rate: 1.0,
                is_playing: self.playback.playing,
            };
            t.buffering = self.playback.buffering;
            t.played_ms = self.scrobbler.played_ms();
            t.transition = self.playback.active_transition_api(now, session_now);
        } else if let Some(e) = &self.engine {
            // Extrapolate the remote stamp to now (never past the track end).
            let pos = e.position_ms();
            let duration = self.playback.duration_ms();
            t.position.position_ms = if duration > 0 { pos.min(duration) } else { pos };
            t.position.taken_at = e.now_session_ms();
            t.transition = None;
        }
        let (device, v) = self.volume_control();
        t.volume = v.volume;
        t.muted = v.muted;
        t.volume_device = device;
        t
    }

    pub(crate) fn emit_transport(&mut self) {
        self.protect_loaded_tracks();
        let transport = self.transport_state();
        self.emit_transport_state(transport);
        self.emit_media_session();
    }

    /// `TransportChanged`, unless receivers would learn nothing from it: the
    /// stamp only carries on from the last one sent (the backend's ~1 Hz
    /// position reports, lease renewals, a second emit for one change).
    /// They extrapolate from the stamp they hold, so it is never sent on a
    /// timer.
    pub(crate) fn emit_transport_state(&mut self, transport: TransportState) {
        self.emit_transport_state_within(transport, crate::media_session::STAMP_TOLERANCE_MS);
    }

    /// [`Self::emit_transport_state`], re-stamping once the position strays
    /// more than `tolerance_ms` from the last stamp's extrapolation. True
    /// when it went out.
    pub(crate) fn emit_transport_state_within(
        &mut self,
        transport: TransportState,
        tolerance_ms: f64,
    ) -> bool {
        if self.emitted_transport.as_ref().is_some_and(|last| {
            crate::media_session::transport_continues_within(last, &transport, tolerance_ms)
        }) {
            return false;
        }
        self.emitted_transport = Some(transport.clone());
        self.emit(Event::TransportChanged { transport });
        true
    }

    /// `DevicesChanged`, unless it is the list just sent (a lease renewal
    /// reports the devices from the engine and again from the actor).
    pub(crate) fn emit_devices(&mut self, devices: Vec<DeviceInfo>) {
        if self.emitted_devices.as_ref() == Some(&devices) {
            return;
        }
        self.emitted_devices = Some(devices.clone());
        self.emit(Event::DevicesChanged { devices });
    }

    /// [`Self::state_view`] with what an action on `target` needs to know.
    pub(crate) fn state_view_for(&self, target: &ActionTarget) -> StateView {
        let mut s = self.state_view();
        if let ActionTarget::Playlists { ids } = target {
            let rows: Vec<_> = ids
                .iter()
                .filter_map(|id| self.db.playlist(id).ok().flatten())
                .collect();
            s.playlists_mine =
                !rows.is_empty() && rows.len() == ids.len() && rows.iter().all(|p| p.is_mine);
            s.playlists_smart = rows.iter().any(|p| p.is_smart);
            s.playlist_covers = rows
                .iter()
                .all(|p| self.subsonic_for(&p.server_id).is_some())
                && self.server_caps().native_api;
        }
        s.playlist_folders = self
            .settings
            .get_bool(crate::settings::registry::keys::LIBRARY_PLAYLIST_FOLDERS);
        s
    }

    pub(crate) fn state_view(&self) -> StateView {
        let doc = self.doc();
        let current = doc.and_then(|d| d.current.as_ref());
        let current_track = current.map(|c| self.summary_or_bare(&c.track));
        let album_id = current_track.as_ref().and_then(|t| t.album_id.clone());
        let artist_id = current_track.as_ref().and_then(|t| t.artist_id.clone());
        let (peer_count, has_resume) = match &self.engine {
            Some(e) => (
                e.devices().iter().filter(|d| !d.is_self).count() as u32,
                e.resume_offer().is_some(),
            ),
            None => (0, false),
        };
        StateView {
            server_id: self.scope_account(),
            has_session: doc.is_some_and(|d| d.context.is_some()),
            has_current: current.is_some(),
            is_playing: self.playback.playing
                || !self.owns_transport()
                    && self
                        .engine
                        .as_ref()
                        .is_some_and(|e| e.transport().position.is_playing),
            can_undo: self.undo.can_undo(),
            can_redo: self.undo.can_redo(),
            shuffle: doc.is_some_and(|d| d.shuffle),
            repeat: doc.map(|d| d.repeat).unwrap_or_default(),
            autoplay: doc.is_some_and(|d| d.autoplay),
            current_track_id: current.map(|c| c.track.id.clone()),
            current_track: current.map(|c| c.track.clone()),
            current_album_id: album_id,
            current_artist_id: artist_id,
            current_loved: current_track.as_ref().map(|t| t.loved).unwrap_or(false),
            current_rating: current_track.as_ref().map(|t| t.rating).unwrap_or(0),
            viewing_playlist: None,
            viewing_playlist_is_smart: false,
            selection_indices: vec![],
            queue_panel_open: false,
            fullscreen: false,
            mini_player: false,
            sleep_timer_active: self.sleep.is_active(),
            peer_count,
            has_resume_offer: has_resume,
            has_cleared_selection: self.undo.has_cleared_selection(),
            text_field_focused: false,
            saved_queue_count: doc
                .map(|d| self.visible_count(&d.saved_queues) as u32)
                .unwrap_or(0),
            volume: {
                let (_, v) = self.volume_control();
                if v.muted {
                    0.0
                } else {
                    v.volume
                }
            },
            volume_unknown: self.volume_control().0.is_none(),
            stash_entries: crate::stash::live(&self.stash)
                .into_iter()
                .map(|e| (e.track.clone(), e.entry_id.clone()))
                .collect(),
            local_saved_sources: self.local_saved_sources().into_iter().collect(),
            library_pins: crate::actions::LibraryPin::list_from(
                &self
                    .settings
                    .get(crate::settings::registry::keys::LIBRARY_PINS),
            ),
            queue_section: self
                .settings
                .get_bool(crate::settings::registry::keys::QUEUE_SECTION),
            queue_group_count: doc
                .filter(|d| d.current.is_some())
                .map(|d| d.upcoming.iter().take_while(|i| i.queued).count() as u32)
                .unwrap_or(0),
            ..Default::default()
        }
    }

    // -- context resolution -----------------------------------------------------

    /// A context's tracks. `source` is where the context's own id is valid;
    /// the tracks name their own (an album's or playlist's are the account's).
    pub(crate) fn resolve_context_tracks(&self, source: &str, kind: &ContextKind) -> Vec<TrackRef> {
        let refs = |r: Result<Vec<Track>, crate::db::DbError>| -> Vec<TrackRef> {
            r.map(|v| {
                v.into_iter()
                    .map(|t| TrackRef::new(t.server_id, t.id))
                    .collect()
            })
            .unwrap_or_default()
        };
        let of_source = |ids: Vec<TrackId>| -> Vec<TrackRef> {
            ids.into_iter()
                .map(|id| TrackRef::new(source, id))
                .collect()
        };
        match kind {
            ContextKind::Album { id } => refs(self.db.album_tracks(id)),
            ContextKind::Artist { id } => refs(self.db.artist_tracks(id)),
            ContextKind::Playlist { id } => self.db.playlist_track_refs(id).unwrap_or_default(),
            // A genre spans the whole library.
            ContextKind::Genre { name } => refs(
                self.db
                    .genre_tracks(&self.library_scope(source.to_string()), name),
            ),
            ContextKind::Filter { filter } => of_source(self.filter_track_ids(filter, source)),
            ContextKind::AdHoc { .. } | ContextKind::Autoplay => vec![],
        }
    }

    /// What the UI calls the playlist `name` ([`crate::playlist_folders`]).
    pub(crate) fn playlist_display_name(&self, name: &str) -> String {
        crate::playlist_folders::display_name(
            name,
            self.settings
                .get_bool(crate::settings::keys::LIBRARY_PLAYLIST_FOLDERS),
        )
    }

    pub(crate) fn context_label(&self, _server_id: &str, kind: &ContextKind) -> String {
        match kind {
            ContextKind::Album { id } => self
                .db
                .album(id)
                .ok()
                .flatten()
                .map(|a| a.name)
                .unwrap_or_else(|| id.clone()),
            ContextKind::Artist { id } => self
                .db
                .artist(id)
                .ok()
                .flatten()
                .map(|a| a.name)
                .unwrap_or_else(|| id.clone()),
            ContextKind::Playlist { id } => self
                .db
                .playlist(id)
                .ok()
                .flatten()
                .map(|p| self.playlist_display_name(&p.name))
                .unwrap_or_else(|| id.clone()),
            ContextKind::Genre { name } => name.clone(),
            ContextKind::Filter { filter } => filter.name.clone(),
            ContextKind::AdHoc { label } => label.clone(),
            ContextKind::Autoplay => "Autoplay".into(),
        }
    }

    pub(crate) fn context_cover(&self, ctx: &QueueContext) -> Option<String> {
        match &ctx.kind {
            ContextKind::Album { id } => self.db.album(id).ok().flatten().and_then(|a| a.cover_art),
            ContextKind::Playlist { id } => self
                .db
                .playlist(id)
                .ok()
                .flatten()
                .and_then(|p| p.cover_art),
            _ => ctx
                .tracks
                .first()
                .and_then(|t| self.db.track_ref(t).ok().flatten())
                .and_then(|t| t.cover_art),
        }
    }
}

pub(crate) fn bare_summary(track: &TrackRef) -> TrackSummary {
    TrackSummary {
        id: track.id.clone(),
        server_id: track.source.clone(),
        title: track.id.clone(),
        ..Default::default()
    }
}

pub(crate) fn track_from_summary(s: &TrackSummary) -> Track {
    Track {
        id: s.id.clone(),
        server_id: s.server_id.clone(),
        title: s.title.clone(),
        album_id: s.album_id.clone(),
        album: s.album.clone(),
        artist_id: s.artist_id.clone(),
        artist: s.artist.clone(),
        artists: s.artists.clone(),
        duration_ms: s.duration_ms,
        cover_art: s.cover_art.clone(),
        rating: s.rating,
        loved: s.loved,
        offline: s.offline,
        ..Default::default()
    }
}

/// Same set (ignoring order): ids and LWW clocks.
pub(crate) fn same_saved_set(a: &[SavedQueue], b: &[SavedQueue]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|x| {
        b.iter()
            .any(|y| y.id == x.id && y.updated_at == x.updated_at && y.pinned == x.pinned)
    })
}

fn command_kind(cmd: &Command) -> &'static str {
    match cmd {
        Command::PlayContext { .. } => "playContext",
        Command::PlayTracks { .. } => "playTracks",
        Command::PlayNext { .. } => "playNext",
        Command::AddToQueue { .. } => "addToQueue",
        Command::PlayLater { .. } => "playLater",
        Command::JumpToQueueItem { .. } => "jump",
        Command::RemoveQueueItems { .. } => "removeFromQueue",
        Command::MoveQueueItem { .. } => "moveQueueItem",
        Command::InsertTracks { .. } => "insertTracks",
        Command::ClearQueue => "clearQueue",
        Command::ClearQueueGroup => "clearQueueGroup",
        Command::SetShuffle { .. } => "shuffle",
        Command::SetRepeat { .. } => "repeat",
        Command::SetAutoplay { .. } => "autoplay",
        Command::Next => "next",
        Command::Previous | Command::PreviousTrack => "previous",
        Command::SkipUnavailable { .. } => "skipUnavailable",
        Command::RestoreSavedQueue { .. } => "restoreSavedQueue",
        Command::PinSavedQueue { .. } => "pinSavedQueue",
        Command::DeleteSavedQueue { .. } => "deleteSavedQueue",
        Command::PinCurrentQueue { .. } => "pinCurrentQueue",
        Command::ClearSavedQueues => "clearSavedQueues",
        Command::RenameQueue { .. } => "renameQueue",
        _ => "session",
    }
}

fn command_label(cmd: &Command) -> String {
    match cmd {
        Command::PlayTracks { label, .. } => format!("Play {label}"),
        Command::PlayNext { tracks, keys, .. } => plural("Play next", tracks.len() + keys.len()),
        Command::AddToQueue { tracks, keys, .. } => {
            plural("Add to queue", tracks.len() + keys.len())
        }
        Command::PlayLater { tracks, keys, .. } => plural("Play later", tracks.len() + keys.len()),
        Command::JumpToQueueItem { .. } => "Jump to track".into(),
        Command::RemoveQueueItems { keys } => plural("Remove from queue", keys.len()),
        Command::MoveQueueItem { .. } => "Move track".into(),
        Command::InsertTracks { tracks, keys, .. } => {
            plural("Add to queue", tracks.len() + keys.len())
        }
        Command::ClearQueue => "Clear queue".into(),
        Command::ClearQueueGroup => "Clear next in queue".into(),
        Command::SetShuffle { enabled } => {
            if *enabled {
                "Shuffle on".into()
            } else {
                "Shuffle off".into()
            }
        }
        Command::SetRepeat { mode } => format!("Repeat {mode:?}").to_lowercase(),
        Command::SetAutoplay { enabled } => {
            if *enabled {
                "Autoplay on".into()
            } else {
                "Autoplay off".into()
            }
        }
        Command::Next => "Next track".into(),
        Command::Previous | Command::PreviousTrack => "Previous track".into(),
        Command::SkipUnavailable { .. } => "Skip unavailable".into(),
        Command::RestoreSavedQueue { .. } => "Restore queue".into(),
        Command::PinSavedQueue { pinned, .. } => {
            if *pinned {
                "Pin queue".into()
            } else {
                "Unpin queue".into()
            }
        }
        Command::DeleteSavedQueue { .. } => "Delete saved queue".into(),
        Command::PinCurrentQueue { pinned } => {
            if *pinned {
                "Pin queue".into()
            } else {
                "Unpin queue".into()
            }
        }
        Command::ClearSavedQueues => "Clear recent queues".into(),
        Command::RenameQueue { .. } => "Rename queue".into(),
        _ => "Queue change".into(),
    }
}

fn plural(base: &str, n: usize) -> String {
    if n == 1 {
        base.to_string()
    } else {
        format!("{base} ({n} tracks)")
    }
}

impl Actor {
    /// `QueueOp` for the effects preview (kept in one place so both paths agree).
    #[allow(dead_code)]
    pub(crate) fn queue_op_of(&self, op: &SessionOp) -> Option<QueueOp> {
        crate::connect::session_adapter::to_queue_op(op)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved_doc(queues: &[(&str, f64)], deletions: SavedQueueDeletions) -> SessionDocument {
        let mut doc = crate::session::new_document("scope", "s".into(), 0.0);
        doc.saved_queues = queues
            .iter()
            .map(|(album, at)| SavedQueue {
                id: format!("sq-{album}"),
                context: QueueContext {
                    source: "srv".into(),
                    kind: ContextKind::Album {
                        id: (*album).into(),
                    },
                    label: (*album).into(),
                    sort: SortOrder::Default,
                    tracks: vec![],
                },
                label: (*album).into(),
                history: vec![],
                current: None,
                upcoming: vec![],
                shuffle: false,
                repeat: RepeatMode::Off,
                position_ms: 0,
                pinned: false,
                created_at: *at,
                last_interacted_at: *at,
                updated_at: *at,
                track_count: 1,
                cover_art: None,
            })
            .collect();
        doc.saved_queue_deletions = deletions;
        doc
    }

    fn deleted(album: &str, at: f64) -> SavedQueueDeletions {
        let mut d = SavedQueueDeletions::default();
        let q = &saved_doc(&[(album, 0.0)], Default::default()).saved_queues[0];
        saved::bury(&mut d, &saved::identity_of(q), at);
        d
    }

    fn albums(doc: &SessionDocument) -> Vec<String> {
        doc.saved_queues.iter().map(|q| q.label.clone()).collect()
    }

    #[test]
    fn undoing_something_else_keeps_a_delete_made_elsewhere_since() {
        // The snapshot (before an unrelated edit) has x; another device deleted it since.
        let mut snapshot = saved_doc(&[("x", 10.0), ("y", 10.0)], Default::default());
        let live = saved_doc(&[("y", 10.0)], deleted("x", 20.0));
        restore_saved_set(&mut snapshot, &live, &Default::default(), false, 30.0);
        assert_eq!(albums(&snapshot), ["y"]);
        assert_eq!(snapshot.saved_queue_deletions, live.saved_queue_deletions);
    }

    #[test]
    fn undoing_a_delete_brings_the_queue_back_newer_than_the_delete() {
        let own = deleted("x", 20.0);
        let mut snapshot = saved_doc(&[("x", 10.0), ("y", 10.0)], Default::default());
        let live = saved_doc(&[("y", 10.0)], own.clone());
        restore_saved_set(&mut snapshot, &live, &own, false, 30.0);
        assert_eq!(albums(&snapshot), ["x", "y"]);
        let x = &snapshot.saved_queues[0];
        assert_eq!(x.updated_at, 30.0);
        assert!(!saved::is_buried(x, &snapshot.saved_queue_deletions));
        assert_eq!(snapshot.saved_queues[1].updated_at, 10.0, "y untouched");
    }

    #[test]
    fn redoing_a_delete_buries_the_restored_queue_again() {
        let own = deleted("x", 20.0);
        // The undo stamped x at 30; the redo snapshot (after the delete) lacks it.
        let live = saved_doc(&[("x", 30.0), ("y", 10.0)], own.clone());
        let mut snapshot = saved_doc(&[("y", 10.0)], own.clone());
        restore_saved_set(&mut snapshot, &live, &own, true, 40.0);
        assert!(saved::is_buried(
            &live.saved_queues[0],
            &snapshot.saved_queue_deletions
        ));
        assert_eq!(albums(&snapshot), ["y"]);
    }

    #[test]
    fn undoing_and_redoing_a_clear() {
        let mut own = SavedQueueDeletions::default();
        saved::clear(&mut own, 20.0);
        let mut snapshot = saved_doc(&[("x", 10.0), ("y", 10.0)], Default::default());
        let live = saved_doc(&[], own.clone());
        restore_saved_set(&mut snapshot, &live, &own, false, 30.0);
        assert_eq!(albums(&snapshot), ["x", "y"]);
        let undone = snapshot.clone();
        let mut redo = saved_doc(&[], own.clone());
        restore_saved_set(&mut redo, &undone, &own, true, 40.0);
        assert!(undone
            .saved_queues
            .iter()
            .all(|q| saved::is_buried(q, &redo.saved_queue_deletions)));
    }

    #[test]
    fn a_cached_summary_keeps_every_artist() {
        // Autoplay caches picks the mirror doesn't have yet from their summaries: the queue then
        // reads them back from the mirror, so the artists list must survive the round trip.
        let summary = TrackSummary {
            id: "t1".into(),
            title: "Low Tide".into(),
            artist: Some("Marlowe Reed feat. Juno".into()),
            artist_id: Some("ar7".into()),
            artists: vec![
                ArtistRef {
                    id: Some("ar7".into()),
                    name: "Marlowe Reed".into(),
                },
                ArtistRef {
                    id: Some("ar8".into()),
                    name: "Juno".into(),
                },
            ],
            ..Default::default()
        };
        let track = track_from_summary(&summary);
        assert_eq!(track.artists, summary.artists);
        assert_eq!(track.artist.as_deref(), Some("Marlowe Reed feat. Juno"));
    }
}

/// An undo (or redo) puts back the snapshot's saved queues, and the deletions must agree, or the
/// next sync takes it back. Only the deletions the command itself made (`own`) are taken back
/// or made again; ones other devices made since stand.
/// - Undo: the snapshot's queues the command deleted are stamped now, so they beat its deletion
///   everywhere.
/// - Redo: the command's deletions are made again, now (an undo stamped their queues later).
fn restore_saved_set(
    doc: &mut SessionDocument,
    live: &SessionDocument,
    own: &SavedQueueDeletions,
    redo: bool,
    now: EpochMs,
) {
    let mut deletions =
        saved::merge_deletions(&live.saved_queue_deletions, &doc.saved_queue_deletions);
    if redo {
        for t in &own.tombstones {
            saved::bury_as(&mut deletions, &t.identity, now, t.spares_pinned);
        }
        if own.cleared_at > 0.0 {
            saved::clear(&mut deletions, now);
        }
    } else {
        for q in doc.saved_queues.iter_mut() {
            if saved::is_buried(q, own) {
                q.updated_at = now;
            }
        }
    }
    saved::apply_deletions(&mut doc.saved_queues, &deletions);
    doc.saved_queue_deletions = deletions;
}
