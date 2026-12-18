//! Plain state the actor keeps beside its subsystems.

use std::sync::Arc;

use crate::api::*;
use crate::db::sync::LibrarySync;
use crate::provider::Provider;
use crate::subsonic::{Client, SubsonicApi};

/// The install's one account: its row, its provider once credentials
/// arrived, and its sync bookkeeping.
pub(crate) struct AccountState {
    pub info: AccountInfo,
    /// Present once the platform supplied credentials (`SignIn`).
    pub provider: Option<Arc<dyn Provider>>,
    /// The concrete Subsonic client, for the capability probe.
    pub client: Option<Arc<Client>>,
    /// The password the platform supplied (kept in memory only: the LAN
    /// room key and the coordinator login are derived from it).
    pub password: Option<crate::api::Secret>,
    pub sync: Option<Arc<LibrarySync>>,
    pub probing: bool,
    /// Monotonic probe attempt id; stale in-flight probes from earlier credentials are ignored.
    pub probe_attempt: u64,
    pub sync_job: Option<JobId>,
    /// Syncs that failed in a row; each waits longer before the next try.
    pub sync_failures: u32,
    /// No sync starts on its own before this (after a failure).
    pub sync_retry_at: f64,
    pub ready_tables: Vec<String>,
}

impl AccountState {
    pub fn new(info: AccountInfo) -> AccountState {
        AccountState {
            info,
            provider: None,
            client: None,
            password: None,
            sync: None,
            probing: false,
            probe_attempt: 0,
            sync_job: None,
            sync_failures: 0,
            sync_retry_at: 0.0,
            ready_tables: vec![],
        }
    }

    /// The Subsonic client, for a Navidrome account with credentials.
    pub fn subsonic(&self) -> Option<Arc<dyn SubsonicApi>> {
        self.provider.as_ref().and_then(|p| p.navidrome().cloned())
    }
}

/// What this device's backend has loaded and where it is.
#[derive(Debug, Clone, Default)]
pub(crate) struct Playback {
    /// Key of the document item the loaded media stands for.
    pub doc_key: Option<QueueKey>,
    /// Key the backend was given (differs from `doc_key` after a gapless
    /// transition: the preloaded item carried its pre-materialisation key).
    pub backend_key: Option<QueueKey>,
    pub track: Option<Track>,
    /// Last known position and the local time it was taken.
    pub position_ms: Ms,
    pub position_at: EpochMs,
    pub playing: bool,
    pub buffering: bool,
    /// Session-clock identity of this play (scrobble dedupe key).
    pub started_at: EpochMs,
    /// Local wall time the play started (play history).
    pub started_local: EpochMs,
    pub scrobbled: bool,
    /// Preloaded follow-up and the document item it stands for.
    pub next: Option<MediaSource>,
    pub next_doc_key: Option<QueueKey>,
    /// The user wants playback (a play command or a play-from-here op).
    pub want_playing: bool,
    /// Consecutive fatal load failures of the current item.
    pub load_failures: u32,
    /// Consecutive items skipped as unavailable.
    pub consecutive_skips: u32,
    /// Something is loaded in the backend.
    pub loaded: bool,
    /// The loaded item played out with nothing after it (the end of the
    /// queue): the backend let it go, so play, seek and restart load it
    /// again rather than drive a player that holds nothing.
    pub finished: bool,
    /// Position to land on the next time this key is loaded (undo, restore).
    pub restore_position: Option<(QueueKey, Ms)>,
    /// Explicit playback state during a local queue replacement undo/redo.
    pub restore_playing: Option<bool>,
    /// This device's volume slider position (0–1).
    pub volume: f64,
    /// This device is muted; `volume` is the level it goes back to.
    pub muted: bool,
    /// The platform owns this device's volume (Android's music stream): it
    /// reports changes with `BackendReport::SystemVolume` and is driven with
    /// `set_system_volume`; the in-player gain carries only the sleep fade.
    pub system_volume: bool,
    /// A volume just sent to the device playing elsewhere, shown until its
    /// stamps catch up (so a dragged slider doesn't jump back): the device,
    /// the volume and when it was sent (local clock).
    pub remote_volume_hold: Option<(DeviceId, DeviceVolume, f64)>,
    /// Sleep-timer fade multiplier applied on top of the user volume.
    pub fade_gain: Option<f64>,
    /// Waiting for a gapless `TransitionedToNext` for this doc key.
    pub awaiting_transition: bool,
    /// When the document's current item was adopted as the backend's
    /// preloaded follow-up without a `Load` (a gapless boundary), until
    /// the backend confirms with `TransitionedToNext`. Past
    /// [`crate::core::actor::ADOPTION_TIMEOUT_MS`] the item is loaded
    /// explicitly: a backend that ended without a follow-up in place (a
    /// `SetNext` still in flight, a preload it dropped) would otherwise
    /// leave the session on an item nothing plays.
    pub adopted_at: Option<EpochMs>,
    /// Silenced by a transient audio-focus loss (a call): the backend still
    /// means to play and resumes on its own (reporting `Playing`) when focus
    /// returns, or, had an item been loaded paused meanwhile, stays paused.
    /// A lease change and the retry after a stream error do not start
    /// playback while it holds; the user's own actions do, and so, for now,
    /// do the core's other reloads and skips.
    pub focus_suspended: bool,
    /// A skip in a burst moved to this item but the backend has not been
    /// given it yet: it is loaded once no further skip arrived by this local
    /// time (see `Actor::defer_load`). Until then the item shows as loading
    /// (`buffering`), the backend holds the old item paused, and
    /// `backend_key` is unset so the old item's reports are ignored.
    pub pending_load: Option<EpochMs>,
    /// AutoMix: the loaded source's `mix_out_ms` (as handed to the backend).
    pub mix_out_ms: Option<Ms>,
    /// AutoMix: a transition the backend reported starting (`TransitionStarted`),
    /// kept through handover until the outgoing tail finishes (`end_ms`) or
    /// playback leaves/seeks/cuts it.
    pub transition: Option<PlaybackTransition>,
    /// Where the item adopted at the last boundary started: 0 after a gapless
    /// join, B's position at the handover after a mix.
    pub adopted_position_ms: Ms,
}

