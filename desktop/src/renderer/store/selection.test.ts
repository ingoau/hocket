import { describe, expect, it } from "vitest";
import { EMPTY_SELECTION, explicitIds, hasRanges, isSelected, navigate, rowSelection, relocateAnchor, selectAll, selectOnly, selectRange, selectRangeAt, selectionCount, toggle, typeAhead } from "./selection";

const order = ["a", "b", "c", "d", "e"];

describe("selection model", () => {
  it("selects one, toggles and ranges", () => {
    let s = selectOnly("b");
    expect(isSelected(s, "b")).toBe(true);
    s = toggle(s, "d");
    expect(selectionCount(s)).toBe(2);
    s = selectRange(s, "e", order, false);
    expect([...s.ids]).toEqual(["d", "e"]);
    s = selectRange(selectOnly("d"), "a", order, false);
    expect([...s.ids].sort()).toEqual(["a", "b", "c", "d"]);
  });

  it("select-all is a predicate with exclusions, never materialised", () => {
    let s = selectAll(50_000);
    expect(selectionCount(s)).toBe(50_000);
    expect(isSelected(s, "zzz")).toBe(true);
    expect(explicitIds(s)).toBeUndefined();
    s = toggle(s, "zzz");
    expect(isSelected(s, "zzz")).toBe(false);
    expect(selectionCount(s)).toBe(49_999);
    expect(explicitIds(EMPTY_SELECTION)).toEqual([]);
  });

  it("navigates with arrows, home/end and pages", () => {
    expect(navigate("ArrowDown", 0, 10, 5)).toBe(1);
    expect(navigate("ArrowUp", 0, 10, 5)).toBe(0);
    expect(navigate("End", 0, 10, 5)).toBe(9);
    expect(navigate("PageDown", 7, 10, 5)).toBe(9);
    expect(navigate("PageUp", 7, 10, 5)).toBe(2);
    expect(navigate("x", 7, 10, 5)).toBeUndefined();
    expect(navigate("ArrowDown", 0, 0, 5)).toBeUndefined();
  });

  it("type-ahead wraps and is case-insensitive", () => {
    const labels = ["Alpha", "beta", "Gamma", "banana"];
    expect(typeAhead("b", labels, 0)).toBe(1);
    expect(typeAhead("b", labels, 1)).toBe(3);
    expect(typeAhead("b", labels, 3)).toBe(1);
    expect(typeAhead("zz", labels, 0)).toBeUndefined();
  });

  it("keeps a shift-click range by row index, across rows that aren't loaded", () => {
    // The anchor at row 3, then a click at row 5000 (rows in between were never loaded).
    let s = selectRangeAt(selectOnly("a", 3), "z", 5000, false);
    expect(hasRanges(s)).toBe(true);
    expect(isSelected(s, "anything", 2500)).toBe(true);
    expect(isSelected(s, "a", 3)).toBe(true);
    expect(isSelected(s, "b", 5001)).toBe(false);
    expect(selectionCount(s)).toBe(4998);
    // Explicit ids can't stand for it: the core resolves the rows from the list.
    expect(explicitIds(s)).toBeUndefined();
    expect(rowSelection(s)).toEqual({ all: false, ranges: [{ start: 3, end: 5001 }], include: [], exclude: [] });
    // Ctrl+click inside the range takes a row out; outside it adds one.
    s = toggle(s, "m", 100);
    expect(isSelected(s, "m", 100)).toBe(false);
    s = toggle(s, "x", 9000);
    expect(isSelected(s, "x", 9000)).toBe(true);
    expect(selectionCount(s)).toBe(4998);
    expect(rowSelection(s)).toEqual({ all: false, ranges: [{ start: 3, end: 5001 }], include: ["x"], exclude: ["m"] });
    // The Ctrl+click moved the anchor (row 9000); a shift-click from it replaces the range.
    s = selectRangeAt(s, "q", 1, false);
    expect(rowSelection(s).ranges).toEqual([{ start: 1, end: 9001 }]);
    expect(selectionCount(s)).toBe(9000);
    // Ctrl+Shift adds a range.
    s = selectRangeAt({ ...s, anchorIndex: 1 }, "q", 9, false);
    expect(selectionCount(s)).toBe(9);
    s = selectRangeAt({ ...s, anchorIndex: 20 }, "r", 24, true);
    expect(rowSelection(s).ranges).toEqual([{ start: 1, end: 10 }, { start: 20, end: 25 }]);
    expect(selectionCount(s)).toBe(14);
    // Overlapping ranges count once: rows 1 to 24.
    s = selectRangeAt({ ...s, anchorIndex: 8 }, "r", 22, true);
    expect(selectionCount(s)).toBe(24);
  });

  it("counts picks and ranges once, as the core resolves them", () => {
    // Click row 1, Ctrl-click row 2, Ctrl+Shift-click row 6: rows 1 to 6.
    let s = toggle(selectOnly("r1", 1), "r2", 2);
    s = selectRangeAt(s, "r6", 6, true);
    const shown = (sel: typeof s) => [1, 2, 3, 4, 5, 6, 7].filter((i) => isSelected(sel, `r${i}`, i));
    expect(shown(s)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(selectionCount(s)).toBe(6);
    // The pick the range covers is part of it now, not a second count.
    expect(rowSelection(s)).toEqual({ all: false, ranges: [{ start: 2, end: 7 }], include: ["r1"], exclude: [] });
    // Ctrl-click row 2 again takes it out, here and for the core (exclude wins over include).
    s = toggle(s, "r2", 2);
    expect(shown(s)).toEqual([1, 3, 4, 5, 6]);
    expect(selectionCount(s)).toBe(5);
    expect(rowSelection(s)).toEqual({ all: false, ranges: [{ start: 2, end: 7 }], include: ["r1"], exclude: ["r2"] });
    // And back in.
    s = toggle(s, "r2", 2);
    expect(shown(s)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(selectionCount(s)).toBe(6);
    // A row taken out of one range is back in when a new additive range covers it.
    s = toggle(s, "r4", 4);
    expect(selectionCount(s)).toBe(5);
    s = selectRangeAt({ ...s, anchorIndex: 3 }, "r5", 5, true);
    expect(shown(s)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(selectionCount(s)).toBe(6);
    expect(rowSelection(s).exclude).toEqual([]);
  });

  it("sends select all as every row but the ones taken out", () => {
    const all = toggle(selectAll(100), "b");
    expect(rowSelection(all)).toEqual({ all: true, exclude: ["b"] });
    expect(isSelected(all, "b", 5)).toBe(false);
  });
});

describe("a pick whose row was forgotten (the list changed under it)", () => {
  it("is found again by id before a range starts from it", () => {
    const stale = { ...selectOnly("x", 50), anchorIndex: undefined, at: undefined };
    const sel = selectRangeAt(relocateAnchor(stale, (id) => (id === "x" ? 3 : -1)), "y", 6, false);
    expect(sel.ranges).toEqual([[3, 6]]);
    expect(sel.anchor).toBe("x");
  });
  it("starts the range at the clicked row when it can't be found", () => {
    const stale = { ...selectOnly("x", 50), anchorIndex: undefined, at: undefined };
    const sel = selectRangeAt(relocateAnchor(stale, () => -1), "y", 6, false);
    expect(sel.ranges).toEqual([[6, 6]]);
    expect(sel.anchor).toBe("y");
  });
});
