// The view sort of a track list the core hands over whole (an album's songs, a playlist's, search results): a
// column header click orders the rows here, without changing the list itself. "default" is the
// list's own order (track numbers, playlist positions). Remembered per list kind, device-local.
import type { SortOrder, Track } from "@core/api";
import { loadLocal, saveLocal } from "./local-settings";
import type { ListSort } from "./list-sort";

export type ViewSortKind = "album" | "playlist" | "search";

export const DEFAULT_VIEW_SORT: ListSort = { sort: "default", descending: false };

/** The orders a header can choose in a list sorted here. */
const SORTABLE: readonly SortOrder[] = ["default", "title", "artist", "album", "year", "dateAdded", "rating", "playCount", "duration", "bpm"];

export function loadViewSort(kind: ViewSortKind): ListSort {
  const raw = loadLocal<unknown>(`viewSort.${kind}`, undefined);
  if (!raw || typeof raw !== "object") return { ...DEFAULT_VIEW_SORT };
  const o = raw as Record<string, unknown>;
  const sort = typeof o.sort === "string" && (SORTABLE as readonly string[]).includes(o.sort) ? o.sort : "default";
  return { sort, descending: typeof o.descending === "boolean" ? o.descending : false };
}

export function saveViewSort(kind: ViewSortKind, value: ListSort): void {
  saveLocal(`viewSort.${kind}`, { sort: value.sort, descending: value.descending });
}

export function isDefaultSort(v: ListSort): boolean {
  return v.sort === "default" && !v.descending;
}

function key(t: Track, sort: string): string | number | undefined {
  switch (sort) {
    case "title": return t.title;
    case "artist": return t.artist ?? undefined;
    case "album": return t.album ?? undefined;
    case "year": return t.year ?? undefined;
    case "dateAdded": return t.created || undefined;
    case "rating": return t.rating || undefined;
    case "playCount": return t.playCount || undefined;
    case "duration": return t.durationMs || undefined;
    case "bpm": return t.sonic?.bpm || undefined;
    default: return undefined;
  }
}

const collator = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });

/**
 * The positions (indices into `tracks`) in `sort` order: rows without the key last either way, ties
 * in the list's own order. "default" is the list's order (reversed when descending).
 */
export function sortedPositions(tracks: readonly (Track | undefined)[], sort: string, descending: boolean): number[] {
  const at = tracks.map((_, i) => i);
  if (sort === "default") return descending ? at.reverse() : at;
  const dir = descending ? -1 : 1;
  const keys = tracks.map((t) => (t ? key(t, sort) : undefined));
  return at.sort((a, b) => {
    const ka = keys[a];
    const kb = keys[b];
    if (ka === undefined || kb === undefined) return ka === kb ? a - b : ka === undefined ? 1 : -1;
    const c = typeof ka === "number" && typeof kb === "number" ? ka - kb : collator.compare(String(ka), String(kb));
    return dir * c || a - b;
  });
}