/// A transition the backend is playing (see `Playback::transition`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlaybackTransition {
    /// Backend queue keys (used to correlate backend reports).
    pub from: QueueKey,
    pub to: QueueKey,
    /// Document queue keys (matching `nowPlaying.item.key` in the UI).
    pub from_doc_key: QueueKey,
    pub to_doc_key: QueueKey,
    pub from_cover_art: Option<String>,
    pub to_cover_art: Option<String>,
    pub start_ms: Ms,
    pub end_ms: Ms,
    pub handover_ms: Ms,
    /// Output offset (ms from tail start) at `at`.
    pub elapsed_ms: Ms,
    /// Local clock timestamp when `elapsed_ms` was captured.
    pub at: EpochMs,
    /// True once the backend handed over `nowPlaying` from `from` to `to`.
    pub handed_over: bool,
}

impl PlaybackTransition {
    pub fn elapsed_now(&self, now: EpochMs, advancing: bool) -> Ms {
        if advancing {
            let dt = (now - self.at).max(0.0);
            (f64::from(self.elapsed_ms) + dt).min(f64::from(self.end_ms)) as Ms
        } else {
            self.elapsed_ms.min(self.end_ms)
        }
    }
}

impl Playback {
    pub fn is_advancing(&self) -> bool {
        self.playing && self.loaded && !self.buffering
    }

    /// True while a transition has started and has not handed over yet.
    pub fn transition_pending(&self) -> bool {
        self.transition.as_ref().is_some_and(|t| !t.handed_over)
    }

    /// Snapshot the transition's elapsed time to `now` before changing
    /// `playing`, `buffering`, or `loaded`. Clears it if already past `end_ms`
    /// after handover.
    pub fn sync_transition(&mut self, now: EpochMs) {
        let advancing = self.is_advancing();
        let finished = if let Some(t) = self.transition.as_mut() {
            t.elapsed_ms = t.elapsed_now(now, advancing);
            t.at = now;
            t.handed_over && t.elapsed_ms >= t.end_ms
        } else {
            false
        };
        if finished {
            self.transition = None;
        }
    }

    /// Drop a post-handover transition once its outgoing tail has finished.
    /// Returns true if a transition was cleared.
    pub fn prune_finished_transition(&mut self, now: EpochMs) -> bool {
        let advancing = self.is_advancing();
        let finished = self
            .transition
            .as_ref()
            .is_some_and(|t| t.handed_over && t.elapsed_now(now, advancing) >= t.end_ms);
        if finished {
            self.transition = None;
        }
        finished
    }

    pub fn active_transition_api(
        &self,
        now: EpochMs,
        session_now: EpochMs,
    ) -> Option<crate::api::ActiveTransition> {
        let t = self.transition.as_ref()?;
        if t.end_ms <= t.start_ms {
            return None;
        }
        let advancing = self.is_advancing();
        let elapsed_ms = t.elapsed_now(now, advancing);
        if t.handed_over && elapsed_ms >= t.end_ms {
            return None;
        }
        Some(crate::api::ActiveTransition {
            from_key: t.from_doc_key.clone(),
            to_key: t.to_doc_key.clone(),
            from_cover_art: t.from_cover_art.clone(),
            to_cover_art: t.to_cover_art.clone(),
            start_ms: t.start_ms,
            end_ms: t.end_ms,
            elapsed_ms,
            taken_at: session_now,
            is_playing: advancing,
        })
    }

    pub fn position_now(&self, now: EpochMs) -> Ms {
        if self.playing && self.loaded && !self.buffering {
            let elapsed = (now - self.position_at).max(0.0);
            let pos = f64::from(self.position_ms) + elapsed;
            let cap = self
                .track
                .as_ref()
                .map(|t| f64::from(t.duration_ms))
                .filter(|d| *d > 0.0)
                .unwrap_or(f64::MAX);
            pos.min(cap).min(f64::from(u32::MAX)) as Ms
        } else {
            self.position_ms
        }
    }

