// The lyrics card (Android's LyricsShare.kt, the same design): the song's cover, title and artist
// at the top, the chosen lines, the brand's lockup at the bottom, over the blurred cover or a
// colour drawn from it. Drawn on a canvas, so the preview and the exported PNG come from the same
// code: every size is relative to the card's width (a 320-unit reference, 250 when tall), so the
// 1080-pixel export looks just like the preview.
import type { AmllLine } from "./lyrics-map";
import { BLACK, brightestPixel, mix, parseColor, scrimAlpha, toHex, type Rgb } from "./contrast";
import { extractAccent } from "./accent";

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

/** The lines' height at [fit] (rows of 1.2 × size, [gap] between lines). */
function linesHeight(lines: readonly CardLine[], fit: number, unit: number, width: number, gap: number, measure: Measure): number {
  let h = 0;
  for (const l of lines) {
    const size = lineBase(l.background) * fit * unit;
    h += wrapText(l.text, width, (s) => measure(s, size, l.background)).length * size * 1.2;
  }
  return h + gap * Math.max(0, lines.length - 1);
}

/** The largest scale (1 down to 0.4, in 0.05 steps) at which [lines] fit [room] pixels tall. */
export function fitScale(lines: readonly CardLine[], unit: number, width: number, room: number, measure: Measure): number {
  if (width <= 0 || room <= 0) return 0.4;
  const gap = 8 * unit;
  let f = 1;
  while (f > 0.4 + 1e-6 && linesHeight(lines, f, unit, width, gap, measure) > room) f = Math.round((f - 0.05) * 100) / 100;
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
  /** Black over the blurred cover: enough for white (and 80% white) text over its brightest part. */
  artworkScrim: number;
  /** The colour background's seed (the cover's accent) and the scrim it needs. */
  seed: Rgb;
  colourScrim: number;
}

const DARK_GREY: Rgb = { r: 0x44, g: 0x44, b: 0x44 };
/** The lyrics' scrim rule (Android's LyricsContrast): 80% white text at 4.5:1, never under 35% black. */
const cardScrim = (brightest: Rgb) => scrimAlpha(brightest, 0.8, 4.5, 0.35);

/** Blur of the background cover, as a share of the card's width. */
const BLUR = 0.07;

/** Loads [url] (a cover) and works out the card's colours from it. */
export async function loadCardArt(url: string | undefined): Promise<CardArt> {
  const cover = url ? await loadImage(url) : undefined;
  let artworkScrim = cardScrim(DARK_GREY);
  if (cover) {
    // The brightest part of the cover as the card shows it (blurred), the worst case for the text.
    const c = document.createElement("canvas");
    c.width = c.height = 48;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    if (ctx) {
      drawCover(ctx, cover, 48, 48);
      artworkScrim = cardScrim(brightestPixel(ctx.getImageData(0, 0, 48, 48).data));
    }
  }
  const accent = url ? await extractAccent(url).catch(() => undefined) : undefined;
  const seed = (accent && parseColor(accent)) || DARK_GREY;
  return { cover, artworkScrim, seed, colourScrim: cardScrim(seed) };
}

function loadImage(url: string): Promise<HTMLImageElement | undefined> {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.decoding = "async";
  img.src = url;
  return img.decode().then(() => (img.naturalWidth ? img : undefined), () => undefined);
}

/** The cover blurred over the whole [w]×[h] area (overscanned, so the blur's soft edge stays outside). */
function drawCover(ctx: CanvasRenderingContext2D, cover: HTMLImageElement, w: number, h: number): void {
  const blur = BLUR * w;
  const side = Math.max(w, h) + blur * 4;
  ctx.save();
  ctx.filter = `blur(${blur}px) saturate(1.2)`;
  ctx.drawImage(cover, (w - side) / 2, (h - side) / 2, side, side);
  ctx.restore();
}

/** The type the card is set in: the app's UI face, and the word mark's. */
export interface CardFonts {
  ui: string;
  brand: string;
}

