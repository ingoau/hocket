//! Library queries never wait behind a database write, and the long writes
//! (an account's purge) run off the actor and survive a restart.

#![cfg(feature = "sim")]

use std::time::{Duration, Instant};

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::core::Internal;
use hocket_core::util::WallClock;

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
async fn removing_an_account_purges_its_rows_in_the_background() {
    let t = synced("stall-remove").await;
    assert_eq!(track_count(&t).await, 12);
    let sid = t.server_id.clone();
    t.run(Command::RemoveAccount { account_id: sid }).await;
    assert_eq!(track_count(&t).await, 0, "the mirror went");
    let db = t.open_db();
    assert!(
        db.saved_state_keys("purge:").unwrap().is_empty(),
        "the purge is recorded until done"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_purge_cut_short_carries_on_at_the_next_start() {
    let t = synced("stall-resume").await;
    let sid = t.server_id.clone();
    t.core.shutdown().await;
    // A removed account's rows the app closed before deleting, and this
    // account recorded as having rows still to go (removed, then added back).
    let db = t.open_db();
    db.with_conn(|c| {
        c.execute_batch(
            "INSERT INTO tracks(id, server_id, title, duration_ms, sync_gen) VALUES
               ('g1', 'ghost', 'Ghost 1', 1000, 1), ('g2', 'ghost', 'Ghost 2', 1000, 1);
             INSERT INTO play_history(server_id, track_id, played_at, played_ms, scrobbled, device_id)
               VALUES ('ghost', 'g1', 1.0, 1000, 0, 'dev');",
        )?;
        Ok(())
    })
    .unwrap();
    db.saved_state_set_raw("purge:ghost", "true", &WallClock)
        .unwrap();
    db.saved_state_set_raw(&format!("purge:{sid}"), "true", &WallClock)
        .unwrap();
    drop(db);
    let TestCore {
        clock, server, dir, ..
    } = t;
    let t = TestCore::start_in("stall-resume", server, None, 1, clock, dir).await;
    t.core.settle().await;
    let db = t.open_db();
    let ghosts: i64 = db
        .with_conn(|c| {
            Ok(c.query_row(
                "SELECT (SELECT count(*) FROM tracks WHERE server_id = 'ghost') + (SELECT count(*) FROM play_history WHERE server_id = 'ghost')",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(ghosts, 0, "the ghost account's rows went");
    assert!(db.saved_state_keys("purge:").unwrap().is_empty());
    // The account installed again finished its own purge inline, before
    // anything of it was written: none of its old rows is left.
    let stale: i64 = db
        .with_conn(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM tracks WHERE server_id = ?1",
                [&sid],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(stale, 0);
}