    pub fn track_id(&self) -> Option<&str> {
        self.track.as_ref().map(|t| t.id.as_str())
    }

    /// What plays, named by its account.
    pub fn track_ref(&self) -> Option<TrackRef> {
        self.track
            .as_ref()
            .map(|t| TrackRef::new(t.server_id.clone(), t.id.clone()))
    }

    pub fn duration_ms(&self) -> Ms {
        self.track.as_ref().map(|t| t.duration_ms).unwrap_or(0)
    }
}

/// This device's playback, remembered so a preview can give it back.
#[derive(Debug, Clone)]
pub(crate) struct PreviewHold {
    pub was_playing: bool,
}

/// The preview session. Not the transport: it never enters the queue,
/// play history, scrobbles or the saved resume position.
#[derive(Debug, Clone)]
pub(crate) struct PreviewSession {
    pub track_id: TrackId,
    pub title: String,
    pub duration_ms: Ms,
    pub position_ms: Ms,
    pub playing: bool,
    /// Set when this device's own playback was paused for the preview.
    /// `None` when a Connect peer is playing: that peer is left alone.
    pub hold: Option<PreviewHold>,
    /// The start offset has been applied. A song whose duration arrives
    /// only once the player opens is seeked to 30% then.
    pub positioned: bool,
    /// When `position_ms` was true (the core's clock): a playing preview has
    /// moved on since.
    pub position_at: f64,
    /// Playing the song for real from here: the preview plays on until the
    /// main player takes over ([`PreviewHandoff`]).
    pub handoff: Option<PreviewHandoff>,
    /// Stops by itself [`crate::core::handlers::preview::PREVIEW_CLIP_MS`]
    /// after `clip_start_ms`.
    pub clipped: bool,
    /// Where the clip began: the opening position, moved by a seek.
    pub clip_start_ms: Ms,
    /// A progress report has landed inside the clip since it (re)started.
    /// Until then the clip can't end: a report the player sent before it
    /// took the load or the seek still carries the old position.
    pub clip_armed: bool,
}

/// Where a preview is in handing over to the main player, which plays the
/// same song on from where the preview has got to. Each stage notes when it
/// began (the core's clock): one that lasts too long is given up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PreviewHandoff {
    /// A play command came in; its load hasn't yet.
    Pending { since: f64 },
    /// The main player is loading the song, paused, near the preview.
    Loading { since: f64 },
    /// It's ready and was moved to the preview's position and started: the
    /// preview stops once it's heard.
    Starting { since: f64 },
}

/// Persisted next to the session document.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct SavedPosition {
    pub key: Option<QueueKey>,
    pub position_ms: Ms,
}

/// A play that reached its scrobble threshold and waits for the session's
/// verdict (`Output::Scrobble`). Kept in `saved_state` under
/// [`pending_scrobbles_key`] from the moment it is asked about until the
/// verdict is recorded (in the same transaction), and asked about again
/// after a restart (connect/mod.rs rule 8), so no play is lost to a restart
/// and none is recorded twice.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingScrobble {
    pub server_id: ServerId,
    pub track_id: TrackId,
    /// The play's identity: its start on the session clock (what the engine
    /// is asked about).
    pub started_at: EpochMs,
    /// What the play is recorded and submitted with.
    pub played_at: EpochMs,
    pub played_ms: Ms,
}

impl PendingScrobble {
    /// The same play (the engine's own tolerance for a `startedAt`).
    pub fn is(&self, track: &TrackRef, started_at: EpochMs) -> bool {
        self.server_id == track.source
            && self.track_id == track.id
            && (self.started_at - started_at).abs() < 1.0
    }

    pub fn track(&self) -> TrackRef {
        TrackRef::new(self.server_id.clone(), self.track_id.clone())
    }
}

/// `saved_state` key of a scope's [`PendingScrobble`]s.
pub(crate) fn pending_scrobbles_key(scope: &str) -> String {
    format!("pendingScrobbles:{scope}")
}

/// Bookkeeping for an undo whose inverse runs as compare-and-swap steps.
#[derive(Debug, Clone)]
pub(crate) struct PendingCas {
    pub outcome: crate::undo::CasOutcome,
    pub label: String,
    pub redo: bool,
    /// Rated or loved items the undo touches, announced once it completes.
    pub items: Vec<(crate::api::LibraryItemKind, String)>,
}

/// Track summaries read from the mirror, valid while the mirror's
/// `tracks` generation is unchanged ([`crate::db::Db::tracks_generation`]).
#[derive(Debug, Default)]
pub(crate) struct SummaryCache {
    pub generation: u64,
    pub map: std::collections::HashMap<TrackRef, TrackSummary>,
}

impl SummaryCache {
    /// Upper bound on cached summaries (a few MB at most).
    pub const CAP: usize = 20_000;
}
