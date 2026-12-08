// A track table's columns as the user set them, per view (Songs, an album, a playlist…): which are
// shown and in what order, and the widths of those dragged to a size. Device-local (localStorage),
// like the list sorts (lib/list-sort.ts). The table drops columns that don't fit a narrow window on
// top of this (TrackTable `fitColumns`); that never changes what is saved.
import { loadLocal, saveLocal } from "./local-settings";

export type ColumnId = "index" | "position" | "art" | "title" | "artist" | "album" | "duration" | "year" | "genre" | "rating" | "love" | "plays" | "added" | "bpm" | "offline";

export interface ColumnLayout {
  /** The shown columns, in order (the title always among them). */
  columns: ColumnId[];
  /** Widths (px) of the columns dragged to a size; the rest keep their own. */
  widths: Partial<Record<ColumnId, number>>;
}

/** The narrowest a column can be dragged to, and the widest. */
export const MIN_COLUMN_W = 28;
export const MAX_COLUMN_W = 800;

const storageKey = (view: string) => `tableColumns.${view}`;

/**
 * A stored layout for a table that offers `available` columns: the stored columns it still offers
 * (once each, the title added back if missing), and their sane widths; undefined when there is
 * nothing usable (the view's own columns then).
 */
export function parseColumns(raw: unknown, available: readonly ColumnId[]): ColumnLayout | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const o = raw as Record<string, unknown>;
  if (!Array.isArray(o.columns)) return undefined;
  const offered = new Set(available);
  const columns: ColumnId[] = [];
  for (const c of o.columns) if (typeof c === "string" && offered.has(c as ColumnId) && !columns.includes(c as ColumnId)) columns.push(c as ColumnId);
  if (!columns.length) return undefined;
  if (!columns.includes("title") && offered.has("title")) columns.splice(Math.min(1, columns.length), 0, "title");
  const widths: Partial<Record<ColumnId, number>> = {};
  if (o.widths && typeof o.widths === "object") {
    for (const [k, v] of Object.entries(o.widths as Record<string, unknown>)) {
      if (offered.has(k as ColumnId) && typeof v === "number" && Number.isFinite(v)) widths[k as ColumnId] = clampWidth(v);
    }
  }
  return { columns, widths };
}

/** The layout saved for `view`, if the user changed its columns. */
export function loadColumns(view: string, available: readonly ColumnId[]): ColumnLayout | undefined {
  return parseColumns(loadLocal<unknown>(storageKey(view), undefined), available);
}

/** Saves a view's layout; `undefined` forgets it (the view's own columns again). */
export function saveColumns(view: string, layout: ColumnLayout | undefined): void {
  saveLocal(storageKey(view), layout ?? null);
}

export function clampWidth(px: number): number {
  return Math.round(Math.min(MAX_COLUMN_W, Math.max(MIN_COLUMN_W, px)));
}

/**
 * Shows or hides a column (never the title). A column shown again goes back where it sits in
 * `available` order: after the nearest shown column that comes before it there.
 */
export function toggleColumn(layout: ColumnLayout, id: ColumnId, available: readonly ColumnId[]): ColumnLayout {
  if (layout.columns.includes(id)) {
    if (id === "title") return layout;
    return { ...layout, columns: layout.columns.filter((c) => c !== id) };
  }
  const before = available.slice(0, Math.max(0, available.indexOf(id))).reverse().find((c) => layout.columns.includes(c));
  const at = before ? layout.columns.indexOf(before) + 1 : 0;
  const columns = [...layout.columns];
  columns.splice(at, 0, id);
  return { ...layout, columns };
}

/** Moves a shown column to `to` (its index once moved), clamped to the row. */
export function moveColumn(layout: ColumnLayout, id: ColumnId, to: number): ColumnLayout {
  const from = layout.columns.indexOf(id);
  if (from < 0) return layout;
  const rest = layout.columns.filter((c) => c !== id);
  const at = Math.max(0, Math.min(rest.length, to));
  if (at === from) return layout;
  rest.splice(at, 0, id);
  return { ...layout, columns: rest };
}

/** Sets a column's width (px), or gives it back its own width with `undefined`. */
export function resizeColumn(layout: ColumnLayout, id: ColumnId, px: number | undefined): ColumnLayout {
  const widths = { ...layout.widths };
  if (px === undefined) delete widths[id];
  else widths[id] = clampWidth(px);
  return { ...layout, widths };
}

/**
 * Where a header dragged to `x` lands: the index it takes among the columns once moved, given each
 * shown column's left and right edge (`edges`, in order) and the dragged column's index `from`.
 */
export function dropIndex(edges: readonly { left: number; right: number }[], from: number, x: number): number {
  let at = 0;
  edges.forEach((e, i) => {
    if (x > (e.left + e.right) / 2) at = i + 1;
  });
  // Indices past the dragged column shift down by one once it leaves its place.
  return at > from ? at - 1 : at;
}
