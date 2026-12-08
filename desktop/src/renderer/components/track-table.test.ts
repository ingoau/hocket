import { describe, expect, it } from "vitest";
import type { Track } from "@core/api";
import { discStarts, fitColumns, type ColumnId } from "./TrackTable";

const SONGS: ColumnId[] = ["art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "bpm", "duration", "offline"];

describe("track table columns at narrow widths (200% zoom, small windows)", () => {
  it("keeps every column when there is room (or before the table is measured)", () => {
    expect(fitColumns(SONGS, 2000)).toEqual(SONGS);
    expect(fitColumns(SONGS, 0)).toEqual(SONGS);
  });

  it("drops the least important columns first and keeps the original order", () => {
    const mid = fitColumns(SONGS, 704);
    expect(mid).not.toContain("bpm");
    expect(mid).not.toContain("genre");
    expect(mid).toEqual(SONGS.filter((c) => mid.includes(c)));
    expect(mid).toEqual(expect.arrayContaining(["title", "artist", "album", "duration", "rating"]));
  });

  it("never drops the title, and keeps title, time and artist at a phone-sized width", () => {
    expect(fitColumns(SONGS, 330)).toEqual(expect.arrayContaining(["title", "duration", "artist"]));
    expect(fitColumns(SONGS, 10)).toEqual(["title"]);
  });

  it("fits: the kept columns' minimum widths never exceed the width", () => {
    const min: Record<string, number> = { art: 44, title: 140, artist: 100, album: 100, year: 52, genre: 70, rating: 92, love: 30, plays: 52, bpm: 52, duration: 56, offline: 28 };
    for (const w of [400, 500, 600, 704, 824, 900]) {
      const kept = fitColumns(SONGS, w);
      expect(kept.reduce((s, c) => s + (min[c] ?? 0), 34), `width ${w}`).toBeLessThanOrEqual(w);
    }
  });
});

describe("disc headings", () => {
  const disc = (n: number | undefined) => ({ id: String(n), discNumber: n }) as Track;
  it("marks where each disc starts when the songs span several", () => {
    expect([...discStarts([disc(1), disc(1), disc(2), disc(2), disc(3)])]).toEqual([[0, 1], [2, 2], [4, 3]]);
  });
  it("marks nothing for one disc or songs without a disc number, and skips rows still loading", () => {
    expect(discStarts([disc(1), disc(1)]).size).toBe(0);
    expect(discStarts([disc(undefined), disc(undefined)]).size).toBe(0);
    expect([...discStarts([disc(1), undefined, disc(2)])]).toEqual([[0, 1], [2, 2]]);
  });
});

describe("track table columns the user sized", () => {
  it("counts a dragged width as the column's whole width when fitting", () => {
    const cols: ColumnId[] = ["title", "artist", "album", "duration"];
    expect(fitColumns(cols, 500)).toEqual(cols);
    // A wide album column no longer fits beside the rest: the lowest priority goes first.
    expect(fitColumns(cols, 500, { album: 400 })).toEqual(["title", "artist", "duration"]);
  });
});
