import { describe, expect, it } from "vitest";
import type { Track } from "@core/api";
import { sortedPositions } from "./track-sort";

const tr = (title: string, extra: Partial<Track> = {}) => ({ id: title, title, rating: 0, playCount: 0, durationMs: 0, ...extra }) as Track;

describe("a list's view sort", () => {
  const list = [tr("b", { year: 2001, rating: 3 }), tr("a", { year: 1999 }), tr("C", { rating: 5 }), tr("a2", { year: 1999 })];
  it("is the list's own order by default (reversed when descending)", () => {
    expect(sortedPositions(list, "default", false)).toEqual([0, 1, 2, 3]);
    expect(sortedPositions(list, "default", true)).toEqual([3, 2, 1, 0]);
  });
  it("sorts text without case and numbers by value, ties in list order", () => {
    expect(sortedPositions(list, "title", false)).toEqual([1, 3, 0, 2]);
    expect(sortedPositions(list, "year", false)).toEqual([1, 3, 0, 2]);
    expect(sortedPositions(list, "year", true)).toEqual([0, 1, 3, 2]);
  });
  it("puts rows without the key last either way", () => {
    expect(sortedPositions(list, "rating", true)).toEqual([2, 0, 1, 3]);
    expect(sortedPositions(list, "rating", false)).toEqual([0, 2, 1, 3]);
  });
});
