//! Repeatable before/after benchmarks for:
//!  1. Coordinator <-> Device WebSocket bytes and frame counts across skips,
//!     reconnects, state syncs, and steady-state playback/idle keepalives.
//!  2. Rust `reduce(QueueOp::Next)` latency on large queues (n=500, 3000, 10000).
//!  3. Startup `emit_everything()` + `RequestSnapshot` event storm.
//!
//! Run with:
//!   cargo test -p hocket-core --features sim --release --test audit_perf_bench -- --nocapture

#![cfg(feature = "sim")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use hocket_core::api::*;
use hocket_core::connect::engine::{Engine, EngineConfig, Input, Output};
use hocket_core::connect::room::{Room, RoomConfig, RoomInput, RoomOutput};
use hocket_core::connect::session_adapter::RealReducer;
use hocket_core::connect::wire::{PlayRecord, WireMessage};
use hocket_core::connect::{PeerId, SessionOp};
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::session::{new_document, reduce, DeterministicEntropy, QueueOp, ReduceCtx};
use hocket_core::sim::SimTime;
use hocket_core::EventSink;
use parking_lot::Mutex;

/// Measure actual WebSocket frame bytes sent on the wire (`encode_frame`: CBOR + deflate).
fn wire_bytes(msg: &WireMessage) -> usize {
    msg.encode_frame().map(|b| b.len()).unwrap_or(0)
}

#[derive(Default, Debug, Clone)]
struct WireStats {
    up_frames: usize,
    up_bytes: usize,
    down_frames: usize,
    down_bytes: usize,
    by_kind: BTreeMap<String, (usize, usize)>,
}

impl WireStats {
    fn reset(&mut self) {
        *self = Self::default();
    }
    fn record(&mut self, dir_up: bool, msg: &WireMessage) {
        let bytes = wire_bytes(msg);
        if dir_up {
            self.up_frames += 1;
            self.up_bytes += bytes;
        } else {
            self.down_frames += 1;
            self.down_bytes += bytes;
        }
        let kind = format!("{:?}", msg.msg)
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or("Unknown")
            .to_string();
        let entry = self.by_kind.entry(kind).or_default();
        entry.0 += 1;
        entry.1 += bytes;
    }
    fn total_frames(&self) -> usize {
        self.up_frames + self.down_frames
    }
    fn total_bytes(&self) -> usize {
        self.up_bytes + self.down_bytes
    }
}

/// Minimal in-process Coordinator (`Room`) + N devices (`Engine`) harness that
/// pumps every `WireMessage` directly and accounts every byte transferred
/// between device 0 ("phone") and the coordinator.
struct CoordHarness {
    clock: Arc<SimTime>,
    room: Room,
    devices: Vec<(PeerId, Engine)>,
    stats: WireStats,
    next_peer: u64,
}

impl CoordHarness {
    fn new(scope: &str, with_peer: bool) -> Self {
        let clock = SimTime::new(1_700_000_000_000.0);
        let reducer = RealReducer::shared();
        let mut rcfg = RoomConfig::new(scope);
        rcfg.auth = hocket_core::connect::room::RoomAuth::Psk {
            psk: hocket_core::connect::auth::Psk::test("bench-coord"),
            device_id: hocket_core::connect::auth::COORDINATOR_ID.into(),
        };
        let room = Room::new(rcfg, clock.clone(), reducer, None);
        let mut h = CoordHarness {
            clock,
            room,
            devices: Vec::new(),
            stats: WireStats::default(),
            next_peer: 1,
        };
        h.add_device("phone", Platform::Android, scope);
        if with_peer {
            h.add_device("desktop", Platform::Linux, scope);
        }
        h.advance(1_500.0, 500.0);
        h
    }

    fn make_device(&self, id: &str, platform: Platform, scope: &str) -> Engine {
        let info = DeviceInfo {
            id: id.into(),
            name: id.into(),
            platform,
            app_version: "0.1.0".into(),
            playing: false,
            ready: false,
            last_seen: 0.0,
            is_self: true,
        };
        let mut cfg = EngineConfig::new(info, scope);
        cfg.coordinator_url = Some("wss://coord.example/".into());
        cfg.lan_enabled = false;
        cfg.auth.coordinator_psk = Some(hocket_core::connect::auth::Psk::test("bench-coord"));
        let doc = new_document(scope, format!("sid-{id}"), 0.0);
        Engine::new(cfg, self.clock.clone(), RealReducer::shared(), doc, None)
    }

