// The Songs list's quick filters (the list toolbar's Filter: Loved, Downloaded, Genre, a year range,
// a minimum rating) and its find-in-list text, as the core's track filter (`FilterNode`, what
// `Query::Tracks` and the list's `ListSource` take). Remembered per view, device-local; the find
// text isn't.
import type { FilterNode, FilterRule } from "@core/api";
import { t } from "@shared/strings";
import { loadLocal, saveLocal } from "./local-settings";

export interface SongFilter {
  loved?: boolean;
  downloaded?: boolean;
  genre?: string;
  yearFrom?: number;
  yearTo?: number;
  /** At least this many stars (1–5). */
  rating?: number;
}

export type SongFilterKey = "loved" | "downloaded" | "genre" | "year" | "rating";

export const NO_FILTER: SongFilter = {};

const rule = (r: FilterRule): FilterNode => ({ type: "rule", data: r });

const year = (v: unknown): number | undefined => (typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 9999 ? v : undefined);

/** The filter as the core's: every chosen part must hold, and the find text in the title, artist or album. */
export function filterNode(f: SongFilter, find = ""): FilterNode | undefined {
  const parts: FilterNode[] = [];
  if (f.loved) parts.push(rule({ field: "loved", op: "isTrue", value: { type: "bool", data: true } }));
  if (f.downloaded) parts.push(rule({ field: "downloaded", op: "isTrue", value: { type: "bool", data: true } }));
  if (f.genre) parts.push(rule({ field: "genre", op: "is", value: { type: "text", data: f.genre } }));
  if (f.yearFrom !== undefined || f.yearTo !== undefined) {
    const low = f.yearFrom ?? 0;
    const high = f.yearTo ?? 9999;
    parts.push(rule({ field: "year", op: "inTheRange", value: { type: "range", data: { low: Math.min(low, high), high: Math.max(low, high) } } }));
  }
  if (f.rating) parts.push(rule({ field: "rating", op: "inTheRange", value: { type: "range", data: { low: f.rating, high: 5 } } }));
  const text = find.trim();
  if (text) {
    parts.push({ type: "any", data: (["title", "artist", "album"] as const).map((field) => rule({ field, op: "contains", value: { type: "text", data: text } })) });
  }
  if (!parts.length) return undefined;
  return parts.length === 1 ? parts[0] : { type: "all", data: parts };
}

/** The filter's parts that are on, in the toolbar's order, each with its chip's text. */
export function activeFilters(f: SongFilter): { key: SongFilterKey; label: string }[] {
  const out: { key: SongFilterKey; label: string }[] = [];
  if (f.loved) out.push({ key: "loved", label: t("songfilter.loved") });
  if (f.downloaded) out.push({ key: "downloaded", label: t("songfilter.downloaded") });
  if (f.genre) out.push({ key: "genre", label: f.genre });
  if (f.yearFrom !== undefined || f.yearTo !== undefined) {
    const range = f.yearFrom !== undefined && f.yearTo !== undefined ? (f.yearFrom === f.yearTo ? `${f.yearFrom}` : `${f.yearFrom}–${f.yearTo}`) : f.yearFrom !== undefined ? `${f.yearFrom}–` : `–${f.yearTo}`;
    out.push({ key: "year", label: t("songfilter.yearChip", { range }) });
  }
  if (f.rating) out.push({ key: "rating", label: t("songfilter.ratingAtLeast", { n: f.rating }) });
  return out;
}

/** The filter without one part. */
export function withoutFilter(f: SongFilter, key: SongFilterKey): SongFilter {
  const next = { ...f };
  if (key === "year") {
    delete next.yearFrom;
    delete next.yearTo;
  } else delete next[key];
  return next;
}

/** A stored filter, its sane parts only. */
export function parseSongFilter(raw: unknown): SongFilter {
  if (!raw || typeof raw !== "object") return NO_FILTER;
  const o = raw as Record<string, unknown>;
  const f: SongFilter = {};
  if (o.loved === true) f.loved = true;
  if (o.downloaded === true) f.downloaded = true;
  if (typeof o.genre === "string" && o.genre) f.genre = o.genre;
  if (year(o.yearFrom) !== undefined) f.yearFrom = year(o.yearFrom);
  if (year(o.yearTo) !== undefined) f.yearTo = year(o.yearTo);
  if (typeof o.rating === "number" && Number.isInteger(o.rating) && o.rating >= 1 && o.rating <= 5) f.rating = o.rating;
  return f;
}

export function loadSongFilter(view: string): SongFilter {
  return parseSongFilter(loadLocal<unknown>(`listFilter.${view}`, undefined));
}

export function saveSongFilter(view: string, f: SongFilter): void {
  saveLocal(`listFilter.${view}`, f);
}
