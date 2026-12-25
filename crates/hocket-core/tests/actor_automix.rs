//! AutoMix in the core (`docs/automix.md` → *Core behaviour*): the plans the
//! actor attaches to the sources it hands the scripted backend, the
//! transition reports, Next during a mix, lock-in and late edits, the
//! setting and the record store.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::audio::scripted::ScriptedCall;
use hocket_core::automix::store::fingerprint_of;
use hocket_core::automix::ANALYSIS_VERSION;
use hocket_core::core::test_support::{seeded_server, TestCore};

/// 200 s tracks; t0..t3 are album al0 tracks 1..4, t4..t7 album al1 5..8.
async fn synced_core(name: &str) -> TestCore {
    let t = TestCore::start(name, seeded_server(8, 200.0)).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t
}

async fn set_mode(t: &TestCore, mode: TransitionMode) {
    t.run(Command::SetTransitionSettings {
        settings: TransitionSettings {
            mode,
            crossfade_seconds: 6.0,
            style: Default::default(),
        },
    })
    .await;
}

/// Plays `ids` (as a selection, in order) from the start.
async fn play(t: &TestCore, ids: &[&str]) {
    t.run(Command::PlayTracks {
        tracks: TrackRef::list(&t.server_id, ids.iter().map(|s| s.to_string())),
        start_index: 0,
        label: "Sel".into(),
        shuffle: false,
        start_position_ms: 0,
    })
    .await;
    t.run_for(500.0).await;
}

fn loads(t: &TestCore) -> usize {
    t.backend
        .log()
        .iter()
        .filter(|c| matches!(c, ScriptedCall::Load { .. }))
        .count()
}

