//! A download's state as `Pin` reports it: downloading, waiting (and why),
//! failed, done (#282).

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::subsonic::fake::FakeServer;
use hocket_core::subsonic::SubsonicError;

async fn synced(name: &str, server: FakeServer) -> TestCore {
    let t = TestCore::start(name, server).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t
}

fn net(kind: NetworkKind, metered: bool) -> Command {
    Command::SetNetworkState {
        state: NetworkState {
            kind,
            metered,
            network_id: Some("home".into()),
        },
    }
}

/// The track pin's state as the last `PinsChanged` gave it.
fn last_state(t: &TestCore) -> Option<(PinState, Option<JobWait>, u32)> {
    t.events.all().into_iter().rev().find_map(|e| match e {
        Event::PinsChanged { pins } => pins
            .iter()
            .find(|p| p.target == PinTarget::Track { id: "t0".into() })
            .map(|p| (p.state, p.waiting, p.failed_count)),
        _ => None,
    })
}

fn pin() -> Command {
    Command::Pin {
        target: PinTarget::Track { id: "t0".into() },
        transcode: false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_waits_for_wifi_says_so_and_finishes_once_allowed() {
    let t = synced("pin-wait", seeded_server(2, 180.0)).await;
    // downloads.wifiOnly is on by default.
    t.run(net(NetworkKind::Cellular, true)).await;
    t.run(pin()).await;
    t.run_for(1_000.0).await;
    assert_eq!(
        last_state(&t),
        Some((PinState::Waiting, Some(JobWait::Metered), 0))
    );
    match t.query(Query::Pins).await {
        QueryResult::Pins(p) => assert_eq!(p[0].state, PinState::Waiting),
        other => panic!("{other:?}"),
    }
    // Wi-Fi: the pin says it is downloading, then done.
    t.run(net(NetworkKind::Wifi, false)).await;
    t.wait_until(10_000.0, |t| {
        last_state(t).is_some_and(|(s, _, _)| s == PinState::Done)
    })
    .await;
    assert!(t
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::PinsChanged { pins }
        if pins.iter().any(|p| p.state == PinState::Downloading))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_download_is_failed_until_retried() {
    let t = synced("pin-failed", seeded_server(2, 180.0)).await;
    t.run(net(NetworkKind::Wifi, false)).await;
    t.server
        .fail_next(SubsonicError::NotFound("http 404".into()), 1);
    t.run(pin()).await;
    t.wait_until(10_000.0, |t| {
        last_state(t).is_some_and(|(s, _, _)| s == PinState::Failed)
    })
    .await;
    assert_eq!(last_state(&t), Some((PinState::Failed, None, 1)));
    // Pinning again is the retry.
    t.run(pin()).await;
    t.wait_until(10_000.0, |t| {
        last_state(t).is_some_and(|(s, _, _)| s == PinState::Done)
    })
    .await;
}
