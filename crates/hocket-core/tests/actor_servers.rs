//! Signing in: the probe decides. Bad credentials or an unreachable host
//! leave no trace (no account row, no job, no problem). One account per
//! install: another is refused until logout, which wipes the account's data.

#![cfg(feature = "sim")]

use std::sync::Arc;

use hocket_core::api::*;
use hocket_core::core::test_support::{
    seeded_server, EventLog, TestBackend, TestCore, TestOptions,
};
use hocket_core::sim::SimTime;
use hocket_core::subsonic::fake::FakeServer;
use hocket_core::Core;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A one-endpoint Subsonic stub answering every request with `body`.
async fn stub_server(body: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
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
    format!("http://{addr}/")
}

struct Bare {
    core: Core,
    events: Arc<EventLog>,
    _dir: tempfile::TempDir,
}

async fn bare_core(name: &str) -> Bare {
    let clock = SimTime::new(1_700_000_000_000.0);
    let dir = tempfile::tempdir().unwrap();
    let config = CoreConfig {
        data_dir: dir.path().join("d").to_string_lossy().into_owned(),
        cache_dir: dir.path().join("c").to_string_lossy().into_owned(),
        device_id: format!("dev-{name}"),
        device_name: name.into(),
        platform: Platform::Linux,
        app_version: "test".into(),
        audio: AudioMode::None,
        coordinator_listen: None,
    };
    let (backend, _scripted) = TestBackend::scripted(clock.clone());
    let core = Core::new_for_test_with(
        config,
        clock,
        TestOptions {
            backend,
            api: None,
            server_url: String::new(),
            password: String::new(),
            net: None,
            lyrics_http: None,
            seed: 3,
            reducer: None,
            ytm_http: None,
        },
    )
    .unwrap();
    let events = Arc::new(EventLog::default());
    core.add_sink(events.clone());
    core.dispatch(Command::Start).unwrap();
    core.settle().await;
    Bare {
        core,
        events,
        _dir: dir,
    }
}

