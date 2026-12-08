//! Saved queues: snapshots of the outgoing queue on context replacement.
//!
//! Rules (design.md "Saved queues"): auto-save on replacement, skip trivial
//! queues, drop finished ones ([`drop_finished`]), cap unpinned entries
//! (default 10, configurable 0–50, 0 disables auto-save), LRU eviction on `last_interacted_at`, 30-day expiry for
//! unpinned, dedupe on context identity, pinned entries are exempt from
//! everything, snapshots of ID-referenced contexts omit their track list, and
//! the whole set is bounded in bytes. Sync is a last-write-wins set keyed on
//! context identity with `updated_at` as the clock. Deleting leaves a tombstone
//! on the context identity ([`bury`]) and clearing a watermark ([`clear`]), so a
//! device or room that still holds an entry can't sync it back.

use std::collections::HashMap;

use md5::{Digest, Md5};

use crate::api::{
    ContextKind, EpochMs, Ms, QueueContext, SavedQueue, SavedQueueDeletions, SavedQueueTombstone,
    SessionDocument, TrackRef,
};

/// Unpinned entries the document keeps. A protocol constant (every replica
/// and the coordinator evict alike); the `queue.savedCap` setting only
/// decides how many of them are shown ([`visible`]), up to this.
pub const MAX_CAP: u32 = 50;
/// Default of the `queue.savedCap` setting.
pub const DEFAULT_CAP: u32 = 10;
/// Total byte budget for all snapshots, pinned included. A protocol constant,
/// part of what keeps a session document under the Connect frame limit:
/// unpinned entries are evicted first (least recent first), and only if the
/// pinned ones alone are over it does the least recent pinned one go too.
pub const DEFAULT_BYTE_CAP: usize = 512 * 1024;
/// Unpinned entries expire after this long without interaction.
pub const DEFAULT_EXPIRY_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct SavedQueuePolicy {
    /// Unpinned entries kept. Zero disables auto-save.
    pub cap: u32,
    pub byte_cap: usize,
    pub expiry_ms: f64,
}

impl Default for SavedQueuePolicy {
    fn default() -> Self {
        SavedQueuePolicy {
            cap: MAX_CAP,
            byte_cap: DEFAULT_BYTE_CAP,
            expiry_ms: DEFAULT_EXPIRY_MS,
        }
    }
}

impl SavedQueuePolicy {
    /// Clamp a user-supplied cap into `0..=MAX_CAP`.
    pub fn with_cap(mut self, cap: u32) -> Self {
        self.cap = cap.min(MAX_CAP);
        self
    }
}

/// Whether a context is referenced by ID (its tracks can be re-resolved) or
/// carries its own track list.
pub fn is_id_referenced(kind: &ContextKind) -> bool {
    !matches!(kind, ContextKind::AdHoc { .. } | ContextKind::Autoplay)
}

/// Stable identity for dedupe and sync. `server_id` + kind + sort; ad-hoc and
/// autoplay contexts hash their track list instead of an ID.
pub fn context_identity(ctx: &QueueContext) -> String {
    let kind = match &ctx.kind {
        ContextKind::Album { id } => format!("album:{id}"),
        ContextKind::Artist { id } => format!("artist:{id}"),
        ContextKind::Playlist { id } => format!("playlist:{id}"),
        ContextKind::Genre { name } => format!("genre:{name}"),
        ContextKind::Filter { filter } => format!("filter:{}", filter.id),
        ContextKind::AdHoc { .. } => format!("adhoc:{}", track_hash(&ctx.tracks)),
        ContextKind::Autoplay => format!("autoplay:{}", track_hash(&ctx.tracks)),
    };
    format!("{}|{}|{:?}", ctx.source, kind, ctx.sort)
}

fn track_hash(tracks: &[TrackRef]) -> String {
    let mut h = Md5::new();
    for t in tracks {
        h.update(t.source.as_bytes());
        h.update([1u8]);
        h.update(t.id.as_bytes());
        h.update([0u8]);
    }
    hex::encode(h.finalize())
}

