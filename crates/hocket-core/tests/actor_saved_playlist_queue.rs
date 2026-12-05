//! A saved playlist queue through a full core: saved without its track list, saved as a playlist,
//! and restored to the same queue.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};

fn queue_ids(q: &QueueView) -> Vec<String> {
    q.current
        .iter()
        .chain(q.upcoming())
        .map(|e| e.track.id.clone())
        .collect()
}

fn context(server: &str, kind: ContextKind) -> QueueContext {
    QueueContext {
        source: server.into(),
        kind,
        label: "queue".into(),
        sort: SortOrder::Default,
        tracks: vec![],
    }
}

/// A saved queue keeps no track list for a playlist; restoring it re-resolves the playlist. The
/// cursor, the shuffle order and each item's context index count positions in the queued list, so
/// the rebuilt list has to be that same list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_shuffled_playlist_queue_comes_back_the_same() {
    let server = seeded_server(10, 200.0);
    let all = ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t9"];
    server.add_playlist("pl", "Mine", "alice", &all, false);
    let t = TestCore::start("playlist-restore", server).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;

    let sid = t.server_id.clone();
    t.run(Command::PlayContext {
        args: PlayContextArgs {
            context: context(&sid, ContextKind::Playlist { id: "pl".into() }),
            start_index: None,
            shuffle: true,
            save_outgoing: false,
            start_position_ms: None,
        },
    })
    .await;
    t.run(Command::Next).await;
    t.run_for(500.0).await;
    let before = queue_ids(&t.queue().await);
    assert_eq!(before.len(), 9, "{before:?}");

    // Playing an album saves the shuffled playlist queue.
    t.run(Command::PlayContext {
        args: PlayContextArgs {
            context: context(&sid, ContextKind::Album { id: "al0".into() }),
            start_index: None,
            shuffle: false,
            save_outgoing: true,
            start_position_ms: None,
        },
    })
    .await;
    t.run_for(500.0).await;
    let saved = t.snapshot().await.session.unwrap().saved_queues;
    let sq = saved
        .iter()
        .find(|q| matches!(&q.context.kind, ContextKind::Playlist { id } if id == "pl"))
        .expect("the playlist queue was saved")
        .clone();
    assert!(
        sq.context.tracks.is_empty(),
        "snapshots omit the track list"
    );

    // Saving it as a playlist keeps the same songs, in the same order.
    t.run(Command::SaveQueueAsPlaylist {
        saved_queue_id: Some(sq.id.clone()),
        name: "Again".into(),
    })
    .await;
    t.run_for(500.0).await;
    let made = (1..=100)
        .map(|i| t.server.playlist_song_ids(&format!("pl-new-{i}")))
        .find(|songs| !songs.is_empty())
        .expect("a playlist was made");
    let mut played = t
        .snapshot()
        .await
        .session
        .unwrap()
        .saved_queues
        .iter()
        .find(|q| q.id == sq.id)
        .unwrap()
        .history
        .iter()
        .map(|i| i.track.id.clone())
        .collect::<Vec<_>>();
    played.extend(before.iter().cloned());
    assert_eq!(made, played);

    t.run(Command::RestoreSavedQueue { id: sq.id.clone() })
        .await;
    t.run_for(500.0).await;
    assert_eq!(queue_ids(&t.queue().await), before);
}

/// A playlist played with no label is labelled by its name, or, with playlist folders on, by the
/// last segment of its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlabelled_playlist_queue_takes_its_folder_display_name() {
    let server = seeded_server(4, 200.0);
    server.add_playlist("pl", r"Rock/AC\/DC", "alice", &["t0", "t1"], false);
    let t = TestCore::start("playlist-folder-label", server).await;
    t.wait_until(30_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SyncProgress { progress } if progress.finished))
    })
    .await;
    let sid = t.server_id.clone();
    play_unlabelled(&t, &sid).await;
    assert_eq!(
        t.queue().await.context_label.as_deref(),
        Some(r"Rock/AC\/DC")
    );

    t.run(Command::SetSetting {
        key: "library.playlistFolders".into(),
        value: "true".into(),
    })
    .await;
    play_unlabelled(&t, &sid).await;
    assert_eq!(t.queue().await.context_label.as_deref(), Some("AC/DC"));
}

async fn play_unlabelled(t: &TestCore, sid: &str) {
    let mut ctx = context(sid, ContextKind::Playlist { id: "pl".into() });
    ctx.label = String::new();
    t.run(Command::PlayContext {
        args: PlayContextArgs {
            context: ctx,
            start_index: None,
            shuffle: false,
            save_outgoing: false,
            start_position_ms: None,
        },
    })
    .await;
}
