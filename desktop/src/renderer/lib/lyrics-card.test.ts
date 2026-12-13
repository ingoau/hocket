import { describe, expect, it } from "vitest";
import { MAX_CARD_LINES, ROBOTO_METRICS, TEX, blockHeight, cardFileName, cardScrim, kawaseBlur, mixOklab, warpBackground, cardHeight, cardLines, ellipsize, extendCardLines, fitScale, initialCardLines, isRtl, pickableLines, toggleCardLine, wrapText, type CardLine } from "./lyrics-card";
import type { AmllLine } from "./lyrics-map";
import { BLACK, WHITE, composite, contrast } from "./contrast";

/** A monospace measure: every character is 10 px at size 10. */
const mono = (s: string) => Array.from(s).length * 10;

const line = (text: string, isBG = false): AmllLine => ({ words: text.split(/(?<= )/).map((word) => ({ word, startTime: 0, endTime: 0 })) as never, translatedLyric: "", romanLyric: "", startTime: 0, endTime: 0, isBG, isDuet: false });

describe("lyrics card", () => {
  it("takes the lyrics view's lines index for index, blank ones unpickable", () => {
    const lines = cardLines([line("I lost my rank "), line(""), line("and title", true), line("   ")]);
    expect(lines).toEqual([
      { text: "I lost my rank", background: false },
      { text: "", background: false },
      { text: "and title", background: true },
      { text: "", background: false },
    ]);
    expect(pickableLines(lines)).toEqual([0, 2]);
  });

  it("opens on the line asked for, or the next one with words", () => {
    const lines: CardLine[] = [{ text: "", background: false }, { text: "a", background: false }, { text: "", background: false }, { text: "b", background: false }];
    expect(initialCardLines(lines, 1)).toEqual([1]);
    expect(initialCardLines(lines, 0)).toEqual([1]);
    expect(initialCardLines(lines, 2)).toEqual([3]);
    expect(initialCardLines(lines, 9)).toEqual([3]);
    expect(initialCardLines([{ text: "", background: false }], 0)).toEqual([]);
  });

  it("toggles lines between one and six, sorted", () => {
    expect(toggleCardLine([3], 1)).toEqual([1, 3]);
    expect(toggleCardLine([1, 3], 3)).toEqual([1]);
    // Never below one line.
    expect(toggleCardLine([1], 1)).toEqual([1]);
    // Never past the cap: the seventh is ignored.
    const full = [0, 1, 2, 3, 4, 5];
    expect(full).toHaveLength(MAX_CARD_LINES);
    expect(toggleCardLine(full, 9)).toEqual(full);
  });

  it("extends a run from the anchor on shift-click, over pickable lines only, up to the cap", () => {
    const pickable = [0, 1, 3, 4, 5, 6, 7, 8, 9];
    expect(extendCardLines([1], pickable, 1, 5)).toEqual([1, 3, 4, 5]);
    // Backwards from the anchor.
    expect(extendCardLines([5], pickable, 5, 1)).toEqual([1, 3, 4, 5]);
    // Kept selections stay; the run stops at six, nearest the anchor first.
    expect(extendCardLines([0, 1], pickable, 1, 9)).toEqual([0, 1, 3, 4, 5, 6]);
    // A full card: the run only passes lines already on it.
    expect(extendCardLines([0, 1, 3, 4, 5, 6], pickable, 6, 9)).toEqual([0, 1, 3, 4, 5, 6]);
    // An anchor that isn't pickable: a plain toggle.
    expect(extendCardLines([1], pickable, 2, 4)).toEqual([1, 4]);
  });

  it("names the file after the song, without characters file systems refuse", () => {
    expect(cardFileName("Word by Word")).toBe("Hocket - Word by Word.png");
    expect(cardFileName('AC/DC: "Live"?')).toBe("Hocket - AC_DC_ _Live__.png");
    expect(cardFileName("  ")).toBe("Hocket - lyrics.png");
    expect(cardFileName("x".repeat(100))).toBe(`Hocket - ${"x".repeat(60)}.png`);
  });

  it("is square or 9:16", () => {
    expect(cardHeight("square", 1080)).toBe(1080);
    expect(cardHeight("tall", 1080)).toBe(1920);
  });

  it("wraps at spaces, and inside a word only when it can't fit alone", () => {
    expect(wrapText("one two three", 80, mono)).toEqual(["one two", "three"]);
    expect(wrapText("abcdefghij", 40, mono)).toEqual(["abcd", "efgh", "ij"]);
    expect(wrapText("", 40, mono)).toEqual([""]);
    // A script without spaces breaks between characters.
    expect(wrapText("夜空に星が", 30, mono)).toEqual(["夜空に", "星が"]);
  });

  it("cuts a title with an ellipsis to fit", () => {
    expect(ellipsize("short", 100, mono)).toBe("short");
    expect(ellipsize("a long title", 60, mono)).toBe("a lon…");
  });

  it("sets the lines as large as fits, down to 0.4", () => {
    const measure = (s: string, size: number) => Array.from(s).length * size * 0.5;
    const one: CardLine[] = [{ text: "hi", background: false }];
    // One short line: full size.
    expect(fitScale(one, 1, 272, 400, measure)).toBe(1);
    // Six long lines in a small room: shrinks.
    const six: CardLine[] = Array.from({ length: 6 }, () => ({ text: "a fairly long lyric line that wraps", background: false }));
    const f = fitScale(six, 1, 272, 200, measure);
    expect(f).toBeLessThan(1);
    expect(f).toBeGreaterThanOrEqual(0.4);
    // Nothing fits: the floor.
    expect(fitScale(six, 1, 272, 10, measure)).toBe(0.4);
  });

  it("reads Hebrew and Arabic lines right to left", () => {
    expect(isRtl("שלום עולם")).toBe(true);
    expect(isRtl("“مرحبا”")).toBe(true);
    expect(isRtl("Hello שלום")).toBe(false);
    expect(isRtl("123")).toBe(false);
  });

  it("sets text heights as Compose: the face's own extent, then a line height per extra row", () => {
    // Roboto at 100 px: ascent 92.8, descent 24.4.
    expect(blockHeight(1, 100, 120, ROBOTO_METRICS)).toBe(93 + 25);
    expect(blockHeight(3, 100, 120, ROBOTO_METRICS)).toBe(93 + 25 + 2 * 120);
    expect(blockHeight(2, 100, 120.2, ROBOTO_METRICS)).toBe(93 + 25 + 121);
    expect(blockHeight(0, 100, 120, ROBOTO_METRICS)).toBe(0);
  });

  it("blends toward black in Oklab, as Compose's lerp", () => {
    const seed = { r: 180, g: 40, b: 120 };
    expect(mixOklab(seed, BLACK, 0)).toEqual(seed);
    expect(mixOklab(seed, BLACK, 1)).toEqual(BLACK);
    // Half way from white to black is Oklab L 0.5: sRGB 99, darker than sRGB's own midpoint.
    expect(mixOklab(WHITE, BLACK, 0.5)).toEqual({ r: 99, g: 99, b: 99 });
  });

  it("scrims enough for white text over the brightest colour", () => {
    expect(cardScrim({ r: 20, g: 20, b: 30 })).toBeCloseTo(0.35);
    for (const bright of [WHITE, { r: 250, g: 220, b: 40 }, { r: 120, g: 200, b: 255 }]) {
      const a = cardScrim(bright);
      expect(a).toBeGreaterThan(0.35);
      const ground = composite(BLACK, a, bright);
      expect(contrast(WHITE, ground)).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("blurs and warps a flat cover to the same flat colour", () => {
    const n = TEX;
    const flat = new Uint8ClampedArray(n * n * 4);
    for (let i = 0; i < flat.length; i += 4) flat.set([90, 30, 140, 255], i);
    const blurred = kawaseBlur(flat, n, n, 4);
    expect(Array.from(blurred)).toEqual(Array.from(flat));
    const warped = warpBackground(blurred, 30, 20);
    expect(warped.length).toBe(30 * 20 * 4);
    for (let i = 0; i < warped.length; i += 4) expect(Array.from(warped.subarray(i, i + 4))).toEqual([90, 30, 140, 255]);
  });

  it("blurs an edge into a ramp, keeping the overall level", () => {
    const n = 8;
    const half = new Uint8ClampedArray(n * n * 4);
    for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) half.set(x < n / 2 ? [0, 0, 0, 255] : [200, 200, 200, 255], (y * n + x) * 4);
    const out = kawaseBlur(half, n, n, 2);
    const row = Array.from({ length: n }, (_, x) => out[x * 4] as number);
    for (let x = 1; x < n; x++) expect(row[x]).toBeGreaterThanOrEqual(row[x - 1] as number);
    expect(row[0]).toBeLessThan(100);
    expect(row[n - 1]).toBeGreaterThan(100);
  });
});