/// Identity of a saved entry.
pub fn identity_of(saved: &SavedQueue) -> String {
    context_identity(&saved.context)
}

/// History entries a snapshot keeps (the most recent ones).
pub const SNAPSHOT_HISTORY: usize = 200;
/// Entries past which a snapshot stores only the current entry and
/// rebuilds the rest from the context's track list on restore (re-resolved
/// for ID-referenced contexts), so one long queue can't take the byte budget.
pub const SNAPSHOT_MAX_ENTRIES: usize = 1000;

/// A queue not worth keeping: nothing was ever played from it, or it holds at
/// most one entry.
pub fn is_trivial(doc: &SessionDocument) -> bool {
    doc.context.is_none()
        || doc.current.is_none()
        || doc.history.len() + 1 + doc.upcoming.len() <= 1
}

/// A snapshot stored without its entries needs the actor to re-resolve its
/// track list before it can be fully restored.
pub fn needs_resolution(saved: &SavedQueue) -> bool {
    is_id_referenced(&saved.context.kind)
        && saved.context.tracks.is_empty()
        && saved.history.is_empty()
        && saved.upcoming.is_empty()
}

/// Snapshot the live queue. `None` when trivial. `id` is the new entry's id
/// (a dedupe against an existing entry keeps the old id instead).
pub fn snapshot(
    doc: &SessionDocument,
    position_ms: Ms,
    now: EpochMs,
    id: String,
) -> Option<SavedQueue> {
    let mut list = doc.history.clone();
    let ptr = list.len();
    list.extend(doc.current.iter().cloned());
    list.extend(doc.upcoming.iter().cloned());
    snapshot_parts(doc, &list, ptr, position_ms, now, id)
}

/// [`snapshot`] of a list held apart from its document (the reducer's).
pub fn snapshot_parts(
    doc: &SessionDocument,
    list: &[crate::api::QueueItem],
    ptr: usize,
    position_ms: Ms,
    now: EpochMs,
    id: String,
) -> Option<SavedQueue> {
    let ctx = doc.context.as_ref()?;
    let current = list.get(ptr)?.clone();
    if list.len() <= 1 {
        return None;
    }
    let history_start = ptr.saturating_sub(SNAPSHOT_HISTORY);
    let kept = list.len() - history_start;
    let mut context = ctx.clone();
    let (history, upcoming) = if kept > SNAPSHOT_MAX_ENTRIES {
        (vec![], vec![])
    } else {
        (list[history_start..ptr].to_vec(), list[ptr + 1..].to_vec())
    };
    // ID-referenced contexts re-resolve their tracks; ad-hoc ones keep them
    // (they are also their identity).
    if is_id_referenced(&context.kind) {
        context.tracks.clear();
    }
    Some(SavedQueue {
        id,
        label: ctx.label.clone(),
        context,
        history,
        current: Some(current),
        upcoming,
        shuffle: doc.shuffle,
        repeat: doc.repeat,
        position_ms,
        pinned: false,
        created_at: now,
        last_interacted_at: now,
        updated_at: now,
        track_count: list.len() as u32,
        cover_art: None,
    })
}

/// The outgoing queue `outgoing` has played out: instead of saving it, forget its unpinned
/// entry (and bury it, so a device that still holds it can't sync it back; a copy pinned
/// elsewhere meanwhile survives the tombstone). Only for contexts
/// referenced by ID, which can be played again from the library; an ad-hoc queue may be the
/// only copy of its track list and is saved as usual. `false` when nothing applies and the
/// caller should save as usual: an ad-hoc context, or a pinned entry (kept and refreshed).
pub fn drop_finished(
    list: &mut Vec<SavedQueue>,
    deletions: &mut SavedQueueDeletions,
    outgoing: &SavedQueue,
    now: EpochMs,
) -> bool {
    if !is_id_referenced(&outgoing.context.kind) {
        return false;
    }
    let identity = identity_of(outgoing);
    if list.iter().any(|q| q.pinned && identity_of(q) == identity) {
        return false;
    }
    // Stamped no earlier than what it removes, like a delete.
    let mut at: Option<EpochMs> = None;
    list.retain(|q| {
        let gone = identity_of(q) == identity;
        if gone {
            at = Some(at.unwrap_or(now).max(q.updated_at));
        }
        !gone
    });
    if let Some(at) = at {
        bury_as(deletions, &identity, at, true);
        prune_deletions(deletions, now);
    }
    true
}

