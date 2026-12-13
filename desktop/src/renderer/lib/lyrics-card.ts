// The lyrics card (Android's LyricsShare.kt, the same design): the song's cover, title and artist
// at the top, the chosen lines, the brand's lockup at the bottom, over the blurred cover or a
// colour drawn from it. Drawn on a canvas, so the preview and the exported PNG come from the same
// code: every size is relative to the card's width (a 320-unit reference, 250 when tall), so the
// 1080-pixel export looks just like the preview. Android's drawing is ported step for step (the
// background's blur and warp, Palette's seed, Roboto and Compose's line metrics, whole-pixel
// layout) so a card made on either looks the same.
import type { AmllLine } from "./lyrics-map";
import { BLACK, WHITE, brightestPixel, composite, contrast, toHex, type Rgb } from "./contrast";
import { paletteSeed, seedFor } from "./artwork-palette";

/** Lines a card can hold: past this it stops reading as a quote. */
export const MAX_CARD_LINES = 6;
/** The exported card's width in pixels, whatever its size on screen. */
export const EXPORT_WIDTH = 1080;

export type CardBackground = "artwork" | "colour";
export type CardAlign = "start" | "centre";
export type CardShape = "square" | "tall";

export interface CardStyle {
  background: CardBackground;
  align: CardAlign;
  shape: CardShape;
}

export const DEFAULT_CARD_STYLE: CardStyle = { background: "artwork", align: "start", shape: "square" };

/** One lyric line as the card shows it; `background` is a background vocal (smaller, softer). */
export interface CardLine {
  text: string;
  background: boolean;
}

/** The lyrics view's lines as card lines, index for index. */
export function cardLines(lines: readonly AmllLine[]): CardLine[] {
  return lines.map((l) => ({ text: l.words.map((w) => w.word).join("").replace(/\s+/g, " ").trim(), background: l.isBG }));
}

/** The lines that can go on a card (any with words), by index. */
export function pickableLines(lines: readonly CardLine[]): number[] {
  const out: number[] = [];
  lines.forEach((l, i) => {
    if (l.text) out.push(i);
  });
  return out;
}

/**
 * The lines a card opens with: [wanted] when it can go on a card, else the nearest pickable line
 * after it (or before it), else the first one.
 */
export function initialCardLines(lines: readonly CardLine[], wanted: number): number[] {
  const pickable = pickableLines(lines);
  if (!pickable.length) return [];
  const after = pickable.find((i) => i >= wanted);
  return [after ?? (pickable[pickable.length - 1] as number)];
}

/** Toggles line [index] in [selected]: never below one line, never past [MAX_CARD_LINES]. Sorted. */
export function toggleCardLine(selected: readonly number[], index: number, max = MAX_CARD_LINES): number[] {
  if (selected.includes(index)) return selected.length > 1 ? selected.filter((i) => i !== index) : [...selected];
  if (selected.length >= max) return [...selected];
  return [...selected, index].sort((a, b) => a - b);
}

/**
 * A shift-click: adds the pickable lines from [anchor] toward [target] (nearest first) to
 * [selected], stopping at [MAX_CARD_LINES]. Sorted.
 */
export function extendCardLines(selected: readonly number[], pickable: readonly number[], anchor: number, target: number, max = MAX_CARD_LINES): number[] {
  const from = pickable.indexOf(anchor);
  const to = pickable.indexOf(target);
  if (from < 0 || to < 0) return toggleCardLine(selected, target, max);
  const next = new Set(selected);
  const step = to >= from ? 1 : -1;
  for (let p = from; next.size < max || next.has(pickable[p] as number); p += step) {
    next.add(pickable[p] as number);
    if (p === to) break;
  }
  return [...next].sort((a, b) => a - b);
}

