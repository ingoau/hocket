import { describe, expect, it } from "vitest";
import { dropIndex, moveColumn, parseColumns, resizeColumn, toggleColumn, type ColumnId, type ColumnLayout } from "./table-columns";

const AVAILABLE: ColumnId[] = ["art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "duration"];
const layout = (columns: ColumnId[], widths: ColumnLayout["widths"] = {}): ColumnLayout => ({ columns, widths });

describe("a track table's saved columns", () => {
  it("keeps only columns the table still offers, once each, and the title always", () => {
    expect(parseColumns({ columns: ["album", "bogus", "album", "artist"], widths: { album: 120, nope: 3 } }, AVAILABLE)).toEqual({ columns: ["album", "title", "artist"], widths: { album: 120 } });
  });
  it("is nothing (the view's own columns) when there is nothing usable", () => {
    expect(parseColumns(null, AVAILABLE)).toBeUndefined();
    expect(parseColumns("x", AVAILABLE)).toBeUndefined();
    expect(parseColumns({ columns: ["bogus"] }, AVAILABLE)).toBeUndefined();
  });
  it("clamps stored widths", () => {
    expect(parseColumns({ columns: ["title"], widths: { title: 5, artist: 5000 } }, AVAILABLE)?.widths).toEqual({ title: 28, artist: 800 });
  });
});

describe("showing, hiding, moving and sizing columns", () => {
  it("hides a column, never the title", () => {
    expect(toggleColumn(layout(["art", "title", "album"]), "album", AVAILABLE).columns).toEqual(["art", "title"]);
    expect(toggleColumn(layout(["art", "title"]), "title", AVAILABLE).columns).toEqual(["art", "title"]);
  });
  it("shows a column again after the nearest shown one before it in the natural order", () => {
    expect(toggleColumn(layout(["art", "title", "duration"]), "year", AVAILABLE).columns).toEqual(["art", "title", "year", "duration"]);
    // Moved columns: it follows the one before it wherever that went.
    expect(toggleColumn(layout(["duration", "title", "album"]), "artist", AVAILABLE).columns).toEqual(["duration", "title", "artist", "album"]);
    expect(toggleColumn(layout(["title"]), "art", AVAILABLE).columns).toEqual(["art", "title"]);
  });
  it("moves a column to an index, clamped", () => {
    expect(moveColumn(layout(["art", "title", "album"]), "album", 0).columns).toEqual(["album", "art", "title"]);
    expect(moveColumn(layout(["art", "title", "album"]), "art", 9).columns).toEqual(["title", "album", "art"]);
  });
  it("sizes a column and gives it its own width back", () => {
    const sized = resizeColumn(layout(["title"]), "title", 333.4);
    expect(sized.widths).toEqual({ title: 333 });
    expect(resizeColumn(sized, "title", undefined).widths).toEqual({});
  });
  it("finds where a dragged header lands", () => {
    const edges = [{ left: 0, right: 100 }, { left: 100, right: 200 }, { left: 200, right: 300 }];
    expect(dropIndex(edges, 0, 260)).toBe(2);
    expect(dropIndex(edges, 0, 140)).toBe(0);
    expect(dropIndex(edges, 2, 10)).toBe(0);
    expect(dropIndex(edges, 2, 160)).toBe(2);
  });
});
