//! A simulated device: a real [`Engine`] with the real session reducer, plus
//! the thinnest possible model of the actor and the playback backend around
//! it. It reacts to every engine [`Output`] the way the real actor would and
//! turns the I/O ones into [`DeviceEffect`]s for the world to perform.

use std::collections::HashMap;
use std::sync::Arc;

use crate::api::{
    DeviceId, DeviceInfo, EpochMs, LibraryItemState, Ms, Platform, PlaylistId, PositionStamp,
    QueueKey, SavedQueue, Snooze, StashEntry, Track, TrackId,
};
use crate::connect::discovery::PeerAdvert;
use crate::connect::engine::{Engine, EngineConfig, Input, Output, ResumeOfferDraft};
use crate::connect::session_adapter::RealReducer;
use crate::connect::wire::{PlaylistEdit, TransportCommand, WireMessage};
use crate::connect::{PeerId, SessionOp, SyncPoint};
use crate::sim::clock::{quantize, DeviceClock};
use crate::util::Clock;

/// Scrobble rule: 50% or 4 minutes, whichever first (Last.fm).
pub fn scrobble_threshold_ms(duration_ms: Ms) -> Ms {
    (duration_ms / 2).min(240_000)
}

/// Tracks the simulated library knows about, with durations.
#[derive(Debug, Clone, Default)]
pub struct Library {
    pub durations: HashMap<TrackId, Ms>,
}

impl Library {
    pub fn synthetic(n: usize) -> Library {
        let mut durations = HashMap::new();
        for i in 0..n {
            // 20 s .. 5 min, deterministic
            let d = 20_000 + ((i as u32 * 37_919) % 280_000);
            durations.insert(format!("t{i}"), d);
        }
        Library { durations }
    }

    pub fn duration(&self, id: &str) -> Ms {
        self.durations.get(id).copied().unwrap_or(180_000)
    }

    pub fn ids(&self) -> Vec<TrackId> {
        let mut v: Vec<TrackId> = self.durations.keys().cloned().collect();
        v.sort();
        v
    }
}

/// What the world must do for a device.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceEffect {
    Connect {
        attempt_id: u64,
        candidates: Vec<String>,
    },
    Send {
        peer: PeerId,
        msg: WireMessage,
    },
    Close {
        peer: PeerId,
    },
    StartListener,
    StopListener,
    Advertise(Option<PeerAdvert>),
    /// Submit to the (fake) Navidrome.
    Scrobble {
        track_id: TrackId,
        started_at: EpochMs,
    },
}

/// The backend model: what is loaded and where it is.
#[derive(Debug, Clone, Default)]
pub struct Playback {
    pub key: Option<QueueKey>,
    pub track_id: Option<TrackId>,
    pub duration_ms: Ms,
    pub position_ms: Ms,
    pub position_at: EpochMs,
    pub playing: bool,
    pub played_ms: Ms,
    pub started_at: EpochMs,
    pub scrobbled: bool,
    /// Reached the end and reported it; stays true until something else loads.
    pub ended: bool,
}

/// State the real app persists; survives a simulated crash.
#[derive(Debug, Clone)]
pub struct Persisted {
    pub document: crate::api::SessionDocument,
    pub sync_base: Option<SyncPoint>,
    pub saved_queues: Vec<SavedQueue>,
    pub stash: Vec<StashEntry>,
    pub snoozes: Vec<Snooze>,
    /// Scrobbles reached but without a verdict yet (the outbox).
    pub outbox: Vec<(TrackId, EpochMs)>,
    /// What the engine knows was scrobbled (persisted with the sync base).
    pub known_scrobbled: Vec<crate::connect::engine::KnownScrobble>,
}

/// A stash edit, by listed index.
#[derive(Debug, Clone, PartialEq)]
pub enum StashEdit {
    Add(Vec<TrackId>),
    Remove(usize),
    Move(usize, usize),
    Clear,
}