/** The PNG's suggested name: "Hocket - <title>.png", without characters file systems refuse. */
export function cardFileName(title: string): string {
  const clean = title.replace(/[\\/:*?"<>|\p{Cc}]/gu, "_").trim().slice(0, 60).trim();
  return `Hocket - ${clean || "lyrics"}.png`;
}

/** The card's height for [width]: square, or 9:16 when tall. */
export function cardHeight(shape: CardShape, width: number): number {
  return shape === "tall" ? Math.round((width * 16) / 9) : width;
}

/** Measures [text] at [size] pixels, for a background vocal (`bg`) or a main line. */
export type Measure = (text: string, size: number, bg: boolean) => number;

/**
 * [text] broken into rows no wider than [maxWidth]: at spaces, and inside a word only when the
 * word alone is too wide (or the script has no spaces).
 */
export function wrapText(text: string, maxWidth: number, measure: (s: string) => number): string[] {
  const rows: string[] = [];
  let row = "";
  const push = (piece: string) => {
    const candidate = row ? `${row} ${piece}` : piece;
    if (measure(candidate) <= maxWidth) {
      row = candidate;
      return;
    }
    if (row) rows.push(row);
    row = "";
    // Too wide on its own: break it between characters.
    if (measure(piece) > maxWidth) {
      let part = "";
      for (const ch of Array.from(piece)) {
        if (part && measure(part + ch) > maxWidth) {
          rows.push(part);
          part = "";
        }
        part += ch;
      }
      row = part;
    } else row = piece;
  };
  for (const word of text.split(" ").filter(Boolean)) push(word);
  if (row) rows.push(row);
  return rows.length ? rows : [""];
}

/** [text] cut with an ellipsis to fit [maxWidth]. */
export function ellipsize(text: string, maxWidth: number, measure: (s: string) => number): string {
  if (measure(text) <= maxWidth) return text;
  const chars = Array.from(text);
  let lo = 0;
  let hi = chars.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (measure(chars.slice(0, mid).join("").trimEnd() + "…") <= maxWidth) lo = mid;
    else hi = mid - 1;
  }
  return chars.slice(0, lo).join("").trimEnd() + "…";
}

/** A line's base type size in card units: main lines 26, background vocals 18. */
export function lineBase(bg: boolean): number {
  return bg ? 18 : 26;
}

/** A face's ascent and descent above and below the baseline, in ems (its hhea metrics). */
export interface VMetrics {
  ascent: number;
  descent: number;
}

/** Roboto's: hhea 1900 / 500 over 2048 units. */
export const ROBOTO_METRICS: VMetrics = { ascent: 1900 / 2048, descent: 500 / 2048 };

/**
 * The height of [rows] rows set at [size] with [lineHeight] between baselines, as Compose sets
 * text on Android: proportional line height with the first row's top and the last row's bottom
 * trimmed to the face's own ascent and descent (LineHeightStyle.Default), in whole pixels.
 */
export function blockHeight(rows: number, size: number, lineHeight: number, m: VMetrics): number {
  if (rows <= 0) return 0;
  return Math.ceil(m.ascent * size) + Math.ceil(m.descent * size) + (rows - 1) * Math.ceil(lineHeight);
}

/** The lines' height at [fit] (rows 1.2 × size apart, [gap] between lines). */
function linesHeight(lines: readonly CardLine[], fit: number, unit: number, width: number, gap: number, measure: Measure, m: VMetrics): number {
  let h = 0;
  for (const l of lines) {
    const size = lineBase(l.background) * fit * unit;
    h += blockHeight(wrapText(l.text, width, (s) => measure(s, size, l.background)).length, size, size * 1.2, m);
  }
  return h + gap * Math.max(0, lines.length - 1);
}

/** The largest scale (1 down to 0.4, in 0.05 steps) at which [lines] fit [room] pixels tall. */
export function fitScale(lines: readonly CardLine[], unit: number, width: number, room: number, measure: Measure, m: VMetrics = ROBOTO_METRICS): number {
  if (width <= 0 || room <= 0) return 0.4;
  const gap = Math.round(8 * unit);
  let f = 1;
  while (f > 0.4 + 1e-6 && linesHeight(lines, f, unit, width, gap, measure, m) > room) f = Math.round((f - 0.05) * 100) / 100;
  return f;
}

/** A strong left-to-right letter (Latin, Greek, Cyrillic, kana, CJK, Hangul) or a right-to-left one (Hebrew, Arabic). */
const RTL = /[\u0590-\u08FF\uFB1D-\uFDFF\uFE70-\uFEFF]/;
const STRONG = new RegExp(`[A-Za-z\u00C0-\u02AF\u0370-\u052F\u3040-\u30FF\u4E00-\u9FFF\uAC00-\uD7AF]|${RTL.source}`);

/** Whether [text] reads right to left (its first strong character is Hebrew or Arabic script). */
export function isRtl(text: string): boolean {
  const m = STRONG.exec(text);
  return !!m && RTL.test(m[0]);
}

/** What the card draws behind and beside the lines: the cover, and the scrims that keep white text readable over it. */
export interface CardArt {
  cover?: HTMLImageElement;
  /** The background's texture: the cover at [TEX] pixels, Kawase-blurred (RGBA). */
  texture: Pixels;
  /** Black over the blurred cover: enough for the lyrics' whites over its brightest part. */
  artworkScrim: number;
  /** The colour background's seed (Palette's vibrant swatch of the cover, as Android) and the scrim it needs. */
  seed: Rgb;
  colourScrim: number;
}

/** RGBA bytes, row by row. */
export type Pixels = Uint8ClampedArray<ArrayBuffer>;

/** Android's Color.DarkGray: the colour ground with no seed. */
const DARK_GREY: Rgb = { r: 0x44, g: 0x44, b: 0x44 };
/** The background texture's side (Android's LyricsBackground). */
export const TEX = 48;

/**
 * The lyrics' scrim rule (Android's LyricsContrast): the least black, from 35% in 1% steps, over
 * which white and 80% white text reach 4.5:1 and 60% white 3:1 against [brightest].
 */
export function cardScrim(brightest: Rgb): number {
  const meets = (bg: Rgb) =>
    contrast(WHITE, bg) >= 4.5 && contrast(composite(WHITE, 0.8, bg), bg) >= 4.5 && contrast(composite(WHITE, 0.6, bg), bg) >= 3;
  for (let a = 0.35; a < 1; a += 0.01) if (meets(composite(BLACK, a, brightest))) return a;
  return 1;
}

/**
 * Android's kawaseBlur: [passes] passes of a 5-tap blur (the pixel and its four diagonal
 * neighbours [pass + 1] away, clamped at the edges) over [w]×[h] RGBA, integer-averaged. Opaque.
 */
export function kawaseBlur(rgba: ArrayLike<number>, w: number, h: number, passes: number): Pixels {
  let a: Pixels = Uint8ClampedArray.from(rgba);
  let b: Pixels = new Uint8ClampedArray(rgba.length);
  for (let pass = 0; pass < passes; pass++) {
    const r = pass + 1;
    for (let y = 0; y < h; y++) {
      const lo = Math.max(0, y - r) * w;
      const hi = Math.min(h - 1, y + r) * w;
      for (let x = 0; x < w; x++) {
        const xl = Math.max(0, x - r);
        const xh = Math.min(w - 1, x + r);
        const taps = [(y * w + x) * 4, (lo + xl) * 4, (lo + xh) * 4, (hi + xl) * 4, (hi + xh) * 4];
        const o = (y * w + x) * 4;
        for (let c = 0; c < 3; c++) {
          let sum = 0;
          for (const t of taps) sum += a[t + c] as number;
          b[o + c] = Math.floor(sum / 5);
        }
        b[o + 3] = 255;
      }
    }
    [a, b] = [b, a];
  }
  return a;
}

/** A texel index in mirror tiling (Skia's MIRROR): 0…n-1, then n-1…0, and so on. */
function mirror(i: number, n: number): number {
  const m = ((i % (2 * n)) + 2 * n) % (2 * n);
  return m < n ? m : 2 * n - 1 - m;
}

/**
 * The background as Android's lyrics backdrop draws it still (its warp shader at time 0): [tex]
 * ([TEX]² RGBA) gently warped and zoomed over [w]×[h], sampled with a cubic B-spline (four
 * bilinear taps, mirror-tiled). Returns opaque RGBA.
 */
export function warpBackground(tex: ArrayLike<number>, w: number, h: number): Pixels {
  const out = new Uint8ClampedArray(w * h * 4);
  const n = TEX;
  const px = [0, 0, 0];
  // A bilinear tap at texel-space point (x, y) (texel centres at k + 0.5), added in with [weight].
  const tap = (x: number, y: number, weight: number) => {
    const sx = x - 0.5;
    const sy = y - 0.5;
    const x0 = Math.floor(sx);
    const y0 = Math.floor(sy);
    const fx = sx - x0;
    const fy = sy - y0;
    const xa = mirror(x0, n);
    const xb = mirror(x0 + 1, n);
    const ya = mirror(y0, n) * n;
    const yb = mirror(y0 + 1, n) * n;
    for (let c = 0; c < 3; c++) {
      const top = (tex[(ya + xa) * 4 + c] as number) * (1 - fx) + (tex[(ya + xb) * 4 + c] as number) * fx;
      const bottom = (tex[(yb + xa) * 4 + c] as number) * (1 - fx) + (tex[(yb + xb) * 4 + c] as number) * fx;
      px[c] = (px[c] as number) + (top * (1 - fy) + bottom * fy) * weight;
    }
  };
  const weights = (f: number) => {
    const f2 = f * f;
    const f3 = f2 * f;
    const w0 = ((1 - f) * (1 - f) * (1 - f)) / 6;
    const w1 = (4 - 6 * f2 + 3 * f3) / 6;
    const w3 = f3 / 6;
    const w2 = 1 - w0 - w1 - w3;
    return { s0: w0 + w1, s1: w2 + w3, o0: -0.5 + w1 / (w0 + w1), o1: 1.5 + w3 / (w2 + w3) };
  };
  for (let y = 0; y < h; y++) {
    const v = (y + 0.5) / h;
    for (let x = 0; x < w; x++) {
      const u = (x + 0.5) / w;
      const qx = 0.5 + (u + Math.sin(v * 3.1) * 0.09 + Math.sin(u * 2.3) * 0.05 - 0.5) * 0.82;
      const qy = 0.5 + (v + Math.cos(u * 2.7) * 0.09 + Math.sin(v * 2.1) * 0.05 - 0.5) * 0.82;
      const stx = qx * n - 0.5;
      const sty = qy * n - 0.5;
      const ix = Math.floor(stx);
      const iy = Math.floor(sty);
      const wx = weights(stx - ix);
      const wy = weights(sty - iy);
      px[0] = px[1] = px[2] = 0;
      tap(ix + wx.o0, iy + wy.o0, wx.s0 * wy.s0);
      tap(ix + wx.o1, iy + wy.o0, wx.s1 * wy.s0);
      tap(ix + wx.o0, iy + wy.o1, wx.s0 * wy.s1);
      tap(ix + wx.o1, iy + wy.o1, wx.s1 * wy.s1);
      const o = (y * w + x) * 4;
      out[o] = px[0] as number;
      out[o + 1] = px[1] as number;
      out[o + 2] = px[2] as number;
      out[o + 3] = 255;
    }
  }
  return out;
}

/** Loads [url] (a cover) and works out the card's background and colours from it. */
export async function loadCardArt(url: string | undefined, coverId?: string): Promise<CardArt> {
  const cover = url ? await loadImage(url) : undefined;
  // As Android: the list-size cover (80 px after its decode) scaled to 48 with a bilinear filter, then blurred.
  const c = document.createElement("canvas");
  c.width = c.height = TEX;
  const ctx = c.getContext("2d", { willReadFrequently: true });
  let texture: Pixels = new Uint8ClampedArray(TEX * TEX * 4);
  if (ctx) {
    if (cover) {
      const mid = document.createElement("canvas");
      mid.width = mid.height = 80;
      const m = mid.getContext("2d");
      if (m) {
        m.imageSmoothingQuality = "high";
        m.drawImage(cover, 0, 0, 80, 80);
        ctx.imageSmoothingQuality = "low";
        ctx.drawImage(mid, 0, 0, TEX, TEX);
      }
    } else {
      // Android's placeholder texture: a diagonal ramp between two hues from the cover's id.
      const g = ctx.createLinearGradient(0, 0, TEX, TEX);
      g.addColorStop(0, toHex(seedFor(coverId ?? "")));
      g.addColorStop(1, toHex(seedFor(`${coverId ?? ""}~`)));
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, TEX, TEX);
    }
    texture = kawaseBlur(ctx.getImageData(0, 0, TEX, TEX).data, TEX, TEX, 4);
  }
  // As Android's artworkSeed: Palette over the cover at 40 px, else a hue from the cover's id; no cover, dark grey.
  const seed = (cover && coverSeed(cover)) ?? (coverId ? seedFor(coverId) : DARK_GREY);
  return { cover, texture, artworkScrim: cardScrim(brightestPixel(texture)), seed, colourScrim: cardScrim(seed) };
}

