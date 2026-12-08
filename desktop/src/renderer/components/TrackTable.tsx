// Virtualised, keyboard-navigable, multi-select track table. Selection is
// keyed by id; Ctrl+A selects the predicate ("all matching") using `total`.
import { Fragment, type CSSProperties, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import type { ActionTarget, ListSource, SortOrder, Track, TrackRef } from "@core/api";
import { t } from "@shared/strings";
import { useApp, useOfflineDimming, useSetting } from "../store/app";
import { useLibraryVersion } from "../store/queries";
import { settledIds, type LibraryDeps } from "../store/library-changes";
import { SK } from "@shared/settings-keys";
import { useSurfaceTuning } from "../lib/gesture-prefs";
import { useSettle, useSwipe } from "../lib/swipe-hook";
import { isRtl, rowSwipeAction, runRowSwipe, SWIPE_DEFAULTS, SWIPE_KEYS, type RowSwipeAction } from "../lib/swipe-actions";
import { usePrefersReducedMotion } from "../lib/media";
import { SwipeReveal } from "./SwipeReveal";
import { EMPTY_SELECTION, clearSelection, hasRanges, isSelected, navigate, rowSelection, relocateAnchor, selectAll, selectOnly, selectRangeAt, selectionCount, toggle, typeAhead, type Selection } from "../store/selection";
import { bridge } from "../core/bridge";
import { openContextMenu, openItemsMenu } from "./ContextMenu";
import { executeAction, type ActionContext } from "../store/actions";
import { fmtDate, fmtTime } from "../lib/format";
import { Artwork } from "./Artwork";
import { TRACK_HEAD_H, TRACK_ROW_H } from "../lib/track-row";
import { scrollParent } from "../lib/scroll-parent";
import { Heart, Stars } from "./Stars";
import { Icon } from "./Icon";
import { OfflineBadge } from "./OfflineBadge";
import type { Primer } from "../lib/use-prime";
import { evictPages, materializePages } from "../lib/paged-window";
import { beginDrag, currentDrag, dragFromControl, finishDrag, insertIndex, isAppDrag, onDragEnded, type DragPayload } from "../lib/drag";
import { primeKey, ratingTarget, refOf } from "../lib/track-ref";
import { unavailableOffline } from "../lib/offline";
import { dropIndex, loadColumns, moveColumn, resizeColumn, saveColumns, toggleColumn, type ColumnId, type ColumnLayout } from "../lib/table-columns";
import type { MenuItem } from "../store/app";
import type { StringId } from "@shared/strings";

export type { ColumnId } from "../lib/table-columns";

interface Column {
  id: ColumnId;
  label: string;
  /** Header text for screen readers when the visible header is empty (icon columns). */
  sr?: string;
  /** Its name in the header's column menu. */
  menu: StringId;
  width: string;
  sort?: SortOrder;
  num?: boolean;
}

const COLUMNS: Record<ColumnId, Column> = {
  // The list's own order: a header click on "#" puts it back after a sort by another column.
  index: { id: "index", label: t("col.track"), menu: "col.number", width: "40px", num: true, sort: "default" },
  /** A list's own order (a playlist's position), where "index" is the album track number. */
  position: { id: "position", label: t("col.track"), menu: "col.position", width: "40px", num: true, sort: "default" },
  /** A 32px cover (m3-library.css `.tr .art`) and the cell's 6px padding either side. */
  art: { id: "art", label: "", sr: t("col.art"), menu: "col.art", width: "44px" },
  title: { id: "title", label: t("col.title"), menu: "col.title", width: "minmax(140px, 3fr)", sort: "title" },
  artist: { id: "artist", label: t("col.artist"), menu: "col.artist", width: "minmax(100px, 2fr)", sort: "artist" },
  album: { id: "album", label: t("col.album"), menu: "col.album", width: "minmax(100px, 2fr)", sort: "album" },
  duration: { id: "duration", label: t("col.duration"), menu: "col.duration", width: "56px", sort: "duration", num: true },
  year: { id: "year", label: t("col.year"), menu: "col.year", width: "52px", sort: "year", num: true },
  genre: { id: "genre", label: t("col.genre"), menu: "col.genre", width: "minmax(70px, 1fr)" },
  rating: { id: "rating", label: t("col.rating"), menu: "col.rating", width: "92px", sort: "rating" },
  love: { id: "love", label: "", sr: t("col.love"), menu: "col.love", width: "30px" },
  plays: { id: "plays", label: t("col.plays"), menu: "col.plays", width: "52px", sort: "playCount", num: true },
  added: { id: "added", label: t("col.added"), menu: "col.added", width: "96px", sort: "dateAdded" },
  bpm: { id: "bpm", label: t("col.bpm"), menu: "col.bpm", width: "52px", sort: "bpm", num: true },
  offline: { id: "offline", label: "", sr: t("col.offline"), menu: "col.offline", width: "28px" },
};

/** A column's grid track: the width it was dragged to, else its own. */
function trackWidth(c: ColumnId, widths?: Partial<Record<ColumnId, number>>): string {
  const w = widths?.[c];
  return w ? `${w}px` : COLUMNS[c].width;
}

/** Columns in the order they give way when the table is narrow (last goes first); the title never does. */
const COLUMN_PRIORITY: ColumnId[] = ["title", "duration", "artist", "index", "position", "art", "album", "rating", "love", "offline", "year", "plays", "genre", "added", "bpm"];

function minWidth(c: ColumnId, widths?: Partial<Record<ColumnId, number>>): number {
  return widths?.[c] ?? Number(/(\d+)px/.exec(COLUMNS[c].width)?.[1] ?? 40);
}

/**
 * The columns that fit `width` px (row padding and a scrollbar included):
 * the lowest-priority columns are dropped until the minimum widths fit, so
 * the table never scrolls sideways at narrow windows or 200% zoom.
 */
export function fitColumns(columns: readonly ColumnId[], width: number, widths?: Partial<Record<ColumnId, number>>): ColumnId[] {
  if (!width) return [...columns];
  const kept = new Set(columns);
  // Grid track minimums include the cells' padding (a dragged width is the column's whole width);
  // 24 px row padding, 10 px scrollbar. The user's columns give way in the same order.
  const need = () => [...kept].reduce((sum, c) => sum + minWidth(c, widths), 24 + 10);
  const dropOrder = [...columns].sort((a, b) => COLUMN_PRIORITY.indexOf(b) - COLUMN_PRIORITY.indexOf(a));
  for (const c of dropOrder) {
    if (need() <= width || kept.size <= 1) break;
    if (c !== "title") kept.delete(c);
  }
  return columns.filter((c) => kept.has(c));
}

/** A disc's heading over its first song, in an album of several discs. */
export const DISC_HEAD_H = 44;

/**
 * Where each disc starts (row index → disc number) when the songs span more than one disc; empty
 * otherwise (a single disc needs no heading).
 */
export function discStarts(tracks: readonly (Track | undefined)[]): Map<number, number> {
  const starts = new Map<number, number>();
  let last: number | undefined;
  tracks.forEach((tr, i) => {
    const disc = tr?.discNumber;
    if (disc !== undefined && disc !== last) starts.set(i, disc);
    if (disc !== undefined) last = disc;
  });
  return starts.size > 1 ? starts : new Map();
}

const NO_DISCS: ReadonlyMap<number, number> = new Map();

/** Whether a track's artist is its album's: the same name, ignoring case and spacing (a track with none counts as the album's). */
export function sameArtist(track: string | null | undefined, album: string | null | undefined): boolean {
  return !track?.trim() || track.trim().toLowerCase() === (album ?? "").trim().toLowerCase();
}

export interface TrackTableProps {
  /** Loaded tracks (may be a window of the total when paging). */
  tracks: (Track | undefined)[];
  /** Total row count for virtualisation and select-all. */
  total: number;
  /** The view's own columns, in order (what it shows until the user changes them). */
  columns: ColumnId[];
  /**
   * Where the user's column choices are kept (one per view: Songs, an album, a playlist): the header
   * then has a column menu (right-click or Shift+F10 on a header: show, hide, move, reset), each
   * header's edge drags to resize it, and a header drags to move it. None: the columns are fixed.
   */
  columnsKey?: string;
  /** The columns the menu offers, in their natural order (default: `columns`). */
  available?: ColumnId[];
  /**
   * The rows are a view sort of the list: row i is at `positions[i]` in the list's own order (a
   * playlist's). The position column, Delete and the row menu's "remove" go by those positions.
   */
  positions?: readonly number[];
  /** Unique id for this list; the selection is scoped to it. */
  scope: string;
  sort?: SortOrder;
  descending?: boolean;
  onSort?: (sort: SortOrder, descending: boolean) => void;
  /** Called with the first row index needed when the virtualiser scrolls into unloaded rows. */
  onNeedRange?: (start: number, end: number) => void;
  /** Play: from this row index within the list's context. */
  onPlay: (index: number, track: Track) => void;
  context?: ActionContext;
  /**
   * The list's own query, for a list that pages: select all and shift-click ranges then name its
   * rows by query (an `ActionTarget` `rows`), so they cover rows that aren't loaded. Without it they
   * are the loaded rows (a list that is all loaded: an album, search results).
   */
  list?: ListSource;
  /** Playlist rows can be reordered by drag: the rows at `indices` (the dragged row, or the selection it is in) go to the gap before row `before`. */
  onReorder?: (indices: number[], before: number) => void;
  /** Songs, albums or queue rows dragged in from elsewhere (accepted by `acceptsDrop`) land at the gap before `atIndex`. */
  onDropItems?: (p: DragPayload, atIndex: number) => void;
  acceptsDrop?: (p: DragPayload) => boolean;
  /** Delete removes from the containing list (playlist) when provided. */
  onDelete?: (indices: number[], ids: string[]) => void;
  emptyMessage?: string;
  playingTrackId?: string;
  /** The track a resume ring replaces the number of, and how far through it playback got. */
  resumeTrackId?: string;
  resumeFraction?: number;
  testId?: string;
  /** Accessible name of the grid (defaults to "Tracks"). */
  label?: string;
  /** Play intent (hover on a row's play button, or keyboard focus resting on a row) primes the track. */
  primer?: Primer;
  /** An album's artist: the artist column leaves it out, naming only the tracks by someone else. */
  omitArtist?: string;
  /**
   * The table is part of a page that scrolls as a whole (album, playlist): it never scrolls itself,
   * it is as tall as its rows and virtualises against the page's scroller, so there is one scrollbar
   * however long the list.
   */
  pageScroll?: boolean;
  /** The rows are still loading: no empty message yet (`total` may already hold placeholders). */
  loading?: boolean;
  /** Head each disc of a several-disc album with its number. */
  discs?: boolean;
}

/**
 * Where `body` starts in `scroller`'s content, kept current as anything above it (a header, an
 * image loading in) or around it resizes.
 */
function useScrollMargin(body: HTMLElement | null, scroller: HTMLElement | null): number {
  const [margin, setMargin] = useState(0);
  useLayoutEffect(() => {
    if (!body || !scroller) return;
    const measure = () => {
      const m = Math.max(0, Math.round(body.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop));
      setMargin((cur) => (cur === m ? cur : m));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(scroller);
    for (let el: Element | null = body; el && el !== scroller; el = el.parentElement) {
      ro.observe(el);
      for (let s = el.previousElementSibling; s; s = s.previousElementSibling) ro.observe(s);
    }
    return () => ro.disconnect();
  }, [body, scroller]);
  return margin;
}

export function TrackTable(props: TrackTableProps) {
  const { tracks, total, scope, sort, descending, onSort, onNeedRange, onPlay, context, list, onReorder, onDelete, playingTrackId, primer, pageScroll = false } = props;
  const parentRef = useRef<HTMLDivElement>(null);
  const tableRef = useRef<HTMLDivElement>(null);
  // In a page that scrolls as a whole, the rows are windowed against the page's scroller, offset by
  // everything above the table.
  const [pageScroller, setPageScroller] = useState<HTMLElement | null>(null);
  const [body, setBody] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    setBody(parentRef.current);
    setPageScroller(pageScroll && parentRef.current ? scrollParent(parentRef.current) : null);
  }, [pageScroll]);
  const scrollMargin = useScrollMargin(body, pageScroller);
  const [width, setWidth] = useState(0);
  // The body's own scrollbar, when it scrolls itself: the header stops short of it too, so the
  // column labels stay over their columns.
  const [gutter, setGutter] = useState(0);
  useLayoutEffect(() => {
    const el = tableRef.current;
    const body = parentRef.current;
    if (!el || !body) return;
    const measure = () => { setWidth(el.clientWidth); setGutter(body.offsetWidth - body.clientWidth); };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    ro.observe(body);
    return () => ro.disconnect();
  }, []);
  // The user's columns for this view (device-local), else the view's own.
  const { columnsKey } = props;
  const available = props.available ?? props.columns;
  const [custom, setCustom] = useState<ColumnLayout | undefined>(() => (columnsKey ? loadColumns(columnsKey, available) : undefined));
  const loadedKey = useRef(columnsKey);
  useEffect(() => {
    if (loadedKey.current === columnsKey) return;
    loadedKey.current = columnsKey;
    setCustom(columnsKey ? loadColumns(columnsKey, available) : undefined);
  }, [columnsKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const layout: ColumnLayout = useMemo(() => custom ?? { columns: props.columns, widths: {} }, [custom, props.columns]);
  const changeLayout = (next: ColumnLayout | undefined, save = true) => {
    setCustom(next);
    if (save && columnsKey) saveColumns(columnsKey, next);
  };
  const columns = useMemo(() => fitColumns(layout.columns, width, layout.widths), [layout, width]);
  /** A row's position in the list's own order (not the view sort's). */
  const { positions } = props;
  const posAt = useCallback((i: number) => positions?.[i] ?? i, [positions]);
  /** Row to move DOM focus to once it is rendered (keyboard navigation). */
  const pendingFocus = useRef<number | undefined>(undefined);
  const selection = useApp((s) => (s.selectionScope === scope ? s.selection : EMPTY_SELECTION));
  const setSelection = useApp((s) => s.setSelection);
  const serverId = useApp((s) => s.account?.id ?? "");
  // Offline, what isn't on this device is skipped when this device plays it: dimmed, still selectable.
  const offline = useOfflineDimming();
  const [focusIdx, setFocusIdx] = useState(0);
  const typeBuf = useRef({ text: "", at: 0 });
  /** A reorder drag in this list: the row dragged by, and every row that moves with it (resolved by the core for a range or select-all). */
  const dragFrom = useRef<{ index: number; indices: Promise<number[]> } | undefined>(undefined);
  // The insertion line while something is dragged over the rows: the gap before this index.
  const [dropGap, setDropGap] = useState<number | undefined>(undefined);
  useEffect(() => onDragEnded(() => { dragFrom.current = undefined; setDropGap(undefined); }), []);
  const { onDropItems, acceptsDrop } = props;
  /** An outside drag this list takes; `true` when it is from another window and can only be read on drop. */
  const external = (e: React.DragEvent): DragPayload | true | undefined => {
    if (!onDropItems || dragFrom.current !== undefined || !isAppDrag(e.dataTransfer)) return undefined;
    const p = currentDrag(e.dataTransfer);
    if (!p) return true;
    return acceptsDrop?.(p) ?? true ? p : undefined;
  };
  const rowDragOver = (e: React.DragEvent<HTMLElement>, i: number) => {
    if (e.defaultPrevented) return;
    const from = dragFrom.current;
    if (onReorder && from !== undefined) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      setDropGap(i > from.index ? i + 1 : i);
      return;
    }
    if (!external(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    setDropGap(insertIndex(i, e.clientY, e.currentTarget.getBoundingClientRect()));
  };
  const rowDrop = (e: React.DragEvent<HTMLElement>, at: number | "end", i = 0) => {
    if (e.defaultPrevented) return;
    const from = dragFrom.current;
    if (onReorder && from !== undefined && at !== "end") {
      e.preventDefault();
      // The gap the line shows: before the row dropped on, or after it below where the drag began.
      const before = i > from.index ? i + 1 : i;
      void from.indices.then((indices) => {
        if (indices.includes(i)) return;
        onReorder(indices, before);
        // The rows moved: a selection by row index would now name others.
        if (hasRanges(selection) || selection.all) publish(clearSelection());
      });
      finishDrag();
      return;
    }
    if (!external(e)) return;
    const p = currentDrag(e.dataTransfer);
    if (!p || !onDropItems || !(acceptsDrop?.(p) ?? true)) return;
    e.preventDefault();
    onDropItems(p, at === "end" ? total : insertIndex(i, e.clientY, e.currentTarget.getBoundingClientRect()));
    finishDrag();
  };

  // The focused row is always rendered so the grid keeps its one Tab stop while scrolled away.
  const focusRef = useRef(focusIdx);
  focusRef.current = focusIdx;
  const rangeExtractor = useCallback((range: Range) => {
    const base = defaultRangeExtractor(range);
    const f = focusRef.current;
    return f < range.count && !base.includes(f) ? [...base, f].sort((a, b) => a - b) : base;
  }, []);
  const discs = useMemo(() => (props.discs ? discStarts(tracks) : NO_DISCS), [props.discs, tracks]);
  const headAt = useCallback((i: number) => (discs.has(i) ? DISC_HEAD_H : 0), [discs]);
  // A disc's first row keys apart from the same row without a heading, so the virtualiser lays the
  // rows out again in the very render the headings arrive in (estimateSize alone doesn't).
  const getItemKey = useCallback((i: number) => (discs.has(i) ? `d${i}` : i), [discs]);
  const rowVirtualizer = useVirtualizer({ count: total, getScrollElement: () => (pageScroll ? pageScroller : parentRef.current), estimateSize: (i) => TRACK_ROW_H + headAt(i), getItemKey, overscan: pageScroll ? 10 : 6, rangeExtractor, scrollMargin: pageScroll ? scrollMargin : 0 });
  /** Where the virtualiser's offsets (counted from the scroller's top) start in the body. */
  const rowOffset = pageScroll ? scrollMargin : 0;
  const items = rowVirtualizer.getVirtualItems();

  // Two-finger swipes on a row run the swipe.list.* settings' actions on that one song (the
  // trackpad's version of Android's swipe actions; the same actions are in the row's menu).
  const swipeTuning = useSurfaceTuning("rows");
  const reducedMotion = usePrefersReducedMotion();
  const settle = useSettle(swipeTuning, reducedMotion);
  const queueSection = useSetting<boolean>(SK.queueSection, true);
  const swipeStart = useSetting<string>(SWIPE_KEYS.list.startToEnd, SWIPE_DEFAULTS.list.startToEnd);
  const swipeEnd = useSetting<string>(SWIPE_KEYS.list.endToStart, SWIPE_DEFAULTS.list.endToStart);
  /** The actions a row's swipe right and left run (right is start-to-end in left-to-right text). */
  const swipeActions = (tr: Track | undefined): { right: RowSwipeAction | null; left: RowSwipeAction | null } => {
    if (!tr) return { right: null, left: null };
    const facts = { loved: !!tr.loved, downloaded: tr.offline === "downloaded", queueSection };
    const rtl = isRtl();
    return { right: rowSwipeAction(rtl ? swipeEnd : swipeStart, facts), left: rowSwipeAction(rtl ? swipeStart : swipeEnd, facts) };
  };
  /** The swiped row, by index and song: a row that changes under the index (the song left the list) is not it. */
  type SwipeKey = { i: number; id: string };
  const [flash, setFlash] = useState<SwipeKey | undefined>(undefined);
  const swipe = useSwipe<SwipeKey>(parentRef, {
    tuning: swipeTuning,
    begin: (e) => {
      const row = (e.target as Element | null)?.closest<HTMLElement>("[data-testid=track-row]");
      const i = row ? Number(row.dataset.index) : NaN;
      const tr = tracks[i];
      const a = swipeActions(tr);
      return tr && Number.isFinite(i) && (a.right || a.left) ? { key: { i, id: tr.id }, sides: { start: !!a.right, end: !!a.left } } : null;
    },
    onCommit: (side, _how, key) => {
      const tr = key && tracks[key.i]?.id === key.id ? tracks[key.i] : undefined;
      const a = tr ? (side > 0 ? swipeActions(tr).right : swipeActions(tr).left) : null;
      if (!tr || !a || !key) return;
      setFlash(key);
      setTimeout(() => setFlash((f) => (f === key ? undefined : f)), 450);
      // The reveal sits where the row rests; the row itself is still pushed aside.
      const body = parentRef.current;
      const anchor = body?.querySelector<HTMLElement>("[data-testid=swipe-reveal]") ?? body?.querySelector<HTMLElement>(`[data-testid=track-row][data-index="${key.i}"]`) ?? null;
      const ref = refOf(tr);
      runRowSwipe(a, { type: "tracks", data: { tracks: [ref] } }, ref, anchor, { ...context, indices: [positions?.[key.i] ?? key.i] });
    },
  });
  useEffect(() => {
    if (!onNeedRange || !items.length) return;
    // The focused row is always rendered (rangeExtractor); far from the rows on screen it isn't part
    // of the range wanted, which would otherwise span the whole list and let the rows on screen go.
    const at = items.map((x) => x.index);
    let lo = 0;
    let hi = at.length - 1;
    if (hi > 0 && at[0] === focusRef.current && (at[1] ?? 0) - (at[0] ?? 0) > 1) lo = 1;
    if (hi > lo && at[hi] === focusRef.current && (at[hi] ?? 0) - (at[hi - 1] ?? 0) > 1) hi -= 1;
    onNeedRange(at[lo] ?? 0, at[hi] ?? 0);
  }, [items, onNeedRange]);

  const template = useMemo(() => columns.map((c) => trackWidth(c, layout.widths)).join(" "), [columns, layout.widths]);
  const idAt = useCallback((i: number) => tracks[i]?.id, [tracks]);
  // The selection is by row id; commands name songs by reference (their account too).
  const refsFor = useCallback((ids: Iterable<string>): TrackRef[] => {
    const byId = new Map<string, Track>();
    for (const x of tracks) if (x && !byId.has(x.id)) byId.set(x.id, x);
    return [...ids].map((id) => byId.get(id)).filter((x): x is Track => !!x).map(refOf);
  }, [tracks]);

  /** The loaded rows a selection holds (by index too: a range names rows by index). */
  const loadedSelected = useCallback((sel: Selection): TrackRef[] => tracks.flatMap((x, i) => (x && isSelected(sel, x.id, i) ? [refOf(x)] : [])), [tracks]);
  /** The whole selection as a target: by query where the list has one and it is more than picked rows. */
  const selectionTarget = useCallback((sel: Selection): ActionTarget => {
    if (sel.all || hasRanges(sel)) return list ? { type: "rows", data: { list, rows: rowSelection(sel) } } : { type: "tracks", data: { tracks: loadedSelected(sel) } };
    return { type: "tracks", data: { tracks: refsFor(sel.ids) } };
  }, [list, loadedSelected, refsFor]);

  // When the list changes under a selection (its query, sort or length): a range names rows by index,
  // so the same row numbers would hold other songs, and it is dropped. A select-all (every row but its
  // exclusions, by id) only follows a new length; a new query or sort is another list and drops it.
  // Picks are by id and stay, but their remembered row numbers are stale, so they are forgotten.
  const queryKey = `${JSON.stringify(list ?? null)}|${sort ?? ""}|${descending ? 1 : 0}`;
  const listKey = `${queryKey}|${total}`;
  const shownKey = useRef(listKey);
  const shownQuery = useRef(queryKey);
  const publishRef = useRef<(sel: Selection) => void>(() => {});
  useEffect(() => {
    if (shownKey.current === listKey) return;
    const sameQuery = shownQuery.current === queryKey;
    shownKey.current = listKey;
    shownQuery.current = queryKey;
    if (hasRanges(selection) || (selection.all && !sameQuery)) publishRef.current(clearSelection());
    else if (selection.all) publishRef.current({ ...selection, total });
    else if (selection.anchorIndex !== undefined || selection.at) publishRef.current({ ...selection, anchorIndex: undefined, at: undefined });
  }, [listKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // And when the list kept its length but its rows moved (a library change): the anchor's row no longer holds the anchor.
  useEffect(() => {
    const i = selection.anchorIndex;
    if (!hasRanges(selection) || i === undefined || !selection.anchor) return;
    const at = tracks[i];
    if (at && at.id !== selection.anchor) publishRef.current(clearSelection());
  }, [tracks]); // eslint-disable-line react-hooks/exhaustive-deps

  const publish = useCallback((sel: Selection) => {
    // The selection goes up with its target, so shortcuts (stash, rate) act on all of it: rows by
    // query for a select-all or a range, which the core resolves.
    setSelection(sel, scope, "tracks", selectionCount(sel) ? selectionTarget(sel) : undefined);
    // Tell the core what the selection is so commands can snapshot it (undo restores it).
    const target: ActionTarget = sel.all && !list ? { type: "none" } : selectionTarget(sel);
    bridge().dispatch({ type: "setSelection", data: { target } });
  }, [setSelection, scope, list, selectionTarget]);
  publishRef.current = publish;

  // A table shown in full on its page (album, playlist) doesn't scroll itself: the page does. Keeping
  // the focused row in view and sizing Page Up/Down then go by the page's scroller instead.
  const ownScroll = () => { const el = parentRef.current; return !pageScroll && !!el && el.scrollHeight > el.clientHeight + 1; };
  const visibleHeight = () => {
    const el = parentRef.current;
    if (!el) return 300;
    if (ownScroll()) return el.clientHeight;
    let up = el.parentElement;
    while (up && !(up.scrollHeight > up.clientHeight + 1 && /(auto|scroll)/.test(getComputedStyle(up).overflowY))) up = up.parentElement;
    return Math.min(el.clientHeight, (up ?? document.documentElement).clientHeight - TRACK_HEAD_H);
  };
  const moveFocus = (i: number) => {
    setFocusIdx(i);
    pendingFocus.current = i;
  };
  useEffect(() => {
    const i = pendingFocus.current;
    if (i === undefined) return;
    const el = parentRef.current?.querySelector<HTMLElement>(`[data-index="${i}"]`);
    if (!el) return;
    pendingFocus.current = undefined;
    el.focus({ preventScroll: true });
    if (!ownScroll()) el.scrollIntoView({ block: "nearest" });
  });

  const click = (e: React.MouseEvent, i: number) => {
    const id = idAt(i);
    if (!id) return;
    setFocusIdx(i);
    // By row index: the anchor's row may have been let go of (or never loaded) in a paged list.
    if (e.shiftKey) publish(selectRangeAt(relocateAnchor(selection, (a) => tracks.findIndex((x) => x?.id === a)), id, i, e.ctrlKey || e.metaKey));
    else if (e.ctrlKey || e.metaKey) publish(toggle(selection.all ? { ...clearSelection(), total } : selection, id, i));
    else publish(selectOnly(id, i));
  };

  const targetFor = (i: number): ActionTarget => {
    const id = idAt(i);
    if (selection.all) return selectionTarget(selection);
    if (id && isSelected(selection, id, i) && selectionCount(selection) > 1) return selectionTarget(selection);
    const tr = tracks[i];
    return { type: "tracks", data: { tracks: tr ? [refOf(tr)] : [] } };
  };
  /** The selected rows, by their position in the list's own order. */
  const selectedIndices = (): number[] => tracks.map((x, i) => (x && isSelected(selection, x.id, i) ? posAt(i) : -1)).filter((i) => i >= 0).sort((a, b) => a - b);
  /** Every selected row by position, loaded or not: a range or select-all over a list is resolved by the core from the list's query. */
  const allSelectedIndices = async (sel: Selection): Promise<number[]> => {
    if ((sel.all || hasRanges(sel)) && list) {
      const r = await bridge().query({ type: "rowIndices", data: { list, rows: rowSelection(sel) } });
      if (r.type === "indices") return r.data;
    }
    return selectedIndices();
  };

  const onContext = (e: React.MouseEvent, i: number) => {
    const id = idAt(i);
    if (id && !isSelected(selection, id, i)) {
      setFocusIdx(i);
      publish(selectOnly(id, i));
      const tr = tracks[i];
      void openContextMenu(e, { type: "tracks", data: { tracks: tr ? [refOf(tr)] : [] } }, { ...context, indices: [posAt(i)] });
      return;
    }
    void openContextMenu(e, targetFor(i), { ...context, indices: selectedIndices() });
  };

  const onKey = (e: React.KeyboardEvent) => {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "a") {
      e.preventDefault();
      e.stopPropagation();
      publish(selectAll(total));
      // Report the count, not ids: SetSelection with a predicate is expressed as "none" + count via TrackCount by the view.
      return;
    }
    if (e.key === "Escape" && selectionCount(selection)) {
      e.stopPropagation();
      publish(clearSelection());
      return;
    }
    const next = navigate(e.key, focusIdx, total, Math.max(1, Math.floor(visibleHeight() / TRACK_ROW_H) - 1));
    if (next !== undefined) {
      e.preventDefault();
      e.stopPropagation();
      moveFocus(next);
      rowVirtualizer.scrollToIndex(next, { align: "auto" });
      const id = idAt(next);
      if (id) publish(e.shiftKey ? selectRangeAt(relocateAnchor(selection, (a) => tracks.findIndex((x) => x?.id === a)), id, next, false) : selectOnly(id, next));
      return;
    }
    if (e.key === "Enter") {
      e.stopPropagation();
      const tr = tracks[focusIdx];
      if (tr) onPlay(focusIdx, tr);
      return;
    }
    if (e.key === "Delete" || e.key === "Backspace") {
      if (onDelete && selectionCount(selection)) {
        e.stopPropagation();
        const sel = selection;
        const byPos = new Map(tracks.map((x, i) => [posAt(i), x?.id ?? ""]));
        void allSelectedIndices(sel).then((idx) => {
          if (!idx.length) return;
          onDelete(idx, idx.map((i) => byPos.get(i) ?? "").filter(Boolean));
          // The rows after them move up: a selection by row index would now name others.
          if (sel.all || hasRanges(sel)) publish(clearSelection());
        });
      }
      return;
    }
    if (e.key === " " && !mod) {
      // Space is play/pause globally; don't type-ahead on it.
      return;
    }
    if (/^[0-5]$/.test(e.key) && !mod && selectionCount(selection)) {
      e.stopPropagation();
      const tgt = targetFor(focusIdx);
      void executeAction(`rate.${e.key}`, tgt, context);
      return;
    }
    if (e.key.length === 1 && !mod && !e.altKey) {
      const now = Date.now();
      const buf = now - typeBuf.current.at < 800 ? typeBuf.current.text + e.key : e.key;
      typeBuf.current = { text: buf, at: now };
      const labels = tracks.map((x) => x?.title ?? "");
      const idx = typeAhead(buf, labels, buf.length === 1 ? focusIdx : focusIdx - 1);
      if (idx !== undefined) {
        e.stopPropagation();
        moveFocus(idx);
        rowVirtualizer.scrollToIndex(idx, { align: "auto" });
        const id = idAt(idx);
        if (id) publish(selectOnly(id, idx));
      }
    }
  };

  // The header's column menu: which columns show (the title always does), moving the one it was
  // opened on, and putting widths or the whole layout back.
  const openColumnMenu = (e: React.MouseEvent, c: ColumnId) => {
    const at = layout.columns.indexOf(c);
    const items: MenuItem[] = [
      { id: "col-heading", label: t("col.menu"), icon: "", enabled: false, heading: true, run: () => {} },
      ...available.filter((x) => x !== "title").map((x): MenuItem => ({
        id: `col-${x}`, label: t(COLUMNS[x].menu), icon: "", enabled: true, checkbox: true, checked: layout.columns.includes(x),
        run: () => changeLayout(toggleColumn(layout, x, available)),
      })),
      { id: "col-move-heading", label: t(COLUMNS[c].menu), icon: "", enabled: false, heading: true, run: () => {} },
      { id: "col-move-left", label: t("col.moveLeft"), icon: "chevronLeft", enabled: at > 0, run: () => changeLayout(moveColumn(layout, c, at - 1)) },
      { id: "col-move-right", label: t("col.moveRight"), icon: "chevronRight", enabled: at >= 0 && at < layout.columns.length - 1, run: () => changeLayout(moveColumn(layout, c, at + 1)) },
      ...(layout.widths[c] ? [{ id: "col-reset-width", label: t("col.resetWidth"), icon: "refresh", enabled: true, run: () => changeLayout(resizeColumn(layout, c, undefined)) }] : []),
      { id: "col-reset", label: t("col.reset"), icon: "refresh", enabled: !!custom, run: () => changeLayout(undefined) },
    ];
    openItemsMenu(e, items);
  };
  const headRef = useRef<HTMLDivElement>(null);
  // A header dragged sideways moves its column: `gap` is the gap (0…n) the line shows it landing in.
  const [moving, setMoving] = useState<{ id: ColumnId; gap: number; dragging: boolean } | undefined>(undefined);
  /** When a header drag last ended: the click that follows it is not a sort. */
  const movedAt = useRef(0);
  const startMove = (e: React.PointerEvent, c: ColumnId) => {
    if (e.button !== 0 || (e.target as Element).closest(".th-resize")) return;
    const x0 = e.clientX;
    const from = columns.indexOf(c);
    let state: { gap: number; dragging: boolean } = { gap: from, dragging: false };
    const edges = () => [...(headRef.current?.querySelectorAll<HTMLElement>("[data-col]") ?? [])].map((el) => el.getBoundingClientRect());
    const move = (ev: PointerEvent) => {
      if (!state.dragging && Math.abs(ev.clientX - x0) < 6) return;
      const boxes = edges();
      let gap = 0;
      boxes.forEach((b, i) => { if (ev.clientX > (b.left + b.right) / 2) gap = i + 1; });
      state = { gap, dragging: true };
      setMoving({ id: c, ...state });
    };
    const up = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setMoving(undefined);
      if (!state.dragging || ev.type === "pointercancel") return;
      movedAt.current = Date.now();
      // Among the shown columns: the one it lands next to keeps its place in the saved order.
      const to = dropIndex(edges(), from, ev.clientX);
      const neighbour = columns.filter((x) => x !== c)[to];
      const target = neighbour ? layout.columns.filter((x) => x !== c).indexOf(neighbour) : layout.columns.length;
      changeLayout(moveColumn(layout, c, target));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };
  const startResize = (e: React.PointerEvent<HTMLElement>, c: ColumnId) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const cell = e.currentTarget.parentElement;
    if (!cell) return;
    const x0 = e.clientX;
    const w0 = cell.getBoundingClientRect().width;
    // Right to left, the column's end edge is on its left.
    const dir = getComputedStyle(cell).direction === "rtl" ? -1 : 1;
    let last = layout;
    const move = (ev: PointerEvent) => {
      last = resizeColumn(layout, c, w0 + dir * (ev.clientX - x0));
      changeLayout(last, false);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      movedAt.current = Date.now();
      if (last !== layout) changeLayout(last);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const count = selectionCount(selection);
  const label = props.label ?? t("a11y.tracksTable");
  return (
    <div ref={tableRef} className={`table${pageScroll ? " in-page" : ""}`} style={gutter ? { "--table-gutter": `${gutter}px` } as CSSProperties : undefined} role="grid" aria-label={count ? `${label}, ${t("selection.count", { count })}` : label} aria-rowcount={total + 1} aria-colcount={columns.length} aria-multiselectable="true" data-testid={props.testId ?? "track-table"}>
      <div role="rowgroup" style={{ display: "contents" }}>
        <div ref={headRef} className={`table-head${columnsKey ? " configurable" : ""}${moving?.dragging ? " moving" : ""}`} style={{ gridTemplateColumns: template }} role="row" aria-rowindex={1}>
          {columns.map((c, ci) => {
            const col = COLUMNS[c];
            const sortable = !!col.sort && !!onSort;
            const sorted = sortable && sort === col.sort;
            const text = col.label || (col.sr ? <span className="sr-only">{col.sr}</span> : null);
            const gap = moving?.dragging ? moving.gap : undefined;
            return (
              <div key={c} className={`th ${col.num ? "num" : ""} ${sortable ? "sortable" : ""} ${sorted ? "sorted" : ""}${moving?.dragging && moving.id === c ? " dragged" : ""}${gap === ci ? " drop-before" : ""}${gap === ci + 1 && ci === columns.length - 1 ? " drop-after" : ""}`}
                role="columnheader" aria-sort={sorted ? (descending ? "descending" : "ascending") : undefined} data-col={c}
                onContextMenu={columnsKey ? (e) => openColumnMenu(e, c) : undefined}
                onPointerDown={columnsKey ? (e) => startMove(e, c) : undefined}>
                {sortable ? (
                  <button type="button" className="th-btn" onClick={() => { if (Date.now() - movedAt.current < 300) return; onSort?.(col.sort as SortOrder, sorted ? !descending : false); }}>
                    {text}
                    {sorted ? <Icon name={descending ? "chevronDown" : "chevronUp"} size={12} /> : null}
                  </button>
                ) : text}
                {/* Drag to resize; a double-click gives the column its own width back (the column menu also has it, for the keyboard). */}
                {columnsKey ? <span className="th-resize" aria-hidden="true" onPointerDown={(e) => startResize(e, c)} onDoubleClick={(e) => { e.stopPropagation(); changeLayout(resizeColumn(layout, c, undefined)); }} data-testid="column-resize" /> : null}
              </div>
            );
          })}
        </div>
      </div>
      <div ref={parentRef} className="table-body" role="rowgroup" onKeyDown={onKey}
        // Below the last row: the end of the list.
        onDragOver={onDropItems ? (e) => { if (e.defaultPrevented || !external(e)) return; e.preventDefault(); e.dataTransfer.dropEffect = "copy"; setDropGap(total); } : undefined}
        onDrop={onDropItems ? (e) => rowDrop(e, "end") : undefined}
        onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropGap(undefined); }}>
        {total === 0 && !props.loading ? <div className="empty" role="row"><div role="gridcell" className="empty-cell"><span className="empty-icon" aria-hidden="true"><Icon name="song" size={32} /></span>{props.emptyMessage ?? t("songs.empty")}</div></div> : null}
        <div style={{ height: rowVirtualizer.getTotalSize(), position: "relative" }}>
          {items.map((vi) => {
            const tr = tracks[vi.index];
            const selected = tr ? isSelected(selection, tr.id, vi.index) : false;
            const focused = vi.index === focusIdx;
            const playing = !!tr && tr.id === playingTrackId;
            const away = !!tr && unavailableOffline(offline, tr.offline);
            const swiped = !!tr && swipe.key?.i === vi.index && swipe.key.id === tr.id && (swipe.stage === "tracking" || swipe.settling);
            const tracking = swiped && swipe.stage === "tracking";
            const reveal = swiped && swipe.side !== 0 ? (swipe.side > 0 ? swipeActions(tr).right : swipeActions(tr).left) : null;
            // A disc's heading takes the top of its first song's slot.
            const disc = discs.get(vi.index);
            const head = disc === undefined ? 0 : DISC_HEAD_H;
            const top = vi.start - rowOffset + head;
            return (
              <Fragment key={vi.key}>
              {disc !== undefined ? <div className="disc-head" aria-hidden="true" style={{ height: head, transform: `translateY(${vi.start - rowOffset}px)` }} data-testid="disc-head"><Icon name="album" size={18} />{t("album.disc", { disc })}</div> : null}
              {reveal && swipe.side !== 0 ? <SwipeReveal action={reveal} side={swipe.side} armed={swipe.armed !== 0} style={{ top: 0, left: "var(--table-inset)", right: "var(--table-inset)", height: vi.size - head, transform: `translateY(${top}px)` }} /> : null}
              <div
                className={`tr ${selected ? "selected" : ""} ${focused ? "focused" : ""} ${playing ? "playing" : ""}${away ? " offline-unavailable" : ""}${swiped ? " swiping" : ""}${flash && flash.i === vi.index && flash.id === tr?.id ? " swipe-flash" : ""}${dropGap === vi.index ? " drop-before" : ""}${dropGap === vi.index + 1 && vi.index === total - 1 ? " drop-after" : ""}`}
                role="row"
                aria-selected={selected}
                aria-rowindex={vi.index + 2}
                aria-current={playing ? "true" : undefined}
                aria-description={[disc !== undefined ? t("album.disc", { disc }) : "", away ? t("misc.notAvailableOffline") : ""].filter(Boolean).join(", ") || undefined}
                title={away ? t("misc.notAvailableOffline") : undefined}
                tabIndex={focused ? 0 : -1}
                data-index={vi.index}
                style={{ gridTemplateColumns: template, transform: `translateY(${top}px)`, height: vi.size - head, ...(swiped ? { translate: `${tracking ? swipe.offset : 0}px 0`, transition: tracking ? "none" : settle } : null) }}
                onFocus={(e) => { if (e.target !== e.currentTarget) return; if (vi.index !== focusIdx) setFocusIdx(vi.index); primer?.enter(primeKey(tr)); }}
                onBlur={(e) => { if (e.target === e.currentTarget) primer?.leave(primeKey(tr)); }}
                onClick={(e) => click(e, vi.index)}
                onDoubleClick={() => tr && onPlay(vi.index, tr)}
                onContextMenu={(e) => onContext(e, vi.index)}
                draggable={!!tr}
                onDragStart={tr ? (e) => {
                  if (dragFromControl(e)) { e.preventDefault(); return; }
                  const target = targetFor(vi.index);
                  const n = target.type === "tracks" ? target.data.tracks.length : target.type === "rows" ? selectionCount(selection) : 0;
                  if ((target.type !== "tracks" && target.type !== "rows") || !n) { e.preventDefault(); return; }
                  beginDrag(e, { target, label: n === 1 ? tr.title : undefined, count: n, origin: scope });
                  // Reordering moves the dragged row, or every row of the selection it is in (loaded or not).
                  const moving = n > 1 && isSelected(selection, tr.id, vi.index) ? allSelectedIndices(selection) : Promise.resolve([posAt(vi.index)]);
                  dragFrom.current = onReorder ? { index: vi.index, indices: moving } : undefined;
                } : undefined}
                onDragEnd={finishDrag}
                onDragOver={onReorder || onDropItems ? (e) => rowDragOver(e, vi.index) : undefined}
                onDrop={onReorder || onDropItems ? (e) => rowDrop(e, vi.index, vi.index) : undefined}
                data-testid="track-row"
                data-track-id={tr?.id}
              >
                {columns.map((c) => (
                  <Cell key={c} col={c} track={tr} index={vi.index} position={posAt(vi.index)} playing={playing} serverId={serverId} onPlay={onPlay} primer={primer} omitArtist={props.omitArtist} resume={props.resumeTrackId && tr?.id === props.resumeTrackId ? (props.resumeFraction ?? 0) : undefined} />
                ))}
              </div>
              </Fragment>
            );
          })}
        </div>
      </div>
    </div>
  );
}

function ResumeRing({ fraction }: { fraction: number }) {
  const r = 6;
  const c = 2 * Math.PI * r;
  const dash = Math.max(0, Math.min(1, fraction)) * c;
  return (
    <svg className="track-resume-ring" viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="8" cy="8" r={r} fill="none" stroke="var(--border)" strokeWidth="2" />
      <circle cx="8" cy="8" r={r} fill="none" stroke="var(--accent)" strokeWidth="2" strokeLinecap="round" strokeDasharray={`${dash} ${c}`} transform="rotate(-90 8 8)" />
    </svg>
  );
}

function Cell({ col, track, index, position, playing, serverId, onPlay, primer, omitArtist, resume }: { col: ColumnId; track: Track | undefined; index: number; position: number; playing: boolean; serverId: string; onPlay: (index: number, track: Track) => void; primer?: Primer; omitArtist?: string; resume?: number }) {
  const navigate = useApp((s) => s.navigate);
  const cls = COLUMNS[col].num ? "td num" : "td";
  // Controls inside rows are not Tab stops: the row is (roving), and its
  // actions are on the keyboard (Enter plays, 0–5 rate, Shift+F10 menu).
  if (!track) return <div className={cls} role="gridcell">{col === "title" ? <span className="faint">…</span> : ""}</div>;
  switch (col) {
    case "index":
    case "position":
      return (
        <div className={`${cls} index`} role="gridcell">
          {playing ? <><Icon name="play" size={12} filled style={{ color: "var(--accent-text)" }} /><span className="sr-only">{t("a11y.playingTrack")}</span></> : resume !== undefined ? <><ResumeRing fraction={resume} /><span className="sr-only">{col === "position" ? position + 1 : (track.trackNumber ?? position + 1)}</span></> : <span className="n">{col === "position" ? position + 1 : (track.trackNumber ?? position + 1)}</span>}
          {/* Pointer shortcut (Enter plays the focused row); resting on it primes the track. */}
          {!playing ? <button type="button" className="row-play" tabIndex={-1} aria-label={t("a11y.playItem", { title: track.title })} onClick={(e) => { e.stopPropagation(); onPlay(index, track); }} onDoubleClick={(e) => e.stopPropagation()} {...primer?.bind(primeKey(track))} data-testid="row-play"><Icon name="play" size={11} filled /></button> : null}
        </div>
      );
    case "art":
      return <div className="td" role="gridcell"><Artwork id={track.coverArt} size={64} className="art" dwell /></div>;
    case "title":
      return <div className={`${cls} title`} role="gridcell" title={track.title}>{track.title}{track.explicit ? <span className="badge" style={{ marginLeft: 6 }}><span aria-hidden="true">E</span><span className="sr-only">{t("a11y.explicit")}</span></span> : null}</div>;
    case "artist":
      if (omitArtist !== undefined && sameArtist(track.artist, omitArtist)) return <div className={`${cls} sub`} role="gridcell" />;
      return <div className={`${cls} sub`} role="gridcell"><a href="#" tabIndex={-1} onClick={(e) => { e.preventDefault(); e.stopPropagation(); if (track.artistId) navigate({ view: "artist", id: track.artistId }); }} style={{ color: "inherit", textDecoration: "none" }}>{track.artist ?? t("misc.unknownArtist")}</a></div>;
    case "album":
      return <div className={`${cls} sub`} role="gridcell"><a href="#" tabIndex={-1} onClick={(e) => { e.preventDefault(); e.stopPropagation(); if (track.albumId) navigate({ view: "album", id: track.albumId }); }} style={{ color: "inherit", textDecoration: "none" }}>{track.album ?? t("misc.unknownAlbum")}</a></div>;
    case "duration":
      return <div className={cls} role="gridcell">{fmtTime(track.durationMs)}</div>;
    case "year":
      return <div className={cls} role="gridcell">{track.year ?? ""}</div>;
    case "genre":
      return <div className={`${cls} sub`} role="gridcell">{track.genre ?? ""}</div>;
    case "rating":
      // Quiet: shown on the row's hover, selection or focus, unless it holds a rating.
      return <div className={`td quiet${track.rating ? " set" : ""}`} role="gridcell"><Stars value={track.rating} tabbable={false} label={t("a11y.ratingOf", { title: track.title })} onChange={(r) => bridge().dispatch({ type: "setRating", data: { targets: [ratingTarget(track)], rating: r } })} /></div>;
    case "love":
      return <div className={`td quiet${track.loved ? " set" : ""}`} role="gridcell"><Heart on={track.loved} size={13} tabbable={false} onToggle={() => bridge().dispatch({ type: "setLoved", data: { targets: [ratingTarget(track)], loved: !track.loved } })} /></div>;
    case "plays":
      return <div className={cls} role="gridcell">{track.playCount || ""}</div>;
    case "added":
      return <div className={`${cls} sub`} role="gridcell">{fmtDate(track.created)}</div>;
    case "bpm":
      return <div className={cls} role="gridcell">{track.sonic?.bpm ? Math.round(track.sonic.bpm) : ""}</div>;
    case "offline":
      return <div className="td" role="gridcell"><OfflineBadge state={track.offline} size={12} /></div>;
  }
  void serverId;
  return null;
}

/** Hook to keep a paged window of tracks loaded for the virtualiser. */
export function usePagedTracks(fetchPage: ((offset: number, limit: number) => Promise<{ items: Track[]; total: number }>) | null, deps: unknown[], library?: LibraryDeps, pageSize = 200) {
  const [rows, setRows] = useState<(Track | undefined)[]>([]);
  const [total, setTotal] = useState(0);
  // Whether this list's first answer is in (until then `total` 0 is "not known yet", not "empty").
  const [loaded, setLoaded] = useState(false);
  const loading = useRef(new Set<number>());
  const generation = useRef(0);
  const pages = useRef(new Map<number, Track[]>());
  const around = useRef(0);
  // Refetched when a library change touches what the list reads (`library`, anything by default).
  const libraryVersion = useLibraryVersion(library, () => settledIds(loading.current.size > 0, () => [...pages.current.values()].flatMap((p) => p.map((t) => t.id))));
  const load = useCallback((page: number) => {
    if (!fetchPage || loading.current.has(page) || pages.current.has(page)) return;
    loading.current.add(page);
    const gen = generation.current;
    void fetchPage(page * pageSize, pageSize)
      .then((res) => {
        if (gen !== generation.current) return;
        pages.current.set(page, res.items);
        evictPages(pages.current, around.current);
        setTotal(res.total);
        setLoaded(true);
        setRows(materializePages(pages.current, res.total, pageSize));
      })
      .catch(() => {
        // A failed first answer still settles the list (it shows as empty rather than loading forever).
        if (gen === generation.current) setLoaded(true);
      })
      .finally(() => {
        // A page from before a reload must not mark the reload's request for it done.
        if (gen === generation.current) loading.current.delete(page);
      });
  }, [fetchPage, pageSize]);
  // A new list (deps) starts empty; a library refresh keeps the rows on screen
  // and reloads the pages that were loaded, so nothing flashes or loses focus.
  const depsKey = JSON.stringify(deps);
  const lastDeps = useRef<string | undefined>(undefined);
  useEffect(() => {
    generation.current += 1;
    loading.current.clear();
    const changed = lastDeps.current !== depsKey;
    lastDeps.current = depsKey;
    if (changed) {
      pages.current = new Map();
      around.current = 0;
      setRows([]);
      setTotal(0);
      setLoaded(false);
      load(0);
      return;
    }
    const keep = [...pages.current.keys()];
    pages.current = new Map();
    for (const p of keep.length ? keep : [0]) load(p);
  }, [depsKey, libraryVersion]);
  const onNeedRange = useCallback((start: number, end: number) => {
    around.current = Math.floor(((start + end) / 2) / pageSize);
    for (let p = Math.floor(start / pageSize); p <= Math.floor(end / pageSize); p++) {
      if (!pages.current.has(p)) load(p);
    }
  }, [load, pageSize]);
  return { rows, total, loaded, onNeedRange, reload: () => { generation.current += 1; loading.current.clear(); pages.current = new Map(); load(0); } };
}