fn transition_started(t: &TestCore) -> bool {
    t.backend.is_mixing()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setting_round_trips_and_defaults_to_off() {
    let t = synced_core("set").await;
    match t.query(Query::Transitions).await {
        QueryResult::Transitions(s) => assert_eq!(s.mode, TransitionMode::Off),
        other => panic!("{other:?}"),
    }
    set_mode(&t, TransitionMode::AutoMix).await;
    match t.query(Query::Transitions).await {
        QueryResult::Transitions(s) => {
            assert_eq!(s.mode, TransitionMode::AutoMix);
            assert_eq!(s.crossfade_seconds, 6.0);
            assert_eq!(s.style, hocket_core::api::MixStyle::Seamless);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_style_change_replans_the_preloaded_song_and_survives_mode_switches() {
    let t = synced_core("style").await;
    for id in ["t0", "t4"] {
        let track = t.open_db().track(id).unwrap().unwrap();
        let bands = BandEnvelope {
            bass: vec![-15; 600],
            mid: vec![-18; 600],
            air: vec![-25; 600],
            width: vec![-12; 600],
            ..Default::default()
        };
        let voices = VocalCurve {
            start_ms: 0,
            hop_ms: 100,
            voice: vec![0.; 600],
        };
        let record = AnalysisRecord {
            version: ANALYSIS_VERSION,
            analyser: "test".into(),
            produced_by: AnalysisProducer::Desktop,
            source: fingerprint_of(&track),
            duration_ms: track.duration_ms,
            audible_end_ms: track.duration_ms,
            head_bands: bands.clone(),
            tail_bands: BandEnvelope {
                start_ms: 140_000,
                ..bands
            },
            head_vocals: voices.clone(),
            tail_vocals: VocalCurve {
                start_ms: 140_000,
                ..voices
            },
            bpm: Some(120.),
            beat_confidence: 1.,
            beats_ms: (0..=400).map(|i| i * 500).collect(),
            downbeats_ms: (0..=100).map(|i| i * 2000).collect(),
            ending: Ending::Stop,
            ..Default::default()
        };
        t.run(Command::StoreAnalysisRecord {
            track_id: id.into(),
            record: Box::new(record),
        })
        .await;
    }
    let mut settings = TransitionSettings {
        mode: TransitionMode::AutoMix,
        style: MixStyle::Dj,
        crossfade_seconds: 9.,
    };
    t.run(Command::SetTransitionSettings {
        settings: settings.clone(),
    })
    .await;
    play(&t, &["t0", "t4"]).await;
    let current = || t.backend.next_source().unwrap().mix_in.unwrap();
    assert_eq!(current().kind, TransitionKind::Blend);
    settings.style = MixStyle::Natural;
    t.run(Command::SetTransitionSettings {
        settings: settings.clone(),
    })
    .await;
    t.run_for(200.).await;
    assert_eq!(current().kind, TransitionKind::Cut);
    settings.style = MixStyle::Dj;
    for mode in [
        TransitionMode::AutoMix,
        TransitionMode::Off,
        TransitionMode::Crossfade,
        TransitionMode::AutoMix,
    ] {
        settings.mode = mode;
        t.run(Command::SetTransitionSettings {
            settings: settings.clone(),
        })
        .await;
        t.run_for(200.).await;
        let QueryResult::Transitions(saved) = t.query(Query::Transitions).await else {
            panic!("missing transitions")
        };
        assert_eq!(saved, settings);
        settings = saved;
    }
    assert_eq!(current().kind, TransitionKind::Blend);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_hands_over_no_plans() {
    let t = synced_core("off").await;
    play(&t, &["t0", "t4", "t1"]).await;
    assert_eq!(t.backend.current_source().unwrap().mix_out_ms, None);
    if let Some(next) = t.backend.next_source() {
        assert!(next.mix_in.is_none());
        assert!(next.mix_out_ms.is_none());
    }
}

/// A crossfade across albums: the follow-up carries the plan, the current
/// source its mix-out; the backend reports the start, and the session moves
/// to the incoming track at the handover, already some way in, without a load.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crossfade_moves_the_session_at_the_handover() {
    let t = synced_core("xf").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;

    let cur = t.backend.current_source().unwrap();
    let next = t.backend.next_source().expect("the follow-up is preloaded");
    assert_eq!(next.track.id, "t4");
    let plan = next.mix_in.clone().expect("t0 → t4 is mixed");
    assert_eq!(plan.kind, TransitionKind::Fade);
    assert_eq!(plan.tail_len_ms, 6_000);
    assert_eq!(plan.tail_start_ms, 194_000);
    assert_eq!(cur.mix_out_ms, Some(plan.tail_start_ms));
    // t4's own mix-out, planned from what follows it (t1, another album).
    assert!(next.mix_out_ms.is_some());
    let loads_before = loads(&t);

    // Into the tail, before the handover.
    t.run_for(194_000.0).await;
    assert!(transition_started(&t), "the tail plays");
    assert_eq!(t.current_track_id().await.as_deref(), Some("t0"));

    // Past the handover (3 s into the overlap).
    t.run_for(3_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    let pos = t.snapshot().await.transport.position.position_ms;
    assert!(
        (2_000..6_000).contains(&pos),
        "the incoming track is already some way in: {pos}"
    );
    assert_eq!(loads(&t), loads_before, "no reload at the handover");
    // The next follow-up (t1) is preloaded with its own plan.
    let after = t.backend.next_source().expect("t1 preloaded");
    assert_eq!(after.track.id, "t1");
    assert!(after.mix_in.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_album_in_track_order_is_not_mixed() {
    let t = synced_core("alb").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t1", "t4"]).await;
    let next = t.backend.next_source().expect("preloaded");
    assert_eq!(next.track.id, "t1");
    assert!(next.mix_in.is_none());
    assert_eq!(t.backend.current_source().unwrap().mix_out_ms, None);
    // t1 → t4 crosses albums: t1's mix-out is planned.
    assert!(next.mix_out_ms.is_some());
}

/// Next before the handover completes the transition: no reload, the
/// incoming track carries on where the mix had it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_during_a_transition_completes_it() {
    let t = synced_core("nxt").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(194_700.0 - 500.0).await;
    assert!(transition_started(&t));
    let loads_before = loads(&t);
    t.backend.clear_log();

    t.run(Command::Next).await;
    t.run_for(200.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    let log = t.backend.log();
    assert!(
        log.iter()
            .any(|c| matches!(c, ScriptedCall::CompleteTransition)),
        "{log:?}"
    );
    assert_eq!(loads(&t), 0, "no load (before: {loads_before})");
    assert!(!t.backend.is_mixing());
    let pos = t.snapshot().await.transport.position.position_ms;
    assert!(pos < 3_000, "B is where the mix had it: {pos}");

    // Next after the handover is an ordinary skip.
    t.run(Command::Next).await;
    t.run_for(500.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t1"));
}

/// A change to what plays next after lock-in keeps the committed tail start
/// and mixes into the new follow-up with a short fade.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_edit_keeps_the_tail_start() {
    let t = synced_core("late").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let committed = t.backend.current_source().unwrap().mix_out_ms.unwrap();

    // Within 30 s of the tail start.
    t.run_for(f64::from(committed) - 20_000.0).await;
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t5"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let next = t.backend.next_source().unwrap();
    assert_eq!(next.track.id, "t5");
    let plan = next.mix_in.expect("still mixed");
    assert_eq!(plan.kind, TransitionKind::Fade);
    assert_eq!(plan.tail_start_ms, committed, "the tail start is kept");
    assert_eq!(plan.tail_len_ms, 3_000, "max(2 s, crossfade / 2)");

    t.run_for(25_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t5"));
}

/// Before lock-in a new follow-up gets a fresh plan from the same tail start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_early_edit_plans_afresh() {
    let t = synced_core("early").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t5"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let plan = t.backend.next_source().unwrap().mix_in.unwrap();
    assert_eq!(plan.tail_len_ms, 6_000);
    assert_eq!(plan.tail_start_ms, 194_000);
}

/// Turning transitions on mid-track plans the preloaded follow-up; turning
/// them off drops the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_the_setting_replans_the_follow_up() {
    let t = synced_core("chg").await;
    play(&t, &["t0", "t4", "t1"]).await;
    set_mode(&t, TransitionMode::Crossfade).await;
    t.run_for(200.0).await;
    let next = t.backend.next_source().expect("preloaded once on");
    assert!(next.mix_in.is_some());

    set_mode(&t, TransitionMode::Off).await;
    t.run_for(200.0).await;
    if let Some(next) = t.backend.next_source() {
        assert!(next.mix_in.is_none());
    }
    // And the track ends without a mix.
    t.run_for(200_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    assert!(t.snapshot().await.transport.position.position_ms < 5_000);
}

/// Repeat-one never mixes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeat_one_is_not_mixed() {
    let t = synced_core("rep").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4"]).await;
    t.run(Command::SetRepeat {
        mode: RepeatMode::One,
    })
    .await;
    t.run_for(200.0).await;
    if let Some(next) = t.backend.next_source() {
        assert!(next.mix_in.is_none(), "{next:?}");
    }
}

/// A seek during the transition cancels it: A plays on from the seek.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seek_cancels_the_transition() {
    let t = synced_core("seek").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(194_700.0 - 500.0).await;
    assert!(transition_started(&t));
    t.run(Command::SeekTo {
        position_ms: 100_000,
    })
    .await;
    t.run_for(5_000.0).await;
    assert!(!t.backend.is_mixing());
    assert_eq!(t.current_track_id().await.as_deref(), Some("t0"));
    // It mixes again at the tail start.
    t.run_for(91_000.0).await;
    assert!(transition_started(&t));
}

/// A stored record is kept, can be read back and is used by the planner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_record_shapes_the_plan() {
    let t = synced_core("rec").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    let track = t.open_db().track("t0").unwrap().unwrap();
    let record = AnalysisRecord {
        version: ANALYSIS_VERSION,
        analyser: "test".into(),
        produced_by: AnalysisProducer::Device,
        source: fingerprint_of(&track),
        duration_ms: track.duration_ms,
        audible_end_ms: 180_000,
        ..Default::default()
    };
    t.run(Command::StoreAnalysisRecord {
        track_id: "t0".into(),
        record: Box::new(record),
    })
    .await;
    match t
        .query(Query::TrackAnalysis {
            track_id: "t0".into(),
        })
        .await
    {
        QueryResult::Analysis(Some(r)) => assert_eq!(r.audible_end_ms, 180_000),
        other => panic!("{other:?}"),
    }

    play(&t, &["t0", "t4"]).await;
    let plan = t.backend.next_source().unwrap().mix_in.unwrap();
    assert_eq!(plan.tail_start_ms, 174_000, "fades out by the audible end");
}

/// Positions the core stamped (`TransportChanged`) since the last clear.
fn stamped_positions(t: &TestCore) -> Vec<Ms> {
    t.events
        .all()
        .iter()
        .filter_map(|e| match e {
            Event::TransportChanged { transport } => Some(transport.position.position_ms),
            _ => None,
        })
        .collect()
}

/// A follow-up with a plan that the backend joined gaplessly (the seek went
/// past the tail start, so no mix started) starts at 0, not at the plan's
/// handover position.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_mix_joins_from_the_start() {
    let t = synced_core("skip").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    assert!(t.backend.next_source().unwrap().mix_in.is_some());
    t.run(Command::SeekTo {
        position_ms: 197_000,
    })
    .await;
    t.events.clear();
    t.run_for(4_000.0).await;
    assert!(!transition_started(&t));
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    let stamps = stamped_positions(&t);
    assert!(
        stamps.iter().all(|p| !(1_500..190_000).contains(p)),
        "B was never placed past its start: {stamps:?}"
    );
}

/// Stores a record for `id` whose audio ends `audible_end_ms` in.
async fn store_audible_end(t: &TestCore, id: &str, audible_end_ms: Ms) {
    let track = t.open_db().track(id).unwrap().unwrap();
    let record = AnalysisRecord {
        version: ANALYSIS_VERSION,
        analyser: "test".into(),
        produced_by: AnalysisProducer::Device,
        source: fingerprint_of(&track),
        duration_ms: track.duration_ms,
        audible_end_ms,
        ..Default::default()
    };
    t.run(Command::StoreAnalysisRecord {
        track_id: id.into(),
        record: Box::new(record),
    })
    .await;
}

/// Right after a handover onto a track whose tail start is near, no plan
/// into the track after has been handed to the backend yet: it gets a full
/// plan, not a late-edit fade.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_track_after_a_handover_gets_a_full_plan() {
    let t = synced_core("short").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    store_audible_end(&t, "t4", 30_000).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(194_000.0 + 3_500.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    let next = t.backend.next_source().expect("t1 preloaded");
    assert_eq!(next.track.id, "t1");
    let plan = next.mix_in.expect("t4 → t1 is mixed");
    assert_eq!(plan.tail_len_ms, 6_000, "a full plan: {plan:?}");
    assert_eq!(plan.tail_start_ms, 24_000);
}

/// After lock-in a context rule (here the sleep timer's end-of-track) still
/// drops the committed plan: A plays out and nothing is mixed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_rule_after_lock_in_drops_the_plan() {
    let t = synced_core("ctx").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let committed = t.backend.current_source().unwrap().mix_out_ms.unwrap();
    t.run_for(f64::from(committed) - 20_000.0).await;
    t.run(Command::SetSleepTimer {
        timer: Some(SleepTimer {
            ends_at: None,
            stop_at_end_of_track: true,
        }),
    })
    .await;
    t.run_for(200.0).await;
    if let Some(next) = t.backend.next_source() {
        assert!(next.mix_in.is_none(), "{next:?}");
    }
    t.run_for(25_000.0).await;
    assert!(!transition_started(&t));
}

/// After lock-in a new follow-up the pair rules would not mix (here the next
/// track of the same album) still gets the late-edit fade: the current
/// source may already be clipped at the committed tail start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_edit_the_pair_rules_refuse_still_fades() {
    let t = synced_core("latealb").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t2"]).await;
    let committed = t.backend.current_source().unwrap().mix_out_ms.unwrap();
    t.run_for(f64::from(committed) - 20_000.0).await;
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t1"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let next = t.backend.next_source().unwrap();
    assert_eq!(next.track.id, "t1");
    let plan = next.mix_in.expect("the edit wins: still faded");
    assert_eq!(plan.kind, TransitionKind::Fade);
    assert_eq!(plan.tail_start_ms, committed);
    assert_eq!(plan.tail_len_ms, 3_000);
}

/// A record that doesn't match the track's file is dropped, and never
/// replaces a usable one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_for_another_file_is_not_stored() {
    let t = synced_core("fp").await;
    store_audible_end(&t, "t0", 180_000).await;
    let track = t.open_db().track("t0").unwrap().unwrap();
    let mut other = fingerprint_of(&track);
    other.duration_ms += 30_000;
    let record = AnalysisRecord {
        version: ANALYSIS_VERSION,
        analyser: "test".into(),
        produced_by: AnalysisProducer::Worker,
        source: other,
        duration_ms: track.duration_ms + 30_000,
        audible_end_ms: 150_000,
        ..Default::default()
    };
    t.run(Command::StoreAnalysisRecord {
        track_id: "t0".into(),
        record: Box::new(record),
    })
    .await;
    match t
        .query(Query::TrackAnalysis {
            track_id: "t0".into(),
        })
        .await
    {
        QueryResult::Analysis(Some(r)) => assert_eq!(r.audible_end_ms, 180_000),
        other => panic!("{other:?}"),
    }
}