/** Palette's seed from [cover] at 40 px (the list-size cover, decoded at a quarter, on Android). */
function coverSeed(cover: HTMLImageElement): Rgb | undefined {
  const c = document.createElement("canvas");
  c.width = c.height = 40;
  const ctx = c.getContext("2d", { willReadFrequently: true });
  if (!ctx) return undefined;
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(cover, 0, 0, 40, 40);
  return paletteSeed(ctx.getImageData(0, 0, 40, 40).data);
}

function loadImage(url: string): Promise<HTMLImageElement | undefined> {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.decoding = "async";
  img.src = url;
  return img.decode().then(() => (img.naturalWidth ? img : undefined), () => undefined);
}

/** Warped backgrounds by texture and size: the preview redraws on every option, the warp is per pixel. */
const warped = new WeakMap<Pixels, Map<string, ImageData>>();

/** The blurred, warped cover over the whole [w]×[h] area. */
function drawCover(ctx: CanvasRenderingContext2D, art: CardArt, w: number, h: number): void {
  let sizes = warped.get(art.texture);
  if (!sizes) warped.set(art.texture, (sizes = new Map()));
  const key = `${w}x${h}`;
  let image = sizes.get(key);
  if (!image) {
    image = new ImageData(warpBackground(art.texture, w, h), w, h);
    sizes.set(key, image);
  }
  // putImageData ignores the clip: drawn through a canvas so the corners stay rounded.
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  c.getContext("2d")?.putImageData(image, 0, 0);
  ctx.drawImage(c, 0, 0);
}

