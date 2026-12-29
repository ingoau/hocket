//! Android opens the library before a screen (or even a UI client) exists.
//! Share startup aggregates across subscribers and keep disk maintenance off
//! the actor that accepts playback commands.
use std::time::Instant;

use super::actor::Actor;
use super::{ActorMsg, Internal};
use crate::api::{Event, JobKind, JobWait, Pin, SourceId, StorageSummary};

/// Media buttons and background services can start a core without an activity.
const HEADLESS_GRACE_MS: f64 = 30_000.0;

#[derive(Default)]
pub(crate) struct Startup {
    deadline: Option<f64>,
    summaries: Option<Summaries>,
    pub computed: usize,
    pub reused: usize,
    /// Retained independently of the rolling logs for diagnostic exports.
    pub timings: Vec<(&'static str, u128)>,
}

struct Summaries {
    generation: u64,
    source: Option<SourceId>,
    hold: Option<JobWait>,
    pins: Vec<Pin>,
    storage: StorageSummary,
}

impl Startup {
    pub fn defer(&mut self, now: f64) {
        self.deadline = Some(now + HEADLESS_GRACE_MS);
    }

    pub fn due(&self, now: f64) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    pub fn record(&mut self, stage: &'static str, since: Instant) {
        self.timings.push((stage, since.elapsed().as_millis()));
    }
}

impl Actor {
    pub(super) fn emit_download_summaries(&mut self) {
        if self.startup.deadline.is_none() {
            self.emit(Event::PinsChanged { pins: self.pins() });
            self.emit(Event::StorageChanged {
                storage: self.storage_summary(),
            });
            return;
        }
        // Read the generation BEFORE the queries, so a concurrent write
        // invalidates these results even if it arrives between the two.
        let generation = self.db.summary_generation();
        let source = self.account_source();
        let hold = self.jobs.hold(JobKind::Download);
        let cached = self
            .startup
            .summaries
            .as_ref()
            .filter(|s| s.generation == generation && s.source == source && s.hold == hold);
        let (pins, storage) = if let Some(s) = cached {
            self.startup.reused += 1;
            let mut storage = s.storage.clone();
            self.downloads.refresh_storage_summary(&mut storage);
            (s.pins.clone(), storage)
        } else {
            self.startup.computed += 1;
            let since = Instant::now();
            let pins = self.pins();
            let storage_start = Instant::now();
            let storage = self.storage_summary();
            if self.startup.summaries.is_none() {
                self.startup
                    .timings
                    .push(("pins", storage_start.duration_since(since).as_millis()));
                self.startup.record("storage", storage_start);
            }
            self.startup.summaries = Some(Summaries {
                generation,
                source,
                hold,
                pins: pins.clone(),
                storage: storage.clone(),
            });
            (pins, storage)
        };
        self.emit(Event::PinsChanged { pins });
        self.emit(Event::StorageChanged { storage });
    }

    pub(crate) fn start_maintenance(&mut self) {
        if self.startup.deadline.take().is_none() {
            return;
        }
        self.startup.summaries = None;
        let epoch = self.db.account_epoch();
        let downloads = self.downloads.in_account_epoch(epoch);
        let jobs = self.jobs.clone();
        let db = self.db.in_account_epoch(epoch);
        let tx = self.tx.clone();
        self.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let start = Instant::now();
                let files = downloads
                    .reconcile_downloads(&jobs)
                    .map_err(|e| e.to_string());
                let verified = Instant::now();
                let cache = downloads
                    .run_startup_maintenance()
                    .map_err(|e| e.to_string());
                let swept = Instant::now();
                if let Err(error) = db.repair_lyrics_index() {
                    tracing::warn!(%error, "repairing lyrics index");
                }
                let timings = [
                    (
                        "verify_downloads",
                        verified.duration_since(start).as_millis(),
                    ),
                    (
                        "reconcile_cache",
                        swept.duration_since(verified).as_millis(),
                    ),
                    ("repair_lyrics", swept.elapsed().as_millis()),
                ];
                Internal::StartupMaintenance {
                    epoch,
                    files,
                    cache,
                    timings,
                }
            })
            .await;
            match result {
                Ok(done) => {
                    let _ = tx.send(ActorMsg::Internal(done));
                }
                Err(error) => tracing::warn!(%error, "startup maintenance failed"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{AudioMode, Command, CoreConfig, Platform, Query, QueryResult};
    use crate::core::test_support::{EventLog, TestBackend, TestOptions};
    use crate::core::Core;
    use crate::sim::SimTime;
    use std::sync::Arc;

    #[tokio::test]
    async fn android_replays_summaries_and_runs_maintenance_once_after_draw_or_headless_timeout() {
        for headless in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let clock = SimTime::new(1_700_000_000_000.0);
            // Keep sync jobs from invalidating the summaries during this replay.
            let core = Core::new_for_test_with(
                CoreConfig {
                    data_dir: dir.path().join("data").to_string_lossy().into_owned(),
                    cache_dir: dir.path().join("cache").to_string_lossy().into_owned(),
                    device_id: "phone".into(),
                    device_name: "Phone".into(),
                    platform: Platform::Android,
                    app_version: "test".into(),
                    audio: AudioMode::None,
                    coordinator_listen: None,
                },
                clock.clone(),
                TestOptions {
                    backend: TestBackend::scripted(clock.clone()).0,
                    api: None,
                    server_url: String::new(),
                    password: String::new(),
                    net: None,
                    lyrics_http: None,
                    seed: 1,
                    reducer: None,
                    ytm_http: None,
                },
            )
            .unwrap();
            let events = Arc::new(EventLog::default());
            core.add_sink(events.clone());
            core.dispatch(Command::Start).unwrap();
            core.dispatch(Command::RequestSnapshot).unwrap();
            core.settle().await;
            let replay = events.take();
            let from = replay
                .iter()
                .position(|e| matches!(e, Event::Snapshot { .. }))
                .unwrap();
            assert!(replay[from..]
                .iter()
                .any(|e| matches!(e, Event::PinsChanged { .. })));
            assert!(replay[from..]
                .iter()
                .any(|e| matches!(e, Event::StorageChanged { .. })));
            let QueryResult::Text(before) = core.query(Query::Diagnostics).await.unwrap() else {
                panic!()
            };
            for label in ["database_open=", "snapshot_delivery=", "pins=", "storage="] {
                assert!(before.contains(label), "{before}");
            }
            assert!(before.contains("db_migrate="));
            assert!(
                before.contains("startup summaries: computed=1 reused=1"),
                "{before}"
            );
            assert!(!before.contains("verify_downloads="));
            if headless {
                clock.advance(HEADLESS_GRACE_MS);
                core.tick().unwrap();
            } else {
                core.dispatch(Command::FirstScreenReady).unwrap();
            }
            core.settle().await;
            let QueryResult::Text(after) = core.query(Query::Diagnostics).await.unwrap() else {
                panic!()
            };
            assert!(after.contains("verify_downloads="), "{after}");
            core.dispatch(Command::FirstScreenReady).unwrap();
            core.settle().await;
            let QueryResult::Text(again) = core.query(Query::Diagnostics).await.unwrap() else {
                panic!()
            };
            assert_eq!(again.matches("repair_lyrics=").count(), 1);
            core.shutdown().await;
        }
    }
}
