//! The actor's side of the stream cache: the signals eviction weighs
//! (autoplay picks, early skips, plays), what is playable offline (a
//! download or a complete cache entry: offline playback skips everything
//! else and autoplay picks from it), the auto-sized budget and the traffic
//! counters behind the "data saved" figure.

use crate::api::*;
use crate::core::actor::Actor;
use crate::core::{ActorMsg, Internal};
use crate::downloads::CacheSignal;
use crate::session::{Effect, QueueOp};
use crate::settings::keys;

/// Leaving a track before this (or before half of it, when shorter) is an
/// early skip.
pub const EARLY_SKIP_MS: Ms = 30_000;
/// Items skipped in a row as unavailable offline before playback stops.
pub const MAX_OFFLINE_SKIPS: u32 = 500;
/// How often the auto-sized budget is re-evaluated and the traffic
/// counters are saved.
pub const CACHE_CHECK_MS: f64 = 10.0 * 60_000.0;

#[derive(Default)]
pub(crate) struct CacheState {
    /// Whether the `links` table has any group (dedup or manual links).
    pub links_present: bool,
    /// Queue keys whose other copies were already looked up.
    pub alts_checked: std::collections::HashSet<crate::api::QueueKey>,
    /// Items skipped in a row because they cannot play offline.
    pub offline_skips: u32,
    /// Whether the "skipping what isn't offline" notice was shown for the
    /// current run of skips.
    pub offline_notice: bool,
    /// The offline marks a clear submitted to a remote room, until its
    /// verdict: refused as stale (a peer's op landed first), the clear runs
    /// once more on the room's document. See `clear_offline_skips`.
    pub offline_clear_sent: Option<std::collections::BTreeSet<QueueKey>>,
    pub last_check: f64,
}

/// How often an artwork ask may re-probe an unreachable account.
const ART_REPROBE_MS: f64 = 30_000.0;

impl Actor {
    pub(crate) fn is_offline(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(|n| n.kind == NetworkKind::Offline)
    }

    /// This account's server can't answer now: the device is offline, or
    /// the server didn't answer its last probe. An ask that would need it
    /// (artwork, artist and album notes, top songs, a live catalogue page,
    /// an export) then answers from what is cached, or with nothing, at
    /// once instead of waiting out a connect timeout. Only a fail-fast
    /// signal: what counts as offline elsewhere is not this.
    ///
    /// Only a probe marks an account reachable again, so an ask that finds
    /// it unreachable probes it (at most every [`ART_REPROBE_MS`]): answers
    /// come back with the server rather than with the next network change.
    pub(crate) fn server_unreachable(&mut self, source: &str) -> bool {
        if self.is_offline() {
            return true;
        }
        let Some(a) = self.accounts.for_source(source) else {
            return false;
        };
        if a.info.reachable || a.probing {
            return false;
        }
        let id = a.info.id.clone();
        let now = self.now();
        if now - self.art_probe_at >= ART_REPROBE_MS {
            self.art_probe_at = now;
            self.probe_account(&id);
        }
        true
    }

    /// Covers and lyrics of every account's downloads that are not kept
    /// yet, in the background. They wait with the downloads (offline, or on
    /// a metered connection with `downloads.wifiOnly`).
    pub(crate) fn keep_download_covers(&mut self) {
        if self.jobs.hold(JobKind::Download).is_some() {
            return;
        }
        let sizes = crate::cache::download_cover_sizes(self.cfg.platform);
        for sid in self.accounts.ids() {
            if self
                .accounts
                .for_source(&sid)
                .is_some_and(|a| !a.info.reachable && !a.probing)
            {
                continue; // its probe's success starts it
            }
            let Some(provider) = self.provider_for(&sid) else {
                continue;
            };
            let caches = self.caches.clone();
            self.spawn(async move {
                caches.keep_download_covers(provider.clone(), sizes).await;
                caches.keep_download_lyrics(provider).await;
            });
        }
    }

    /// Playable with no network: downloaded, or complete in the stream
    /// cache (in the profile playback asks for, the original, or another
    /// complete variant).
    pub(crate) fn available_offline(&self, track: &Track) -> bool {
        if matches!(
            self.downloads.downloaded_path(&track.server_id, &track.id),
            Ok(Some(_))
        ) {
            return true;
        }
        let profile = self.downloads.track_profile(track);
        matches!(
            self.downloads
                .cache_lookup(&track.server_id, &track.id, profile.as_ref(), false),
            Ok(Some(_))
        )
    }