const toLinear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const fromLinear = (c: number) => (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055);

function toOklab(c: Rgb): [number, number, number] {
  const r = toLinear(c.r / 255), g = toLinear(c.g / 255), b = toLinear(c.b / 255);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
}

function fromOklab([L, A, B]: [number, number, number]): Rgb {
  const l = (L + 0.3963377774 * A + 0.2158037573 * B) ** 3;
  const m = (L - 0.1055613458 * A - 0.0638541728 * B) ** 3;
  const s = (L - 0.0894841775 * A - 1.291485548 * B) ** 3;
  const ch = (v: number) => Math.round(Math.min(1, Math.max(0, fromLinear(v))) * 255);
  return { r: ch(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s), g: ch(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s), b: ch(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s) };
}

/** [a] blended toward [b] by [t] in Oklab, as Compose's `lerp(Color, Color, Float)`. */
export function mixOklab(a: Rgb, b: Rgb, t: number): Rgb {
  const x = toOklab(a), y = toOklab(b);
  return fromOklab([x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t, x[2] + (y[2] - x[2]) * t]);
}

/**
 * The type the card is set in, as Android's card: Roboto (bundled, the platform face there) for
 * the text and Unbounded for the word mark, with each face's vertical metrics.
 */
export interface CardFonts {
  ui: string;
  brand: string;
  uiMetrics: VMetrics;
  brandMetrics: VMetrics;
}