/// The follow-up failing for good during its mix ends the transition: a
/// later edit preloads a new follow-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_failing_mid_mix_ends_the_transition() {
    let t = synced_core("fail").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(194_000.0).await;
    assert!(transition_started(&t));
    let next = t.backend.next_source().unwrap();
    t.backend.report(BackendReport::Error {
        key: next.key.clone(),
        message: "gone".into(),
        fatal: true,
    });
    t.run_for(100.0).await;
    t.backend.clear_log();
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t5"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let log = t.backend.log();
    assert!(
        log.iter()
            .any(|c| matches!(c, ScriptedCall::SetNext { next: Some(_) })),
        "{log:?}"
    );
}

/// The same track twice in a row (a duplicate queue entry) is never mixed
/// into itself, not even as a crossfade: it joins gaplessly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_track_twice_is_not_mixed() {
    let t = synced_core("dup").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t4", "t4", "t1"]).await;
    let next = t.backend.next_source().expect("preloaded");
    assert_eq!(next.track.id, "t4");
    assert!(next.mix_in.is_none(), "{next:?}");
    assert_eq!(t.backend.current_source().unwrap().mix_out_ms, None);
    // The second t4 → t1 is mixed as usual.
    assert!(next.mix_out_ms.is_some());
}

/// After lock-in, a duplicate of the current track put next drops the
/// committed plan (unlike the other pair rules, the edit doesn't win).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_duplicate_drops_the_plan() {
    let t = synced_core("latedup").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let committed = t.backend.current_source().unwrap().mix_out_ms.unwrap();
    t.run_for(f64::from(committed) - 20_000.0).await;
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t0"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let next = t.backend.next_source().unwrap();
    assert_eq!(next.track.id, "t0");
    assert!(next.mix_in.is_none(), "{next:?}");
    t.run_for(25_000.0).await;
    assert!(!transition_started(&t));
}

