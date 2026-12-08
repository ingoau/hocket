import { describe, expect, it } from "vitest";
import { leadRows } from "./AlbumGrid";
import { selectAll, selectOnly, selectRangeAt } from "../store/selection";

const items = [{ id: "p1", title: "" }, { id: "p2", title: "" }, { id: "a", title: "" }, { id: "b", title: "" }];

describe("a grid with its pins first", () => {
  it("names a range over the pins by id and the rest by row, moved back past the pins", () => {
    const sel = selectRangeAt(selectOnly("p2", 1), "b", 3, false);
    expect(leadRows(sel, 2, items)).toMatchObject({ all: false, ranges: [{ start: 0, end: 2 }], include: ["p2"] });
  });
  it("leaves a range wholly in the pins with no rows of the list", () => {
    const sel = selectRangeAt(selectOnly("p1", 0), "p2", 1, false);
    expect(leadRows(sel, 2, items)).toMatchObject({ ranges: [], include: ["p1", "p2"] });
  });
  it("is the whole list for select all", () => {
    expect(leadRows(selectAll(4), 2, items)).toEqual({ all: true, exclude: [] });
  });
});