export const FALLBACK_CARD_FONTS: CardFonts = { ui: "system-ui, sans-serif", brand: "system-ui, sans-serif", uiMetrics: ROBOTO_METRICS, brandMetrics: ROBOTO_METRICS };

/** A face's metrics as the canvas reads them (falling back to Roboto's). */
function faceMetrics(weight: number, family: string): VMetrics {
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return ROBOTO_METRICS;
  ctx.font = `${weight} 100px ${family}`;
  const m = ctx.measureText("Hg");
  const ascent = m.fontBoundingBoxAscent / 100;
  const descent = m.fontBoundingBoxDescent / 100;
  return ascent > 0 && descent >= 0 ? { ascent, descent } : ROBOTO_METRICS;
}

/** The card's faces, loaded so the canvas can draw with them. */
export async function loadCardFonts(): Promise<CardFonts> {
  const ui = `"Roboto", system-ui, sans-serif`;
  const brand = `"Unbounded", ${ui}`;
  await Promise.all([document.fonts.load(`700 26px ${ui}`), document.fonts.load(`500 26px ${ui}`), document.fonts.load(`400 14px ${ui}`), document.fonts.load(`500 15px ${brand}`)]).catch(() => undefined);
  return { ui, brand, uiMetrics: ROBOTO_METRICS, brandMetrics: faceMetrics(500, brand) };
}

