//! Offline launch: a server this device already authenticated with is
//! installed immediately from its persisted row (downloads play with no
//! network), verified in the background, and re-probed when the network
//! comes back. Plus: `SignIn` rejects URLs that are not plain http(s).

#![cfg(feature = "sim")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server_with_id, server_id_for, TestCore};
use hocket_core::sim::SimTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A Subsonic stub that answers every request with an `ok` ping while
/// `online`, and drops connections otherwise.
async fn stub_server() -> (String, Arc<AtomicBool>) {
    let online = Arc::new(AtomicBool::new(true));
    let flag = online.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            if !flag.load(Ordering::SeqCst) {
                drop(sock);
                continue;
            }
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                loop {
                    let Ok(n) = sock.read(&mut buf[read..]).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    read += n;
                    if buf[..read].windows(4).any(|w| w == b"\r\n\r\n") || read == buf.len() {
                        break;
                    }
                }
                let body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome","serverVersion":"0.63.1","openSubsonic":true}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (format!("http://{addr}/"), online)
}

fn network(kind: NetworkKind) -> Command {
    Command::SetNetworkState {
        state: NetworkState {
            kind,
            metered: false,
            network_id: Some("home".into()),
        },
    }
}

async fn wait_for_probe_result(t: &TestCore, want_reachable: bool) {
    for _ in 0..400 {
        t.core.settle().await;
        let servers = match t.query(Query::Account).await {
            QueryResult::Account(s) => s.into_iter().collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let reached = servers.first().is_some_and(|s| s.reachable);
        let failed = t.events.all().iter().any(|e| {
            matches!(
                e,
                Event::Error {
                    kind: ErrorKind::Network,
                    ..
                }
            )
        });
        if (want_reachable && reached) || (!want_reachable && failed) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("probe did not finish (want reachable = {want_reachable})");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_server_installs_offline_plays_downloads_and_reprobes_online() {
    let (url, online) = stub_server().await;
    // First run: the server is authenticated and a track is pinned.
    let server_id = server_id_for(&url, "alice");
    let server = seeded_server_with_id(&server_id, 2, 100.0);
    server.set_media("t0", vec![0u8; 4096]);
    let clock = SimTime::new(1_700_000_000_000.0);
    let dir = tempfile::tempdir().unwrap();
    let t = TestCore::start_in_with(
        "first",
        server.clone(),
        None,
        1,
        clock.clone(),
        dir,
        true,
        &url,
        "secret",
    )
    .await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t.run(Command::Pin {
        target: PinTarget::Track { id: "t0".into() },
        transcode: false,
    })
    .await;
    t.wait_until(20_000.0, |t| {
        t.events.all().iter().any(|e| {
            matches!(e, Event::PinsChanged { pins } if pins.iter().any(|p| p.downloaded_count == 1))
        })
    })
    .await;
    t.core.shutdown().await;
    let TestCore { dir, .. } = t;

    // Second run, offline, the way a platform starts: the persisted row is
    // there but no API until the keystore replays `SignIn`.
    online.store(false, Ordering::SeqCst);
    let t =
        TestCore::start_in_with("second", server, None, 1, clock, dir, false, &url, "secret").await;
    t.run(network(NetworkKind::Offline)).await;
    t.events.clear();
    t.run(Command::SignIn {
        setup: AccountSetup::Navidrome {
            url: url.clone(),
            username: "alice".into(),
            password: "secret".into(),
            name: None,
        },
    })
    .await;
    // Installed at once, marked unreachable, announced.
    let servers = match t.query(Query::Account).await {
        QueryResult::Account(s) => s.into_iter().collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].id, server_id);
    assert!(!servers[0].reachable);
    assert!(t
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::AccountChanged { account: Some(_) })));
    // The pinned download plays with no network at all.
    match t
        .query(Query::MediaSource {
            track_id: "t0".into(),
        })
        .await
    {
        QueryResult::Source(Some(s)) => assert!(s.url.starts_with("file://"), "{}", s.url),
        other => panic!("{other:?}"),
    }
    t.run(Command::PlayTracks {
        tracks: TrackRef::list(&server_id, ["t0"]),
        start_index: 0,
        label: "Downloaded".into(),
        shuffle: false,
        start_position_ms: 0,
    })
    .await;
    t.run_for(500.0).await;
    assert!(t.backend.is_playing(), "the download plays offline");
    // Offline, the server is not probed at all (it could only fail): no
    // error, and the server stays installed.
    t.run_for(2_000.0).await;
    assert!(
        !t.events.all().iter().any(|e| matches!(
            e,
            Event::Error {
                kind: ErrorKind::Network,
                ..
            }
        )),
        "no probe while offline"
    );
    let servers = match t.query(Query::Account).await {
        QueryResult::Account(s) => s.into_iter().collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(servers.len(), 1, "an unverified server stays");
    assert!(!servers[0].reachable);
    assert!(t.backend.is_playing());

    // The network comes back: re-probe, now reachable.
    online.store(true, Ordering::SeqCst);
    t.events.clear();
    t.run(network(NetworkKind::Wifi)).await;
    wait_for_probe_result(&t, true).await;
    let servers = match t.query(Query::Account).await {
        QueryResult::Account(s) => s.into_iter().collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert!(servers[0].reachable);
    assert!(servers[0].capabilities.open_subsonic);
    assert!(t
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::AccountChanged { account: Some(a) } if a.reachable)));
    t.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_server_rejects_urls_that_are_not_plain_http() {
    let t = TestCore::start("urls", seeded_server_with_id("srv", 1, 100.0)).await;
    for url in [
        "mailto:alice@music.example",
        "data:text/plain,hello",
        "ftp://music.example/",
        "http://alice:pw@music.example/",
        "http:///rest",
        "not a url",
    ] {
        t.events.clear();
        t.run(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.into(),
                username: "alice".into(),
                password: "pw".into(),
                name: None,
            },
        })
        .await;
        t.core.settle().await;
        assert!(
            t.events.all().iter().any(|e| matches!(
                e,
                Event::Toast { toast } if toast.message.starts_with("That server address isn't valid: ") && toast.kind == ToastKind::Error
            )),
            "{url}: {:?}",
            t.events.all()
        );
        assert!(
            t.events.all().iter().any(|e| matches!(
                e,
                Event::Error {
                    kind: ErrorKind::Internal,
                    message,
                    ..
                } if message == "Invalid server URL"
            )),
            "{url}: setup form needs Event::Error so it stops waiting: {:?}",
            t.events.all()
        );
        assert!(
            !t.events.all().iter().any(|e| matches!(
                e,
                Event::AccountChanged { .. }
                    | Event::Error {
                        kind: ErrorKind::Auth | ErrorKind::Network | ErrorKind::Protocol,
                        ..
                    }
            )),
            "{url}: nothing was probed or installed"
        );
    }
    // The preset server is untouched.
    match t.query(Query::Account).await {
        QueryResult::Account(s) => {
            let s: Vec<_> = s.into_iter().collect();
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].id, "srv");
        }
        other => panic!("{other:?}"),
    }
}

