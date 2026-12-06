//! Playlist editing tools: sort, remove duplicates, duplicate, folders, covers,
//! and the ownership guard.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};
use hocket_core::subsonic::fake::FakeServer;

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

async fn mirror_playlist(t: &TestCore, id: &str) -> Vec<String> {
    match t
        .query(Query::PlaylistTracks {
            id: id.into(),
            page: Page {
                offset: 0,
                limit: 100,
            },
        })
        .await
    {
        QueryResult::Tracks(p) => p.items.into_iter().map(|t| t.id).collect(),
        other => panic!("{other:?}"),
    }
}

async fn playlist(t: &TestCore, id: &str) -> Option<Playlist> {
    match t.query(Query::Playlist { id: id.into() }).await {
        QueryResult::PlaylistDetail(p) => p,
        other => panic!("{other:?}"),
    }
}

fn toasted(t: &TestCore, message: &str) -> bool {
    t.events
        .all()
        .iter()
        .any(|e| matches!(e, Event::Toast { toast } if toast.message == message))
}

fn names(t: &TestCore) -> Vec<String> {
    let mut v: Vec<String> = t
        .server
        .state
        .lock()
        .playlists
        .values()
        .map(|p| p.name.clone())
        .collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sort_reorders_on_the_server_and_undoes_in_one_step() {
    let server = seeded_server(6, 180.0);
    server.add_playlist("pl", "Mine", "alice", &["t2", "t0", "t5", "t1"], false);
    let t = synced("pl-sort", server).await;

    t.run(Command::SortPlaylist {
        playlist_id: "pl".into(),
        by: PlaylistSort::Title,
        descending: true,
    })
    .await;
    assert_eq!(mirror_playlist(&t, "pl").await, ["t5", "t2", "t1", "t0"]);
    t.run_for(500.0).await;
    assert_eq!(t.server.playlist_song_ids("pl"), ["t5", "t2", "t1", "t0"]);

    t.run(Command::Undo).await;
    t.run_for(500.0).await;
    assert_eq!(t.server.playlist_song_ids("pl"), ["t2", "t0", "t5", "t1"]);
    assert_eq!(mirror_playlist(&t, "pl").await, ["t2", "t0", "t5", "t1"]);

    t.run(Command::Redo).await;
    t.run_for(500.0).await;
    assert_eq!(t.server.playlist_song_ids("pl"), ["t5", "t2", "t1", "t0"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reorder_keeps_songs_added_elsewhere_meanwhile() {
    let server = seeded_server(6, 180.0);
    server.add_playlist("pl", "Mine", "alice", &["t0", "t1", "t2"], false);
    let t = synced("pl-rebase", server).await;
    t.server.set_offline(true);
    t.run(Command::SetNetworkState {
        state: NetworkState {
            kind: NetworkKind::Offline,
            metered: false,
            network_id: None,
        },
    })
    .await;
    t.run(Command::ReorderPlaylist {
        playlist_id: "pl".into(),
        track_ids: vec!["t2".into(), "t1".into(), "t0".into()],
    })
    .await;
    // Someone adds t4 on the server before the reorder is sent.
    t.server
        .state
        .lock()
        .playlist_songs
        .get_mut("pl")
        .unwrap()
        .push("t4".into());
    t.server.set_offline(false);
    t.run(Command::SetNetworkState {
        state: NetworkState {
            kind: NetworkKind::Wifi,
            metered: false,
            network_id: None,
        },
    })
    .await;
    t.run_for(40_000.0).await;
    assert_eq!(t.server.playlist_song_ids("pl"), ["t2", "t1", "t0", "t4"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_duplicates_keeps_the_first_copy() {
    let server = seeded_server(6, 180.0);
    server.add_playlist(
        "pl",
        "Mine",
        "alice",
        &["t0", "t1", "t0", "t2", "t1"],
        false,
    );
    let t = synced("pl-dupes", server).await;

    t.run(Command::RemovePlaylistDuplicates {
        playlist_id: "pl".into(),
    })
    .await;
    t.run_for(500.0).await;
    assert_eq!(t.server.playlist_song_ids("pl"), ["t0", "t1", "t2"]);
    assert!(toasted(&t, "Removed 2 duplicates"));

    t.run(Command::RemovePlaylistDuplicates {
        playlist_id: "pl".into(),
    })
    .await;
    assert!(toasted(&t, "No songs are in this playlist twice"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_copies_the_servers_songs_into_a_new_playlist() {
    let server = seeded_server(6, 180.0);
    server.add_playlist("pl", "Rock/Mix", "bob", &["t0", "t3"], false);
    let t = synced("pl-copy", server).await;

    // Someone else's playlist can be copied; the copy is yours.
    t.run(Command::DuplicatePlaylist {
        playlist_id: "pl".into(),
    })
    .await;
    t.run_for(500.0).await;
    let state = t.server.state.lock();
    let copy = state
        .playlists
        .values()
        .find(|p| p.name == "Rock/Mix copy")
        .expect("a copy")
        .clone();
    assert_eq!(copy.owner.as_deref(), Some("alice"));
    assert_eq!(state.playlist_songs[&copy.id], ["t0", "t3"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_duplicates_made_offline_are_two_copies() {
    let server = seeded_server(6, 180.0);
    server.add_playlist("pl", "Mix", "alice", &["t0", "t1"], false);
    let t = synced("pl-copy-twice", server).await;
    t.server.set_offline(true);
    t.run(Command::SetNetworkState {
        state: NetworkState {
            kind: NetworkKind::Offline,
            metered: false,
            network_id: None,
        },
    })
    .await;
    for _ in 0..2 {
        t.run(Command::DuplicatePlaylist {
            playlist_id: "pl".into(),
        })
        .await;
    }
    t.run_for(2_000.0).await;
    t.server.set_offline(false);
    t.run(Command::SetNetworkState {
        state: NetworkState {
            kind: NetworkKind::Wifi,
            metered: false,
            network_id: None,
        },
    })
    .await;
    t.run_for(40_000.0).await;
    assert_eq!(names(&t), ["Mix", "Mix copy", "Mix copy"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folder_tools_rename_playlists_and_undo_as_one() {
    let server = seeded_server(4, 180.0);
    server.add_playlist("a", "Rock/90s/Grunge", "alice", &[], false);
    server.add_playlist("b", "Rock/Classics", "alice", &[], false);
    server.add_playlist("c", "Rockabilly", "alice", &[], false);
    server.add_playlist("d", "Rock/Theirs", "bob", &[], false);
    server.add_playlist("e", r"AC\/DC", "alice", &[], false);
    let t = synced("pl-folders", server).await;

    t.run(Command::RenamePlaylistFolder {
        folder: vec!["Rock".into()],
        name: "Guitar".into(),
    })
    .await;
    t.run_for(500.0).await;
    assert_eq!(
        names(&t),
        [
            r"AC\/DC",
            "Guitar/90s/Grunge",
            "Guitar/Classics",
            "Rock/Theirs",
            "Rockabilly"
        ]
    );
    assert_eq!(playlist(&t, "a").await.unwrap().name, "Guitar/90s/Grunge");

    t.run(Command::Undo).await;
    t.run_for(500.0).await;
    assert_eq!(
        names(&t),
        [
            r"AC\/DC",
            "Rock/90s/Grunge",
            "Rock/Classics",
            "Rock/Theirs",
            "Rockabilly"
        ]
    );

    t.run(Command::UngroupPlaylistFolder {
        folder: vec!["Rock".into(), "90s".into()],
    })
    .await;
    t.run_for(500.0).await;
    assert_eq!(playlist(&t, "a").await.unwrap().name, "Rock/Grunge");

    t.run(Command::MovePlaylistsToFolder {
        playlist_ids: vec!["c".into(), "e".into()],
        folder: vec!["Old".into(), " Fifties ".into()],
    })
    .await;
    t.run_for(500.0).await;
    assert_eq!(
        playlist(&t, "c").await.unwrap().name,
        "Old/Fifties/Rockabilly"
    );
    assert_eq!(playlist(&t, "e").await.unwrap().name, r"Old/Fifties/AC\/DC");

    t.run(Command::MovePlaylistsToFolder {
        playlist_ids: vec!["c".into()],
        folder: vec![],
    })
    .await;
    t.run_for(500.0).await;
    assert_eq!(playlist(&t, "c").await.unwrap().name, "Rockabilly");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn someone_elses_playlist_is_not_edited() {
    let server = seeded_server(4, 180.0);
    server.add_playlist("pl", "Theirs", "bob", &["t0", "t1"], false);
    let t = synced("pl-theirs", server).await;

    t.run(Command::RenamePlaylist {
        playlist_id: "pl".into(),
        name: "Mine now".into(),
        comment: None,
        public: None,
    })
    .await;
    t.run(Command::PlaylistMove {
        playlist_id: "pl".into(),
        from_index: 0,
        to_index: 1,
    })
    .await;
    t.run(Command::DeletePlaylist {
        playlist_id: "pl".into(),
    })
    .await;
    t.run_for(500.0).await;
    assert!(toasted(&t, "Only the playlist's owner can change it"));
    assert_eq!(names(&t), ["Theirs"]);
    assert_eq!(t.server.playlist_song_ids("pl"), ["t0", "t1"]);
}

async fn enabled_actions(t: &TestCore, id: &str) -> Vec<String> {
    match t
        .query(Query::Actions {
            surface: "contextMenu".into(),
            target: ActionTarget::Playlists {
                ids: vec![id.into()],
            },
        })
        .await
    {
        QueryResult::Actions(a) => a.into_iter().filter(|a| a.enabled).map(|a| a.id).collect(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn playlist_actions_follow_ownership_and_the_folder_setting() {
    let server = seeded_server(4, 180.0);
    server.add_playlist("mine", "Mine", "alice", &["t0"], false);
    server.add_playlist("smart", "Smart", "alice", &[], true);
    server.add_playlist("theirs", "Theirs", "bob", &["t0"], false);
    let t = synced("pl-actions", server).await;

    let mine = enabled_actions(&t, "mine").await;
    for a in [
        "editPlaylist",
        "changePlaylistCover",
        "sortPlaylist",
        "removePlaylistDuplicates",
        "duplicatePlaylist",
        "deletePlaylist",
    ] {
        assert!(mine.iter().any(|m| m == a), "{a} in {mine:?}");
    }
    assert!(!mine.iter().any(|m| m == "moveToFolder"), "folders are off");

    let smart = enabled_actions(&t, "smart").await;
    assert!(smart.iter().any(|m| m == "editPlaylist"));
    assert!(!smart.iter().any(|m| m == "sortPlaylist"));

    let theirs = enabled_actions(&t, "theirs").await;
    assert!(theirs.iter().any(|m| m == "duplicatePlaylist"));
    for a in ["editPlaylist", "sortPlaylist", "deletePlaylist"] {
        assert!(!theirs.iter().any(|m| m == a), "{a} in {theirs:?}");
    }

    t.run(Command::SetSetting {
        key: "library.playlistFolders".into(),
        value: "true".into(),
    })
    .await;
    assert!(enabled_actions(&t, "mine")
        .await
        .iter()
        .any(|m| m == "moveToFolder"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cover_upload_changes_the_playlists_cover_id() {
    let server = seeded_server(4, 180.0);
    server.add_playlist("pl", "Mine", "alice", &["t0"], false);
    let t = synced("pl-cover", server).await;
    let before = playlist(&t, "pl").await.unwrap().cover_art;

    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("cover.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[0; 32]);
    std::fs::write(&png, &bytes).unwrap();
    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, b"hello").unwrap();

    t.run(Command::SetPlaylistCover {
        playlist_id: "pl".into(),
        path: Some(txt.to_string_lossy().into()),
    })
    .await;
    t.wait_until(5_000.0, |t| {
        toasted(t, "Use a JPEG, PNG, GIF or WebP image")
    })
    .await;

    t.run(Command::SetPlaylistCover {
        playlist_id: "pl".into(),
        path: Some(png.to_string_lossy().into()),
    })
    .await;
    t.wait_until(5_000.0, |t| {
        t.server.state.lock().playlist_images.contains_key("pl")
    })
    .await;
    assert_eq!(t.server.state.lock().playlist_images["pl"], bytes);
    for _ in 0..50 {
        if playlist(&t, "pl").await.unwrap().cover_art != before {
            break;
        }
        t.run_for(100.0).await;
    }
    let after = playlist(&t, "pl").await.unwrap().cover_art;
    assert_ne!(after, before, "the new cover id reaches the mirror");

    t.run(Command::SetPlaylistCover {
        playlist_id: "pl".into(),
        path: None,
    })
    .await;
    t.wait_until(5_000.0, |t| {
        !t.server.state.lock().playlist_images.contains_key("pl")
    })
    .await;
}