/// A record of another analysis version is dropped, and never replaces a
/// usable one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_of_another_version_is_not_stored() {
    let t = synced_core("ver").await;
    store_audible_end(&t, "t0", 180_000).await;
    let track = t.open_db().track("t0").unwrap().unwrap();
    for version in [ANALYSIS_VERSION - 1, ANALYSIS_VERSION + 1] {
        let record = AnalysisRecord {
            version,
            analyser: "old".into(),
            produced_by: AnalysisProducer::Worker,
            source: fingerprint_of(&track),
            duration_ms: track.duration_ms,
            audible_end_ms: 150_000,
            ..Default::default()
        };
        t.run(Command::StoreAnalysisRecord {
            track_id: "t0".into(),
            record: Box::new(record),
        })
        .await;
    }
    match t
        .query(Query::TrackAnalysis {
            track_id: "t0".into(),
        })
        .await
    {
        QueryResult::Analysis(Some(r)) => {
            assert_eq!(r.audible_end_ms, 180_000);
            assert_eq!(r.version, ANALYSIS_VERSION);
        }
        other => panic!("{other:?}"),
    }
}

async fn outcome_lines(t: &TestCore) -> Vec<String> {
    match t.query(Query::Diagnostics).await {
        QueryResult::Text(s) => s
            .lines()
            .filter(|l| l.contains("automix outcome="))
            .map(|l| l.trim().to_string())
            .collect(),
        other => panic!("{other:?}"),
    }
}

