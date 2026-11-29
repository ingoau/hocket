import { describe, expect, it } from "vitest";
import type { SearchResults } from "@core/api";
import { BOX_LIMIT, boxBatchComplete } from "./search-handoff";

const batch = (n: number, serverAnswered?: boolean): SearchResults => ({
  requestId: "r",
  query: "q",
  tracks: Array.from({ length: n }, (_, i) => ({ id: `t${i}` }) as SearchResults["tracks"][number]),
  albums: [],
  artists: [],
  playlists: [],
  fromServer: true,
  lyrics: [],
  serverAnswered,
});

describe("the search box's server batch on the search page", () => {
  it("is the whole answer only when the servers answered with less than a box's worth", () => {
    expect(boxBatchComplete(batch(2, true))).toBe(true);
    expect(boxBatchComplete(batch(BOX_LIMIT, true))).toBe(false);
  });

  it("is no answer when the servers were not asked or failed", () => {
    expect(boxBatchComplete(batch(0, false))).toBe(false);
    expect(boxBatchComplete(batch(0))).toBe(false);
  });
});
