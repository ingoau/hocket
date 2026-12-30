//! Developer diagnostics across devices: three full cores on the in-memory
//! Connect network (LAN tier). One asks; the room answers for itself; a
//! device with developer mode on sends its platform's bundle (or, when the
//! platform stays silent, the core's own); a device with it off declines.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::io::memory::MemoryNet;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::sim::SimTime;

async fn trio() -> (TestCore, TestCore, TestCore) {
    let server = seeded_server(4, 200.0);
    let net = MemoryNet::new();
    let clock = SimTime::new(1_700_000_000_000.0);
    let a = TestCore::start_on("a", server.clone(), Some(net.clone()), 1, clock.clone()).await;
    let b = TestCore::start_on("b", server.clone(), Some(net.clone()), 2, clock.clone()).await;
    let c = TestCore::start_on("c", server.clone(), Some(net.clone()), 3, clock.clone()).await;
    TestCore::run_all_for(&[&a, &b, &c], 8_000.0).await;
    for t in [&a, &b, &c] {
        let s = t.snapshot().await.connection;
        assert!(s.connected && s.peer_count >= 2, "{s:?}");
    }
    (a, b, c)
}

async fn developer_mode(t: &TestCore, on: bool) {
    t.run(Command::SetSetting {
        key: "developer.mode".into(),
        value: on.to_string(),
    })
    .await;
}

fn requested(t: &TestCore) -> Option<(String, String)> {
    t.events.all().into_iter().find_map(|e| match e {
        Event::DiagnosticsRequested {
            request_id,
            from_device,
        } => Some((request_id, from_device)),
        _ => None,
    })
}

/// Every `RoomDiagnosticsChanged` `t` emitted, in order.
fn statuses(t: &TestCore) -> Vec<RoomDiagnosticsStatus> {
    t.events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            Event::RoomDiagnosticsChanged { status } => Some(status),
            _ => None,
        })
        .collect()
}