async fn wait_for_error(b: &Bare) -> ErrorKind {
    for _ in 0..600 {
        b.core.settle().await;
        if let Some(k) = b.events.all().iter().find_map(|e| match e {
            Event::Error { kind, .. } => Some(*kind),
            _ => None,
        }) {
            return k;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no Event::Error");
}

async fn assert_nothing_added(b: &Bare) {
    match b.core.query(Query::Account).await.unwrap() {
        QueryResult::Account(s) => assert!(s.is_none(), "no account row: {s:?}"),
        other => panic!("{other:?}"),
    }
    match b.core.query(Query::Jobs).await.unwrap() {
        QueryResult::Jobs(j) => assert!(j.is_empty(), "no job: {j:?}"),
        other => panic!("{other:?}"),
    }
    match b.core.query(Query::Problems).await.unwrap() {
        QueryResult::Problems(p) => assert!(p.is_empty(), "no problem: {p:?}"),
        other => panic!("{other:?}"),
    }
    let events = b.events.all();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(_) })),
        "no AccountChanged with an account"
    );
    assert!(!events
        .iter()
        .any(|e| matches!(e, Event::SyncProgress { .. })));
    assert!(events.iter().any(|e| matches!(e, Event::Toast { .. })));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_server_with_wrong_password_adds_nothing() {
    let url = stub_server(
        r#"{"subsonic-response":{"status":"failed","version":"1.16.1","type":"navidrome","serverVersion":"0.63.1","error":{"code":40,"message":"Wrong username or password"}}}"#,
    )
    .await;
    let b = bare_core("auth").await;
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url,
                username: "alice".into(),
                password: "nope".into(),
                name: None,
            },
        })
        .unwrap();
    assert_eq!(wait_for_error(&b).await, ErrorKind::Auth);
    // It names the account, so a platform drops that login and no other.
    assert!(b.events.all().iter().any(|e| matches!(
        e,
        Event::Error { kind: ErrorKind::Auth, account_id: Some(id), .. } if !id.is_empty()
    )));
    assert_nothing_added(&b).await;
    let snap = match b.core.query(Query::Snapshot).await.unwrap() {
        QueryResult::SnapshotResult(s) => s,
        other => panic!("{other:?}"),
    };
    // The session is the signed-out one (open from the start), never the refused account's.
    assert!(snap.account.is_none());
    assert_eq!(snap.session.map(|d| d.scope), Some("local".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_server_that_is_unreachable_adds_nothing() {
    let b = bare_core("net").await;
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: "http://127.0.0.1:9/".into(),
                username: "alice".into(),
                password: "pw".into(),
                name: Some("Nowhere".into()),
            },
        })
        .unwrap();
    assert_eq!(wait_for_error(&b).await, ErrorKind::Network);
    assert_nothing_added(&b).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_server_that_answers_the_probe_is_persisted_and_synced() {
    // An old server: the ping succeeds, so it is added with a floor warning,
    // and the sync starts (the stub answers every endpoint with a bare ok).
    let url = stub_server(
        r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome","serverVersion":"0.62.0","openSubsonic":false}}"#,
    )
    .await;
    let b = bare_core("old").await;
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "pw".into(),
                name: Some("Old".into()),
            },
        })
        .unwrap();
    for _ in 0..600 {
        b.core.settle().await;
        if b.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(_) }))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    match b.core.query(Query::Account).await.unwrap() {
        QueryResult::Account(s) => {
            let s: Vec<_> = s.into_iter().collect();
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].name, "Old");
            assert_eq!(s[0].url, url);
            assert!(!s[0].capabilities.meets_floor);
            assert!(s[0].reachable);
        }
        other => panic!("{other:?}"),
    }
    assert!(b
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::Log { message, .. } if message.contains("floor"))));
    match b.core.query(Query::Jobs).await.unwrap() {
        QueryResult::Jobs(j) => assert!(j.iter().any(|j| j.kind == JobKind::LibrarySync)),
        other => panic!("{other:?}"),
    }
    assert!(!b
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::Error { .. })));
    b.core.dispatch(Command::Shutdown).unwrap();
}

