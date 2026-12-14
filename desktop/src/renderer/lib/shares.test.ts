import { describe, expect, it } from "vitest";
import type { PublicShare } from "@core/api";
import { canExtend, expiryLabel, extendedExpiry, shareContents, shareName, splitShares, visitsLabel } from "./shares";

const DAY = 86_400_000;
const NOW = new Date(2026, 11, 13, 12).getTime();
const share = (over: Partial<PublicShare> = {}): PublicShare => ({
  id: "sh1", url: "https://music.example/share/sh1", description: "", contents: "song", title: "One", artist: "X", songCount: 1, others: 0, visitCount: 0, ...over,
});

describe("shares", () => {
  it("names a link by its description, else by what it plays", () => {
    expect(shareName(share())).toBe("One – X");
    expect(shareName(share({ description: "For Sam" }))).toBe("For Sam");
    expect(shareContents(share({ contents: "album", title: "Album", songCount: 9 }))).toBe("Album – X");
    expect(shareContents(share({ contents: "songs", songCount: 40, others: 3 }))).toBe("One and 3 more");
    expect(shareContents(share({ contents: "songs", title: "", songCount: 0 }))).toBe("Nothing left to play");
  });

  it("says when a link expires", () => {
    expect(expiryLabel(share(), NOW)).toBe("Never expires");
    expect(expiryLabel(share({ expires: NOW + 2 * 3_600_000 }), NOW)).toBe("Expires today");
    expect(expiryLabel(share({ expires: NOW + DAY }), NOW)).toBe("Expires tomorrow");
    expect(expiryLabel(share({ expires: NOW + 5 * DAY }), NOW)).toBe("Expires in 5 days");
    // Calendar days: late tonight, tomorrow morning is tomorrow.
    const late = new Date(2026, 11, 13, 23).getTime();
    expect(expiryLabel(share({ expires: new Date(2026, 11, 14, 9).getTime() }), late)).toBe("Expires tomorrow");
    expect(expiryLabel(share({ expires: new Date(2026, 11, 15, 1).getTime() }), late)).toBe("Expires in 2 days");
    expect(expiryLabel(share({ expires: NOW + 90 * DAY }), NOW)).toMatch(/^Expires /);
    expect(expiryLabel(share({ expires: NOW - DAY }), NOW)).toMatch(/^Expired /);
  });

  it("counts visits", () => {
    expect(visitsLabel(share())).toBe("Not opened yet");
    expect(visitsLabel(share({ visitCount: 1 }))).toBe("Opened once");
    expect(visitsLabel(share({ visitCount: 3, lastVisited: Date.now() }))).toBe("Opened 3 times, last just now");
  });

  it("extends from the current expiry, or from now once it has passed; never a link that doesn't expire", () => {
    expect(extendedExpiry(NOW + DAY, 7, NOW)).toBe(NOW + 8 * DAY);
    expect(extendedExpiry(NOW - DAY, 7, NOW)).toBe(NOW + 7 * DAY);
    expect(canExtend(share({ expires: NOW + DAY }))).toBe(true);
    expect(canExtend(share())).toBe(false);
  });

  it("puts expired links apart", () => {
    const live = share({ id: "a", expires: NOW + DAY });
    const never = share({ id: "b" });
    const gone = share({ id: "c", expires: NOW - DAY });
    expect(splitShares([gone, live, never], NOW)).toEqual({ active: [live, never], expired: [gone] });
  });
});
