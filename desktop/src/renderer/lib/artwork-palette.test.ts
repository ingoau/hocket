import { describe, expect, it } from "vitest";
import { hsl, hslToRgb, palette, paletteSeed, seedFor, splitIndex } from "./artwork-palette";

/** RGBA pixels: [count] of each colour. */
function image(...runs: [number, [number, number, number]][]): Uint8ClampedArray {
  const px: number[] = [];
  for (const [count, [r, g, b]] of runs) for (let i = 0; i < count; i++) px.push(r, g, b, 255);
  return Uint8ClampedArray.from(px);
}

describe("artwork palette (AndroidX Palette)", () => {
  it("picks a vivid mid-lightness colour as vibrant", () => {
    const p = palette(image([400, [200, 40, 120]], [100, [40, 48, 56]]));
    expect(p.vibrant?.rgb).toEqual({ r: 200, g: 40, b: 120 });
    expect(p.dominant?.rgb).toEqual({ r: 200, g: 40, b: 120 });
    expect(p.dominant?.population).toBe(400);
  });

  it("ignores near white, near black and skin tones", () => {
    const p = palette(image([500, [255, 255, 255]], [500, [0, 0, 0]], [500, [224, 172, 140]], [10, [40, 80, 200]]));
    expect(p.swatches.map((s) => s.rgb)).toEqual([{ r: 40, g: 80, b: 200 }]);
    expect(paletteSeed(image([500, [255, 255, 255]], [10, [40, 80, 200]]))).toEqual({ r: 40, g: 80, b: 200 });
  });

  it("quantizes many colours down to at most 16 swatches, keeping every pixel", () => {
    const runs: [number, [number, number, number]][] = [];
    for (let i = 0; i < 64; i++) runs.push([5, [20 + ((i * 7) % 60), 60 + ((i * 71) % 140), 120 + ((i * 13) % 120)]]);
    const p = palette(image(...runs));
    expect(p.swatches.length).toBeLessThanOrEqual(16);
    expect(p.swatches.length).toBeGreaterThan(8);
    expect(p.swatches.reduce((n, s) => n + s.population, 0)).toBe(64 * 5);
  });

  it("falls back to the dominant colour when nothing is vibrant", () => {
    expect(paletteSeed(image([300, [128, 128, 128]], [100, [96, 104, 112]]))).toEqual({ r: 128, g: 128, b: 128 });
    expect(paletteSeed(image([10, [255, 255, 255]]))).toBeUndefined();
  });

  it("converts HSL as AndroidX ColorUtils", () => {
    expect(hsl({ r: 255, g: 0, b: 0 })).toEqual([0, 1, 0.5]);
    const [h, s, l] = hsl({ r: 40, g: 80, b: 200 });
    expect(h).toBeCloseTo(225, 3);
    expect(s).toBeCloseTo(0.6667, 3);
    expect(l).toBeCloseTo(0.4706, 3);
    expect(hslToRgb(225, 2 / 3, 120 / 255)).toEqual({ r: 40, g: 80, b: 200 });
  });

  it("gives an id a stable hue from its Java hash", () => {
    // "hello".hashCode() is 99162322: hue 322.
    expect(seedFor("hello")).toEqual({ r: 203, g: 77, b: 157 });
    expect(seedFor("hello")).toEqual(seedFor("hello"));
  });

  it("splits a box where the running count reaches half the population, halved as Java's ints", () => {
    // Population 5: half is 2, reached by the second colour (not 2.5, reached by the third).
    expect(splitIndex([1, 1, 1, 1, 1], 5)).toBe(1);
    expect(splitIndex([1, 1, 1, 1], 4)).toBe(1);
    // Always leaves at least one colour for the new box.
    expect(splitIndex([1, 9], 10)).toBe(0);
    expect(splitIndex([9, 1], 10)).toBe(0);
  });
});
