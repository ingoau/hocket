//! Where an album was left off, read from its queue.
//!
//! An album has no resume record of its own. Its saved queue (see `crate::session::saved`)
//! already holds where it was left, so the album page offers Resume while the album has a saved
//! queue the UIs show and that queue isn't finished. Resume restores that queue, edits and
//! shuffle included; deleting the queue (or Start over) forgets the album's place. While the
//! album is the queue that is playing, the live queue is read instead. This module is pure; the
//! actor supplies durations and decides which saved queues are shown.

use crate::api::{
    AlbumId, AlbumResumePoint, ContextKind, EpochMs, Ms, QueueContext, QueueItem, QueueSource,
    SavedQueue, SessionDocument, TrackRef,
};

/// Within this much of the last track's end, the album counts as finished.
pub const FINISH_BUFFER_MS: Ms = 5_000;

/// The album a queue plays, when it is an album.
pub fn album_of(context: &QueueContext) -> Option<&AlbumId> {
    match &context.kind {
        ContextKind::Album { id } => Some(id),
        _ => None,
    }
}

/// The resume point of one queue, or none when it isn't an album, nothing of it is current,
/// autoplay has taken over (the album ran out) or its last track has (nearly) ended.
///
/// `duration_ms` is the current track's length, 0 when unknown: an unknown length never counts
/// as finished.
#[allow(clippy::too_many_arguments)]
pub fn point(
    context: &QueueContext,
    history: &[QueueItem],
    current: Option<&QueueItem>,
    upcoming: &[QueueItem],
    track_count: u32,
    position_ms: Ms,
    duration_ms: Ms,
    updated_at: EpochMs,
) -> Option<AlbumResumePoint> {
    let album_id = album_of(context)?;
    let current = current?;
    let index = context_index(history, current)?;
    if finished(
        history,
        current,
        upcoming,
        track_count,
        position_ms,
        duration_ms,
    ) {
        return None;
    }
    Some(AlbumResumePoint {
        source: context.source.clone(),
        album_id: album_id.clone(),
        track_id: current.track.id.clone(),
        track_index: index,
        position_ms,
        duration_ms,
        updated_at,
    })
}

/// Where in its context's track list a queue is, `None` once autoplay has taken over. While an
/// inserted song plays, the context continues after it, from the last of its own tracks that
/// played.
fn context_index(history: &[QueueItem], current: &QueueItem) -> Option<u32> {
    match &current.source {
        QueueSource::Context { index } => Some(*index),
        QueueSource::Autoplay { .. } => None,
        QueueSource::Inserted => Some(
            history
                .iter()
                .rev()
                .find_map(|i| match i.source {
                    QueueSource::Context { index } => Some(index),
                    _ => None,
                })
                .unwrap_or(0),
        ),
    }
}

/// Whether a queue has played out: nothing of its context is left to come and its last track
/// has (nearly) ended, or what plays now came after it (autoplay, or songs added after its last
/// track). Any kind of context, not only albums.
///
/// `duration_ms` is the current track's length, 0 when unknown: an unknown length never counts
/// as finished.
pub fn finished(
    history: &[QueueItem],
    current: &QueueItem,
    upcoming: &[QueueItem],
    track_count: u32,
    position_ms: Ms,
    duration_ms: Ms,
) -> bool {
    let Some(index) = context_index(history, current) else {
        return true;
    };
    // The context's own tracks have all played once nothing of it is left to come. A snapshot
    // too long to keep its entries stores only the current one: the track count decides.
    let more = upcoming
        .iter()
        .any(|i| matches!(i.source, QueueSource::Context { .. }));
    let entries_kept = !history.is_empty() || !upcoming.is_empty();
    let last = !more && (entries_kept || index + 1 >= track_count);
    match current.source {
        // Its last track (nearly) over.
        QueueSource::Context { .. } => {
            last && duration_ms > 0 && position_ms.saturating_add(FINISH_BUFFER_MS) >= duration_ms
        }
        // Songs added after the context's last track: the context itself is done.
        _ => {
            last && history
                .iter()
                .any(|i| matches!(i.source, QueueSource::Context { .. }))
        }
    }
}

/// [`finished`] for the playing queue, at `position_ms` into a current track `duration_ms` long.
pub fn document_finished(doc: &SessionDocument, position_ms: Ms, duration_ms: Ms) -> bool {
    let (Some(context), Some(current)) = (doc.context.as_ref(), doc.current.as_ref()) else {
        return false;
    };
    finished(
        &doc.history,
        current,
        &doc.upcoming,
        context.tracks.len() as u32,
        position_ms,
        duration_ms,
    )
}

/// A saved queue's resume point. `duration_of` gives a track's length (0 when unknown).
pub fn of_saved(q: &SavedQueue, duration_of: impl Fn(&TrackRef) -> Ms) -> Option<AlbumResumePoint> {
    let duration = q
        .current
        .as_ref()
        .map(|c| duration_of(&c.track))
        .unwrap_or(0);
    point(
        &q.context,
        &q.history,
        q.current.as_ref(),
        &q.upcoming,
        q.track_count,
        q.position_ms,
        duration,
        q.last_interacted_at,
    )
}

/// The playing queue's resume point, at `position_ms` into a track `duration_ms` long.
pub fn of_document(
    doc: &SessionDocument,
    position_ms: Ms,
    duration_ms: Ms,
    now: EpochMs,
) -> Option<AlbumResumePoint> {
    let context = doc.context.as_ref()?;
    point(
        context,
        &doc.history,
        doc.current.as_ref(),
        &doc.upcoming,
        context.tracks.len() as u32,
        position_ms,
        duration_ms,
        now,
    )
}

/// The saved queues that play `album_id`.
pub fn saved_of<'a>(
    list: &'a [SavedQueue],
    album_id: &'a str,
) -> impl Iterator<Item = &'a SavedQueue> + 'a {
    list.iter()
        .filter(move |q| album_of(&q.context).is_some_and(|id| id == album_id))
}

/// Every album the shown saved queues can resume, most recently left first, one per album.
pub fn points(
    shown: &[SavedQueue],
    duration_of: impl Fn(&TrackRef) -> Ms,
) -> Vec<AlbumResumePoint> {
    let mut out: Vec<AlbumResumePoint> = Vec::new();
    for q in shown {
        if let Some(p) = of_saved(q, &duration_of) {
            match out.iter_mut().find(|o| o.album_id == p.album_id) {
                Some(o) if o.updated_at >= p.updated_at => {}
                Some(o) => *o = p,
                None => out.push(p),
            }
        }
    }
    out.sort_by(|a, b| b.updated_at.total_cmp(&a.updated_at));
    out
}

#[cfg(test)]
mod tests;