    /// Record what eviction weighs when `item` is loaded: the track being
    /// left early is a skip; an autoplay pick is marked; a track about to
    /// play is no longer a primed-but-never-played entry.
    pub(crate) fn note_cache_signals(
        &mut self,
        item: &QueueItem,
        track: &Track,
        transitioned: bool,
        play: bool,
    ) {
        if self.playback.loaded
            && !transitioned
            && self.playback.doc_key.as_deref() != Some(item.key.as_str())
        {
            self.note_left_early();
        }
        let dl = self.downloads.clone();
        let record = |sid: &str, tid: &str, s: CacheSignal| {
            if let Err(e) = dl.cache_signal(sid, tid, s) {
                tracing::debug!(target: "hocket_core", error = %e, "cache signal");
            }
        };
        if matches!(item.source, QueueSource::Autoplay { .. }) {
            record(&track.server_id, &track.id, CacheSignal::Autoplay);
        }
        if play {
            record(&track.server_id, &track.id, CacheSignal::Played);
        }
    }

    /// The loaded track is being left: before [`EARLY_SKIP_MS`] (or half
    /// its length) that is a skip.
    pub(crate) fn note_left_early(&mut self) {
        let Some(prev) = self.playback.track.as_ref() else {
            return;
        };
        let pos = self.playback.position_now(self.now());
        if pos < EARLY_SKIP_MS.min(prev.duration_ms / 2) {
            if let Err(e) =
                self.downloads
                    .cache_signal(&prev.server_id, &prev.id, CacheSignal::Skipped)
            {
                tracing::debug!(target: "hocket_core", error = %e, "cache signal");
            }
        }
    }

    /// Playable with no network here: [`available_offline`](Self::available_offline),
    /// and not on a remote renderer, which fetches everything from the server.
    pub(crate) fn playable_offline(&self, track: &Track) -> bool {
        self.renderer.is_none() && self.available_offline(track)
    }

    /// Offline, an item that is neither downloaded nor fully cached is
    /// skipped (as unavailable on this device) instead of failing to load.
    /// `true` when it was skipped and must not be loaded.
    pub(crate) fn skip_if_unavailable_offline(&mut self, item: &QueueItem, track: &Track) -> bool {
        if !self.is_offline() || !self.owns_transport() || self.playable_offline(track) {
            self.cache.offline_skips = 0;
            self.cache.offline_notice = false;
            return false;
        }
        self.cache.offline_skips += 1;
        tracing::debug!(target: "hocket::player", key = %item.key, track = %track.id, "offline, and neither downloaded nor cached: skipping");
        if self.cache.offline_skips > MAX_OFFLINE_SKIPS {
            self.cache.offline_skips = 0;
            self.playback.want_playing = false;
            self.player_notice(
                PlayerNoticeCode::NothingAvailableOffline,
                "Nothing in the queue is available offline",
                None,
            );
            return true;
        }
        if !self.cache.offline_notice {
            self.cache.offline_notice = true;
            self.player_notice(
                PlayerNoticeCode::OfflineSkipping,
                "Offline: skipping tracks that aren't downloaded or cached",
                None,
            );
        }
        // Skipped on the next turn of the loop (never from inside the
        // reaction that is loading it).
        let _ = self.tx.send(ActorMsg::Internal(Internal::SkipOffline {
            key: item.key.clone(),
        }));
        true
    }

    pub(crate) fn on_skip_offline(&mut self, key: QueueKey) {
        let current = self
            .doc()
            .and_then(|d| d.current.as_ref())
            .map(|c| c.key.clone());
        if current.as_deref() == Some(key.as_str()) && self.owns_transport() {
            self.playback.want_playing = true;
            // Marked as an offline skip (cleared when the network returns),
            // not as a failure; the offline notice already said why.
            self.local_reduced_op(QueueOp::SkipOffline { key: key.clone() }, |e| {
                !matches!(e, Effect::Skipped { .. })
            });
            // Marks stay on the entries (nothing is consumed), so a queue with
            // nothing playable offline stops here rather than looping: say why.
            let stuck = self.doc().is_some_and(|d| {
                d.current.as_ref().map(|c| &c.key) == Some(&key)
                    && d.history
                        .iter()
                        .chain(d.current.iter())
                        .chain(d.upcoming.iter())
                        .all(|i| i.unavailable)
            });
            if stuck {
                self.cache.offline_skips = 0;
                self.playback.want_playing = false;
                self.player_notice(
                    PlayerNoticeCode::NothingAvailableOffline,
                    "Nothing in the queue is available offline",
                    None,
                );
            }
        }
    }

