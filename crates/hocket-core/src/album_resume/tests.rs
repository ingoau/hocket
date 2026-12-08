use super::*;
use crate::api::{AutoplayProvider, SortOrder};

fn item(track: &str, source: QueueSource) -> QueueItem {
    QueueItem {
        key: format!("k-{track}"),
        track: TrackRef::new("s", track),
        source,
        unavailable: false,
        added: false,
        queued: false,
        settled: false,
        ordinal: 0,
    }
}

fn ctx(i: u32) -> QueueSource {
    QueueSource::Context { index: i }
}

fn context(kind: ContextKind, n: u32) -> QueueContext {
    QueueContext {
        source: "s".into(),
        kind,
        label: "L".into(),
        sort: SortOrder::Default,
        tracks: (0..n)
            .map(|i| TrackRef::new("s", format!("t{i}")))
            .collect(),
    }
}

fn album(id: &str) -> ContextKind {
    ContextKind::Album { id: id.into() }
}

/// An album of `n` tracks saved on track `at`, `position` into it.
fn saved(id: &str, album_id: &str, n: u32, at: u32, position: Ms, when: EpochMs) -> SavedQueue {
    let all: Vec<QueueItem> = (0..n).map(|i| item(&format!("t{i}"), ctx(i))).collect();
    SavedQueue {
        id: id.into(),
        context: context(album(album_id), n),
        label: "L".into(),
        history: all[..at as usize].to_vec(),
        current: Some(all[at as usize].clone()),
        upcoming: all[at as usize + 1..].to_vec(),
        shuffle: false,
        repeat: Default::default(),
        position_ms: position,
        pinned: false,
        created_at: when,
        last_interacted_at: when,
        updated_at: when,
        track_count: n,
        cover_art: None,
    }
}

const MIN: Ms = 60_000;

fn three_minutes(_: &TrackRef) -> Ms {
    3 * MIN
}

#[test]
fn a_saved_album_offers_its_current_track_and_position() {
    let q = saved("q", "a1", 10, 3, 42_000, 5.0);
    let p = of_saved(&q, three_minutes).unwrap();
    assert_eq!(p.album_id, "a1");
    assert_eq!(p.track_id, "t3");
    assert_eq!(p.track_index, 3);
    assert_eq!(p.position_ms, 42_000);
    assert_eq!(p.duration_ms, 3 * MIN);
    assert_eq!(p.updated_at, 5.0);
}

#[test]
fn the_first_track_is_offered_too() {
    let q = saved("q", "a1", 10, 0, 0, 1.0);
    assert_eq!(of_saved(&q, three_minutes).unwrap().track_index, 0);
}

#[test]
fn not_an_album_offers_nothing() {
    let mut q = saved("q", "a1", 10, 3, 0, 1.0);
    q.context.kind = ContextKind::Playlist { id: "p".into() };
    assert!(of_saved(&q, three_minutes).is_none());
}

#[test]
fn the_end_of_the_last_track_is_finished() {
    let q = saved("q", "a1", 10, 9, 3 * MIN - 1_000, 1.0);
    assert!(of_saved(&q, three_minutes).is_none());
    // Earlier in the last track it still resumes.
    let q = saved("q", "a1", 10, 9, MIN, 1.0);
    assert!(of_saved(&q, three_minutes).is_some());
    // The end of a track before the last one is not the end of the album.
    let q = saved("q", "a1", 10, 4, 3 * MIN, 1.0);
    assert!(of_saved(&q, three_minutes).is_some());
}

#[test]
fn an_unknown_length_never_counts_as_finished() {
    let q = saved("q", "a1", 10, 9, 3 * MIN, 1.0);
    assert!(of_saved(&q, |_| 0).is_some());
}

#[test]
fn autoplay_after_the_album_is_finished() {
    let mut q = saved("q", "a1", 3, 2, MIN, 1.0);
    let done = q.current.take().unwrap();
    q.history.push(done);
    q.current = Some(item(
        "x",
        QueueSource::Autoplay {
            provider: AutoplayProvider::Random,
            reason: String::new(),
            score: None,
        },
    ));
    assert!(of_saved(&q, three_minutes).is_none());
}

#[test]
fn shuffled_finishes_when_none_of_the_album_is_left_to_come() {
    // Played in the order 4, 0, 2 ...: the last to play is index 1, not the album's last track.
    let mut q = saved("q", "a1", 3, 0, 0, 1.0);
    q.shuffle = true;
    q.history = vec![item("t2", ctx(2)), item("t0", ctx(0))];
    q.current = Some(item("t1", ctx(1)));
    q.upcoming = vec![];
    q.position_ms = 3 * MIN;
    assert!(of_saved(&q, three_minutes).is_none());
    q.upcoming = vec![item("t2", ctx(2))];
    assert_eq!(of_saved(&q, three_minutes).unwrap().track_index, 1);
}