export interface CardContent {
  title: string;
  artist?: string;
  lines: readonly CardLine[];
  style: CardStyle;
  art: CardArt;
  fonts: CardFonts;
}

const WHITE_TEXT = "#ffffff";
const SECONDARY_TEXT = "rgba(255, 255, 255, 0.8)";
/** The word mark's ink on dark grounds (docs/brand.md). */
const BRAND_INK = "#ECE9FF";
/** The Crescendo wave, as BrandMark.tsx and build/icon.svg (viewBox 10 28.4 80 43.2, stroke 12). */
const WAVE = ["M16 48.5 C23 37.81 26 37.81 33 48.5", "M33 48.5 C40 63.2 43 63.2 50 48.5", "M50 48.5 C57 29.8 60 29.8 67 48.5", "M67 48.5 C74 71.21 77 71.21 84 48.5"];

/** Draws the card at [width]×[height] pixels into [ctx] (from its origin). */
export function drawLyricsCard(ctx: CanvasRenderingContext2D, width: number, height: number, card: CardContent): void {
  const { style, art, fonts } = card;
  const unit = width / (style.shape === "tall" ? 250 : 320);
  const u = (n: number) => n * unit;
  // Lengths laid out as Compose does, in whole pixels (type sizes stay fractional).
  const px = (n: number) => Math.round(n * unit);
  ctx.save();
  // Fractional glyph advances, as Android sets text (Chromium on Linux otherwise rounds them).
  ctx.textRendering = "geometricPrecision";
  ctx.clearRect(0, 0, width, height);
  // Rounded off (7% of the shorter side); outside the corners stays transparent in the PNG.
  ctx.beginPath();
  ctx.roundRect(0, 0, width, height, Math.min(width, height) * 0.07);
  ctx.clip();

  if (style.background === "artwork") {
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, width, height);
    drawCover(ctx, art, width, height);
    ctx.fillStyle = `rgba(0, 0, 0, ${art.artworkScrim})`;
    ctx.fillRect(0, 0, width, height);
  } else {
    const g = ctx.createLinearGradient(0, 0, 0, height);
    g.addColorStop(0, toHex(art.seed));
    g.addColorStop(1, toHex(mixOklab(art.seed, BLACK, 0.55)));
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = `rgba(0, 0, 0, ${art.colourScrim})`;
    ctx.fillRect(0, 0, width, height);
  }

  const centred = style.align === "centre";
  const pad = px(24);
  const inner = width - 2 * pad;
  const font = (weight: number, size: number, family = fonts.ui) => `${weight} ${size}px ${family}`;
  const measureWith = (f: string) => (s: string) => {
    ctx.font = f;
    return ctx.measureText(s).width;
  };

  // Header: the cover (52) beside the title (17 bold) over the artist (14, softer), centred on each other.
  const artSize = px(52);
  const gap = px(12);
  const um = fonts.uiMetrics;
  const titleFont = font(700, u(17));
  const artistFont = font(400, u(14));
  const textMax = inner - artSize - gap;
  const title = ellipsize(card.title, textMax, measureWith(titleFont));
  const artist = card.artist ? ellipsize(card.artist, textMax, measureWith(artistFont)) : undefined;
  // Cut short, a line takes all the room it was given (as Compose's ellipsized Text).
  const cut = title !== card.title || (!!card.artist && artist !== card.artist);
  const textWidth = cut ? textMax : Math.ceil(Math.max(measureWith(titleFont)(title), artist ? measureWith(artistFont)(artist) : 0));
  const rowWidth = artSize + gap + textWidth;
  const titleH = blockHeight(1, u(17), u(21), um);
  const colH = titleH + (artist ? blockHeight(1, u(14), u(18), um) : 0);
  const rowH = Math.max(artSize, colH);
  const headX = pad + (centred ? Math.round((inner - rowWidth) / 2) : 0);
  const artY = pad + Math.round((rowH - artSize) / 2);
  ctx.save();
  ctx.beginPath();
  ctx.roundRect(headX, artY, artSize, artSize, u(10));
  ctx.clip();
  if (art.cover) ctx.drawImage(art.cover, headX, artY, artSize, artSize);
  else {
    ctx.fillStyle = "rgba(255, 255, 255, 0.16)";
    ctx.fillRect(headX, artY, artSize, artSize);
  }
  ctx.restore();
  const textX = headX + artSize + gap;
  const colY = pad + Math.round((rowH - colH) / 2);
  ctx.textBaseline = "alphabetic";
  ctx.textAlign = "left";
  ctx.direction = "ltr";
  ctx.font = titleFont;
  ctx.fillStyle = WHITE_TEXT;
  ctx.fillText(title, textX, colY + Math.ceil(um.ascent * u(17)));
  if (artist) {
    ctx.font = artistFont;
    ctx.fillStyle = SECONDARY_TEXT;
    ctx.fillText(artist, textX, colY + titleH + Math.ceil(um.ascent * u(14)));
  }

  // Footer: the lockup, the bare wave and the word mark, 15 units.
  const fs = u(15);
  const footerH = Math.max(Math.round(fs * 0.8), blockHeight(1, fs, fs, fonts.brandMetrics));
  const footerTop = height - pad - footerH;
  drawLockup(ctx, fs, footerTop, footerH, centred ? "centre" : "start", pad, width, fonts);

  // The lines, as large as fits (up to 1×) between the header and the footer, centred in that space.
  const top = pad + rowH + px(16);
  const bottom = footerTop - px(16);
  const room = bottom - top;
  const lineMeasure: Measure = (s, size, bg) => measureWith(font(bg ? 500 : 700, size))(s);
  // Sized against Android's allowance for the header and footer (154 units), so both pick the same size.
  const fit = fitScale(card.lines, unit, inner, height - px(154), lineMeasure, um);
  const laid = card.lines.map((l) => {
    const size = lineBase(l.background) * fit * unit;
    return { line: l, size, rows: wrapText(l.text, inner, (s) => lineMeasure(s, size, l.background)) };
  });
  const lineGap = px(8);
  const total = laid.reduce((h, l) => h + blockHeight(l.rows.length, l.size, l.size * 1.2, um), 0) + lineGap * Math.max(0, laid.length - 1);
  let y = top + Math.max(0, Math.round((room - total) / 2));
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, top, width, room);
  ctx.clip();
  for (const l of laid) {
    const rtl = isRtl(l.line.text);
    ctx.font = font(l.line.background ? 500 : 700, l.size);
    ctx.fillStyle = l.line.background ? SECONDARY_TEXT : WHITE_TEXT;
    ctx.direction = rtl ? "rtl" : "ltr";
    ctx.textAlign = centred ? "center" : "start";
    const x = centred ? width / 2 : rtl ? width - pad : pad;
    const step = Math.ceil(l.size * 1.2);
    let baseline = y + Math.ceil(um.ascent * l.size);
    for (const row of l.rows) {
      ctx.fillText(row, x, baseline);
      baseline += step;
    }
    y += blockHeight(l.rows.length, l.size, l.size * 1.2, um) + lineGap;
  }
  ctx.restore();
  ctx.restore();
}

