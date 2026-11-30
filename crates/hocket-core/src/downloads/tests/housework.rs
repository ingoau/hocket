//! Batched offline refresh, file removal off the caller's thread, the
//! stream cache's running byte total and its background eviction.

use std::time::Duration;

use super::*;

const WAIT: Duration = Duration::from_secs(10);

fn offline(f: &Fixture, id: &str) -> OfflineState {
    f.db.track(id).unwrap().unwrap().offline
}

fn summed_cache_bytes(f: &Fixture) -> f64 {
    f.db.with_conn(|c| {
        Ok(c.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM cache_entries",
            [],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

/// A partial entry for `id`, `total` bytes long, with nothing merged yet.
fn begin(f: &Fixture, id: &str, total: u64) -> CacheRow {
    f.dl.cache_begin("srv", id, None, Some("flac"), Some(total), None, None)
        .unwrap()
        .unwrap()
}

#[test]
fn refresh_offline_many_sets_each_tracks_state_in_one_go() {
    let f = fixture();
    f.db.with_conn(|c| {
        c.execute_batch(
            "INSERT INTO pin_tracks(server_id, target_kind, target_id, track_id, state, path, bytes) VALUES
               ('srv', 'track', 't0', 't0', 'done', '/x/t0', 1),
               ('srv', 'track', 't1', 't1', 'wanted', NULL, 0);
             INSERT INTO cache_entries(server_id, track_id, profile, path, bytes, complete, created_at, last_used_at)
               VALUES ('srv', 't2', '', '/x/t2', 1, 1, 0, 0), ('srv', 't3', '', '/x/t3', 1, 0, 0, 0);
             UPDATE tracks SET offline = 2 WHERE id = 't4';",
        )?;
        Ok(())
    })
    .unwrap();
    let ids: Vec<String> = (0..6).map(|i| format!("t{i}")).collect();
    f.dl.refresh_offline_many("srv", &ids).unwrap();
    assert_eq!(offline(&f, "t0"), OfflineState::Downloaded);
    assert_eq!(offline(&f, "t1"), OfflineState::Downloading);
    assert_eq!(offline(&f, "t2"), OfflineState::Cached);
    assert_eq!(
        offline(&f, "t3"),
        OfflineState::None,
        "a partial entry is not offline"
    );
    assert_eq!(
        offline(&f, "t4"),
        OfflineState::None,
        "a stale mark is cleared"
    );
    assert_eq!(offline(&f, "t5"), OfflineState::None);
    // More ids than one statement takes, unknown ones among them.
    let many: Vec<String> = (0..crate::db::CHUNK_ROWS * 2 + 7)
        .map(|i| format!("t{i}"))
        .collect();
    f.db.with_conn(|c| {
        c.execute("UPDATE tracks SET offline = 1 WHERE id = 't5'", [])?;
        Ok(())
    })
    .unwrap();
    f.dl.refresh_offline_many("srv", &many).unwrap();
    assert_eq!(offline(&f, "t5"), OfflineState::None);
    assert_eq!(offline(&f, "t0"), OfflineState::Downloaded);
}

#[tokio::test]
async fn unpin_removes_its_files_on_the_housework_thread() {
    let f = fixture();
    let album = PinTarget::Album { id: "al0".into() };
    run_job(&f, f.dl.pin("srv", &album, false).unwrap().unwrap()).await;
    let paths: Vec<PathBuf> = ["t0", "t1", "t2"]
        .iter()
        .map(|t| f.dl.downloaded_path("srv", t).unwrap().unwrap())
        .collect();
    assert_eq!(f.dl.unpin("srv", &album).unwrap(), 3);
    // The rows and states are already right.
    assert!(f.dl.pins("srv").unwrap().is_empty());
    assert_eq!(f.dl.downloads_bytes().unwrap(), 0.0);
    for t in ["t0", "t1", "t2"] {
        assert_eq!(offline(&f, t), OfflineState::None);
    }
    assert!(f.dl.wait_for_housework(WAIT));
    assert!(paths.iter().all(|p| !p.exists()), "files left: {paths:?}");
}

#[tokio::test]
async fn a_file_pinned_again_before_its_removal_runs_is_kept() {
    let f = fixture();
    let song = PinTarget::Track { id: "t0".into() };
    run_job(&f, f.dl.pin("srv", &song, false).unwrap().unwrap()).await;
    let path = f.dl.downloaded_path("srv", "t0").unwrap().unwrap();
    // The pin's rows went, then a new pin finished the track at the same
    // path before the old removal ran.
    f.db.with_conn(|c| {
        c.execute(
            "UPDATE pin_tracks SET target_kind = 'album', target_id = 'al0' WHERE track_id = 't0'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    f.dl.remove_files_now("srv", vec![("t0".into(), path.clone())]);
    assert!(path.exists(), "the new pin's file stays");
    f.db.with_conn(|c| {
        c.execute("DELETE FROM pin_tracks WHERE track_id = 't0'", [])?;
        Ok(())
    })
    .unwrap();
    f.dl.remove_files_now("srv", vec![("t0".into(), path.clone())]);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_playlist_losing_songs_drops_their_rows_at_once_and_files_later() {
    let f = fixture();
    let pl = PinTarget::Playlist { id: "pl".into() };
    run_job(&f, f.dl.pin("srv", &pl, false).unwrap().unwrap()).await;
    let t4 = f.dl.downloaded_path("srv", "t4").unwrap().unwrap();
    let t0 = f.dl.downloaded_path("srv", "t0").unwrap().unwrap();
    f.db.set_playlist_tracks("srv", "pl", &[]).unwrap();
    assert!(f.dl.reconcile_playlist("srv", "pl").unwrap().is_none());
    assert_eq!(offline(&f, "t0"), OfflineState::None);
    assert_eq!(offline(&f, "t4"), OfflineState::None);
    assert!(f.dl.wait_for_housework(WAIT));
    assert!(!t0.exists() && !t4.exists());
}

#[test]
fn cache_bytes_is_a_running_total_that_notices_other_writes() {
    let f = fixture();
    f.dl.set_cache_budget(1e12);
    assert_eq!(f.dl.cache_bytes().unwrap(), 0.0);
    let a = begin(&f, "t0", 1000);
    let b = begin(&f, "t1", 1000);
    for (row, at) in [(&a, 0), (&b, 0), (&a, 300), (&b, 500), (&a, 700)] {
        f.dl.cache_merge(
            &row.key(),
            &spans::SpanSet::of(at, at + 300),
            Some(1000),
            None,
        )
        .unwrap();
        assert_eq!(f.dl.cache_bytes().unwrap(), summed_cache_bytes(&f));
    }
    // t0: 0-300, 300-600, 700-1000; t1: 0-300, 500-800.
    assert_eq!(f.dl.cache_bytes().unwrap(), 900.0 + 600.0);
    // A write that is not a merge (another account's rows going, say).
    f.db.with_conn(|c| {
        c.execute("DELETE FROM cache_entries WHERE track_id = 't1'", [])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(f.dl.cache_bytes().unwrap(), 900.0);
    assert_eq!(f.dl.cache_bytes().unwrap(), summed_cache_bytes(&f));
}

#[test]
fn a_merge_past_the_budget_leaves_eviction_to_the_housework_thread() {
    let f = fixture();
    let heard: Arc<parking_lot::Mutex<Vec<TrackKey>>> = Default::default();
    let sink = heard.clone();
    f.dl.set_change_notify(Arc::new(move |tracks| sink.lock().extend(tracks)));
    f.dl.set_cache_budget(1500.0);
    let a = begin(&f, "t0", 1000);
    let out =
        f.dl.cache_merge(&a.key(), &spans::SpanSet::of(0, 1000), Some(1000), None)
            .unwrap();
    assert!(out.complete);
    // Older, so it goes first.
    f.db.with_conn(|c| {
        c.execute(
            "UPDATE cache_entries SET last_used_at = 1 WHERE track_id = 't0'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let b = begin(&f, "t1", 1000);
    let out =
        f.dl.cache_merge(&b.key(), &spans::SpanSet::of(0, 1000), Some(1000), None)
            .unwrap();
    assert!(out.complete);
    assert_eq!(
        out.changed,
        vec![("srv".to_string(), "t1".to_string())],
        "the merge itself evicts nothing"
    );
    assert!(f.dl.wait_for_housework(WAIT));
    assert_eq!(f.dl.cache_bytes().unwrap(), 1000.0);
    assert!(!a.path.exists() && b.path.exists());
    assert_eq!(*heard.lock(), vec![("srv".to_string(), "t0".to_string())]);
    assert_eq!(offline(&f, "t0"), OfflineState::None);
    assert_eq!(offline(&f, "t1"), OfflineState::Cached);
}

#[test]
fn eviction_requests_while_one_waits_are_one_pass() {
    let f = fixture();
    let passes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = passes.clone();
    f.dl.set_change_notify(Arc::new(move |_| {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    for i in 0..4 {
        let row = begin(&f, &format!("t{i}"), 1000);
        f.dl.cache_merge(&row.key(), &spans::SpanSet::of(0, 1000), Some(1000), None)
            .unwrap();
    }
    f.dl.set_cache_budget(1000.0);
    for _ in 0..10 {
        f.dl.schedule_eviction();
    }
    assert!(f.dl.housework_pending());
    assert!(f.dl.wait_for_housework(WAIT));
    assert_eq!(passes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(f.dl.cache_bytes().unwrap(), 1000.0);
}
