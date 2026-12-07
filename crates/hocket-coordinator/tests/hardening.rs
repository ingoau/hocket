//! The unauthenticated surface: sockets without the join key (or a login
//! the server accepts) are refused and persist nothing, a login is checked
//! with one ping to `--navidrome-url` and only admits its own room, two
//! accounts on one coordinator never see each other, oversized frames end
//! the socket, and one address cannot open connections without bound.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use common::{
    connect_from, exchange, fake_navidrome, frame, join, keyed, login, start, try_join,
    try_join_on, Login, Me,
};
use hocket_coordinator::{Args, MAX_FRAME_BYTES};
use hocket_core::connect::auth::{self, JoinKey};
use hocket_core::connect::wire::{Msg, RefuseReason};

fn replica_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".json"))
        .count()
}

/// Refused as a wrong username or password (the client stops sending it).
fn login_rejected(got: &[Msg]) -> bool {
    got.iter().any(|m| {
        matches!(
            m,
            Msg::Refuse {
                reason: RefuseReason::LoginRejected,
                ..
            }
        )
    })
}

fn refused(got: &[Msg]) -> bool {
    got.iter().any(|m| {
        matches!(
            m,
            Msg::Refuse {
                reason: RefuseReason::Unauthorised,
                ..
            }
        )
    })
}