/// Whether the sync that just finished told every screen to refresh.
async fn sync_refreshes(t: &TestCore, full: bool) -> bool {
    t.events.clear();
    t.run(Command::SyncLibrary { full }).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    let events = t.events.all();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { .. })),
        "the last sync time is announced either way"
    );
    events.iter().any(
        |e| matches!(e, Event::LibraryChanged { server_id, tables, .. } if tables.is_empty() && *server_id == t.server_id),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_that_changes_nothing_refreshes_no_screen() {
    let server = seeded_server(8, 100.0);
    server.state.lock().scan_status.last_scan = Some("2024-06-01T00:00:00Z".into());
    let t = TestCore::start("quiet-sync", server).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    assert!(!sync_refreshes(&t, false).await, "nothing moved");
    // A scan that found nothing new is not a change either.
    t.server.state.lock().scan_status.last_scan = Some("2024-06-02T00:00:00Z".into());
    assert!(!sync_refreshes(&t, false).await);
    // A new album is.
    t.server.state.lock().scan_status.last_scan = Some("2024-06-03T00:00:00Z".into());
    let mut c = FakeServer::song("t99", "New Song", "al9", "ar0", 90.0);
    c.created = Some("2030-05-01T00:00:00Z".into());
    t.server.add_song(c);
    t.server.state.lock().albums.get_mut("al9").unwrap().created =
        Some("2030-05-01T00:00:00Z".into());
    assert!(sync_refreshes(&t, false).await);
    // A full pass always counts.
    assert!(sync_refreshes(&t, true).await);
}

async fn track_count(t: &TestCore) -> u32 {
    match t
        .query(Query::TrackCount {
            server_id: String::new(),
            filter: None,
        })
        .await
    {
        QueryResult::Count(n) => n,
        other => panic!("{other:?}"),
    }
}

async fn synced(name: &str) -> TestCore {
    let server = seeded_server(4, 100.0);
    server.set_media("t0", vec![0u8; 4096]);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signing_in_to_another_account_is_refused_until_logout() {
    let t = synced("lock").await;
    t.events.clear();
    t.run(Command::SignIn {
        setup: AccountSetup::Navidrome {
            url: "https://other.example/".into(),
            username: "bob".into(),
            password: "pw".into(),
            name: None,
        },
    })
    .await;
    t.run_for(1_000.0).await;
    assert!(t.events.all().iter().any(|e| matches!(
        e,
        Event::Error { kind: ErrorKind::Auth, message, .. } if message.contains("Log out first")
    )));
    // Anonymous YouTube Music is another account too.
    t.events.clear();
    t.run(Command::SignIn {
        setup: AccountSetup::YoutubeMusic {
            cookies: None,
            js_host: false,
            personalise: None,
        },
    })
    .await;
    assert!(t.events.all().iter().any(|e| matches!(
        e,
        Event::Error {
            kind: ErrorKind::Auth,
            ..
        }
    )));
    match t.query(Query::Account).await {
        QueryResult::Account(Some(a)) => assert_eq!(a.id, t.server_id),
        other => panic!("{other:?}"),
    }
    assert_eq!(track_count(&t).await, 4, "the library stays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logging_out_wipes_the_account_and_keeps_device_settings() {
    let t = synced("logout").await;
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
    t.run(Command::SetSetting {
        key: "lyrics.external.enabled".into(),
        value: "true".into(),
    })
    .await;
    // A change the server hasn't had yet.
    t.run(Command::SetNetworkState {
        state: NetworkState {
            kind: NetworkKind::Offline,
            metered: false,
            network_id: None,
        },
    })
    .await;
    t.run(Command::SetLoved {
        targets: vec![RatingTarget::Track {
            id: "t1".into(),
            source: t.server_id.clone(),
        }],
        loved: true,
    })
    .await;
    match t.query(Query::SignOutPreview).await {
        QueryResult::SignOutPreview(p) => {
            assert_eq!(p.unsent_changes, 1, "{p:?}");
            assert_eq!(p.downloaded_tracks, 1, "{p:?}");
            assert!(p.downloaded_bytes > 0.0, "{p:?}");
        }
        other => panic!("{other:?}"),
    }
    let downloads = t.data_dir().join("downloads");
    assert!(downloads.exists());

    t.events.clear();
    t.run(Command::SignOut).await;
    assert!(t
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::AccountChanged { account: None })));
    match t.query(Query::Account).await {
        QueryResult::Account(a) => assert!(a.is_none(), "{a:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(track_count(&t).await, 0);
    match t.query(Query::Pins).await {
        QueryResult::Pins(p) => assert!(p.is_empty(), "{p:?}"),
        other => panic!("{other:?}"),
    }
    match t.query(Query::SignOutPreview).await {
        QueryResult::SignOutPreview(p) => assert_eq!(p, SignOutPreview::default()),
        other => panic!("{other:?}"),
    }
    assert!(!downloads.exists(), "downloaded files went");
    match t.query(Query::Jobs).await {
        QueryResult::Jobs(j) => assert!(j.is_empty(), "{j:?}"),
        other => panic!("{other:?}"),
    }
    // Device settings stay.
    match t
        .query(Query::Setting {
            key: "lyrics.external.enabled".into(),
        })
        .await
    {
        QueryResult::SettingDetail(Some(s)) => assert_eq!(s.value, "true"),
        other => panic!("{other:?}"),
    }
    // Signed out, another account may sign in (the core stays usable).
    let snap = t.snapshot().await;
    assert!(snap.account.is_none());
    assert!(snap.session.is_some(), "the session opened again, empty");
}

/// A stub Subsonic server whose `/rest/ping` can block one request behind `gate`
/// and return `blocked_body`, while answering all other requests immediately with `ok_body`.
async fn gated_ping_server(
    ok_body: &'static str,
    blocked_body: &'static str,
    gate_next_ping: Arc<std::sync::atomic::AtomicBool>,
    ping_arrived: Arc<tokio::sync::Notify>,
    release_ping: Arc<tokio::sync::Notify>,
) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let gate_next_ping = gate_next_ping.clone();
            let ping_arrived = ping_arrived.clone();
            let release_ping = release_ping.clone();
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
                let req = String::from_utf8_lossy(&buf[..read]);
                let is_ping = req.starts_with("GET /rest/ping");
                let body =
                    if is_ping && gate_next_ping.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        ping_arrived.notify_one();
                        release_ping.notified().await;
                        blocked_body
                    } else {
                        ok_body
                    };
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
    format!("http://{addr}/")
}

async fn wait_for_reachable(b: &Bare) {
    for _ in 0..200 {
        b.core.settle().await;
        if b.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(a) } if a.reachable))
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("account never became reachable: {:?}", b.events.all());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reauth_supersedes_inflight_probe_and_ignores_stale_answer() {
    let ok = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome","serverVersion":"0.63.1","openSubsonic":true,"openSubsonicExtensions":[]}}"#;
    let bad_auth = r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"Wrong username or password"}}}"#;
    let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let url = gated_ping_server(ok, bad_auth, gate.clone(), arrived.clone(), release.clone()).await;

    let b = bare_core("reauth-race").await;
    // Initial sign-in installs the account.
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "first".into(),
                name: None,
            },
        })
        .unwrap();
    wait_for_reachable(&b).await;

    // First re-auth blocks in-flight on `/rest/ping`.
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    b.events.clear();
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "wrong".into(),
                name: None,
            },
        })
        .unwrap();
    arrived.notified().await;

    // Second re-auth while the first probe is still in flight must start a fresh probe and succeed.
    b.events.clear();
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "good".into(),
                name: None,
            },
        })
        .unwrap();
    wait_for_reachable(&b).await;

    // Releasing the stale first probe's auth error must be ignored.
    b.events.clear();
    release.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    b.core.settle().await;
    assert!(
        !b.events.all().iter().any(|e| matches!(
            e,
            Event::Error {
                kind: ErrorKind::Auth,
                ..
            }
        )),
        "stale probe must not emit auth error: {:?}",
        b.events.all()
    );
    match b.core.query(Query::Account).await.unwrap() {
        QueryResult::Account(Some(a)) => assert!(a.reachable, "account stays reachable"),
        other => panic!("{other:?}"),
    }
    b.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn newer_pending_sign_in_ignores_stale_probe_error() {
    let ok = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome","serverVersion":"0.63.1","openSubsonic":true,"openSubsonicExtensions":[]}}"#;
    let bad_auth = r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"Wrong username or password"}}}"#;
    let gate = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let url = gated_ping_server(ok, bad_auth, gate, arrived.clone(), release.clone()).await;

    let b = bare_core("pending-race").await;
    // First sign-in blocks in-flight on `/rest/ping`.
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "wrong".into(),
                name: None,
            },
        })
        .unwrap();
    arrived.notified().await;

    // Second sign-in replaces the pending attempt and succeeds immediately.
    b.core
        .dispatch(Command::SignIn {
            setup: AccountSetup::Navidrome {
                url: url.clone(),
                username: "alice".into(),
                password: "good".into(),
                name: None,
            },
        })
        .unwrap();
    wait_for_reachable(&b).await;

    // Releasing the stale first probe must not clobber the installed account or emit an auth error.
    b.events.clear();
    release.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    b.core.settle().await;
    assert!(
        !b.events.all().iter().any(|e| matches!(
            e,
            Event::Error {
                kind: ErrorKind::Auth,
                ..
            }
        )),
        "stale pending probe must not emit auth error: {:?}",
        b.events.all()
    );
    match b.core.query(Query::Account).await.unwrap() {
        QueryResult::Account(Some(a)) => assert!(a.reachable, "account stays reachable"),
        other => panic!("{other:?}"),
    }
    b.core.shutdown().await;
}