fn network_events(t: &TestCore) -> Vec<Option<NetworkState>> {
    t.events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            Event::NetworkChanged { network } => Some(network),
            _ => None,
        })
        .collect()
}

/// `Snapshot.network` does not go stale: every change is announced, and the
/// attach replay carries the current state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_changes_are_announced_and_replayed() {
    let t = TestCore::start(
        "network-event",
        hocket_core::core::test_support::seeded_server(2, 100.0),
    )
    .await;
    let wifi = NetworkState {
        kind: NetworkKind::Wifi,
        metered: false,
        network_id: None,
    };
    let offline = NetworkState {
        kind: NetworkKind::Offline,
        metered: false,
        network_id: None,
    };
    t.events.clear();
    t.run(Command::SetNetworkState {
        state: offline.clone(),
    })
    .await;
    assert_eq!(network_events(&t), [Some(offline.clone())]);
    // The same state again is not a change.
    t.run(Command::SetNetworkState {
        state: offline.clone(),
    })
    .await;
    assert_eq!(network_events(&t).len(), 1);
    t.run(Command::SetNetworkState {
        state: wifi.clone(),
    })
    .await;
    assert_eq!(network_events(&t), [Some(offline), Some(wifi.clone())]);
    assert_eq!(t.snapshot().await.network, Some(wifi.clone()));

    // A late attach (RequestSnapshot) replays it in the Snapshot itself.
    t.events.clear();
    t.run(Command::RequestSnapshot).await;
    assert!(t.events.all().iter().any(|e| matches!(
        e,
        Event::Snapshot { snapshot } if snapshot.network == Some(wifi.clone())
    )));
    t.core.shutdown().await;
}

fn battery_saver_events(t: &TestCore) -> Vec<(SaverLevel, bool)> {
    t.events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            Event::BatterySaverChanged { saver } => Some((saver.level, saver.automatic)),
            _ => None,
        })
        .collect()
}

/// `Snapshot.batterySaver` does not go stale either (#65).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn battery_saver_changes_are_announced_and_replayed() {
    let t = TestCore::start(
        "battery-saver-event",
        hocket_core::core::test_support::seeded_server(2, 100.0),
    )
    .await;
    t.events.clear();
    // Power save engages the automatic level (medium by default).
    t.run(Command::SetPowerSave { enabled: true }).await;
    assert_eq!(battery_saver_events(&t), [(SaverLevel::Medium, true)]);
    // The same state again is not a change.
    t.run(Command::SetPowerSave { enabled: true }).await;
    assert_eq!(battery_saver_events(&t), [(SaverLevel::Medium, true)]);
    // A stronger chosen level holds over the automatic one.
    t.run(Command::SetSetting {
        key: "battery.level".into(),
        value: "\"max\"".into(),
    })
    .await;
    t.run(Command::SetPowerSave { enabled: false }).await;
    assert_eq!(
        battery_saver_events(&t),
        [(SaverLevel::Medium, true), (SaverLevel::Max, false)]
    );
    t.run(Command::SetSetting {
        key: "battery.level".into(),
        value: "\"off\"".into(),
    })
    .await;
    assert_eq!(
        battery_saver_events(&t).last(),
        Some(&(SaverLevel::Off, false))
    );

    t.events.clear();
    t.run(Command::RequestSnapshot).await;
    assert!(t.events.all().iter().any(|e| matches!(
        e,
        Event::Snapshot { snapshot }
            if snapshot.battery_saver.level == SaverLevel::Off && !snapshot.battery_saver.automatic
    )));
    t.core.shutdown().await;
}