pub struct SimDevice {
    pub id: DeviceId,
    pub engine: Engine,
    pub clock: Arc<DeviceClock>,
    pub library: Arc<Library>,
    pub playback: Playback,
    pub saved_queues: Vec<SavedQueue>,
    /// The account's stash as the actor holds it (tombstones included).
    pub stash: Vec<StashEntry>,
    /// The account's snoozes as the actor holds them (tombstones included).
    pub snoozes: Vec<Snooze>,
    /// The identity's library records as the actor holds them.
    pub library_records: Vec<crate::library::LibraryRecord>,
    pub outbox: Vec<(TrackId, EpochMs)>,
    pub resume_offer: Option<ResumeOfferDraft>,
    pub picker_open: bool,
    pub picker_targets: Vec<DeviceInfo>,
    pub filed_count: u32,
    pub scrobbles_reached: Vec<(TrackId, EpochMs)>,
    pub listener_port: Option<u16>,
    pub asleep: bool,
    /// The mirror's ratings and loves (keyed by item id), as far as the
    /// library edits this device made or received go.
    pub library_items: HashMap<String, LibraryItemState>,
    /// The mirror's playlist orders; absent = unknown or deleted.
    pub playlists: HashMap<PlaylistId, Vec<TrackId>>,
    /// `LibraryEditReceived` outputs, by sending device.
    pub library_edits_from: Vec<DeviceId>,
    prebuffer_ready_at: Option<(EpochMs, QueueKey)>,
    next_tick_at: EpochMs,
    queued: Vec<Input>,
    effects: Vec<DeviceEffect>,
    id_counter: u32,
    pub log: Vec<String>,
    pub keep_log: bool,
}

impl std::fmt::Debug for SimDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimDevice")
            .field("id", &self.id)
            .field("engine", &self.engine)
            .finish()
    }
}

pub fn device_info(id: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: format!("Device {id}"),
        platform: Platform::Linux,
        app_version: "sim".into(),
        playing: false,
        ready: false,
        last_seen: 0.0,
        is_self: true,
    }
}

impl SimDevice {
    /// `identity` is the device's (its id is the session scope); it
    /// outlives the device across restarts, like the app's database.
    pub fn new(
        id: &str,
        identity: crate::identity::SharedIdentity,
        clock: Arc<DeviceClock>,
        library: Arc<Library>,
        coordinator_url: Option<String>,
        lan: bool,
        persisted: Option<Persisted>,
    ) -> Self {
        let scope = identity.lock().id.clone();
        let scope = scope.as_str();
        let mut cfg = EngineConfig::new(device_info(id), scope);
        cfg.coordinator_url = coordinator_url;
        cfg.lan_enabled = lan;
        cfg.identity = Some(identity);
        let now = clock.now_ms();
        let (doc, sync_base, saved, stash, snoozes, outbox, known) = match persisted {
            Some(p) => (
                p.document,
                p.sync_base,
                p.saved_queues,
                p.stash,
                p.snoozes,
                p.outbox,
                p.known_scrobbled,
            ),
            None => (
                crate::session::new_document(scope, format!("session-{id}"), now),
                None,
                vec![],
                vec![],
                vec![],
                vec![],
                vec![],
            ),
        };
        let world_start = clock.world_now_ms();
        let mut engine = Engine::new(cfg, clock.clone(), RealReducer::shared(), doc, sync_base);
        // What the app does after a restart (connect/mod.rs rule 8).
        engine.restore_known_scrobbled(known);
        let mut d = SimDevice {
            id: id.into(),
            engine,
            clock,
            library,
            playback: Playback::default(),
            saved_queues: saved.clone(),
            stash: stash.clone(),
            snoozes: snoozes.clone(),
            library_records: vec![],
            outbox: vec![],
            resume_offer: None,
            picker_open: false,
            picker_targets: vec![],
            filed_count: 0,
            scrobbles_reached: vec![],
            listener_port: None,
            asleep: false,
            library_items: HashMap::new(),
            playlists: HashMap::new(),
            library_edits_from: vec![],
            prebuffer_ready_at: None,
            next_tick_at: world_start,
            queued: vec![],
            effects: vec![],
            id_counter: 0,
            log: vec![],
            keep_log: false,
        };
        if !saved.is_empty() {
            d.handle(Input::SavedQueuesChanged(saved));
        }
        if !stash.is_empty() {
            d.handle(Input::StashChanged(stash));
        }
        if !snoozes.is_empty() {
            d.handle(Input::SnoozesChanged(snoozes));
        }
        // The outbox retries: ask again for every scrobble without a verdict.
        for (t, s) in outbox {
            d.outbox.push((t.clone(), s));
            d.handle(Input::ScrobbleReached {
                track_id: crate::api::TrackRef::from(t),
                started_at: s,
            });
        }
        // Kick the tier selection (the engine only connects on a config change or tick).
        d.handle(Input::Tick);
        d
    }