#[test]
fn songs_added_after_the_last_track_do_not_hold_the_album_open() {
    let mut q = saved("q", "a1", 3, 2, 3 * MIN, 1.0);
    q.history.push(q.current.take().unwrap());
    q.current = Some(item("added", QueueSource::Inserted));
    assert!(of_saved(&q, three_minutes).is_none());
}

#[test]
fn an_inserted_song_resumes_after_the_last_album_track_played() {
    let mut q = saved("q", "a1", 10, 4, 0, 1.0);
    q.history.push(q.current.take().unwrap());
    q.current = Some(item("x", QueueSource::Inserted));
    let p = of_saved(&q, three_minutes).unwrap();
    assert_eq!(p.track_index, 4);
    assert_eq!(p.track_id, "x");
}

#[test]
fn a_snapshot_without_entries_uses_the_track_count() {
    let mut q = saved("q", "a1", 10, 9, 3 * MIN, 1.0);
    q.history.clear();
    q.upcoming.clear();
    assert!(of_saved(&q, three_minutes).is_none());
    q.current = Some(item("t5", ctx(5)));
    assert!(of_saved(&q, three_minutes).is_some());
}

#[test]
fn points_are_most_recent_first_and_one_per_album() {
    let mut other_sort = saved("q3", "a1", 10, 6, 0, 9.0);
    other_sort.context.sort = SortOrder::Title;
    let shown = vec![
        saved("q1", "a1", 10, 3, 0, 2.0),
        saved("q2", "a2", 10, 3, 0, 4.0),
        other_sort,
        saved("q4", "a3", 3, 2, 3 * MIN, 8.0),
    ];
    let p = points(&shown, three_minutes);
    let order: Vec<(&str, u32)> = p
        .iter()
        .map(|p| (p.album_id.as_str(), p.track_index))
        .collect();
    assert_eq!(order, vec![("a1", 6), ("a2", 3)]);
}

#[test]
fn the_playing_document_reads_like_a_saved_queue() {
    let q = saved("q", "a1", 10, 3, 0, 1.0);
    let mut doc = crate::session::document::new_document("s", "sess".into(), 1.0);
    let empty = doc.clone();
    doc.context = Some(q.context.clone());
    doc.history = q.history.clone();
    doc.current = q.current.clone();
    doc.upcoming = q.upcoming.clone();
    let p = of_document(&doc, 12_000, 3 * MIN, 7.0).unwrap();
    assert_eq!(
        (p.track_index, p.position_ms, p.updated_at),
        (3, 12_000, 7.0)
    );
    assert!(of_document(&empty, 0, 0, 7.0).is_none());
}

#[test]
fn saved_of_finds_every_queue_of_the_album() {
    let list = vec![
        saved("q1", "a1", 10, 3, 0, 2.0),
        saved("q2", "a2", 10, 3, 0, 4.0),
        saved("q3", "a1", 10, 3, 0, 4.0),
    ];
    let ids: Vec<&str> = saved_of(&list, "a1").map(|q| q.id.as_str()).collect();
    assert_eq!(ids, vec!["q1", "q3"]);
}

#[test]
fn any_context_can_be_finished() {
    let all: Vec<QueueItem> = (0..3).map(|i| item(&format!("t{i}"), ctx(i))).collect();
    let (history, current) = (&all[..2], &all[2]);
    let playlist = context(ContextKind::Playlist { id: "p".into() }, 3);
    let mut doc = crate::session::document::new_document("scope", "s".into(), 0.0);
    doc.context = Some(playlist);
    doc.history = history.to_vec();
    doc.current = Some(current.clone());
    assert!(document_finished(&doc, 176_000, 180_000));
    assert!(
        !document_finished(&doc, 60_000, 180_000),
        "its last track isn't over"
    );
    assert!(
        !document_finished(&doc, 176_000, 0),
        "an unknown length isn't over"
    );
    // Left before the last track: not finished, however far in.
    doc.history = all[..1].to_vec();
    doc.current = Some(all[1].clone());
    doc.upcoming = all[2..].to_vec();
    assert!(!document_finished(&doc, 179_000, 180_000));
    // Autoplay took over.
    let auto = item(
        "x",
        QueueSource::Autoplay {
            provider: AutoplayProvider::SimilarSongs,
            reason: String::new(),
            score: None,
        },
    );
    doc.history = all.clone();
    doc.current = Some(auto);
    doc.upcoming = vec![];
    assert!(document_finished(&doc, 0, 180_000));
    // A song added after the last one.
    let mut added = item("y", QueueSource::Inserted);
    added.added = true;
    doc.current = Some(added);
    assert!(document_finished(&doc, 0, 180_000));
}