/// Serialised size estimate used for the byte cap.
pub fn estimate_bytes(saved: &SavedQueue) -> usize {
    serde_json::to_vec(saved).map(|v| v.len()).unwrap_or(0)
}

/// Total estimated size of a list.
pub fn total_bytes(list: &[SavedQueue]) -> usize {
    list.iter().map(estimate_bytes).sum()
}

/// Insert or refresh (dedupe on identity) and enforce the policy. Returns
/// whether the list changed. With `cap == 0` only an existing pinned entry
/// of the same identity is refreshed.
pub fn upsert(
    list: &mut Vec<SavedQueue>,
    mut entry: SavedQueue,
    policy: &SavedQueuePolicy,
    now: EpochMs,
) -> bool {
    let identity = identity_of(&entry);
    if let Some(existing) = list.iter_mut().find(|q| identity_of(q) == identity) {
        entry.id = existing.id.clone();
        entry.pinned = existing.pinned;
        entry.created_at = existing.created_at;
        entry.cover_art = entry.cover_art.or_else(|| existing.cover_art.clone());
        entry.last_interacted_at = now;
        entry.updated_at = now;
        *existing = entry;
        enforce(list, policy, now);
        return true;
    }
    if policy.cap == 0 && !entry.pinned {
        return false;
    }
    list.push(entry);
    enforce(list, policy, now);
    true
}

/// Apply expiry, the count cap and the byte cap; sort newest-interacted first.
/// Returns whether anything changed.
pub fn enforce(list: &mut Vec<SavedQueue>, policy: &SavedQueuePolicy, now: EpochMs) -> bool {
    let before = list.clone();
    list.retain(|q| q.pinned || now - q.last_interacted_at <= policy.expiry_ms);
    sort_recent_first(list);
    // Count cap: the unpinned entries beyond `cap`, walking from the least recent.
    let mut unpinned_seen = 0u32;
    let mut keep: Vec<bool> = Vec::with_capacity(list.len());
    for q in list.iter() {
        if q.pinned {
            keep.push(true);
        } else {
            unpinned_seen += 1;
            keep.push(unpinned_seen <= policy.cap);
        }
    }
    let mut i = 0;
    list.retain(|_| {
        let k = keep[i];
        i += 1;
        k
    });
    // Byte cap: evict LRU unpinned until under budget, then (pinned alone
    // over it) LRU pinned: the budget is a hard bound on the document.
    let mut sizes: Vec<usize> = list.iter().map(estimate_bytes).collect();
    let mut total: usize = sizes.iter().sum();
    while total > policy.byte_cap {
        let Some(pos) = list
            .iter()
            .rposition(|q| !q.pinned)
            .or_else(|| list.len().checked_sub(1))
        else {
            break;
        };
        list.remove(pos);
        total -= sizes.remove(pos);
    }
    *list != before
}

/// The saved queues a UI shows: every pinned one and the `cap` most recent
/// unpinned ones (the `queue.savedCap` setting; zero shows only pinned).
pub fn visible(list: &[SavedQueue], cap: u32) -> Vec<SavedQueue> {
    let mut unpinned = 0u32;
    list.iter()
        .filter(|q| {
            if q.pinned {
                return true;
            }
            unpinned += 1;
            unpinned <= cap
        })
        .cloned()
        .collect()
}

/// Count of [`visible`] saved queues without cloning any queue or track list.
pub fn visible_count(list: &[SavedQueue], cap: u32) -> usize {
    let mut unpinned = 0u32;
    list.iter()
        .filter(|q| {
            if q.pinned {
                return true;
            }
            unpinned += 1;
            unpinned <= cap
        })
        .count()
}

