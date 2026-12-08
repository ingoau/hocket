// Selection model for virtualised lists: keyed by id, with an "all matching"
// predicate mode so Ctrl+A over 50,000 rows never materialises ids
// (design.md "Library and bulk edits → Lists"). A shift-click range is kept by row
// index, so it holds rows a paged list has let go of (or never loaded); the core
// resolves it from the list's query (`ActionTarget` `rows`).
import type { RowSelection } from "@core/api";

export interface Selection {
  /** Explicit ids when `all` is false (rows outside `ranges`); exclusions when `all` is true. */
  ids: ReadonlySet<string>;
  all: boolean;
  /** Count of the filtered list, for `all` mode. */
  total: number;
  anchor: string | undefined;
  focus: string | undefined;
  /** The anchor's row index, where the list knows it: a range reaches rows not loaded. */
  anchorIndex?: number;
  /** Row ranges (inclusive) selected by index, when `all` is false. */
  ranges?: readonly (readonly [number, number])[];
  /** Ids taken back out of `ranges` (a Ctrl+click inside a range). They win over everything else, as the core resolves rows. */
  excluded?: ReadonlySet<string>;
  /** The row index of each id in `ids` and `excluded`, where it is known: a new range takes picks it covers into itself. */
  at?: ReadonlyMap<string, number>;
}

export const EMPTY_SELECTION: Selection = { ids: new Set(), all: false, total: 0, anchor: undefined, focus: undefined };

function inRanges(sel: Selection, index: number | undefined): boolean {
  return index !== undefined && !!sel.ranges?.some(([lo, hi]) => lo <= index && index <= hi);
}

/**
 * Whether a row is selected; `index` is its row, for a selection that holds ranges. The same rule
 * the core resolves rows by (`RowSelection`): an excluded id is out, else a pick or a row in a range is in.
 */
export function isSelected(sel: Selection, id: string, index?: number): boolean {
  if (sel.all) return !sel.ids.has(id);
  if (sel.excluded?.has(id)) return false;
  return sel.ids.has(id) || inRanges(sel, index);
}

/** Whether the selection names rows by index (it can only be resolved from its list). */
export function hasRanges(sel: Selection): boolean {
  return !sel.all && !!sel.ranges?.length;
}

/** Rows the ranges cover (overlaps once). */
function rangeRows(ranges: readonly (readonly [number, number])[]): number {
  const sorted = [...ranges].sort((a, b) => a[0] - b[0]);
  let n = 0;
  let end = -1;
  for (const [lo, hi] of sorted) {
    if (hi <= end) continue;
    n += hi - Math.max(lo, end + 1) + 1;
    end = hi;
  }
  return n;
}

/** Picks are the rows outside the ranges and exclusions rows inside them (see `toggle`, `selectRangeAt`), so they add and take away exactly. */
export function selectionCount(sel: Selection): number {
  if (sel.all) return Math.max(0, sel.total - sel.ids.size);
  if (!sel.ranges?.length) return sel.ids.size;
  return Math.max(0, rangeRows(sel.ranges) - (sel.excluded?.size ?? 0)) + sel.ids.size;
}

export function selectOnly(id: string, index?: number): Selection {
  return { ids: new Set([id]), all: false, total: 0, anchor: id, focus: id, anchorIndex: index, at: index === undefined ? undefined : new Map([[id, index]]) };
}

/** Ctrl+click: in or out of the selection (out of a range by excluding it when its row is in one). */
export function toggle(sel: Selection, id: string, index?: number): Selection {
  if (sel.all) {
    const ids = new Set(sel.ids);
    if (ids.has(id)) ids.delete(id);
    else ids.add(id);
    return { ...sel, ids, anchor: id, focus: id, anchorIndex: index };
  }
  const row = index ?? sel.at?.get(id);
  const at = new Map(sel.at);
  if (row !== undefined) at.set(id, row);
  const ids = new Set(sel.ids);
  const excluded = new Set(sel.excluded);
  if (inRanges(sel, row)) {
    // A row a range covers: in or out by its exclusion (a pick of it would count twice).
    ids.delete(id);
    if (excluded.has(id)) excluded.delete(id);
    else excluded.add(id);
  } else if (ids.has(id)) {
    ids.delete(id);
  } else {
    excluded.delete(id);
    ids.add(id);
  }
  return { ...sel, ids, excluded, at, anchor: id, focus: id, anchorIndex: index };
}