    fn add_device(&mut self, id: &str, platform: Platform, scope: &str) {
        let peer: PeerId = format!("peer-{}", self.next_peer);
        self.next_peer += 1;
        let mut eng = self.make_device(id, platform, scope);
        let outs = eng.handle(Input::ConnectCoordinator);
        self.devices.push((peer, eng));
        let idx = self.devices.len() - 1;
        self.deliver_engine_outputs(idx, outs);
    }

    fn deliver_engine_outputs(&mut self, dev_idx: usize, outs: Vec<Output>) {
        let mut queue: std::collections::VecDeque<(usize, Output)> =
            outs.into_iter().map(|o| (dev_idx, o)).collect();
        let mut room_queue: std::collections::VecDeque<RoomOutput> = Default::default();

        while !queue.is_empty() || !room_queue.is_empty() {
            while let Some((idx, o)) = queue.pop_front() {
                match o {
                    Output::Connect {
                        attempt_id,
                        candidates,
                    } => {
                        let url = candidates
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "wss://coord.example/".into());
                        let peer = self.devices[idx].0.clone();
                        let ro = self.room.handle(RoomInput::Connected(peer.clone()));
                        room_queue.extend(ro);
                        let eo = self.devices[idx].1.handle(Input::Connected {
                            attempt_id,
                            peer,
                            url,
                        });
                        for eo_item in eo {
                            queue.push_back((idx, eo_item));
                        }
                    }
                    Output::WireOut { peer: _, msg } => {
                        let peer = self.devices[idx].0.clone();
                        if idx == 0 {
                            self.stats.record(true, &msg);
                        }
                        let ro = self.room.handle(RoomInput::Message(peer, msg));
                        room_queue.extend(ro);
                    }
                    Output::Disconnect { peer } => {
                        let ro = self.room.handle(RoomInput::Disconnected(peer));
                        room_queue.extend(ro);
                    }
                    _ => {}
                }
            }
            while let Some(ro) = room_queue.pop_front() {
                if let RoomOutput::Send(peer, msg) = ro {
                    if let Some(idx) = self.devices.iter().position(|(p, _)| *p == peer) {
                        if idx == 0 {
                            self.stats.record(false, &msg);
                        }
                        let eo = self.devices[idx].1.handle(Input::WireIn { peer, msg });
                        for eo_item in eo {
                            queue.push_back((idx, eo_item));
                        }
                    }
                }
            }
        }
    }

    fn pump(&mut self) {
        for _ in 0..4 {
            let ro = self.room.handle(RoomInput::Tick);
            for o in ro {
                if let RoomOutput::Send(peer, msg) = o {
                    if let Some(idx) = self.devices.iter().position(|(p, _)| *p == peer) {
                        if idx == 0 {
                            self.stats.record(false, &msg);
                        }
                        let eo = self.devices[idx].1.handle(Input::WireIn { peer, msg });
                        self.deliver_engine_outputs(idx, eo);
                    }
                }
            }
            for idx in 0..self.devices.len() {
                let eo = self.devices[idx].1.handle(Input::Tick);
                self.deliver_engine_outputs(idx, eo);
            }
        }
    }

    fn advance(&mut self, ms: f64, step_ms: f64) {
        let mut left = ms;
        while left > 0.0 {
            let dt = left.min(step_ms);
            self.clock.advance(dt);
            self.pump();
            left -= dt;
        }
    }

    fn send_input(&mut self, idx: usize, input: Input) {
        let eo = self.devices[idx].1.handle(input);
        self.deliver_engine_outputs(idx, eo);
    }

    /// Seed realistic playback state on phone: 500-track playlist + 10 saved
    /// queues (50 tracks each) + 30 settings + 50 stash entries + 50 scrobbles.
    fn seed_realistic_state(&mut self) {
        for sq in 0..10 {
            let tracks = (0..50)
                .map(|i| TrackRef::new("srv", format!("sq{sq}_t{i:03}")))
                .collect();
            self.send_input(
                0,
                Input::LocalOp {
                    op: SessionOp::PlayContext {
                        outgoing_finished: false,
                        args: PlayContextArgs {
                            context: QueueContext {
                                source: "srv".into(),
                                kind: ContextKind::Album {
                                    id: format!("alb-{sq}"),
                                },
                                label: format!("Album {sq}"),
                                sort: SortOrder::Default,
                                tracks,
                            },
                            start_index: Some(0),
                            shuffle: false,
                            save_outgoing: true,
                            start_position_ms: None,
                        },
                    },
                },
            );
            self.clock.advance(100.0);
        }
        let tracks = (0..500)
            .map(|i| TrackRef::new("srv", format!("t{i:04}")))
            .collect();
        self.send_input(
            0,
            Input::LocalOp {
                op: SessionOp::PlayContext {
                    outgoing_finished: false,
                    args: PlayContextArgs {
                        context: QueueContext {
                            source: "srv".into(),
                            kind: ContextKind::Playlist {
                                id: "pl-big".into(),
                            },
                            label: "Big Mix".into(),
                            sort: SortOrder::Default,
                            tracks,
                        },
                        start_index: Some(0),
                        shuffle: false,
                        save_outgoing: true,
                        start_position_ms: None,
                    },
                },
            },
        );
        // Sync saved queues as Actor::on_document_changed does.
        let (sq, del) = {
            let d = self.devices[0].1.document();
            (d.saved_queues.clone(), d.saved_queue_deletions.clone())
        };
        self.send_input(
            0,
            Input::SavedQueuesChanged {
                queues: sq,
                deletions: del,
            },
        );
        // Claim transport lease & stamp playing
        self.send_input(0, Input::ClaimTransport { takeover: true });
        self.send_input(
            0,
            Input::LocalStamp {
                key: self.devices[0]
                    .1
                    .document()
                    .current
                    .as_ref()
                    .map(|c| c.key.clone()),
                track_id: Some(TrackRef::new("srv", "t0000")),
                position: PositionStamp {
                    position_ms: 0,
                    taken_at: self.clock.now_ms(),
                    rate: 1.0,
                    is_playing: true,
                },
                played_ms: 0,
                started_at: self.clock.now_ms(),
                scrobbled: false,
                volume: Some(DeviceVolume {
                    volume: 0.8,
                    muted: false,
                }),
                renderer: None,
            },
        );
        // 30 synced settings
        for i in 0..30 {
            self.send_input(
                0,
                Input::SettingChanged(Setting {
                    key: format!("display.setting_{i:02}"),
                    value: format!("\"value_{i:02}\""),
                    updated_at: self.clock.now_ms(),
                    scope: SettingScope::AccountSynced,
                }),
            );
        }
        // 50 stash entries
        let stash: Vec<StashEntry> = (0..50)
            .map(|i| StashEntry {
                entry_id: format!("st-{i:03}"),
                track: TrackRef::new("srv", format!("t{i:04}")),
                sort_key: i as f64,
                added_at: self.clock.now_ms(),
                updated_at: self.clock.now_ms(),
                removed: false,
                removed_at: 0.0,
                title: format!("Stashed Song Number {i}"),
                artist: Some("Example Artist Name".into()),
                album: Some("Example Album Title".into()),
                cover_art: Some(format!("al-{i:03}")),
                duration_ms: 215_000,
                origin_device: "phone".into(),
            })
            .collect();
        self.send_input(0, Input::StashChanged(stash));
        // 50 known scrobbles
        for i in 0..50 {
            self.send_input(
                0,
                Input::ScrobbleReached {
                    track_id: TrackRef::new("srv", format!("sc-{i:03}")),
                    started_at: 1_700_000_000_000.0 + (i as f64) * 200_000.0,
                },
            );
        }
        self.advance(5_000.0, 1_000.0);
    }

    fn simulate_phone_skip(&mut self) {
        let before = self.devices[0].1.document().clone();
        let before_rev = before.revision;
        self.send_input(
            0,
            Input::LocalOp {
                op: SessionOp::Next,
            },
        );
        self.send_input(
            0,
            Input::UndoEntryCreated {
                entry: UndoEntry {
                    id: format!("u{}", before_rev),
                    label: "Next track".into(),
                    device_id: "phone".into(),
                    at: self.clock.now_ms(),
                    note: None,
                    replaces_queue: false,
                },
                before_revision: before_rev,
                before: Some(before),
            },
        );
        self.pump();
    }
}