fn sort_recent_first(list: &mut [SavedQueue]) {
    list.sort_by(|a, b| {
        b.last_interacted_at
            .partial_cmp(&a.last_interacted_at)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Last-write-wins merge keyed on context identity. `updated_at` decides;
/// ties keep the local entry. Pin state rides along with the winning record.
pub fn merge_saved_queues(local: &[SavedQueue], remote: &[SavedQueue]) -> Vec<SavedQueue> {
    let mut by_identity: HashMap<String, SavedQueue> = HashMap::new();
    let mut order: Vec<String> = vec![];
    for q in local {
        let id = identity_of(q);
        if !by_identity.contains_key(&id) {
            order.push(id.clone());
        }
        by_identity.entry(id).or_insert_with(|| q.clone());
    }
    for q in remote {
        let id = identity_of(q);
        match by_identity.get(&id) {
            Some(existing) if existing.updated_at >= q.updated_at => {}
            Some(_) => {
                by_identity.insert(id, q.clone());
            }
            None => {
                order.push(id.clone());
                by_identity.insert(id, q.clone());
            }
        }
    }
    let mut out: Vec<SavedQueue> = order
        .into_iter()
        .filter_map(|id| by_identity.remove(&id))
        .collect();
    sort_recent_first(&mut out);
    out
}

/// How long a single deletion is remembered: as long as an unpinned queue lives unused, so an
/// unpinned copy held by a device that was away all that time has expired by itself. (A pinned
/// copy held that long by a device that stayed away comes back.)
pub const TOMBSTONE_TTL_MS: EpochMs = DEFAULT_EXPIRY_MS;
/// How many single deletions are remembered at most (the most recent).
pub const MAX_TOMBSTONES: usize = 200;

/// Remember the context `identity` as deleted at `at`. Keeps the tombstones sorted.
pub fn bury(deletions: &mut SavedQueueDeletions, identity: &str, at: EpochMs) {
    bury_as(deletions, identity, at, false);
}

/// [`bury`], sparing pinned copies when `spares_pinned` (a queue that played out). Of two
/// deletions of one identity the later decides; at the same time a delete beats a spare.
pub fn bury_as(
    deletions: &mut SavedQueueDeletions,
    identity: &str,
    at: EpochMs,
    spares_pinned: bool,
) {
    let tombstones = &mut deletions.tombstones;
    match tombstones.binary_search_by(|t| t.identity.as_str().cmp(identity)) {
        Ok(i) => {
            let t = &mut tombstones[i];
            if at > t.deleted_at {
                t.spares_pinned = spares_pinned;
            } else if at == t.deleted_at {
                t.spares_pinned &= spares_pinned;
            }
            t.deleted_at = t.deleted_at.max(at);
        }
        Err(i) => tombstones.insert(
            i,
            SavedQueueTombstone {
                identity: identity.to_string(),
                deleted_at: at,
                spares_pinned,
            },
        ),
    }
}

/// "Clear recent queues" at `at`: buries every unpinned queue no newer.
pub fn clear(deletions: &mut SavedQueueDeletions, at: EpochMs) {
    deletions.cleared_at = deletions.cleared_at.max(at);
}

/// Union of two deletion sets: the later clear, and the later `deleted_at` per identity.
pub fn merge_deletions(
    ours: &SavedQueueDeletions,
    theirs: &SavedQueueDeletions,
) -> SavedQueueDeletions {
    let mut out = SavedQueueDeletions {
        cleared_at: ours.cleared_at.max(theirs.cleared_at),
        tombstones: vec![],
    };
    for t in ours.tombstones.iter().chain(&theirs.tombstones) {
        bury_as(&mut out, &t.identity, t.deleted_at, t.spares_pinned);
    }
    out
}

/// The deletions in `after` that `before` lacks: what one command deleted.
pub fn added_deletions(
    before: &SavedQueueDeletions,
    after: &SavedQueueDeletions,
) -> SavedQueueDeletions {
    SavedQueueDeletions {
        cleared_at: if after.cleared_at > before.cleared_at {
            after.cleared_at
        } else {
            0.0
        },
        tombstones: after
            .tombstones
            .iter()
            .filter(|t| {
                !before
                    .tombstones
                    .iter()
                    .any(|b| b.identity == t.identity && b.deleted_at >= t.deleted_at)
            })
            .cloned()
            .collect(),
    }
}

/// Whether `deletions` bury this copy of a saved queue.
pub fn is_buried(q: &SavedQueue, deletions: &SavedQueueDeletions) -> bool {
    if !q.pinned && q.updated_at <= deletions.cleared_at {
        return true;
    }
    if deletions.tombstones.is_empty() {
        return false;
    }
    let identity = identity_of(q);
    match deletions
        .tombstones
        .binary_search_by(|t| t.identity.as_str().cmp(&identity))
    {
        Ok(i) => {
            let t = &deletions.tombstones[i];
            !(q.pinned && t.spares_pinned) && q.updated_at <= t.deleted_at
        }
        Err(_) => false,
    }
}

/// Drop the saved queues `deletions` bury.
pub fn apply_deletions(queues: &mut Vec<SavedQueue>, deletions: &SavedQueueDeletions) {
    if deletions.cleared_at > 0.0 || !deletions.tombstones.is_empty() {
        queues.retain(|q| !is_buried(q, deletions));
    }
}

/// Forget single deletions older than [`TOMBSTONE_TTL_MS`] and all but the [`MAX_TOMBSTONES`]
/// most recent. Keeps the order.
pub fn prune_deletions(deletions: &mut SavedQueueDeletions, now: EpochMs) {
    let tombstones = &mut deletions.tombstones;
    tombstones.retain(|t| now - t.deleted_at < TOMBSTONE_TTL_MS);
    if tombstones.len() > MAX_TOMBSTONES {
        let mut times: Vec<EpochMs> = tombstones.iter().map(|t| t.deleted_at).collect();
        times.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let oldest_kept = times[MAX_TOMBSTONES - 1];
        tombstones.retain(|t| t.deleted_at >= oldest_kept);
        // Ties at the cut can leave a few over; drop them by identity, which every replica
        // agrees on.
        while tombstones.len() > MAX_TOMBSTONES {
            let Some(i) = tombstones.iter().rposition(|t| t.deleted_at == oldest_kept) else {
                break;
            };
            tombstones.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_deletions_are_what_one_command_deleted() {
        let mut before = SavedQueueDeletions::default();
        bury(&mut before, "old", 10.0);
        let mut after = before.clone();
        bury(&mut after, "new", 20.0);
        let own = added_deletions(&before, &after);
        assert_eq!(own.cleared_at, 0.0);
        assert_eq!(own.tombstones.len(), 1);
        assert_eq!(own.tombstones[0].identity, "new");
        clear(&mut after, 30.0);
        assert_eq!(added_deletions(&before, &after).cleared_at, 30.0);
        assert_eq!(
            added_deletions(&after, &after),
            SavedQueueDeletions::default()
        );
    }
    use crate::api::{QueueItem, QueueSource, SortOrder};

    fn ctx(kind: ContextKind, tracks: &[&str]) -> QueueContext {
        QueueContext {
            source: "srv".into(),
            kind,
            label: "L".into(),
            sort: SortOrder::Default,
            tracks: tracks
                .iter()
                .map(|s| s.to_string())
                .map(crate::api::TrackRef::from)
                .collect(),
        }
    }

    fn entry(id: &str, kind: ContextKind, tracks: &[&str], at: f64) -> SavedQueue {
        SavedQueue {
            id: id.into(),
            context: ctx(kind, tracks),
            label: "L".into(),
            history: vec![],
            current: None,
            upcoming: vec![],
            shuffle: false,
            repeat: Default::default(),
            position_ms: 0,
            pinned: false,
            created_at: at,
            last_interacted_at: at,
            updated_at: at,
            track_count: tracks.len() as u32,
            cover_art: None,
        }
    }

    fn album(id: &str) -> ContextKind {
        ContextKind::Album { id: id.into() }
    }

    #[test]
    fn identity_rules() {
        let a = ctx(album("a1"), &["t1", "t2"]);
        let mut a_other_tracks = a.clone();
        a_other_tracks.tracks = vec!["x".into()];
        assert_eq!(context_identity(&a), context_identity(&a_other_tracks));
        let mut sorted = a.clone();
        sorted.sort = SortOrder::Title;
        assert_ne!(context_identity(&a), context_identity(&sorted));

        let adhoc = ctx(ContextKind::AdHoc { label: "s".into() }, &["t1", "t2"]);
        let adhoc2 = ctx(
            ContextKind::AdHoc {
                label: "other label".into(),
            },
            &["t1", "t2"],
        );
        let adhoc3 = ctx(ContextKind::AdHoc { label: "s".into() }, &["t2", "t1"]);
        assert_eq!(context_identity(&adhoc), context_identity(&adhoc2));
        assert_ne!(context_identity(&adhoc), context_identity(&adhoc3));
    }

    fn item(key: &str, track: &str, index: u32) -> QueueItem {
        QueueItem {
            settled: false,
            key: key.into(),
            track: track.into(),
            source: QueueSource::Context { index },
            unavailable: false,
            added: false,
            queued: false,
            ordinal: index,
        }
    }

    #[test]
    fn snapshot_keeps_the_list_and_omits_tracks_for_id_referenced_only() {
        let mut doc = crate::session::document::new_document("s", "id".into(), 0.0);
        doc.context = Some(ctx(album("a"), &["t1", "t2", "t3"]));
        doc.history = vec![item("k0", "t1", 0)];
        doc.current = Some(item("k1", "t2", 1));
        doc.upcoming = vec![item("k2", "t3", 2)];
        let s = snapshot(&doc, 1234, 10.0, "sq1".into()).unwrap();
        assert!(s.context.tracks.is_empty());
        assert!(!needs_resolution(&s), "the entries are kept");
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.upcoming.len(), 1);
        assert_eq!(s.track_count, 3);
        assert_eq!(s.position_ms, 1234);

        doc.context = Some(ctx(
            ContextKind::AdHoc {
                label: "sel".into(),
            },
            &["t1", "t2", "t3"],
        ));
        let s = snapshot(&doc, 0, 10.0, "sq2".into()).unwrap();
        assert_eq!(s.context.tracks.len(), 3);
        assert!(!needs_resolution(&s));
    }

    #[test]
    fn long_queues_keep_only_the_current_entry_and_recent_history() {
        let mut doc = crate::session::document::new_document("s", "id".into(), 0.0);
        let n = SNAPSHOT_MAX_ENTRIES + 10;
        let names: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        doc.context = Some(ctx(album("a"), &refs));
        doc.current = Some(item("k0", "t0", 0));
        doc.upcoming = (1..n)
            .map(|i| item(&format!("k{i}"), &names[i], i as u32))
            .collect();
        let s = snapshot(&doc, 0, 10.0, "sq".into()).unwrap();
        assert!(s.upcoming.is_empty() && s.history.is_empty());
        assert!(needs_resolution(&s));
        assert_eq!(s.track_count, n as u32);

        // A long history is cut to the most recent entries.
        let mut doc = crate::session::document::new_document("s", "id".into(), 0.0);
        doc.context = Some(ctx(album("a"), &["t"]));
        doc.history = (0..500).map(|i| item(&format!("h{i}"), "t", 0)).collect();
        doc.current = Some(item("c", "t", 0));
        let s = snapshot(&doc, 0, 10.0, "sq".into()).unwrap();
        assert_eq!(s.history.len(), SNAPSHOT_HISTORY);
        assert_eq!(s.history[0].key, "h300");
    }

    #[test]
    fn trivial_queues_are_skipped() {
        let mut doc = crate::session::document::new_document("s", "id".into(), 0.0);
        assert!(snapshot(&doc, 0, 0.0, "x".into()).is_none());
        doc.context = Some(ctx(album("a"), &["t1", "t2"]));
        // Never played from.
        assert!(snapshot(&doc, 0, 0.0, "x".into()).is_none());
        doc.current = Some(item("k", "t1", 0));
        // Single entry.
        assert!(snapshot(&doc, 0, 0.0, "x".into()).is_none());
        doc.upcoming = vec![item("k2", "t2", 1)];
        assert!(snapshot(&doc, 0, 0.0, "x".into()).is_some());
    }

    #[test]
    fn dedupe_keeps_id_and_pin() {
        let policy = SavedQueuePolicy::default();
        let mut list = vec![];
        let mut first = entry("id1", album("a"), &[], 100.0);
        first.pinned = true;
        assert!(upsert(&mut list, first, &policy, 100.0));
        let second = entry("id2", album("a"), &[], 200.0);
        assert!(upsert(&mut list, second, &policy, 200.0));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "id1");
        assert!(list[0].pinned);
        assert_eq!(list[0].last_interacted_at, 200.0);
        assert_eq!(list[0].created_at, 100.0);
    }

    #[test]
    fn cap_evicts_lru_unpinned_and_spares_pinned() {
        let policy = SavedQueuePolicy::default().with_cap(2);
        let mut list = vec![];
        let mut pinned = entry("p", album("p"), &[], 1.0);
        pinned.pinned = true;
        upsert(&mut list, pinned, &policy, 1.0);
        for (i, at) in [(1, 10.0), (2, 20.0), (3, 30.0)] {
            let e = entry(&format!("u{i}"), album(&format!("a{i}")), &[], at);
            upsert(&mut list, e, &policy, at);
        }
        let ids: Vec<&str> = list.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, vec!["u3", "u2", "p"]);
        // Touching u2 makes u3 the LRU when a new one arrives.
        list.iter_mut()
            .find(|q| q.id == "u2")
            .unwrap()
            .last_interacted_at = 40.0;
        upsert(
            &mut list,
            entry("u4", album("a4"), &[], 50.0),
            &policy,
            50.0,
        );
        let ids: Vec<&str> = list.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, vec!["u4", "u2", "p"]);
    }

    #[test]
    fn cap_zero_disables_autosave_but_refreshes_pinned() {
        let policy = SavedQueuePolicy::default().with_cap(0);
        let mut list = vec![];
        assert!(!upsert(
            &mut list,
            entry("u1", album("a"), &[], 1.0),
            &policy,
            1.0
        ));
        assert!(list.is_empty());
        let mut p = entry("p", album("b"), &[], 1.0);
        p.pinned = true;
        list.push(p);
        assert!(upsert(
            &mut list,
            entry("x", album("b"), &[], 2.0),
            &policy,
            2.0
        ));
        assert_eq!(list.len(), 1);
        assert!(list[0].pinned);
        assert_eq!(list[0].last_interacted_at, 2.0);
        assert!(SavedQueuePolicy::default().with_cap(999).cap == MAX_CAP);
    }

    #[test]
    fn expiry_drops_unpinned_only() {
        let policy = SavedQueuePolicy::default();
        let old = entry("old", album("a"), &[], 0.0);
        let mut old_pinned = entry("op", album("b"), &[], 0.0);
        old_pinned.pinned = true;
        let mut list = vec![old, old_pinned];
        let now = DEFAULT_EXPIRY_MS + 1.0;
        assert!(enforce(&mut list, &policy, now));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "op");
        assert!(!enforce(&mut list, &policy, now));
    }

    #[test]
    fn byte_cap_evicts_lru_unpinned() {
        let big_tracks: Vec<String> = (0..500).map(|i| format!("track-{i:06}")).collect();
        let big: Vec<&str> = big_tracks.iter().map(|s| s.as_str()).collect();
        let one = estimate_bytes(&entry(
            "x",
            ContextKind::AdHoc { label: "s".into() },
            &big,
            0.0,
        ));
        let policy = SavedQueuePolicy {
            cap: 10,
            byte_cap: one * 2 + one / 2,
            expiry_ms: DEFAULT_EXPIRY_MS,
        };
        let mut list = vec![];
        for i in 0..4 {
            let mut tracks = big.clone();
            tracks[0] = if i == 0 {
                "a"
            } else if i == 1 {
                "b"
            } else if i == 2 {
                "c"
            } else {
                "d"
            };
            let mut e = entry(
                &format!("e{i}"),
                ContextKind::AdHoc { label: "s".into() },
                &tracks,
                i as f64,
            );
            e.pinned = i == 0;
            upsert(&mut list, e, &policy, i as f64);
        }
        let ids: Vec<&str> = list.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, vec!["e3", "e0"]);
        assert!(total_bytes(&list) <= policy.byte_cap);
    }

    #[test]
    fn byte_cap_is_hard_even_for_pinned() {
        let big_tracks: Vec<String> = (0..500).map(|i| format!("track-{i:06}")).collect();
        let big: Vec<&str> = big_tracks.iter().map(|s| s.as_str()).collect();
        let one = estimate_bytes(&entry(
            "x",
            ContextKind::AdHoc { label: "s".into() },
            &big,
            0.0,
        ));
        let policy = SavedQueuePolicy {
            byte_cap: one * 2 + one / 2,
            ..SavedQueuePolicy::default()
        };
        let mut list = vec![];
        for (i, first) in ["a", "b", "c"].into_iter().enumerate() {
            let mut tracks = big.clone();
            tracks[0] = first;
            let mut e = entry(
                &format!("p{i}"),
                ContextKind::AdHoc { label: "s".into() },
                &tracks,
                i as f64,
            );
            e.pinned = true;
            upsert(&mut list, e, &policy, i as f64);
        }
        // Pinned alone over the budget: the least recent pinned one goes.
        let ids: Vec<&str> = list.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, vec!["p2", "p1"]);
        assert!(total_bytes(&list) <= policy.byte_cap);
    }

    #[test]
    fn visible_shows_pinned_and_the_most_recent_unpinned() {
        let policy = SavedQueuePolicy::default();
        assert_eq!(policy.cap, MAX_CAP);
        let mut list = vec![];
        let mut p = entry("p", album("p"), &[], 1.0);
        p.pinned = true;
        upsert(&mut list, p, &policy, 1.0);
        for i in 0..5 {
            let at = 10.0 + i as f64;
            upsert(
                &mut list,
                entry(&format!("u{i}"), album(&format!("a{i}")), &[], at),
                &policy,
                at,
            );
        }
        let ids = |v: Vec<SavedQueue>| v.into_iter().map(|q| q.id).collect::<Vec<_>>();
        assert_eq!(ids(visible(&list, 2)), vec!["u4", "u3", "p"]);
        assert_eq!(ids(visible(&list, 0)), vec!["p"]);
        assert_eq!(list.len(), 6, "the document keeps them all");
    }

    #[test]
    fn lww_merge() {
        let l1 = entry("l1", album("a"), &[], 100.0);
        let mut l2 = entry("l2", album("b"), &[], 50.0);
        l2.pinned = true;
        let mut r1 = entry("r1", album("a"), &[], 200.0);
        r1.pinned = true;
        let r2 = entry("r2", album("b"), &[], 40.0);
        let r3 = entry("r3", album("c"), &[], 10.0);
        let merged = merge_saved_queues(&[l1, l2], &[r1, r2, r3]);
        assert_eq!(merged.len(), 3);
        let a = merged
            .iter()
            .find(|q| matches!(q.context.kind, ContextKind::Album { ref id } if id == "a"))
            .unwrap();
        assert_eq!(a.id, "r1");
        assert!(a.pinned, "pin state rides with the winner");
        let b = merged
            .iter()
            .find(|q| matches!(q.context.kind, ContextKind::Album { ref id } if id == "b"))
            .unwrap();
        assert_eq!(b.id, "l2");
        assert!(b.pinned);
        assert!(merged.iter().any(|q| q.id == "r3"));
        // Ties keep local.
        let tie = merge_saved_queues(
            &[entry("l", album("z"), &[], 5.0)],
            &[entry("r", album("z"), &[], 5.0)],
        );
        assert_eq!(tie[0].id, "l");
    }
}
