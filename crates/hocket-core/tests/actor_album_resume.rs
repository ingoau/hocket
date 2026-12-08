//! Album resume reads the album's saved queue: leaving an album part way offers Resume, which
//! restores that queue as it was; deleting the queue (or Start over) forgets it.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};

/// Albums of four three-minute tracks: al0 is t0..t3, al1 is t4..t7.
fn album(server_id: &str, id: &str, start: u32) -> PlayContextArgs {
    PlayContextArgs {
        context: QueueContext {
            source: server_id.into(),
            kind: ContextKind::Album { id: id.into() },
            label: String::new(),
            sort: SortOrder::Default,
            tracks: vec![],
        },
        start_index: Some(start),
        shuffle: false,
        save_outgoing: true,
        start_position_ms: None,
    }
}

async fn synced(name: &str) -> TestCore {
    let t = TestCore::start(name, seeded_server(8, 180.0)).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    t
}

async fn point(t: &TestCore, album_id: &str) -> Option<AlbumResumePoint> {
    match t
        .query(Query::AlbumResume {
            id: album_id.into(),
        })
        .await
    {
        QueryResult::AlbumResumeState(p) => p,
        other => panic!("{other:?}"),
    }
}

async fn saved(t: &TestCore) -> Vec<SavedQueue> {
    match t.query(Query::SavedQueues).await {
        QueryResult::SavedQueues(q) => q,
        other => panic!("{other:?}"),
    }
}

async fn saved_album(t: &TestCore, album_id: &str) -> Option<SavedQueue> {
    saved(t)
        .await
        .into_iter()
        .find(|q| matches!(&q.context.kind, ContextKind::Album { id } if id == album_id))
}

async fn play(t: &TestCore, args: PlayContextArgs) {
    t.run(Command::PlayContext { args }).await;
    t.run_for(300.0).await;
}

/// Play al0 from its second track, 45 s in, paused; then leave it for al1.
async fn leave_al0_part_way(t: &TestCore) {
    let sid = t.server_id.clone();
    play(t, album(&sid, "al0", 1)).await;
    t.run(Command::SeekTo {
        position_ms: 45_000,
    })
    .await;
    t.run(Command::Pause).await;
    play(t, album(&sid, "al1", 0)).await;
}

