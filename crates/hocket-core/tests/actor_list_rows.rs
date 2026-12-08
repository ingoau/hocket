//! List rows named by query (`ActionTarget::Rows`, `Command::PlayList`): select all, ranges and
//! playing a whole list act on every matching row, not just the ones a UI has loaded.

#![cfg(feature = "sim")]

use hocket_core::api::*;
use hocket_core::core::test_support::{seeded_server, TestCore};

async fn synced(name: &str, songs: usize) -> TestCore {
    let server = seeded_server(songs, 180.0);
    server.add_playlist(
        "pl",
        "Mine",
        "alice",
        &["t0", "t1", "t2", "t3", "t4"],
        false,
    );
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

/// Songs by title, Z to A: t5 … t0 for six songs.
fn by_title_desc() -> ListSource {
    ListSource::Tracks {
        server_id: String::new(),
        filter: None,
        sort: SortOrder::Title,
        descending: true,
    }
}

fn track_ids(target: &ActionTarget) -> Vec<String> {
    match target {
        ActionTarget::Tracks { tracks } => tracks.iter().map(|t| t.id.clone()).collect(),
        other => panic!("not tracks: {other:?}"),
    }
}

async fn resolve(t: &TestCore, list: ListSource, rows: RowSelection) -> ActionTarget {
    match t
        .query(Query::ResolveTarget {
            target: ActionTarget::Rows { list, rows },
        })
        .await
    {
        QueryResult::Target(target) => target,
        other => panic!("{other:?}"),
    }
}

fn queue_ids(q: &QueueView) -> Vec<String> {
    q.current
        .iter()
        .chain(q.upcoming())
        .map(|e| e.track.id.clone())
        .collect()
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_resolve_from_the_lists_own_filter_and_sort() {
    let t = synced("rows-resolve", 6).await;
    // Select all, two deselected: in the list's order.
    let all = RowSelection {
        exclude: vec!["t4".into(), "t1".into()],
        ..RowSelection::every()
    };
    assert_eq!(
        track_ids(&resolve(&t, by_title_desc(), all).await),
        ["t5", "t3", "t2", "t0"]
    );
    // A shift-click range by row index, plus a row picked outside it.
    let range = RowSelection {
        ranges: vec![RowRange { start: 1, end: 3 }],
        include: vec!["t0".into()],
        ..Default::default()
    };
    assert_eq!(
        track_ids(&resolve(&t, by_title_desc(), range).await),
        ["t4", "t3", "t0"]
    );
    // A filter narrows the list the rows count in.
    let loved_none = ListSource::Tracks {
        server_id: String::new(),
        filter: Some(FilterNode::Rule(FilterRule {
            field: FilterField::Loved,
            op: FilterOp::Is,
            value: FilterValue::Bool(true),
        })),
        sort: SortOrder::Title,
        descending: false,
    };
    assert!(track_ids(&resolve(&t, loved_none, RowSelection::every()).await).is_empty());
    // Playlist songs, albums and artists.
    assert_eq!(
        track_ids(
            &resolve(
                &t,
                ListSource::PlaylistTracks { id: "pl".into() },
                RowSelection {
                    ranges: vec![RowRange { start: 3, end: 9 }],
                    ..Default::default()
                }
            )
            .await
        ),
        ["t3", "t4"]
    );
    let albums = ListSource::Albums {
        server_id: String::new(),
        artist_id: None,
        genre: None,
        sort: SortOrder::Title,
        descending: true,
        pinned: vec![],
    };
    assert_eq!(
        resolve(&t, albums, RowSelection::every()).await,
        ActionTarget::Albums {
            ids: vec!["al1".into(), "al0".into()]
        }
    );
    let artists = ListSource::Artists {
        server_id: String::new(),
        sort: SortOrder::Default,
        descending: false,
        pinned: vec![],
    };
    assert_eq!(
        resolve(&t, artists, RowSelection::every()).await,
        ActionTarget::Artists {
            ids: vec!["ar0".into()]
        }
    );
    // Any other target comes back as it is.
    let plain = ActionTarget::Albums {
        ids: vec!["al0".into()],
    };
    match t
        .query(Query::ResolveTarget {
            target: plain.clone(),
        })
        .await
    {
        QueryResult::Target(target) => assert_eq!(target, plain),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_albums_and_artists_lead_and_the_query_leaves_them_out() {
    let t = synced("list-rows-pins", 6).await;
    // A to Z the albums are al0, al1; pinning al1 puts it first and drops it from the query.
    match t
        .query(Query::Albums {
            server_id: String::new(),
            artist_id: None,
            genre: None,
            sort: SortOrder::Title,
            descending: false,
            page: Page {
                offset: 0,
                limit: 50,
            },
            exclude: vec!["al1".into()],
        })
        .await
    {
        QueryResult::Albums(page) => {
            assert_eq!(page.total, 1);
            let ids: Vec<_> = page.items.iter().map(|a| a.id.as_str()).collect();
            assert_eq!(ids, ["al0"]);
        }
        other => panic!("{other:?}"),
    }
    let albums = ListSource::Albums {
        server_id: String::new(),
        artist_id: None,
        genre: None,
        sort: SortOrder::Title,
        descending: false,
        pinned: vec!["al1".into()],
    };
    assert_eq!(
        resolve(&t, albums.clone(), RowSelection::every()).await,
        ActionTarget::Albums {
            ids: vec!["al1".into(), "al0".into()]
        }
    );
    // Indices count the pins first, as the list shows them.
    assert_eq!(
        resolve(
            &t,
            albums,
            RowSelection {
                ranges: vec![RowRange { start: 1, end: 2 }],
                ..Default::default()
            }
        )
        .await,
        ActionTarget::Albums {
            ids: vec!["al0".into()]
        }
    );
    match t
        .query(Query::Artists {
            server_id: String::new(),
            page: Page {
                offset: 0,
                limit: 50,
            },
            sort: SortOrder::Default,
            descending: false,
            exclude: vec!["ar0".into()],
        })
        .await
    {
        QueryResult::Artists(page) => {
            assert_eq!(page.total, 0);
            assert!(page.items.is_empty());
        }
        other => panic!("{other:?}"),
    }
    let artists = ListSource::Artists {
        server_id: String::new(),
        sort: SortOrder::Default,
        descending: false,
        pinned: vec!["ar0".into()],
    };
    assert_eq!(
        resolve(&t, artists, RowSelection::every()).await,
        ActionTarget::Artists {
            ids: vec!["ar0".into()]
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actions_on_rows_cover_the_whole_list() {
    let t = synced("rows-actions", 6).await;
    t.run(Command::RunAction {
        action_id: "play".into(),
        target: ActionTarget::Rows {
            list: by_title_desc(),
            rows: RowSelection {
                exclude: vec!["t2".into()],
                ..RowSelection::every()
            },
        },
    })
    .await;
    assert_eq!(queue_ids(&t.queue().await), ["t5", "t4", "t3", "t1", "t0"]);
    // The menu is the menu of the songs the rows stand for (here, several).
    match t
        .query(Query::Menu {
            target: ActionTarget::Rows {
                list: by_title_desc(),
                rows: RowSelection::every(),
            },
            screen: MenuScreen::List,
            app_items: vec![],
            extras: 0,
        })
        .await
    {
        QueryResult::Menu(m) => assert!(m.items.iter().any(|i| i.id == "playNext")),
        other => panic!("{other:?}"),
    }
    t.run(Command::RunAction {
        action_id: "addToQueue".into(),
        target: ActionTarget::Rows {
            list: by_title_desc(),
            rows: RowSelection {
                ranges: vec![RowRange { start: 5, end: 6 }],
                ..Default::default()
            },
        },
    })
    .await;
    let ids = queue_ids(&t.queue().await);
    assert_eq!(ids.len(), 6, "{ids:?}");
    assert!(ids.contains(&"t0".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn play_list_starts_at_a_row_of_the_whole_list() {
    let t = synced("rows-play", 6).await;
    t.run(Command::PlayList {
        list: by_title_desc(),
        start_index: Some(2),
        shuffle: false,
    })
    .await;
    let q = t.queue().await;
    assert_eq!(q.current.as_ref().map(|e| e.track.id.as_str()), Some("t3"));
    assert_eq!(q.total, 6);
    assert_eq!(q.context_label.as_deref(), Some("Songs"));
    // Shuffle: every song, shuffled.
    t.run(Command::PlayList {
        list: by_title_desc(),
        start_index: None,
        shuffle: true,
    })
    .await;
    let q = t.queue().await;
    assert!(q.shuffle);
    let mut ids = queue_ids(&q);
    ids.sort();
    assert_eq!(ids, ["t0", "t1", "t2", "t3", "t4", "t5"]);
    // With no row chosen, a shuffle starts anywhere, not always at the list's first song (t5).
    let mut firsts = std::collections::BTreeSet::new();
    for _ in 0..8 {
        t.run(Command::PlayList {
            list: by_title_desc(),
            start_index: None,
            shuffle: true,
        })
        .await;
        let q = t.queue().await;
        firsts.insert(q.current.as_ref().unwrap().track.id.clone());
    }
    assert!(firsts.len() > 1, "always starts at {firsts:?}");
    // A row of an album list is that album: row 1 (al1) starts at its first song, t4, after
    // al0's four.
    t.run(Command::PlayList {
        list: ListSource::Albums {
            server_id: String::new(),
            artist_id: None,
            genre: None,
            sort: SortOrder::Title,
            descending: false,
            pinned: vec![],
        },
        start_index: Some(1),
        shuffle: false,
    })
    .await;
    let q = t.queue().await;
    assert_eq!(q.current.as_ref().map(|e| e.track.id.as_str()), Some("t4"));
    assert_eq!(q.total, 6);
    // A playlist plays as itself.
    t.run(Command::PlayList {
        list: ListSource::PlaylistTracks { id: "pl".into() },
        start_index: Some(1),
        shuffle: false,
    })
    .await;
    let q = t.queue().await;
    assert_eq!(q.current.as_ref().map(|e| e.track.id.as_str()), Some("t1"));
    assert_eq!(q.context_label.as_deref(), Some("Mine"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_playlist_rows_move_together_in_one_undo_step() {
    let t = synced("rows-move", 6).await;
    // t1 and t3 to the end.
    t.run(Command::PlaylistMoveRows {
        playlist_id: "pl".into(),
        indices: vec![3, 1],
        before: 5,
    })
    .await;
    assert_eq!(
        mirror_playlist(&t, "pl").await,
        ["t0", "t2", "t4", "t1", "t3"]
    );
    t.run_for(500.0).await;
    assert_eq!(
        t.server.playlist_song_ids("pl"),
        ["t0", "t2", "t4", "t1", "t3"]
    );
    t.run(Command::Undo).await;
    t.run_for(500.0).await;
    assert_eq!(
        mirror_playlist(&t, "pl").await,
        ["t0", "t1", "t2", "t3", "t4"]
    );
    // One row moves as PlaylistMove: t4 to the top.
    t.run(Command::PlaylistMoveRows {
        playlist_id: "pl".into(),
        indices: vec![4],
        before: 0,
    })
    .await;
    assert_eq!(
        mirror_playlist(&t, "pl").await,
        ["t4", "t0", "t1", "t2", "t3"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shuffling_a_list_over_the_queue_cap_samples_all_of_it() {
    let t = synced(
        "rows-huge-shuffle",
        hocket_core::session::MAX_QUEUE_LEN + 2_000,
    )
    .await;
    t.run(Command::PlayList {
        list: ListSource::Tracks {
            server_id: String::new(),
            filter: None,
            sort: SortOrder::Title,
            descending: false,
        },
        start_index: None,
        shuffle: true,
    })
    .await;
    let q = t.queue().await;
    assert_eq!(q.total as usize, hocket_core::session::MAX_QUEUE_LEN);
    // Not just the window at the top: songs from past the first cap's worth play too.
    let ids = queue_ids(&q);
    let past_top = ids
        .iter()
        .filter(|id| id[1..].parse::<usize>().unwrap() >= hocket_core::session::MAX_QUEUE_LEN)
        .count();
    assert!(past_top > 0, "only the top window plays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn row_indices_and_counts_name_the_whole_selection() {
    let t = synced("rows-indices", 6).await;
    let rows = RowSelection {
        all: false,
        ranges: vec![RowRange { start: 1, end: 4 }],
        include: vec!["t0".into()],
        // By title Z to A, rows 1..4 are t4, t3, t2; t3 is taken out.
        exclude: vec!["t3".into()],
    };
    match t
        .query(Query::RowIndices {
            list: by_title_desc(),
            rows: rows.clone(),
        })
        .await
    {
        QueryResult::Indices(i) => assert_eq!(i, [1, 3, 5]),
        other => panic!("{other:?}"),
    }
    match t
        .query(Query::TargetCount {
            target: ActionTarget::Rows {
                list: by_title_desc(),
                rows,
            },
        })
        .await
    {
        QueryResult::Count(n) => assert_eq!(n, 3),
        other => panic!("{other:?}"),
    }
}