/// `me` with another join key: it can't check the coordinator's proof, so
/// this answers the challenge anyway (as a rogue would) with its own MAC.
async fn join_with_wrong_key(url: &str, me: &Me) -> Vec<Msg> {
    let Login::Key(wrong) = &me.login else {
        panic!("a key login")
    };
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(frame(Msg::Challenge {
        nonce: auth::new_nonce(),
        scope: Some(me.scope.clone()),
        eph: None,
    }))
    .await
    .unwrap();
    let got = common::until(&mut ws, |m| matches!(m, Msg::Challenge { .. })).await;
    let Some(Msg::Challenge { nonce, .. }) = got.last() else {
        return got;
    };
    ws.send(frame(Msg::Proof {
        device_id: me.device_id.clone(),
        mac: Some(auth::prove(
            &auth::join_psk(wrong, &me.scope),
            auth::Role::Joiner,
            &me.scope,
            nonce,
            &me.device_id,
        )),
        credential: None,
        eph: None,
    }))
    .await
    .unwrap();
    common::until(&mut ws, |m| matches!(m, Msg::Refuse { .. })).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_sockets_persist_nothing_and_open_no_lasting_room() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = Args::for_tests();
    args.data_dir = Some(dir.path().to_path_buf());
    let (app, url, _stop) = start(args).await;
    assert!(dir
        .path()
        .join(hocket_coordinator::admission::JOIN_KEY_FILE)
        .exists());

    // a frame that names no room
    let got = exchange(
        &url,
        vec![Message::text(
            "{\"protocolVersion\":7,\"msg\":{\"type\":\"syncRequest\",\"data\":null}}",
        )],
    )
    .await;
    assert!(refused(&got), "{got:?}");

    // fifty devices with the wrong key, each in a room of its own
    for i in 0..50 {
        let mut me = keyed(&app, &format!("ytm|stranger{i}"), "dev");
        me.login = Login::Key(JoinKey::generate());
        let got = join_with_wrong_key(&url, &me).await;
        assert!(refused(&got), "{got:?}");
    }
    // a login, but this coordinator takes none (no --navidrome-url)
    let me = login("https://music.example", "ann", "pw", "dev");
    let got = try_join(&url, &me, false).await.err().unwrap();
    assert!(refused(&got), "{got:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.room_count(), 0);
    assert_eq!(
        replica_files(dir.path()),
        0,
        "nothing on disk for refused sockets"
    );
    app.flush_all();
    assert_eq!(replica_files(dir.path()), 0);
    assert_eq!(app.connection_count(), 0);
    assert_eq!(app.verification_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_join_key_holder_is_admitted_and_the_room_persists_only_then() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = Args::for_tests();
    args.data_dir = Some(dir.path().to_path_buf());
    let (app, url, _stop) = start(args).await;
    let a = keyed(&app, "ytm|UCa", "a");
    // The wrong key: the device sees the coordinator's proof fail and stops...
    let mut wrong = a.device("x");
    wrong.login = Login::Key(JoinKey::generate());
    assert!(try_join(&url, &wrong, false).await.is_err());
    // ...and a rogue that answers anyway is refused.
    assert!(refused(&join_with_wrong_key(&url, &wrong).await));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(replica_files(dir.path()), 0);
    // The right key gets in.
    let mut ws = join(&url, &a).await;
    assert!(app.has_member("ytm|UCa", "a"));
    ws.close(None).await.unwrap();
    drop(ws);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.room_count(), 0);
    assert_eq!(replica_files(dir.path()), 1);
    // The key outlives the process.
    let again = hocket_coordinator::admission::load_or_create_join_key(dir.path()).unwrap();
    assert_eq!(&again, app.join_key());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_navidrome_login_is_checked_with_one_ping_to_that_server() {
    let (server, pings) = fake_navidrome("ann", "secret").await;
    let mut args = Args::for_tests();
    args.navidrome_url = Some(server.clone());
    let (app, url, _stop) = start(args).await;
    // Good credentials: admitted to the login's own room.
    let ann = login(&server, "ann", "secret", "a1");
    let _ws = join(&url, &ann).await;
    assert!(app.has_member(&ann.scope, "a1"));
    assert_eq!(pings.load(Ordering::Relaxed), 1);
    // A wrong password: refused as one.
    let bad = login(&server, "ann", "guess", "a2");
    let got = try_join(&url, &bad, false).await.err().unwrap();
    assert!(login_rejected(&got), "{got:?}");
    assert_eq!(pings.load(Ordering::Relaxed), 2);
    assert!(!app.has_member(&ann.scope, "a2"));
    // A good login for another room (bob's scope, ann's credential): refused
    // without a ping.
    let mut sneaky = ann.device("a3");
    sneaky.scope = hocket_core::connect::wire::scope_key(&server, "bob");
    let got = try_join(&url, &sneaky, false).await.err().unwrap();
    assert!(refused(&got), "{got:?}");
    assert_eq!(pings.load(Ordering::Relaxed), 2);
    // The same login on another server's scope: refused too.
    let other = login("https://elsewhere.example", "ann", "secret", "a4");
    assert!(refused(&try_join(&url, &other, false).await.err().unwrap()));
    assert_eq!(app.verification_count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_passwords_lock_the_address_out_of_that_accounts_logins() {
    let (server, pings) = fake_navidrome("ann", "secret").await;
    let mut args = Args::for_tests();
    args.navidrome_url = Some(server.clone());
    let (app, url, _stop) = start(args).await;
    for i in 0..hocket_coordinator::admission::PING_FAILURES_ALLOWED {
        let guess = login(&server, "ann", &format!("guess{i}"), "x");
        assert!(login_rejected(
            &try_join(&url, &guess, false).await.err().unwrap()
        ));
    }
    let allowed = hocket_coordinator::admission::PING_FAILURES_ALLOWED as u64;
    assert_eq!(pings.load(Ordering::Relaxed), allowed);
    // Now even the right password is refused from this address, without a
    // ping, whatever spelling of the server URL the scope uses. Not as a
    // wrong password: the device tries again later.
    let ann = login(&server, "ann", "secret", "a1");
    let got = try_join(&url, &ann, false).await.err().unwrap();
    assert!(
        got.iter().any(|m| matches!(m, Msg::Refuse { message, .. } if message.contains("too many wrong passwords"))),
        "{got:?}"
    );
    assert!(!login_rejected(&got), "{got:?}");
    let mut respelled = ann.device("a2");
    respelled.scope = format!("{}|ann", server.replace("http://", "HTTP://"));
    assert!(refused(
        &try_join(&url, &respelled, false).await.err().unwrap()
    ));
    assert_eq!(pings.load(Ordering::Relaxed), allowed);
    // Another account, and the join key, are unaffected.
    let bob = login(&server, "bob", "x", "b1");
    assert!(login_rejected(
        &try_join(&url, &bob, false).await.err().unwrap()
    ));
    assert_eq!(pings.load(Ordering::Relaxed), allowed + 1);
    join(&url, &keyed(&app, &ann.scope, "a3")).await;
    // The account's device on another address logs in as ever.
    let elsewhere = ann.device("a4");
    let ws = connect_from(&url, [127, 0, 0, 2]).await;
    // Kept open: dropping it would leave the room before the check below.
    let _a4 = try_join_on(ws, &elsewhere, true)
        .await
        .unwrap_or_else(|got| panic!("not admitted: {got:?}"));
    assert!(app.has_member(&ann.scope, "a4"));
    assert_eq!(pings.load(Ordering::Relaxed), allowed + 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_devices_logging_in_at_once_are_all_checked() {
    let (server, pings) = fake_navidrome("ann", "secret").await;
    let mut args = Args::for_tests();
    args.navidrome_url = Some(server.clone());
    let (app, url, _stop) = start(args).await;
    // More than the wrong passwords allowed, all in flight together from
    // one address (within its unadmitted sockets): none is refused for the
    // others still being checked.
    let n = hocket_coordinator::admission::PING_FAILURES_ALLOWED + 2;
    assert!(n <= hocket_coordinator::UNADMITTED_PER_ADDRESS);
    let joins = (0..n).map(|i| {
        let me = login(&server, "ann", "secret", &format!("d{i}"));
        let url = url.clone();
        async move { try_join(&url, &me, true).await }
    });
    let got = futures::future::join_all(joins).await;
    assert!(got.iter().all(|r| r.is_ok()));
    let ann = login(&server, "ann", "secret", "x");
    for i in 0..n {
        assert!(app.has_member(&ann.scope, &format!("d{i}")));
    }
    assert_eq!(pings.load(Ordering::Relaxed), n as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_login_for_a_trivially_different_server_url_is_admitted() {
    let (server, pings) = fake_navidrome("ann", "secret").await;
    let mut args = Args::for_tests();
    // The operator wrote the URL in capitals, without the trailing slash.
    args.navidrome_url = Some(server.trim_end_matches('/').replace("http://", "HTTP://"));
    let (app, url, _stop) = start(args).await;
    let ann = login(&server, "ann", "secret", "a1");
    let _ws = join(&url, &ann).await;
    assert!(app.has_member(&ann.scope, "a1"));
    assert_eq!(pings.load(Ordering::Relaxed), 1);
    // Another server: refused with the reason, without a ping.
    let other = login("https://elsewhere.example", "ann", "secret", "a2");
    let got = try_join(&url, &other, false).await.err().unwrap();
    assert!(
        got.iter().any(|m| matches!(m, Msg::Refuse { message, .. } if message.contains("checks logins for") && message.contains("elsewhere.example"))),
        "{got:?}"
    );
    assert_eq!(pings.load(Ordering::Relaxed), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_address_cannot_fill_a_room_with_unfinished_handshakes() {
    let (app, url, _stop) = start(Args::for_tests()).await;
    let scope = "ytm|alice";
    let mut waiting = vec![];
    for _ in 0..hocket_coordinator::UNADMITTED_PER_ADDRESS {
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        ws.send(frame(Msg::Challenge {
            nonce: auth::new_nonce(),
            scope: Some(scope.into()),
            eph: None,
        }))
        .await
        .unwrap();
        let got = common::until(&mut ws, |m| matches!(m, Msg::Challenge { .. })).await;
        assert!(
            got.iter().any(|m| matches!(m, Msg::Challenge { .. })),
            "{got:?}"
        );
        waiting.push(ws);
    }
    // One more from the same address is turned away.
    let got = exchange(
        &url,
        vec![frame(Msg::Challenge {
            nonce: auth::new_nonce(),
            scope: Some(scope.into()),
            eph: None,
        })],
    )
    .await;
    assert!(
        got.iter().any(|m| matches!(
            m,
            Msg::Refuse {
                reason: RefuseReason::Full,
                ..
            }
        )),
        "{got:?}"
    );
    // Another room still takes it, and the account's own device still gets in.
    let got = exchange(
        &url,
        vec![frame(Msg::Challenge {
            nonce: auth::new_nonce(),
            scope: Some("ytm|bob".into()),
            eph: None,
        })],
    )
    .await;
    assert!(
        got.iter().any(|m| matches!(m, Msg::Challenge { .. })),
        "{got:?}"
    );
    drop(waiting.pop());
    tokio::time::sleep(Duration::from_millis(300)).await;
    join(&url, &keyed(&app, scope, "alice")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unfinished_handshake_is_dropped_soon() {
    let (app, url, _stop) = start(Args::for_tests()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(frame(Msg::Challenge {
        nonce: auth::new_nonce(),
        scope: Some("ytm|alice".into()),
        eph: None,
    }))
    .await
    .unwrap();
    let limit = Duration::from_millis(hocket_core::connect::room::UNADMITTED_TIMEOUT_MS as u64);
    let ended = tokio::time::timeout(limit + Duration::from_secs(3), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the unadmitted socket was never closed");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.room_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_login_is_refused_while_its_server_is_down() {
    // A port nothing listens on.
    let server = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/", l.local_addr().unwrap())
    };
    let mut args = Args::for_tests();
    args.navidrome_url = Some(server.clone());
    let (app, url, _stop) = start(args).await;
    let ann = login(&server, "ann", "secret", "a1");
    // Refused, but not as a wrong password (nothing is known of it), and
    // not counted as one: tried again, it is checked again.
    for i in 1..=hocket_coordinator::admission::PING_FAILURES_ALLOWED + 1 {
        let got = try_join(&url, &ann, false).await.err().unwrap();
        assert!(refused(&got) && !login_rejected(&got), "{got:?}");
        assert_eq!(app.verification_count(), i as u64);
    }
    // The join key still works with the server down.
    join(&url, &keyed(&app, &ann.scope, "a2")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_accounts_on_one_coordinator_never_meet() {
    let (server, _) = fake_navidrome("ann", "secret").await;
    let mut args = Args::for_tests();
    args.navidrome_url = Some(server.clone());
    let (app, url, _stop) = start(args).await;
    let ann = login(&server, "ann", "secret", "ann-phone");
    let yt = keyed(&app, "ytm|UCbob", "bob-phone");
    let mut wa = join(&url, &ann).await;
    let mut wb = join(&url, &yt).await;
    // Each account's second device sees only its own account's.
    let presence_ids = |got: Vec<Msg>| -> Vec<String> {
        got.into_iter()
            .find_map(|m| match m {
                Msg::Presence { devices } => {
                    Some(devices.into_iter().map(|d| d.id).collect::<Vec<_>>())
                }
                _ => None,
            })
            .unwrap_or_default()
    };
    let _wb2 = join(&url, &yt.device("bob-laptop")).await;
    let seen = presence_ids(common::until(&mut wb, |m| matches!(m, Msg::Presence { .. })).await);
    assert!(seen.contains(&"bob-phone".to_string()), "{seen:?}");
    assert!(seen.contains(&"bob-laptop".to_string()), "{seen:?}");
    assert!(!seen.contains(&"ann-phone".to_string()), "{seen:?}");
    assert!(app.has_member(&ann.scope, "ann-phone"));
    assert!(!app.has_member(&ann.scope, "bob-phone"));
    assert!(!app.has_member("ytm|UCbob", "ann-phone"));
    // ann's room heard nothing of bob's laptop.
    let got = common::until(
        &mut wa,
        |m| matches!(m, Msg::Presence { devices } if devices.iter().any(|d| d.id == "bob-laptop")),
    )
    .await;
    assert!(
        !got.iter().any(
            |m| matches!(m, Msg::Presence { devices } if devices.iter().any(|d| d.id.starts_with("bob")))
        ),
        "{got:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_frames_end_the_socket() {
    let (app, url, _stop) = start(Args::for_tests()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let big = format!(
        r#"{{"protocolVersion":2,"msg":{{"type":"bye","data":{{"reason":"{}"}}}}}}"#,
        "x".repeat(MAX_FRAME_BYTES + 1024)
    );
    // The server may close before the whole frame is read: sending can fail too.
    let _ = ws.send(Message::text(big)).await;
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the socket was closed");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(app.room_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_address_cannot_open_connections_without_bound() {
    let mut args = Args::for_tests();
    args.per_ip_connections = 2;
    args.per_ip_rate = 2;
    let (_app, url, _stop) = start(args).await;
    let a = tokio_tungstenite::connect_async(&url).await.unwrap();
    let b = tokio_tungstenite::connect_async(&url).await.unwrap();
    // a third live one from the same address is refused before the upgrade
    let refused = tokio_tungstenite::connect_async(&url).await;
    match refused {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), 429);
        }
        other => panic!("expected an HTTP 429, got {:?}", other.map(|_| ())),
    }
    drop(a);
    drop(b);
    tokio::time::sleep(Duration::from_millis(300)).await;
    // the live count freed up, but the minute's tokens are spent
    let refused = tokio_tungstenite::connect_async(&url).await;
    match refused {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), 429);
        }
        other => panic!("expected an HTTP 429, got {:?}", other.map(|_| ())),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_socket_that_never_speaks_is_dropped() {
    let (app, url, _stop) = start(Args::for_tests()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(app.connection_count(), 1);
    // silent: the server hangs up after HELLO_TIMEOUT, no room was opened
    let ended = tokio::time::timeout(
        hocket_coordinator::HELLO_TIMEOUT + Duration::from_secs(3),
        async {
            loop {
                match ws.next().await {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                    Some(Ok(_)) => {}
                }
            }
        },
    )
    .await;
    assert!(ended.is_ok(), "the silent socket was never closed");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.connection_count(), 0);
    assert_eq!(app.room_count(), 0);
}