/** The app's UI face (`--font-ui`) and the word mark's, loaded so the canvas can draw with them. */
export async function loadCardFonts(): Promise<CardFonts> {
  const ui = getComputedStyle(document.documentElement).getPropertyValue("--font-ui").trim() || "system-ui, sans-serif";
  const brand = `"Unbounded", ${ui}`;
  await Promise.all([document.fonts.load(`700 26px ${ui}`), document.fonts.load(`500 26px ${ui}`), document.fonts.load(`400 14px ${ui}`), document.fonts.load(`500 15px ${brand}`)]).catch(() => undefined);
  return { ui, brand };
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
  ctx.save();
  ctx.clearRect(0, 0, width, height);
  // Rounded off (7% of the shorter side); outside the corners stays transparent in the PNG.
  ctx.beginPath();
  ctx.roundRect(0, 0, width, height, Math.min(width, height) * 0.07);
  ctx.clip();

  if (style.background === "artwork") {
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, width, height);
    if (art.cover) drawCover(ctx, art.cover, width, height);
    ctx.fillStyle = `rgba(0, 0, 0, ${art.artworkScrim})`;
    ctx.fillRect(0, 0, width, height);
  } else {
    const g = ctx.createLinearGradient(0, 0, 0, height);
    g.addColorStop(0, toHex(art.seed));
    g.addColorStop(1, toHex(mix(art.seed, BLACK, 0.55)));
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = `rgba(0, 0, 0, ${art.colourScrim})`;
    ctx.fillRect(0, 0, width, height);
  }

  const centred = style.align === "centre";
  const pad = u(24);
  const inner = width - 2 * pad;
  const font = (weight: number, size: number, family = fonts.ui) => `${weight} ${size}px ${family}`;
  const measureWith = (f: string) => (s: string) => {
    ctx.font = f;
    return ctx.measureText(s).width;
  };

  // Header: the cover (52) beside the title (17 bold) over the artist (14, softer).
  const artSize = u(52);
  const gap = u(12);
  const titleFont = font(700, u(17));
  const artistFont = font(400, u(14));
  const textMax = inner - artSize - gap;
  const title = ellipsize(card.title, textMax, measureWith(titleFont));
  const artist = card.artist ? ellipsize(card.artist, textMax, measureWith(artistFont)) : undefined;
  const textWidth = Math.max(measureWith(titleFont)(title), artist ? measureWith(artistFont)(artist) : 0);
  const rowWidth = artSize + gap + textWidth;
  const headX = centred ? (width - rowWidth) / 2 : pad;
  ctx.save();
  ctx.beginPath();
  ctx.roundRect(headX, pad, artSize, artSize, u(10));
  ctx.clip();
  if (art.cover) ctx.drawImage(art.cover, headX, pad, artSize, artSize);
  else {
    ctx.fillStyle = "rgba(255, 255, 255, 0.16)";
    ctx.fillRect(headX, pad, artSize, artSize);
  }
  ctx.restore();
  const textX = headX + artSize + gap;
  const blockH = u(21) + (artist ? u(18) : 0);
  const blockTop = pad + (artSize - blockH) / 2;
  ctx.textBaseline = "middle";
  ctx.textAlign = "left";
  ctx.direction = "ltr";
  ctx.font = titleFont;
  ctx.fillStyle = WHITE_TEXT;
  ctx.fillText(title, textX, blockTop + u(21) / 2);
  if (artist) {
    ctx.font = artistFont;
    ctx.fillStyle = SECONDARY_TEXT;
    ctx.fillText(artist, textX, blockTop + u(21) + u(18) / 2);
  }

  // Footer: the lockup, the bare wave and the word mark, 15 units.
  const fs = u(15);
  const footerTop = height - pad - fs;
  drawLockup(ctx, fs, footerTop, centred ? "centre" : "start", pad, width, fonts.brand);

  // The lines, as large as fits (up to 1×) between the header and the footer, centred in that space.
  const top = pad + artSize + u(16);
  const bottom = footerTop - u(16);
  const room = bottom - top;
  const lineMeasure: Measure = (s, size, bg) => measureWith(font(bg ? 500 : 700, size))(s);
  const fit = fitScale(card.lines, unit, inner, room, lineMeasure);
  const laid = card.lines.map((l) => {
    const size = lineBase(l.background) * fit * unit;
    return { line: l, size, rows: wrapText(l.text, inner, (s) => lineMeasure(s, size, l.background)) };
  });
  const lineGap = u(8);
  const total = laid.reduce((h, l) => h + l.rows.length * l.size * 1.2, 0) + lineGap * Math.max(0, laid.length - 1);
  let y = top + Math.max(0, (room - total) / 2);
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
    for (const row of l.rows) {
      ctx.fillText(row, x, y + (l.size * 1.2) / 2);
      y += l.size * 1.2;
    }
    y += lineGap;
  }
  ctx.restore();
  ctx.restore();
}

/** The brand's lockup in its ink: the wave (0.8 × [fs] tall), a 0.3 × [fs] gap, "hocket" in Unbounded 500. */
function drawLockup(ctx: CanvasRenderingContext2D, fs: number, top: number, align: "start" | "centre", pad: number, width: number, brandFont: string): void {
  const markH = fs * 0.8;
  const scale = markH / 43.2;
  const markW = 80 * scale;
  ctx.font = `500 ${fs}px ${brandFont}`;
  ctx.letterSpacing = `${-0.03 * fs}px`;
  const word = ctx.measureText("hocket");
  const total = markW + fs * 0.3 + word.width;
  const x = align === "centre" ? (width - total) / 2 : pad;
  const mid = top + fs / 2;
  ctx.save();
  ctx.translate(x, mid - markH / 2);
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
  // Centred on the glyphs themselves (the word has no descenders).
  ctx.fillText("hocket", x + markW + fs * 0.3, mid + (word.actualBoundingBoxAscent - word.actualBoundingBoxDescent) / 2);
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