    /// An identity library record, as the actor puts it: put the record, hand the set to the engine.
    pub fn put_library_record(&mut self, record: crate::library::LibraryRecord) {
        let now = self.now();
        crate::library::put(&mut self.library_records, record, now);
        self.handle(Input::LibraryRecordsChanged(self.library_records.clone()));
    }

    pub fn persisted(&self) -> Persisted {
        Persisted {
            document: self.engine.document().clone(),
            sync_base: self.engine.sync_base().cloned(),
            saved_queues: self.saved_queues.clone(),
            stash: self.stash.clone(),
            snoozes: self.snoozes.clone(),
            outbox: self.outbox.clone(),
            known_scrobbled: self.engine.known_scrobbled(),
        }
    }

    /// Device-local time (skewed), what the engine sees.
    pub fn now(&self) -> EpochMs {
        self.clock.now_ms()
    }

    /// World time, for scheduling only.
    pub fn world_now(&self) -> EpochMs {
        self.clock.world_now_ms()
    }

    pub fn owns(&self) -> bool {
        self.engine.owns_transport()
    }

    pub fn take_effects(&mut self) -> Vec<DeviceEffect> {
        std::mem::take(&mut self.effects)
    }

    fn note(&mut self, s: String) {
        if self.keep_log {
            self.log
                .push(format!("[{:>9.0}] {}: {}", self.now(), self.id, s));
        }
    }

    /// What the actor does for a rating, love or playlist edit: apply it to
    /// the mirror, then tell the room.
    pub fn edit_library(&mut self, items: Vec<LibraryItemState>, playlists: Vec<PlaylistEdit>) {
        self.apply_library(&items, &playlists);
        self.handle(Input::LibraryEdited { items, playlists });
    }

    /// The listed stash, as track ids in order.
    pub fn stash_tracks(&self) -> Vec<TrackId> {
        crate::stash::track_ids(&self.stash)
            .into_iter()
            .map(|t| t.id)
            .collect()
    }

    /// The entry id listed at `index`.
    pub fn stash_entry(&self, index: usize) -> Option<String> {
        crate::stash::live(&self.stash)
            .get(index)
            .map(|e| e.entry_id.clone())
    }

    /// What the actor does for a stash command: edit its copy, then hand the engine the whole set.
    pub fn edit_stash(&mut self, edit: StashEdit) {
        let now = self.now();
        match edit {
            StashEdit::Add(ids) => {
                let tracks: Vec<Track> = ids
                    .into_iter()
                    .map(|id| Track {
                        id,
                        ..Track::default()
                    })
                    .collect();
                let device = self.id.clone();
                crate::stash::add(&mut self.stash, &tracks, &device, now);
            }
            StashEdit::Remove(index) => {
                if let Some(id) = self.stash_entry(index) {
                    crate::stash::set_removed(&mut self.stash, &[id], true, now);
                }
            }
            StashEdit::Move(index, to) => {
                if let Some(id) = self.stash_entry(index) {
                    crate::stash::move_to(&mut self.stash, &id, to, now);
                }
            }
            StashEdit::Clear => {
                crate::stash::clear(&mut self.stash, now);
            }
        }
        self.handle(Input::StashChanged(self.stash.clone()));
    }

    /// Track ids snoozed right now.
    pub fn snoozed_tracks(&self) -> Vec<TrackId> {
        crate::snooze::active_ids(&self.snoozes, self.now())
            .into_iter()
            .map(|t| t.id)
            .collect()
    }

    /// What the actor does for a snooze: edit its copy, then hand the engine the whole set.
    pub fn edit_snooze(&mut self, track: &str, until: Option<EpochMs>, removed: bool) {
        let now = self.now();
        if removed {
            crate::snooze::clear(&mut self.snoozes, &crate::api::TrackRef::from(track), now);
        } else {
            crate::snooze::set(
                &mut self.snoozes,
                &crate::api::TrackRef::from(track),
                until,
                now,
            );
        }
        self.handle(Input::SnoozesChanged(self.snoozes.clone()));
    }