/**
 * The brand's lockup in its ink, [height] tall from [top]: the wave (0.8 × [fs] tall) centred in
 * it, a 0.3 × [fs] gap, and "hocket" in Unbounded 500 set as one Compose line.
 */
function drawLockup(ctx: CanvasRenderingContext2D, fs: number, top: number, height: number, align: "start" | "centre", pad: number, width: number, fonts: CardFonts): void {
  const markH = Math.round(fs * 0.8);
  const scale = markH / 43.2;
  const markW = Math.round(80 * scale);
  const space = Math.round(fs * 0.3);
  ctx.font = `500 ${fs}px ${fonts.brand}`;
  ctx.letterSpacing = `${-0.03 * fs}px`;
  const word = ctx.measureText("hocket");
  const total = markW + space + Math.ceil(word.width);
  const x = pad + (align === "centre" ? Math.round((width - 2 * pad - total) / 2) : 0);
  ctx.save();
  ctx.translate(x, top + Math.round((height - markH) / 2));
  ctx.scale(scale, scale);
  ctx.translate(-10, -28.4);
  ctx.strokeStyle = BRAND_INK;
  ctx.lineWidth = 12;
  ctx.lineCap = "round";
  for (const d of WAVE) ctx.stroke(new Path2D(d));
  ctx.restore();
  ctx.fillStyle = BRAND_INK;
  ctx.textAlign = "left";
  ctx.direction = "ltr";
  ctx.textBaseline = "alphabetic";
  const textH = blockHeight(1, fs, fs, fonts.brandMetrics);
  ctx.fillText("hocket", x + markW + space, top + Math.round((height - textH) / 2) + Math.ceil(fonts.brandMetrics.ascent * fs));
  ctx.letterSpacing = "0px";
}

/** The card as a PNG, [EXPORT_WIDTH] pixels wide. */
export async function renderCardPng(card: CardContent): Promise<Uint8Array> {
  const canvas = document.createElement("canvas");
  canvas.width = EXPORT_WIDTH;
  canvas.height = cardHeight(card.style.shape, EXPORT_WIDTH);
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no 2d context");
  drawLyricsCard(ctx, canvas.width, canvas.height, card);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (!blob) throw new Error("couldn't encode the card");
  return new Uint8Array(await blob.arrayBuffer());
}
