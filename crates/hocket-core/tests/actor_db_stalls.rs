//! Library queries never wait behind a database write, and the long writes
//! (an account's purge) run off the actor and survive a restart.

#![cfg(feature = "sim")]

use std::time::{Duration, Instant};

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::core::Internal;

async fn synced(name: &str) -> TestCore {
    let t = TestCore::start(name, seeded_server(12, 200.0)).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t.core.settle().await;
    t
}

fn all_tracks() -> Query {
    Query::Tracks {
        server_id: String::new(),
        filter: None,
        sort: SortOrder::default(),
        descending: false,
        page: Page {
            offset: 0,
            limit: 100,
        },
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn library_queries_answer_while_the_database_writer_is_busy() {
    let t = synced("stall-reads").await;
    // Another writer (a sync's page, an eviction, an account purge) holds the
    // connection for longer than any page should take.
    let (held, is_held) = tokio::sync::oneshot::channel();
    t.core
        .post_internal(Internal::HoldDbWriter { ms: 3_000, held })
        .unwrap();
    is_held.await.unwrap();
    let started = Instant::now();
    match t.query(all_tracks()).await {
        QueryResult::Tracks(page) => assert_eq!(page.items.len(), 12),
        other => panic!("{other:?}"),
    }
    assert_eq!(track_count(&t).await, 12);
    match t
        .query(Query::Albums {
            server_id: String::new(),
            artist_id: None,
            genre: None,
            sort: SortOrder::default(),
            descending: false,
            page: Page {
                offset: 0,
                limit: 50,
            },
            exclude: vec![],
        })
        .await
    {
        QueryResult::Albums(page) => assert!(!page.items.is_empty()),
        other => panic!("{other:?}"),
    }
    match t
        .query(Query::Track {
            track: TrackRef::new(t.server_id.clone(), "t0"),
        })
        .await
    {
        QueryResult::TrackDetail(Some(track)) => assert_eq!(track.id, "t0"),
        other => panic!("{other:?}"),
    }
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(1_500),
        "the queries waited for the writer: {took:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logging_out_empties_the_library_at_once() {
    let t = synced("stall-logout").await;
    assert_eq!(track_count(&t).await, 12);
    t.run(Command::SignOut).await;
    assert_eq!(track_count(&t).await, 0, "the mirror went");
}