    fn apply_library(&mut self, items: &[LibraryItemState], playlists: &[PlaylistEdit]) {
        for it in items {
            self.library_items.insert(it.id.clone(), it.clone());
        }
        for p in playlists {
            match (&p.playlist, &p.track_ids) {
                (None, _) => {
                    self.playlists.remove(&p.playlist_id);
                }
                (Some(_), Some(ids)) => {
                    self.playlists.insert(p.playlist_id.clone(), ids.clone());
                }
                (Some(_), None) => {
                    self.playlists.entry(p.playlist_id.clone()).or_default();
                }
            }
        }
    }

    /// Feed the engine and act on its outputs (recursively, for inputs the
    /// reactions generate).
    pub fn handle(&mut self, input: Input) {
        self.queued.push(input);
        self.drain();
    }

    /// Process everything queued, in order, including what the reactions queue.
    fn drain(&mut self) {
        let mut guard = 0;
        while !self.queued.is_empty() {
            let batch: Vec<Input> = std::mem::take(&mut self.queued);
            for input in batch {
                let outs = self.engine.handle(input);
                for o in outs {
                    self.react(o);
                }
            }
            guard += 1;
            assert!(guard < 1000, "device {} reaction loop", self.id);
        }
    }

    fn react(&mut self, o: Output) {
        match o {
            Output::WireOut { peer, msg } => self.effects.push(DeviceEffect::Send { peer, msg }),
            Output::Connect {
                attempt_id,
                candidates,
            } => self.effects.push(DeviceEffect::Connect {
                attempt_id,
                candidates,
            }),
            Output::Disconnect { peer } => self.effects.push(DeviceEffect::Close { peer }),
            Output::StartListener => self.effects.push(DeviceEffect::StartListener),
            Output::StopListener => self.effects.push(DeviceEffect::StopListener),
            Output::Advertise(a) => self.effects.push(DeviceEffect::Advertise(a)),
            Output::IdentityChanged => self.note("identity changed".into()),
            Output::Paired { device_id, name } => self.note(format!("paired {name} ({device_id})")),
            Output::PairFailed { message } => self.note(format!("pairing refused: {message}")),
            Output::CoordinatorInvites { .. }
            | Output::CoordinatorYtm { .. }
            | Output::CoordinatorUnreachable => {}
            Output::DocumentChanged {
                document,
                cause,
                start_position_ms,
            } => {
                self.note(format!(
                    "doc rev {} ({cause:?}) current={:?}",
                    document.revision,
                    document.current.as_ref().map(|c| &c.track)
                ));
                if self.owns() {
                    let key = document.current.as_ref().map(|c| c.key.clone());
                    if key != self.playback.key {
                        let keep_playing = self.playback.playing || self.playback.ended;
                        match document.current.clone() {
                            Some(item) => self.load(
                                item.key,
                                (item.track).id,
                                start_position_ms,
                                0,
                                self.engine.now_session_ms(),
                                false,
                                keep_playing,
                            ),
                            None => {
                                self.playback = Playback::default();
                                self.stamp();
                            }
                        }
                    }
                }
            }
            Output::LeaseChanged { owns, detached, .. } => {
                self.note(format!("lease owns={owns} detached={detached}"));
                if owns {
                    if self.playback.key.is_none() {
                        if let Some(item) = self.engine.document().current.clone() {
                            self.load(
                                item.key,
                                (item.track).id,
                                0,
                                0,
                                self.engine.now_session_ms(),
                                false,
                                true,
                            );
                        }
                    } else if !self.playback.playing {
                        self.set_playing(true);
                    }
                } else {
                    self.set_playing(false);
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
            } => {
                self.note(format!(
                    "take transport {track_id} @ {position_ms} played={played_ms}"
                ));
                self.load(
                    key,
                    (track_id).id,
                    position_ms,
                    played_ms,
                    started_at,
                    scrobbled,
                    play,
                );
            }
            Output::ReleaseTransport => {
                self.note("release transport".into());
                self.set_playing(false);
            }
            Output::TransportCommand(cmd) => self.transport_command(cmd),
            Output::Prime { .. } => {}
            Output::PreBuffer { key, .. } => {
                self.prebuffer_ready_at = Some((quantize(self.world_now() + 500.0), key));
            }
            Output::DiscardPreBuffer => self.prebuffer_ready_at = None,
            Output::Scrobble {
                track_id,
                started_at,
                allowed,
            } => {
                self.outbox
                    .retain(|(t, s)| !(t == &track_id && *s == started_at));
                if allowed {
                    self.note(format!(
                        "scrobble {track_id} @ {started_at} via {:?}",
                        self.engine
                    ));
                    self.effects.push(DeviceEffect::Scrobble {
                        track_id: track_id.id,
                        started_at,
                    });
                } else {
                    self.note(format!(
                        "scrobble {track_id} @ {started_at} was a duplicate"
                    ));
                }
            }
            Output::FilePreviousStateAsSavedQueue { document, reason } => {
                self.note(format!("filing previous state as saved queue: {reason}"));
                self.filed_count += 1;
                self.id_counter += 1;
                let id = format!("sq-{}-{}", self.id, self.id_counter);
                if let Some(mut sq) = crate::session::saved::snapshot(
                    &document,
                    self.playback.position_ms,
                    self.now(),
                    id,
                ) {
                    sq.updated_at = self.engine.now_session_ms();
                    sq.label = format!("{} (from {})", sq.label, self.id);
                    let (merged, _) =
                        crate::connect::wire::merge_saved_queues(&self.saved_queues, &[sq]);
                    self.saved_queues = merged.clone();
                    self.queued.push(Input::SavedQueuesChanged(merged));
                }
            }
            Output::SavedQueuesMerged(list) => self.saved_queues = list,
            Output::StashMerged(list) => {
                // What the actor does: merge into its own copy (an edit may have raced it).
                self.stash = crate::stash::merge(&self.stash, &list).0;
            }
            Output::SnoozesMerged(list) => {
                self.snoozes = crate::snooze::merge(&self.snoozes, &list).0;
            }
            Output::AlbumResumeMerged(_) => {}
            Output::LibraryRecordsMerged(list) => {
                self.library_records = crate::library::merge(&self.library_records, &list).0;
            }
            Output::LibraryEditReceived {
                from,
                items,
                playlists,
            } => {
                self.note(format!(
                    "library edit from {from}: {} items, {} playlists",
                    items.len(),
                    playlists.len()
                ));
                self.apply_library(&items, &playlists);
                self.library_edits_from.push(from);
            }
            Output::ResumeOffer(o) => self.resume_offer = o,
            Output::PickerChanged { open, targets } => {
                self.picker_open = open;
                self.picker_targets = targets;
            }
            Output::ConnectionChanged(_)
            | Output::DevicesChanged(_)
            | Output::TransportChanged { .. }
            | Output::SettingsMerged(_)
            | Output::UndoEntryReceived { .. }
            | Output::PlaysSyncReady
            | Output::PlaysPushed { .. }
            | Output::PlaysReceived { .. }
            | Output::DiagnosticsRequested { .. }
            | Output::DiagnosticsReply(_)
            | Output::ReplicaChanged(_)
            | Output::AnalysisStore(_)
            | Output::AnalysisRecords(_) => {}
            Output::Log { level, message } => self.note(format!("{level}: {message}")),
            Output::HeadphonePull { from, .. } => {
                self.note(format!("headphones pulled from {from}"))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn load(
        &mut self,
        key: QueueKey,
        track_id: TrackId,
        position_ms: Ms,
        played_ms: Ms,
        started_at: EpochMs,
        scrobbled: bool,
        play: bool,
    ) {
        let duration_ms = self.library.duration(&track_id);
        self.playback = Playback {
            key: Some(key),
            track_id: Some(track_id),
            duration_ms,
            position_ms,
            position_at: self.now(),
            playing: play,
            played_ms,
            started_at,
            scrobbled,
            ended: false,
        };
        self.stamp();
    }

    fn set_playing(&mut self, playing: bool) {
        if self.playback.key.is_none() || self.playback.playing == playing {
            return;
        }
        self.advance();
        self.playback.playing = playing;
        self.stamp();
    }

    fn transport_command(&mut self, cmd: TransportCommand) {
        match cmd {
            TransportCommand::Play => self.set_playing(true),
            TransportCommand::Pause | TransportCommand::Stop => self.set_playing(false),
            TransportCommand::TogglePlay => {
                let p = self.playback.playing;
                self.set_playing(!p)
            }
            TransportCommand::SeekTo { position_ms } => {
                self.advance();
                self.playback.position_ms = position_ms.min(self.playback.duration_ms);
                self.stamp();
            }
            TransportCommand::SeekBy { delta_ms } => {
                self.advance();
                let p = self.playback.position_ms as i64 + delta_ms as i64;
                self.playback.position_ms = p.clamp(0, self.playback.duration_ms as i64) as Ms;
                self.stamp();
            }
            TransportCommand::SetVolume { .. } => {}
        }
    }

    /// Send a stamp: only ever from here, only on change.
    fn stamp(&mut self) {
        if !self.owns() {
            return;
        }
        let p = &self.playback;
        let input = Input::LocalStamp {
            key: p.key.clone(),
            track_id: p.track_id.clone().map(crate::api::TrackRef::from),
            position: PositionStamp {
                position_ms: p.position_ms,
                taken_at: p.position_at,
                rate: 1.0,
                is_playing: p.playing,
            },
            played_ms: p.played_ms,
            started_at: p.started_at,
            scrobbled: p.scrobbled,
            volume: None,
            renderer: None,
        };
        self.queued.push(input);
    }

    /// Move playback forward to now; detect track end and scrobble threshold.
    fn advance(&mut self) {
        let now = self.now();
        if !self.owns() || !self.playback.playing || self.playback.key.is_none() {
            self.playback.position_at = now;
            return;
        }
        let elapsed = (now - self.playback.position_at).max(0.0) as Ms;
        self.playback.position_at = now;
        self.playback.position_ms = self.playback.position_ms.saturating_add(elapsed);
        self.playback.played_ms = self.playback.played_ms.saturating_add(elapsed);
        if !self.playback.scrobbled
            && self.playback.played_ms >= scrobble_threshold_ms(self.playback.duration_ms)
        {
            self.playback.scrobbled = true;
            let t = self.playback.track_id.clone().expect("loaded");
            let s = self.playback.started_at;
            self.scrobbles_reached.push((t.clone(), s));
            self.outbox.push((t.clone(), s));
            self.queued.push(Input::ScrobbleReached {
                track_id: crate::api::TrackRef::from(t),
                started_at: s,
            });
            self.stamp();
        }
        if self.playback.position_ms >= self.playback.duration_ms && !self.playback.ended {
            // Natural end: report it once. If the document changes we load the
            // next item (`DocumentChanged`); if the queue ran out we stay
            // stopped on the last item, as the real backend would.
            self.playback.position_ms = self.playback.duration_ms;
            self.playback.ended = true;
            self.playback.playing = false;
            self.queued.push(Input::LocalOp {
                op: SessionOp::TrackEnded,
            });
        }
    }

    /// Called by the world every scheduling step.
    pub fn step(&mut self) {
        if self.asleep {
            return;
        }
        let now = self.world_now();
        self.advance();
        if let Some((at, key)) = self.prebuffer_ready_at.clone() {
            if now >= at {
                self.prebuffer_ready_at = None;
                self.queued.push(Input::PreBufferReady { key });
            }
        }
        if now >= self.next_tick_at {
            self.next_tick_at = quantize(now + 1000.0);
            self.queued.push(Input::Tick);
        }
        self.drain();
        // Playback may have run into the end of the queue: nothing to play.
        if self.owns() && self.engine.document().current.is_none() && self.playback.key.is_some() {
            self.playback = Playback::default();
        }
    }

    pub fn next_tick_at(&self) -> EpochMs {
        self.next_tick_at.min(
            self.prebuffer_ready_at
                .as_ref()
                .map(|(t, _)| *t)
                .unwrap_or(f64::MAX),
        )
    }

    /// Current playback position (for assertions and snapshots).
    pub fn position_ms(&self) -> Ms {
        if self.playback.playing && self.owns() {
            self.playback.position_ms + (self.now() - self.playback.position_at).max(0.0) as Ms
        } else {
            self.playback.position_ms
        }
    }
}