/// One outcome line per planned transition: a mix that stands is `mixed`
/// once 20 s have passed after the handover.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mix_that_stands_logs_mixed() {
    let t = synced_core("logmix").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(200_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    assert!(
        outcome_lines(&t).await.is_empty(),
        "not yet: inside the window"
    );
    t.run_for(20_000.0).await;
    let lines = outcome_lines(&t).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    let l = &lines[0];
    assert!(
        l.contains("outcome=mixed kind=Fade tail_len_ms=6000"),
        "{l}"
    );
    assert!(l.contains("from=t0 (") && l.contains("to=t4 ("), "{l}");
}

/// Next during the overlap is `skipped`; a follow-up changed before the
/// tail is `replanned`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skips_and_edits_log_their_outcome() {
    let t = synced_core("logskip").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run(Command::PlayNext {
        tracks: TrackRef::list(&t.server_id, ["t5"]),
        keys: vec![],
    })
    .await;
    t.run_for(200.0).await;
    let lines = outcome_lines(&t).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("outcome=replanned"), "{lines:?}");
    assert!(lines[0].contains("to=t4 ("), "{lines:?}");

    t.run_for(194_500.0 - 700.0).await;
    assert!(transition_started(&t));
    t.run(Command::Next).await;
    t.run_for(200.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t5"));
    let lines = outcome_lines(&t).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("outcome=skipped"), "{lines:?}");
    assert!(lines[1].contains("from=t0 (") && lines[1].contains("to=t5 ("));
    assert!(!lines[1].contains("after_handover_ms"), "{lines:?}");

    // The completed transition logs nothing more.
    t.run_for(25_000.0).await;
    let lines = outcome_lines(&t).await;
    assert_eq!(lines.len(), 2, "nothing new: {lines:?}");
}