fn upcoming_ids(q: &QueueView) -> Vec<String> {
    let at = q.current_index.expect("a current entry") as usize;
    q.entries[at + 1..]
        .iter()
        .map(|e| e.track.id.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_playing_album_offers_its_live_place() {
    let t = synced("live").await;
    let sid = t.server_id.clone();
    play(&t, album(&sid, "al0", 2)).await;
    t.run(Command::SeekTo {
        position_ms: 30_000,
    })
    .await;
    t.run(Command::Pause).await;
    let p = point(&t, "al0").await.expect("the paused album resumes");
    assert_eq!((p.track_id.as_str(), p.track_index), ("t2", 2));
    assert_eq!(p.position_ms, 30_000);
    assert!(saved_album(&t, "al0").await.is_none(), "nothing saved yet");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_album_resumes_its_saved_queue_with_its_edits() {
    let t = synced("restore").await;
    let sid = t.server_id.clone();
    play(&t, album(&sid, "al0", 1)).await;
    // Take t3 out of what's left: the edit is part of where the album was left.
    let q = t.queue().await;
    let t3 = q
        .entries
        .iter()
        .find(|e| e.track.id == "t3")
        .expect("t3 queued")
        .item
        .key
        .clone();
    t.run(Command::RemoveQueueItems { keys: vec![t3] }).await;
    t.run(Command::SeekTo {
        position_ms: 45_000,
    })
    .await;
    t.run(Command::Pause).await;
    play(&t, album(&sid, "al1", 0)).await;

    let p = point(&t, "al0").await.expect("al0 was left part way");
    assert_eq!((p.track_id.as_str(), p.track_index), ("t1", 1));
    assert_eq!(p.position_ms, 45_000);
    assert!(
        t.events.all().iter().any(|e| matches!(
            e,
            Event::AlbumResumesChanged { points } if points.iter().any(|p| p.album_id == "al0")
        )),
        "leaving the album announces it"
    );

    t.run(Command::ResumeAlbum {
        album_id: "al0".into(),
    })
    .await;
    t.run_for(300.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t1"));
    let at = t.transport().await.position.position_ms;
    assert!((40_000..50_000).contains(&at), "resumes near 45s, got {at}");
    assert_eq!(upcoming_ids(&t.queue().await), vec!["t2".to_string()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_over_and_deleting_the_queue_forget_the_album() {
    let t = synced("forget").await;
    leave_al0_part_way(&t).await;
    assert!(point(&t, "al0").await.is_some());
    t.run(Command::ClearAlbumResume {
        album_id: "al0".into(),
    })
    .await;
    assert!(point(&t, "al0").await.is_none(), "start over forgets it");
    assert!(saved_album(&t, "al0").await.is_none(), "its queue is gone");

    leave_al0_part_way(&t).await;
    let q = saved_album(&t, "al0").await.expect("saved again");
    t.run(Command::DeleteSavedQueue { id: q.id }).await;
    assert!(
        point(&t, "al0").await.is_none(),
        "deleting the queue forgets the album"
    );

    // With nothing to resume, Resume plays the album from the top.
    t.run(Command::ResumeAlbum {
        album_id: "al0".into(),
    })
    .await;
    t.run_for(300.0).await;
    assert_eq!(t.current_track_id().await.as_deref(), Some("t0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_album_offers_nothing() {
    let t = synced("finished").await;
    let sid = t.server_id.clone();
    play(&t, album(&sid, "al0", 3)).await;
    t.run(Command::SetAutoplay { enabled: false }).await;
    t.run(Command::SeekTo {
        position_ms: 178_500,
    })
    .await;
    t.run_for(4_000.0).await;
    assert!(point(&t, "al0").await.is_none(), "the album played out");
    play(&t, album(&sid, "al1", 0)).await;
    assert!(
        saved_album(&t, "al0").await.is_none(),
        "a queue that played out isn't kept"
    );
    assert!(point(&t, "al0").await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_left_on_its_last_track_is_kept() {
    let t = synced("last-track").await;
    let sid = t.server_id.clone();
    play(&t, album(&sid, "al0", 3)).await;
    t.run(Command::SeekTo {
        position_ms: 60_000,
    })
    .await;
    t.run(Command::Pause).await;
    play(&t, album(&sid, "al1", 0)).await;
    assert!(
        saved_album(&t, "al0").await.is_some(),
        "its last track wasn't over"
    );
    assert!(point(&t, "al0").await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_pinned_album_is_kept() {
    let t = synced("pinned").await;
    let sid = t.server_id.clone();
    play(&t, album(&sid, "al0", 3)).await;
    t.run(Command::PinCurrentQueue { pinned: true }).await;
    t.run(Command::SetAutoplay { enabled: false }).await;
    t.run(Command::SeekTo {
        position_ms: 178_500,
    })
    .await;
    t.run_for(4_000.0).await;
    play(&t, album(&sid, "al1", 0)).await;
    let q = saved_album(&t, "al0").await.expect("pinned queues stay");
    assert!(q.pinned);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_shown_queues_resume_and_the_switch_hides_them() {
    let t = synced("shown").await;
    leave_al0_part_way(&t).await;
    assert!(point(&t, "al0").await.is_some());

    t.run(Command::SetSetting {
        key: "queue.savedCap".into(),
        value: "0".into(),
    })
    .await;
    assert!(
        point(&t, "al0").await.is_none(),
        "a queue the list doesn't show can't hold the album's place"
    );
    let q = saved_album(&t, "al0").await;
    assert!(q.is_none(), "hidden from the list too");
    t.run(Command::SetSetting {
        key: "queue.savedCap".into(),
        value: "10".into(),
    })
    .await;
    let q = saved_album(&t, "al0").await.expect("shown again");
    t.run(Command::SetSetting {
        key: "queue.savedCap".into(),
        value: "0".into(),
    })
    .await;
    t.run(Command::PinSavedQueue {
        id: q.id,
        pinned: true,
    })
    .await;
    assert!(point(&t, "al0").await.is_some(), "a pinned queue is shown");

    t.run(Command::SetSetting {
        key: "playback.resumeAlbums".into(),
        value: "false".into(),
    })
    .await;
    assert!(point(&t, "al0").await.is_none(), "the switch hides it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_playing_album_hides_its_older_saved_copy() {
    let t = synced("shadow").await;
    let sid = t.server_id.clone();
    leave_al0_part_way(&t).await;
    // Back to al0 from the top: its saved copy (t1, 45 s) stays until al0 is left again, but the
    // playing queue is what counts.
    play(&t, album(&sid, "al0", 0)).await;
    t.run(Command::Pause).await;
    let p = point(&t, "al0").await.expect("the paused album resumes");
    assert_eq!(p.track_id, "t0");
    let points = t
        .events
        .all()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            Event::AlbumResumesChanged { points } => Some(points),
            _ => None,
        })
        .expect("announced");
    let al0: Vec<&str> = points
        .iter()
        .filter(|p| p.album_id == "al0")
        .map(|p| p.track_id.as_str())
        .collect();
    assert_eq!(al0, vec!["t0"]);
}
