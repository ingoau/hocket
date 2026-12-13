import { describe, expect, it } from "vitest";
import { MAX_CARD_LINES, cardFileName, cardHeight, cardLines, ellipsize, extendCardLines, fitScale, initialCardLines, isRtl, pickableLines, toggleCardLine, wrapText, type CardLine } from "./lyrics-card";
import type { AmllLine } from "./lyrics-map";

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
});