/// Ask `t` for the room's diagnostics while `all` keep running; the text it answers.
async fn collect(t: &TestCore, all: &[&TestCore], answer: impl Fn(&[&TestCore])) -> String {
    let core = t.core.clone();
    let pending = tokio::spawn(async move { core.query(Query::RoomDiagnostics).await });
    for _ in 0..240 {
        TestCore::run_all_for(all, 250.0).await;
        answer(all);
        if pending.is_finished() {
            break;
        }
    }
    match pending.await.unwrap().unwrap() {
        QueryResult::Text(text) => text,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_device_answers_or_declines_by_its_own_developer_mode() {
    let (a, b, c) = trio().await;
    developer_mode(&a, true).await;
    developer_mode(&b, true).await;
    for t in [&a, &b, &c] {
        t.events.clear();
    }

    let b_core = b.core.clone();
    let text = collect(&a, &[&a, &b, &c], |_| {
        if let Some((request_id, _)) = requested(&b) {
            let _ = b_core.dispatch(Command::AnswerDiagnosticsRequest {
                request_id,
                text: "the bundle b's platform built".into(),
            });
            b.events.clear();
        }
    })
    .await;

    assert!(text.contains("1 of 2 sent a bundle"), "{text}");
    assert!(text.contains("the bundle b's platform built"), "{text}");
    assert!(
        text.contains("(declined: developer mode is off on this device)"),
        "{text}"
    );
    assert!(text.contains("Room\n----"), "{text}");
    assert!(text.contains("members (3)"), "{text}");
    assert!(
        requested(&c).is_none(),
        "c was never asked to build anything"
    );
    assert!(requested(&a).is_none(), "nobody asks the asking device");

    // The page followed along: waiting for the room first, the final word last.
    let seen = statuses(&a);
    assert!(seen.len() >= 3, "{seen:?}");
    assert!(!seen[0].done && !seen[0].room_answered && seen[0].devices.is_empty());
    assert!(seen[..seen.len() - 1].iter().all(|s| !s.done));
    let last = seen.last().unwrap();
    assert!(last.done && last.room_answered && last.unavailable.is_none());
    assert!(last.coordinator.is_none(), "a LAN room has no coordinator");
    let source = last
        .devices
        .iter()
        .find(|s| s.state == DiagnosticsSourceState::Received)
        .unwrap();
    let read = |request_id| Query::DiagnosticsSource {
        request_id,
        source_id: source.id.clone(),
    };
    let QueryResult::Text(one) = a.core.query(read(last.request_id.clone())).await.unwrap() else {
        panic!()
    };
    assert_eq!(one, "the bundle b's platform built");
    let QueryResult::Text(stale) = a.core.query(read("stale".into())).await.unwrap() else {
        panic!()
    };
    assert!(stale.is_empty());
    developer_mode(&a, false).await;
    let QueryResult::Text(off) = a.core.query(read(last.request_id.clone())).await.unwrap() else {
        panic!()
    };
    assert!(off.is_empty());
    let mut states: Vec<_> = last.devices.iter().map(|d| d.state).collect();
    states.sort_by_key(|s| format!("{s:?}"));
    assert_eq!(
        states,
        vec![
            DiagnosticsSourceState::Declined,
            DiagnosticsSourceState::Received
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ready_device_can_be_attached_while_another_is_still_collecting() {
    let (a, b, c) = trio().await;
    for t in [&a, &b, &c] {
        developer_mode(t, true).await;
        t.events.clear();
    }
    let core = a.core.clone();
    let pending = tokio::spawn(async move { core.query(Query::RoomDiagnostics).await });
    for _ in 0..30 {
        TestCore::run_all_for(&[&a, &b, &c], 250.0).await;
        if let Some((request_id, _)) = requested(&b) {
            b.core
                .dispatch(Command::AnswerDiagnosticsRequest {
                    request_id,
                    text: "ready on b".into(),
                })
                .unwrap();
            b.events.clear();
        }
        let Some(status) = statuses(&a).pop() else {
            continue;
        };
        let Some(source) = status
            .devices
            .iter()
            .find(|s| s.state == DiagnosticsSourceState::Received)
        else {
            continue;
        };
        assert!(!status.done);
        let result = a
            .core
            .query(Query::DiagnosticsSource {
                request_id: status.request_id,
                source_id: source.id.clone(),
            })
            .await
            .unwrap();
        assert!(matches!(result, QueryResult::Text(text) if text == "ready on b"));
        assert!(!pending.is_finished());
        TestCore::run_all_for(&[&a, &b, &c], 30_000.0).await;
        pending.await.unwrap().unwrap();
        return;
    }
    panic!("no source became ready before the silent platform's timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_platform_gets_the_cores_own_bundle_sent() {
    let (a, b, c) = trio().await;
    developer_mode(&a, true).await;
    developer_mode(&b, true).await;
    developer_mode(&c, true).await;
    let text = collect(&a, &[&a, &b, &c], |_| {}).await;
    assert!(text.contains("2 of 2 sent a bundle"), "{text}");
    assert_eq!(
        text.matches("the app did not build its bundle in time")
            .count(),
        2,
        "{text}"
    );
    assert!(
        text.contains("Hocket core"),
        "the core's diagnostics: {text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_asked_while_developer_mode_is_off_here() {
    let (a, b, c) = trio().await;
    developer_mode(&b, true).await;
    developer_mode(&c, true).await;
    let text = collect(&a, &[&a, &b, &c], |_| {}).await;
    assert!(
        text.contains("developer mode is off on this device"),
        "{text}"
    );
    TestCore::run_all_for(&[&a, &b, &c], 1_000.0).await;
    assert!(requested(&b).is_none() && requested(&c).is_none());
    let seen = statuses(&a);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].done);
    assert_eq!(
        seen[0].unavailable,
        Some(RoomDiagnosticsUnavailable::DeveloperModeOff)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_developer_mode_off_while_a_bundle_is_built_sends_nothing() {
    let (a, b, c) = trio().await;
    developer_mode(&a, true).await;
    developer_mode(&b, true).await;
    for t in [&a, &b, &c] {
        t.events.clear();
    }
    let b_core = b.core.clone();
    let text = collect(&a, &[&a, &b, &c], |_| {
        if let Some((request_id, _)) = requested(&b) {
            b.events.clear();
            let _ = b_core.dispatch(Command::SetSetting {
                key: "developer.mode".into(),
                value: "false".into(),
            });
            let _ = b_core.dispatch(Command::AnswerDiagnosticsRequest {
                request_id,
                text: "b's bundle, built a moment too late".into(),
            });
        }
    })
    .await;
    assert!(!text.contains("a moment too late"), "{text}");
    assert_eq!(
        text.matches("(declined: developer mode is off on this device)")
            .count(),
        2,
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn asking_again_too_soon_answers_with_the_collection_before() {
    let (a, b, c) = trio().await;
    developer_mode(&a, true).await;
    developer_mode(&b, true).await;
    for t in [&a, &b, &c] {
        t.events.clear();
    }
    // b's platform answers at once, so the collection is over well within the room's 10 s.
    let b_core = b.core.clone();
    let answer = |_: &[&TestCore]| {
        if let Some((request_id, _)) = requested(&b) {
            let _ = b_core.dispatch(Command::AnswerDiagnosticsRequest {
                request_id,
                text: "b's bundle".into(),
            });
            b.events.clear();
        }
    };
    let first = collect(&a, &[&a, &b, &c], answer).await;
    assert!(first.contains("1 of 2 sent a bundle"), "{first}");
    a.events.clear();
    // Within the room's 10 s: it asks nobody, so the last collection answers again.
    let again = collect(&a, &[&a, &b, &c], answer).await;
    assert_eq!(again, first);
    let last = statuses(&a).pop().unwrap();
    assert!(last.done && last.room_declined.is_none());
    assert_eq!(last.devices.len(), 2, "{last:?}");
}