#[test]
fn measure_coordinator_device_bandwidth() {
    // --- Scenario A: 10 track skips while ALONE in room ---
    {
        let mut h = CoordHarness::new("s", false);
        h.seed_realistic_state();
        h.stats.reset();
        for _ in 0..10 {
            h.simulate_phone_skip();
            h.clock.advance(500.0);
        }
        println!(
            "MEASURE coord_bw skips_10_alone: frames={} up_bytes={} down_bytes={} total_bytes={} kinds={:?}",
            h.stats.total_frames(),
            h.stats.up_bytes,
            h.stats.down_bytes,
            h.stats.total_bytes(),
            h.stats.by_kind
        );
        assert!(
            h.stats.total_bytes() < 5_000,
            "10 skips alone regressed to {} B",
            h.stats.total_bytes()
        );
    }

    // --- Scenario B: 10 track skips WITH 1 PEER in room ---
    {
        let mut h = CoordHarness::new("s", true);
        h.seed_realistic_state();
        h.stats.reset();
        for _ in 0..10 {
            h.simulate_phone_skip();
            h.clock.advance(500.0);
        }
        println!(
            "MEASURE coord_bw skips_10_with_peer: frames={} up_bytes={} down_bytes={} total_bytes={} kinds={:?}",
            h.stats.total_frames(),
            h.stats.up_bytes,
            h.stats.down_bytes,
            h.stats.total_bytes(),
            h.stats.by_kind
        );
        assert!(
            h.stats.total_bytes() < 8_000,
            "10 skips with peer regressed to {} B (UndoEntryShared before omitted?)",
            h.stats.total_bytes()
        );
    }

    // --- Scenario C: Clean mobile reconnect (0 state changes) ---
    {
        let mut h = CoordHarness::new("s", false);
        h.seed_realistic_state();
        h.stats.reset();
        let peer = h.devices[0].0.clone();
        let _ = h.room.handle(RoomInput::Disconnected(peer.clone()));
        h.send_input(0, Input::Disconnected { peer });
        h.advance(5_000.0, 500.0);
        println!(
            "MEASURE coord_bw clean_reconnect_zero_changes: frames={} up_bytes={} down_bytes={} total_bytes={} kinds={:?}",
            h.stats.total_frames(),
            h.stats.up_bytes,
            h.stats.down_bytes,
            h.stats.total_bytes(),
            h.stats.by_kind
        );
        assert!(
            h.stats.total_bytes() < 4_000,
            "clean reconnect regressed to {} B",
            h.stats.total_bytes()
        );
    }

    // --- Scenario D: State mutations (1 setting + 1 stash edit + 10 plays pushed + 1 library edit) ---
    {
        let mut h = CoordHarness::new("s", false);
        h.seed_realistic_state();
        h.stats.reset();
        h.send_input(
            0,
            Input::SettingChanged(Setting {
                key: "display.setting_00".into(),
                value: "\"updated\"".into(),
                updated_at: h.clock.now_ms() + 10.0,
                scope: SettingScope::AccountSynced,
            }),
        );
        let mut stash = h.devices[0].1.stash().to_vec();
        stash.push(StashEntry {
            entry_id: "st-new".into(),
            track: TrackRef::new("srv", "t0499"),
            sort_key: 50.0,
            added_at: h.clock.now_ms() + 20.0,
            updated_at: h.clock.now_ms() + 20.0,
            removed: false,
            removed_at: 0.0,
            title: "Newly Stashed".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            cover_art: Some("al-new".into()),
            duration_ms: 200_000,
            origin_device: "phone".into(),
        });
        h.send_input(0, Input::StashChanged(stash));
        let plays: Vec<PlayRecord> = (0..10)
            .map(|i| PlayRecord {
                track_id: TrackRef::new("srv", format!("t{i:04}")),
                played_at: h.clock.now_ms() + (i as f64) * 1000.0,
                played_ms: 180_000,
                device_id: "phone".into(),
                seq: 0,
            })
            .collect();
        h.send_input(0, Input::PushPlays { batch: 1, plays });
        h.send_input(
            0,
            Input::LibraryEdited {
                items: vec![LibraryItemState {
                    kind: LibraryItemKind::Track,
                    id: "t0001".into(),
                    server_id: "srv".into(),
                    rating: 5,
                    loved: true,
                }],
                playlists: vec![],
            },
        );
        h.pump();
        println!(
            "MEASURE coord_bw state_mutations_alone: frames={} up_bytes={} down_bytes={} total_bytes={} kinds={:?}",
            h.stats.total_frames(),
            h.stats.up_bytes,
            h.stats.down_bytes,
            h.stats.total_bytes(),
            h.stats.by_kind
        );
    }

    // --- Scenario E: 10 min playback + 10 min paused with 1 idle peer online ---
    {
        let mut h = CoordHarness::new("s", true);
        h.seed_realistic_state();
        h.stats.reset();
        h.advance(600_000.0, 1_000.0);
        let play_frames = h.stats.total_frames();
        let play_bytes = h.stats.total_bytes();
        h.send_input(
            0,
            Input::LocalStamp {
                key: h.devices[0]
                    .1
                    .document()
                    .current
                    .as_ref()
                    .map(|c| c.key.clone()),
                track_id: Some(TrackRef::new("srv", "t0000")),
                position: PositionStamp {
                    position_ms: 60_000,
                    taken_at: h.clock.now_ms(),
                    rate: 1.0,
                    is_playing: false,
                },
                played_ms: 60_000,
                started_at: h.clock.now_ms(),
                scrobbled: false,
                volume: Some(DeviceVolume {
                    volume: 0.8,
                    muted: false,
                }),
                renderer: None,
            },
        );
        h.stats.reset();
        h.advance(600_000.0, 1_000.0);
        let pause_frames = h.stats.total_frames();
        let pause_bytes = h.stats.total_bytes();
        println!(
            "MEASURE coord_bw keepalive_with_peer_10m: play_frames={play_frames} play_bytes={play_bytes} pause_frames={pause_frames} pause_bytes={pause_bytes}"
        );
    }
}

