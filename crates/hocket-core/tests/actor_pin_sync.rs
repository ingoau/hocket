//! Pins after a library sync: an album pin takes songs the server added to
//! the album since it was pinned, and a pinned song whose file changed on
//! the server is downloaded again.

#![cfg(feature = "sim")]

mod stream_common;

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::subsonic::fake::FakeServer;
use stream_common::*;

async fn synced(t: &TestCore) {
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
}

async fn downloaded_url(t: &TestCore, id: &str) -> String {
    match t
        .query(Query::MediaSource {
            track_id: id.into(),
        })
        .await
    {
        QueryResult::Source(Some(s)) => s.url,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_brings_an_album_pin_up_to_date() {
    let t = TestCore::start("pin-sync", seeded_server(3, 100.0)).await;
    synced(&t).await;
    t.run(Command::Pin {
        target: PinTarget::Album { id: "al0".into() },
        transcode: false,
    })
    .await;
    for id in ["t0", "t1", "t2"] {
        wait_offline(&t, id, OfflineState::Downloaded).await;
    }
    assert!(downloaded_url(&t, "t0").await.ends_with("t0.flac"));
    // On the server: t3 joins the album, t0's file is replaced by an mp3.
    let mut added = FakeServer::song("t3", "Track 3", "al0", "ar0", 100.0);
    added.track = Some(4);
    t.server.add_song(added);
    let mut replaced = FakeServer::song("t0", "Track 0", "al0", "ar0", 100.0);
    replaced.track = Some(1);
    replaced.size = Some(5000.0);
    replaced.suffix = Some("mp3".into());
    replaced.content_type = Some("audio/mpeg".into());
    t.server.add_song(replaced);
    t.events.clear();
    t.run(Command::SyncLibrary {
        account_id: t.server_id.clone(),
        full: true,
    })
    .await;
    synced(&t).await;
    wait_offline(&t, "t3", OfflineState::Downloaded).await;
    for _ in 0..400 {
        t.core.settle().await;
        if downloaded_url(&t, "t0").await.ends_with("t0.mp3") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(downloaded_url(&t, "t0").await.ends_with("t0.mp3"));
    match t.query(Query::Pins).await {
        QueryResult::Pins(pins) => {
            let pin = pins
                .iter()
                .find(|p| p.target == PinTarget::Album { id: "al0".into() })
                .unwrap();
            assert_eq!((pin.track_count, pin.downloaded_count), (4, 4));
        }
        other => panic!("{other:?}"),
    }
    t.core.shutdown().await;
}