/// Leaving the incoming track within 20 s of the handover is `skipped`, with
/// how long after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skip_soon_after_the_handover_logs_skipped() {
    let t = synced_core("logafter").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    t.run_for(205_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    t.run(Command::Next).await;
    t.run_for(500.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t1"));
    let lines = outcome_lines(&t).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("outcome=skipped"), "{lines:?}");
    assert!(lines[0].contains("after_handover_ms="), "{lines:?}");
}

/// Transport state exposes the active transition from `TransitionStarted`
/// across pause/resume and through handover until `end_ms`, then clears it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transport_exposes_active_transition_through_handover_until_fade_ends() {
    let t = synced_core("txview").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let plan = t.backend.next_source().unwrap().mix_in.clone().unwrap();
    assert_eq!(plan.tail_len_ms, 6_000);
    assert_eq!(plan.handover_ms, 3_000);

    // Before the tail starts: no active transition.
    assert!(t.transport().await.transition.is_none());

    // Enter the tail (1s into the 6s crossfade, before the 3s handover).
    t.run_for(f64::from(plan.tail_start_ms) + 1_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t0"));
    let tr = t
        .transport()
        .await
        .transition
        .expect("transition exposed once started");
    assert_eq!(tr.start_ms, plan.incoming_at_ms);
    assert_eq!(tr.end_ms, plan.tail_len_ms);
    assert!(tr.is_playing);
    assert!(tr.elapsed_ms >= 500 && tr.elapsed_ms < 2_500, "{tr:?}");
    assert_ne!(tr.from_key, tr.to_key);
    assert!(tr.from_cover_art.is_some());
    assert!(tr.to_cover_art.is_some());

    // Pausing freezes the transition clock; resuming continues it.
    t.run(Command::Pause).await;
    t.run_for(1_500.0).await;
    let paused = t
        .transport()
        .await
        .transition
        .expect("transition survives pause");
    assert!(!paused.is_playing);
    let frozen_elapsed = paused.elapsed_ms;
    t.run_for(2_000.0).await;
    let still_paused = t.transport().await.transition.expect("still paused");
    assert_eq!(still_paused.elapsed_ms, frozen_elapsed);
    t.run(Command::Play).await;

    // Cross the handover (3s into the 6s overlap): nowPlaying switches to t4
    // while the transition stays active for the second half of the fade, and
    // t1 is still allowed to preload as the next track.
    t.run_for(3_000.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    let post = t
        .transport()
        .await
        .transition
        .expect("transition stays active after handover until tail ends");
    assert!(post.is_playing);
    assert!(
        post.elapsed_ms >= plan.handover_ms && post.elapsed_ms < plan.tail_len_ms,
        "{post:?}"
    );
    assert_eq!(
        t.backend.next_source().map(|s| s.track.id),
        Some("t1".into()),
        "follow-up preloads after handover even while tail fades"
    );

    // Once past end_ms, the transition clears automatically.
    t.run_for(4_000.0).await;
    assert!(t.transport().await.transition.is_none());
}

/// Seeking before or after handover, or pressing Next during a transition,
/// clears the exposed transition state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seek_and_next_clear_active_transition() {
    let t = synced_core("txclear").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let plan = t.backend.next_source().unwrap().mix_in.clone().unwrap();

    // Seek before handover cancels the transition.
    t.run_for(f64::from(plan.tail_start_ms) + 1_000.0).await;
    assert!(t.transport().await.transition.is_some());
    t.run(Command::SeekTo {
        position_ms: plan.tail_start_ms - 5_000,
    })
    .await;
    t.run_for(200.0).await;
    assert!(t.transport().await.transition.is_none());

    // Enter the tail again and let it cross handover; seeking on B clears the
    // remaining tail transition.
    t.run_for(5_000.0 + f64::from(plan.handover_ms) + 500.0)
        .await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t4"));
    assert!(t.transport().await.transition.is_some());
    t.run(Command::SeekTo {
        position_ms: 10_000,
    })
    .await;
    t.run_for(200.0).await;
    assert!(t.transport().await.transition.is_none());
}

/// Restarting the current track during a transition (tapping it in the
/// queue) cuts the transition: the UI must not keep dissolving into the
/// follow-up's art while the restarted track plays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restarting_the_current_track_clears_the_active_transition() {
    let t = synced_core("txrestart").await;
    set_mode(&t, TransitionMode::Crossfade).await;
    play(&t, &["t0", "t4", "t1"]).await;
    let plan = t.backend.next_source().unwrap().mix_in.clone().unwrap();

    t.run_for(f64::from(plan.tail_start_ms) + 1_000.0).await;
    assert!(t.transport().await.transition.is_some());
    let key = t.snapshot().await.queue.current.expect("current").item.key;
    t.run(Command::JumpToQueueItem { key }).await;
    t.run_for(200.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t0"));
    assert!(t.transport().await.transition.is_none());
}
