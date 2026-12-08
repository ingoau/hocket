import { describe, expect, it } from "vitest";
import { activeFilters, filterNode, parseSongFilter, withoutFilter } from "./song-filter";

describe("the Songs list's quick filters", () => {
  it("is no filter when nothing is chosen", () => {
    expect(filterNode({})).toBeUndefined();
    expect(filterNode({}, "  ")).toBeUndefined();
  });
  it("is the one rule when one part is on", () => {
    expect(filterNode({ loved: true })).toEqual({ type: "rule", data: { field: "loved", op: "isTrue", value: { type: "bool", data: true } } });
  });
  it("needs every part, a year range either side open, a minimum rating, and the find text in title, artist or album", () => {
    const node = filterNode({ downloaded: true, genre: "Rock", yearFrom: 1990, rating: 4 }, "love");
    expect(node?.type).toBe("all");
    const parts = node?.type === "all" ? node.data : [];
    expect(parts).toContainEqual({ type: "rule", data: { field: "genre", op: "is", value: { type: "text", data: "Rock" } } });
    expect(parts).toContainEqual({ type: "rule", data: { field: "year", op: "inTheRange", value: { type: "range", data: { low: 1990, high: 9999 } } } });
    expect(parts).toContainEqual({ type: "rule", data: { field: "rating", op: "inTheRange", value: { type: "range", data: { low: 4, high: 5 } } } });
    expect(parts.at(-1)).toMatchObject({ type: "any" });
    expect(parts).toHaveLength(5);
  });
  it("names each active part for its chip, and removes one", () => {
    const f = { loved: true, yearFrom: 1990, yearTo: 1999, rating: 3 };
    expect(activeFilters(f).map((c) => c.key)).toEqual(["loved", "year", "rating"]);
    expect(activeFilters(f).find((c) => c.key === "year")?.label).toContain("1990–1999");
    expect(withoutFilter(f, "year")).toEqual({ loved: true, rating: 3 });
  });
  it("reads back only sane stored parts", () => {
    expect(parseSongFilter({ loved: true, downloaded: "yes", genre: "", yearFrom: 1990.5, yearTo: 2000, rating: 9 })).toEqual({ loved: true, yearTo: 2000 });
    expect(parseSongFilter(null)).toEqual({});
  });
});