/** Shift-click: select the contiguous range between anchor and `id` in `order`. */
export function selectRange(sel: Selection, id: string, order: readonly string[], additive: boolean): Selection {
  const anchor = sel.anchor ?? id;
  const a = order.indexOf(anchor);
  const b = order.indexOf(id);
  if (a < 0 || b < 0) return selectOnly(id);
  const [lo, hi] = a < b ? [a, b] : [b, a];
  const ids = additive && !sel.all ? new Set(sel.ids) : new Set<string>();
  for (let i = lo; i <= hi; i++) ids.add(order[i] as string);
  return { ids, all: false, total: sel.total, anchor, focus: id, anchorIndex: sel.anchorIndex };
}

/**
 * Shift-click in a paged list: the rows between the anchor's row and `index`, by index, so rows
 * scrolled out of memory (or never loaded) are in it too. `additive` (Ctrl+Shift) keeps what was
 * selected: picks and exclusions the new range covers become part of it (selected).
 */
/** [sel] with its anchor's row found again by [indexOf] when the list forgot it (a sort or length change). */
export function relocateAnchor(sel: Selection, indexOf: (id: string) => number): Selection {
  if (sel.anchorIndex !== undefined || !sel.anchor) return sel;
  const i = indexOf(sel.anchor);
  return i < 0 ? sel : { ...sel, anchorIndex: i };
}

export function selectRangeAt(sel: Selection, id: string, index: number, additive: boolean): Selection {
  const from = sel.anchorIndex ?? index;
  const range = [Math.min(from, index), Math.max(from, index)] as const;
  const keep = additive && !sel.all;
  const covered = (x: string) => {
    const i = sel.at?.get(x);
    return i !== undefined && range[0] <= i && i <= range[1];
  };
  return {
    ids: keep ? new Set([...sel.ids].filter((x) => !covered(x))) : new Set(),
    all: false,
    total: sel.total,
    // An anchor whose row isn't known (forgotten when the list changed) can't start a range: this row does.
    anchor: sel.anchorIndex === undefined ? id : (sel.anchor ?? id),
    anchorIndex: from,
    focus: id,
    ranges: keep ? [...(sel.ranges ?? []), range] : [range],
    excluded: keep ? new Set([...(sel.excluded ?? [])].filter((x) => !covered(x))) : new Set(),
    at: keep ? sel.at : undefined,
  };
}

/** The selection as the core's rows of its list (select all, ranges, picks). */
export function rowSelection(sel: Selection): RowSelection {
  if (sel.all) return { all: true, exclude: [...sel.ids] };
  return {
    all: false,
    ranges: (sel.ranges ?? []).map(([lo, hi]) => ({ start: lo, end: hi + 1 })),
    include: [...sel.ids],
    exclude: [...(sel.excluded ?? [])],
  };
}

export function selectAll(total: number): Selection {
  return { ids: new Set(), all: true, total, anchor: undefined, focus: undefined };
}

export function clearSelection(): Selection {
  return EMPTY_SELECTION;
}

/** Materialise ids for a command when not in `all` mode. Returns undefined in `all` mode (or with ranges). */
export function explicitIds(sel: Selection): string[] | undefined {
  return sel.all || hasRanges(sel) ? undefined : [...sel.ids];
}

/** Keyboard navigation over a list: returns the new focus index. */
export function navigate(key: string, focusIndex: number, count: number, pageSize: number): number | undefined {
  if (count === 0) return undefined;
  switch (key) {
    case "ArrowDown":
      return Math.min(count - 1, focusIndex + 1);
    case "ArrowUp":
      return Math.max(0, focusIndex - 1);
    case "Home":
      return 0;
    case "End":
      return count - 1;
    case "PageDown":
      return Math.min(count - 1, focusIndex + pageSize);
    case "PageUp":
      return Math.max(0, focusIndex - pageSize);
    default:
      return undefined;
  }
}

/** Type-ahead: find the next index whose label starts with the buffer, wrapping. */
export function typeAhead(buffer: string, labels: readonly string[], from: number): number | undefined {
  const b = buffer.toLowerCase();
  if (!b) return undefined;
  const n = labels.length;
  for (let i = 1; i <= n; i++) {
    const idx = (from + i) % n;
    if ((labels[idx] ?? "").toLowerCase().startsWith(b)) return idx;
  }
  return undefined;
}
