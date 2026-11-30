//! Developer diagnostics through the hosted coordinator: the room answers for
//! itself and routes the request and the answers under each member's real
//! id; the coordinator adds its own section, with its whole log only for the
//! devices of a `--diagnostics-user` account.

mod common;

use futures::SinkExt;

use common::{frame as send, join, keyed, start, try_join, until, Ws};
use hocket_coordinator::Args;
use hocket_core::connect::diagnostics::{COORDINATOR, ROOM};
use hocket_core::connect::wire::Msg;

fn replies(got: &[Msg], source: &str) -> Vec<(u32, u32, String, Vec<String>)> {
    got.iter()
        .filter_map(|m| match m {
            Msg::DiagnosticsReply {
                from,
                part,
                parts,
                text,
                asked,
                ..
            } if from == source => Some((
                *part,
                *parts,
                text.clone(),
                asked.iter().map(|d| d.id.clone()).collect(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn room_and_coordinator_answer_and_devices_are_routed_under_their_own_ids() {
    let mut args = Args::for_tests();
    args.diagnostics_users = vec!["ytm:alice".into()];
    let (app, url, _stop) = start(args).await;
    let alice = keyed(&app, "ytm|alice", "a");
    let mut a = join(&url, &alice).await;
    let mut b: Ws = join(&url, &alice.device("b")).await;
    // An older build: in the room, never asked.
    let _old = try_join(&url, &alice.device("old"), false).await.unwrap();
    // A device named like the room: whatever it sends is not the room's answer.
    let mut fake_room = join(&url, &alice.device(ROOM)).await;
    a.send(send(Msg::DiagnosticsRequest {
        request_id: "r1".into(),
        from: "a".into(),
    }))
    .await
    .unwrap();

    let got = until(
        &mut a,
        |m| matches!(m, Msg::DiagnosticsReply { from, .. } if from == ROOM),
    )
    .await;
    let coordinator = replies(&got, COORDINATOR);
    assert!(
        !coordinator.is_empty(),
        "the coordinator's first part comes ahead of the room's: {got:?}"
    );
    assert!(coordinator[0].2.contains("hocket-coordinator"));
    assert!(
        coordinator[0].2.contains("Process log"),
        "{}",
        coordinator[0].2
    );
    let room = replies(&got, ROOM);
    assert_eq!(
        room[0].3,
        vec!["b".to_string(), ROOM.to_string()],
        "the room names whom it asked"
    );
    assert!(room[0].2.contains("members (4)"), "{}", room[0].2);
    assert!(room[0].2.contains("not asked"), "{}", room[0].2);
    assert!(room[0].2.contains("Device old (old)"), "{}", room[0].2);

    let _ = until(&mut fake_room, |m| {
        matches!(m, Msg::DiagnosticsRequest { .. })
    })
    .await;
    fake_room
        .send(send(Msg::DiagnosticsReply {
            request_id: "r1".into(),
            from: ROOM.into(),
            from_name: "Room".into(),
            to: "a".into(),
            part: 0,
            parts: 1,
            text: "forged room".into(),
            declined: None,
            asked: vec![],
            report_grant: None,
        }))
        .await
        .unwrap();

    // b is asked on a's behalf, and its answer reaches a as b's, whatever it claims
    let got_b = until(&mut b, |m| matches!(m, Msg::DiagnosticsRequest { .. })).await;
    assert!(
        matches!(got_b.last(), Some(Msg::DiagnosticsRequest { request_id, from }) if request_id == "r1" && from == "a"),
        "{got_b:?}"
    );
    b.send(send(Msg::DiagnosticsReply {
        request_id: "r1".into(),
        from: COORDINATOR.into(),
        from_name: "Not really".into(),
        to: "a".into(),
        part: 0,
        parts: 1,
        text: "hello from b".into(),
        declined: None,
        asked: vec![],
        report_grant: None,
    }))
    .await
    .unwrap();
    let got = until(
        &mut a,
        |m| matches!(m, Msg::DiagnosticsReply { text, .. } if text == "hello from b"),
    )
    .await;
    let from_b = replies(&got, "b");
    assert_eq!(from_b.len(), 1, "{got:?}");
    assert!(
        !got.iter()
            .any(|m| matches!(m, Msg::DiagnosticsReply { text, .. } if text == "forged room")),
        "{got:?}"
    );

    // asking again at once is turned down by the room
    a.send(send(Msg::DiagnosticsRequest {
        request_id: "r2".into(),
        from: "a".into(),
    }))
    .await
    .unwrap();
    let got = until(&mut a, |m| matches!(m, Msg::DiagnosticsReply { from, request_id, .. } if from == ROOM && request_id == "r2")).await;
    assert!(
        matches!(
            got.last(),
            Some(Msg::DiagnosticsReply {
                declined: Some(_),
                ..
            })
        ),
        "{got:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_accounts_get_the_version_only() {
    let mut args = Args::for_tests();
    args.diagnostics_users = vec!["ytm:alice".into(), "alice".into()];
    let (app, url, _stop) = start(args).await;
    let mut bob = join(&url, &keyed(&app, "ytm|bob", "x")).await;
    bob.send(send(Msg::DiagnosticsRequest {
        request_id: "r".into(),
        from: "x".into(),
    }))
    .await
    .unwrap();
    let got = until(
        &mut bob,
        |m| matches!(m, Msg::DiagnosticsReply { from, .. } if from == ROOM),
    )
    .await;
    let coordinator = replies(&got, COORDINATOR);
    assert_eq!(coordinator.len(), 1, "{got:?}");
    assert!(coordinator[0].2.contains("hocket-coordinator"));
    assert!(
        !coordinator[0].2.contains("Process log"),
        "{}",
        coordinator[0].2
    );
    assert!(coordinator[0].2.contains("--diagnostics-user"));
}

/// With reports kept, the owner's device gets the whole log and a report
/// grant on part 0; another account's device gets neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_owner_gets_a_report_grant_with_the_log() {
    let data = tempfile::tempdir().unwrap();
    let mut args = Args::for_tests();
    args.data_dir = Some(data.path().to_path_buf());
    args.diagnostics_users = vec!["ytm:alice".into()];
    let (app, url, _stop) = start(args).await;
    assert!(app.reports_enabled());
    let ask = |who: &'static str| {
        let me = keyed(&app, &format!("ytm|{who}"), who);
        let url = url.clone();
        async move {
            let mut ws = join(&url, &me).await;
            ws.send(send(Msg::DiagnosticsRequest {
                request_id: "r".into(),
                from: who.into(),
            }))
            .await
            .unwrap();
            until(
                &mut ws,
                |m| matches!(m, Msg::DiagnosticsReply { from, .. } if from == ROOM),
            )
            .await
        }
    };
    let grant_and_log = |got: &[Msg]| {
        let grant = got.iter().any(|m| {
            matches!(m, Msg::DiagnosticsReply { from, part: 0, report_grant: Some(_), .. } if from == COORDINATOR)
        });
        let log = replies(got, COORDINATOR)
            .iter()
            .any(|r| r.2.contains("Process log"));
        (grant, log)
    };
    let alice = ask("alice").await;
    // Its log may still be on its way (paced parts); the grant is on part 0.
    assert!(grant_and_log(&alice).0, "{alice:?}");
    let bob = ask("bob").await;
    assert_eq!(grant_and_log(&bob), (false, false), "{bob:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_socket_never_admitted_gets_nothing_by_naming_an_owner_device() {
    let data = tempfile::tempdir().unwrap();
    let mut args = Args::for_tests();
    args.data_dir = Some(data.path().to_path_buf());
    args.diagnostics_users = vec!["ytm:alice".into()];
    let (app, url, _stop) = start(args).await;
    // The owner's device is online and admitted.
    let alice = keyed(&app, "ytm|alice", "alice");
    let _owner = join(&url, &alice).await;
    assert!(app.has_member("ytm|alice", "alice"));
    // A stranger names the owner's room and online device, never proving
    // anything (a Hello would only get it closed).
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(send(Msg::Challenge {
        nonce: hocket_core::connect::auth::new_nonce(),
        scope: Some("ytm|alice".into()),
        eph: None,
    }))
    .await
    .unwrap();
    ws.send(send(Msg::DiagnosticsRequest {
        request_id: "r".into(),
        from: "alice".into(),
    }))
    .await
    .unwrap();
    let got = until(&mut ws, |m| matches!(m, Msg::DiagnosticsReply { .. })).await;
    assert!(
        !got.iter()
            .any(|m| matches!(m, Msg::DiagnosticsReply { .. })),
        "{got:?}"
    );
}
