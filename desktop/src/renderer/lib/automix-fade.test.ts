import { describe, expect, it } from "vitest";
import type { ActiveTransition } from "@core/api";
import { activeMixFor, transitionProgress } from "./automix-fade";

function makeTransition(overrides: Partial<ActiveTransition> = {}): ActiveTransition {
  return {
    fromKey: "k1",
    toKey: "k2",
    fromCoverArt: "art-1",
    toCoverArt: "art-2",
    startMs: 0,
    endMs: 6_000,
    elapsedMs: 0,
    takenAt: 10_000,
    isPlaying: true,
    ...overrides,
  };
}

describe("transitionProgress", () => {
  it("interpolates linearly across startMs..endMs while playing", () => {
    const t = makeTransition({ startMs: 1_000, endMs: 5_000, elapsedMs: 0, takenAt: 10_000 });
    expect(transitionProgress(t, 10_500)).toBe(0);
    expect(transitionProgress(t, 11_000)).toBe(0);
    expect(transitionProgress(t, 13_000)).toBeCloseTo(0.5);
    expect(transitionProgress(t, 15_000)).toBe(1);
    expect(transitionProgress(t, 20_000)).toBe(1);
  });

  it("holds steady when paused", () => {
    const t = makeTransition({ elapsedMs: 2_400, takenAt: 10_000, isPlaying: false });
    expect(transitionProgress(t, 10_000)).toBeCloseTo(0.4);
    expect(transitionProgress(t, 15_000)).toBeCloseTo(0.4);
  });

  it("applies session clockOffsetMs", () => {
    const t = makeTransition({ elapsedMs: 0, takenAt: 10_500 });
    expect(transitionProgress(t, 13_000, 500)).toBeCloseTo(0.5);
  });

  it("returns 1 for degenerate zero-length fade", () => {
    const t = makeTransition({ startMs: 3_000, endMs: 3_000 });
    expect(transitionProgress(t, 10_000)).toBe(1);
  });
});

describe("activeMixFor", () => {
  it("matches both fromKey (pre-handover) and toKey (post-handover)", () => {
    const t = makeTransition();
    expect(activeMixFor(t, "k1")).toBe(t);
    expect(activeMixFor(t, "k2")).toBe(t);
    expect(activeMixFor(t, "k3")).toBeUndefined();
  });

  it("ignores transitions with identical cover art or empty fade span", () => {
    expect(activeMixFor(makeTransition({ fromCoverArt: "same", toCoverArt: "same" }), "k1")).toBeUndefined();
    expect(activeMixFor(makeTransition({ startMs: 4_000, endMs: 4_000 }), "k1")).toBeUndefined();
  });

  it("allows fading between missing cover art and present cover art", () => {
    const t = makeTransition({ fromCoverArt: undefined, toCoverArt: "art-2" });
    expect(activeMixFor(t, "k1")).toBe(t);
  });
});