#[test]
fn measure_reduce_next_latency() {
    for n in [500usize, 3_000, 10_000] {
        let e = DeterministicEntropy::new(1);
        let ctx = ReduceCtx {
            now: 1.0,
            position_ms: 0,
            entropy: &e,
        };
        let context = QueueContext {
            source: "srv".into(),
            kind: ContextKind::Playlist { id: "p".into() },
            label: "Playlist".into(),
            sort: SortOrder::Default,
            tracks: (0..n)
                .map(|i| TrackRef::new("srv", format!("t{i:05}")))
                .collect(),
        };
        let mut doc = reduce(
            &new_document("s", "id".into(), 0.0),
            QueueOp::PlayContext {
                outgoing_finished: false,
                args: PlayContextArgs {
                    context,
                    start_index: Some(0),
                    shuffle: false,
                    save_outgoing: false,
                    start_position_ms: None,
                },
            },
            &ctx,
        )
        .unwrap()
        .0;
        let iters = 50u32;
        let start = Instant::now();
        for i in 0..iters {
            let c = ReduceCtx {
                now: f64::from(i + 2),
                position_ms: 0,
                entropy: &e,
            };
            doc = reduce(&doc, QueueOp::Next, &c).unwrap().0;
        }
        let elapsed = start.elapsed();
        let per_us = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters);
        println!(
            "MEASURE reduce_next n={n}: avg_us={per_us:.1} total_ms={:.2}",
            elapsed.as_secs_f64() * 1000.0
        );
    }
}

