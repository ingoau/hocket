import { describe, expect, it } from "vitest";
import type { PublicShare } from "@core/api";
import { expiryLabel, extendedExpiry, shareContents, shareName, splitShares, visitsLabel } from "./shares";

const DAY = 86_400_000;
const NOW = Date.UTC(2026, 11, 13, 12);
const share = (over: Partial<PublicShare> = {}): PublicShare => ({
  id: "sh1", url: "https://music.example/share/sh1", description: "", contents: "song", title: "One", artist: "X", songCount: 1, visitCount: 0, ...over,
});

describe("shares", () => {
  it("names a link by its description, else by what it plays", () => {
    expect(shareName(share())).toBe("One – X");
    expect(shareName(share({ description: "For Sam" }))).toBe("For Sam");
    expect(shareContents(share({ contents: "album", title: "Album", songCount: 9 }))).toBe("Album – X");
    expect(shareContents(share({ contents: "songs", songCount: 4 }))).toBe("One and 3 more");
    expect(shareContents(share({ contents: "songs", title: "", songCount: 0 }))).toBe("Nothing left to play");
  });

  it("says when a link expires", () => {
    expect(expiryLabel(share(), NOW)).toBe("Never expires");
    expect(expiryLabel(share({ expires: NOW + 2 * 3_600_000 }), NOW)).toBe("Expires today");
    expect(expiryLabel(share({ expires: NOW + 5 * DAY }), NOW)).toBe("Expires in 5 days");
    expect(expiryLabel(share({ expires: NOW + 90 * DAY }), NOW)).toMatch(/^Expires /);
    expect(expiryLabel(share({ expires: NOW - DAY }), NOW)).toMatch(/^Expired /);
  });

  it("counts visits", () => {
    expect(visitsLabel(share())).toBe("Not opened yet");
    expect(visitsLabel(share({ visitCount: 1 }))).toBe("Opened once");
    expect(visitsLabel(share({ visitCount: 3, lastVisited: Date.now() }))).toBe("Opened 3 times, last just now");
  });

  it("extends from the current expiry, or from now once it has passed", () => {
    expect(extendedExpiry(share({ expires: NOW + DAY }), 7, NOW)).toBe(NOW + 8 * DAY);
    expect(extendedExpiry(share({ expires: NOW - DAY }), 7, NOW)).toBe(NOW + 7 * DAY);
    expect(extendedExpiry(share(), 30, NOW)).toBe(NOW + 30 * DAY);
  });

  it("puts expired links apart", () => {
    const live = share({ id: "a", expires: NOW + DAY });
    const never = share({ id: "b" });
    const gone = share({ id: "c", expires: NOW - DAY });
    expect(splitShares([gone, live, never], NOW)).toEqual({ active: [live, never], expired: [gone] });
  });
});