    /// Autoplay while offline: tracks that play without a network, nearest
    /// the listening first (same artist, then genre), least recently played
    /// first, never what the queue already holds.
    pub(crate) fn offline_autoplay_picks(
        &self,
        seeds: &crate::autoplay::SeedInput,
        recently_autoplayed: &[TrackId],
        want: usize,
    ) -> Vec<crate::autoplay::AutoplayPick> {
        // Autoplay stays within the seed's account.
        let seed = seeds.recent.first().and_then(|s| {
            self.db
                .track_ref(&TrackRef::new(s.server_id.clone(), s.id.clone()))
                .ok()
                .flatten()
        });
        let Some(sid) = seed
            .as_ref()
            .map(|t| t.server_id.clone())
            .or_else(|| self.scope_account())
        else {
            return vec![];
        };
        let artist = seed.as_ref().and_then(|t| t.artist_id.clone());
        let genre = seed.as_ref().and_then(|t| t.genre.clone());
        let ids: Vec<String> = self
            .db
            .with_conn(|c| {
                let mut st = c.prepare_cached(
                    "SELECT id FROM tracks WHERE server_id = ?1 AND offline IN (1, 2)
                     ORDER BY (artist_id IS ?2 AND ?2 IS NOT NULL) DESC, (genre IS ?3 AND ?3 IS NOT NULL) DESC,
                              COALESCE(local_last_played, 0) ASC, id",
                )?;
                let rows = st.query_map(rusqlite::params![sid, artist, genre], |r| r.get(0))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap_or_default();
        let taken: std::collections::HashSet<&TrackId> = seeds
            .exclude
            .iter()
            .chain(seeds.recent.iter().map(|t| &t.id))
            .collect();
        let fresh: Vec<&String> = ids
            .iter()
            .filter(|id| !taken.contains(id) && !recently_autoplayed.contains(id))
            .collect();
        let pool: Vec<&String> = if fresh.is_empty() {
            ids.iter().filter(|id| !taken.contains(id)).collect()
        } else {
            fresh
        };
        pool.into_iter()
            .take(want)
            .filter_map(|id| {
                let track = self.db.track(id).ok().flatten()?;
                Some(crate::autoplay::AutoplayPick {
                    track: crate::subsonic::convert::summary_of(&track),
                    provider: AutoplayProvider::Random,
                    reason: "Available offline".into(),
                    score: None,
                })
            })
            .collect()
    }

    /// The stream cache's budget: `storage.cacheMaxBytes` when the user
    /// chose a size (any size, the old 2 GiB default included), otherwise
    /// (`null`, the default) sized from the cache volume. Enforced at once
    /// when it shrank.
    pub(crate) fn apply_cache_budget(&mut self) {
        let before = self.downloads.cache_budget();
        let user = self
            .settings
            .get(keys::STORAGE_CACHE_MAX_BYTES)
            .as_f64()
            .filter(|b| *b > 0.0);
        match user {
            Some(b) => {
                self.downloads.set_cache_budget(b);
                self.downloads.set_cache_budget_auto(false);
            }
            None => {
                let b = self.downloads.auto_cache_budget();
                self.downloads.set_cache_budget(b);
                self.downloads.set_cache_budget_auto(true);
            }
        }
        if self.downloads.cache_budget() < before {
            // Off the actor; what it evicts comes back as `StreamCacheChanged`.
            self.downloads.schedule_eviction();
        }
    }

    /// Every [`CACHE_CHECK_MS`]: re-size an automatic budget (free space
    /// moves) and save the traffic counters.
    pub(crate) fn cache_tick(&mut self, now: f64) {
        if now - self.cache.last_check < CACHE_CHECK_MS {
            return;
        }
        self.cache.last_check = now;
        self.apply_cache_budget();
        self.downloads.save_traffic();
    }
}