#[derive(Default)]
struct EventCounter {
    count: Mutex<usize>,
    setting_changed: Mutex<usize>,
    bytes: Mutex<usize>,
}

impl EventSink for EventCounter {
    fn on_event(&self, event: Event) {
        let mut ev = event;
        slim_ui_event(&mut ev);
        if matches!(ev, Event::SettingChanged { .. }) {
            *self.setting_changed.lock() += 1;
        }
        *self.count.lock() += 1;
        *self.bytes.lock() += serde_json::to_vec(&ev).map(|b| b.len()).unwrap_or(0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measure_startup_snapshot_event_storm() {
    let t = TestCore::start("snap", seeded_server(20, 200.0)).await;
    t.run_for(1_000.0).await;
    let counter = Arc::new(EventCounter::default());
    t.core.add_sink(counter.clone());
    t.dispatch(Command::RequestSnapshot);
    t.core.settle().await;
    println!(
        "MEASURE request_snapshot_storm: events={} settingChanged={} bytes={}",
        *counter.count.lock(),
        *counter.setting_changed.lock(),
        *counter.bytes.lock()
    );
    assert_eq!(
        *counter.setting_changed.lock(),
        0,
        "RequestSnapshot should not re-emit individual SettingChanged events"
    );
    assert!(
        *counter.count.lock() <= 25,
        "RequestSnapshot event storm regressed: {} events",
        *counter.count.lock()
    );
}
