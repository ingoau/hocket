// AndroidX Palette (androidx.palette 1.0), ported so a seed taken from the artwork here matches
// the one Android takes (ArtworkColors.seedFrom: maximumColorCount(16), vibrant ?: dominant ?: muted).
// The quantizer (ColorCutQuantizer), the default filter and the six default targets, as upstream.
import type { Rgb } from "./contrast";

export interface Swatch {
  rgb: Rgb;
  population: number;
}

export interface Palette {
  swatches: Swatch[];
  dominant?: Swatch;
  vibrant?: Swatch;
  muted?: Swatch;
}

const W = 5;
const MASK = (1 << W) - 1;
const qr = (c: number) => (c >> (W + W)) & MASK;
const qg = (c: number) => (c >> W) & MASK;
const qb = (c: number) => c & MASK;
const to888 = (r: number, g: number, b: number): Rgb => ({ r: r << 3, g: g << 3, b: b << 3 });

/** ColorUtils.RGBToHSL: hue in degrees, saturation and lightness 0..1 (in float, as Java). */
export function hsl(c: Rgb): [number, number, number] {
  const r = Math.fround(c.r / 255), g = Math.fround(c.g / 255), b = Math.fround(c.b / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b);
  const delta = Math.fround(max - min);
  const l = Math.fround((max + min) / 2);
  let h: number, s: number;
  if (max === min) h = s = 0;
  else {
    if (max === r) h = Math.fround(Math.fround((g - b) / delta) % 6);
    else if (max === g) h = Math.fround((b - r) / delta) + 2;
    else h = Math.fround((r - g) / delta) + 4;
    s = Math.fround(delta / (1 - Math.abs(2 * l - 1)));
  }
  h = Math.fround(h * 60) % 360;
  if (h < 0) h += 360;
  const clamp = (v: number, hi: number) => Math.min(hi, Math.max(0, v));
  return [clamp(h, 360), clamp(s, 1), clamp(l, 1)];
}

/** The default filter: not near white, near black, or the "red I line" (skin tones). */
function ignored(c: Rgb): boolean {
  const [h, s, l] = hsl(c);
  return l >= 0.95 || l <= 0.05 || (h >= 10 && h <= 37 && s <= 0.82);
}

/**
 * Where a box splits, given its colours' counts in order: at the first colour that brings the
 * running count to half the population (halved in integers, as Java), keeping one colour after it.
 */
export function splitIndex(counts: readonly number[], population: number): number {
  const mid = Math.floor(population / 2);
  let count = 0;
  for (let i = 0; i < counts.length; i++) {
    count += counts[i] as number;
    if (count >= mid) return Math.min(counts.length - 2, i);
  }
  return 0;
}

/** A box of the colour cube over colors[lower..upper], as ColorCutQuantizer.Vbox. */
class Vbox {
  minR = 0; maxR = 0; minG = 0; maxG = 0; minB = 0; maxB = 0; population = 0;
  constructor(private q: Quantizer, public lower: number, public upper: number) {
    this.fit();
  }

  get volume(): number {
    return (this.maxR - this.minR + 1) * (this.maxG - this.minG + 1) * (this.maxB - this.minB + 1);
  }

  get canSplit(): boolean {
    return this.upper + 1 - this.lower > 1;
  }

  fit(): void {
    const { colors, hist } = this.q;
    let minR = 32, minG = 32, minB = 32, maxR = -1, maxG = -1, maxB = -1, pop = 0;
    for (let i = this.lower; i <= this.upper; i++) {
      const c = colors[i] as number;
      pop += hist[c] as number;
      const r = qr(c), g = qg(c), b = qb(c);
      if (r > maxR) maxR = r;
      if (r < minR) minR = r;
      if (g > maxG) maxG = g;
      if (g < minG) minG = g;
      if (b > maxB) maxB = b;
      if (b < minB) minB = b;
    }
    Object.assign(this, { minR, maxR, minG, maxG, minB, maxB, population: pop });
  }

  split(): Vbox {
    const point = this.splitPoint();
    const box = new Vbox(this.q, point + 1, this.upper);
    this.upper = point;
    this.fit();
    return box;
  }

  private splitPoint(): number {
    const { colors, hist } = this.q;
    const rl = this.maxR - this.minR, gl = this.maxG - this.minG, bl = this.maxB - this.minB;
    const dim = rl >= gl && rl >= bl ? 0 : gl >= rl && gl >= bl ? 1 : 2;
    // Make the longest dimension the most significant, sort, and swap back.
    const swap = (c: number) => (dim === 1 ? (qg(c) << (W + W)) | (qr(c) << W) | qb(c) : dim === 2 ? (qb(c) << (W + W)) | (qg(c) << W) | qr(c) : c);
    for (let i = this.lower; i <= this.upper; i++) colors[i] = swap(colors[i] as number);
    colors.subarray(this.lower, this.upper + 1).sort();
    for (let i = this.lower; i <= this.upper; i++) colors[i] = swap(colors[i] as number);
    const counts = Array.from(colors.subarray(this.lower, this.upper + 1), (c) => hist[c] as number);
    return this.lower + splitIndex(counts, this.population);
  }

  average(): Swatch {
    const { colors, hist } = this.q;
    let r = 0, g = 0, b = 0, pop = 0;
    for (let i = this.lower; i <= this.upper; i++) {
      const c = colors[i] as number;
      const n = hist[c] as number;
      pop += n;
      r += n * qr(c);
      g += n * qg(c);
      b += n * qb(c);
    }
    // Java's Math.round(float): half up.
    const mean = (v: number) => Math.floor(Math.fround(v / pop) + 0.5);
    return { rgb: to888(mean(r), mean(g), mean(b)), population: pop };
  }
}

/** java.util.PriorityQueue's binary heap, so boxes of equal volume split in the same order. */
class Heap {
  private items: Vbox[] = [];
  private before = (a: Vbox, b: Vbox) => b.volume - a.volume < 0;
  get size(): number {
    return this.items.length;
  }

  offer(v: Vbox): void {
    const q = this.items;
    let k = q.length;
    q.push(v);
    while (k > 0) {
      const parent = (k - 1) >>> 1;
      const e = q[parent] as Vbox;
      if (!this.before(v, e)) break;
      q[k] = e;
      k = parent;
    }
    q[k] = v;
  }

  poll(): Vbox | undefined {
    const q = this.items;
    if (!q.length) return undefined;
    const result = q[0];
    const x = q.pop() as Vbox;
    const n = q.length;
    if (n) {
      let k = 0;
      const half = n >>> 1;
      while (k < half) {
        let child = 2 * k + 1;
        let c = q[child] as Vbox;
        const right = child + 1;
        if (right < n && this.before(q[right] as Vbox, c)) c = q[(child = right)] as Vbox;
        if (!this.before(c, x)) break;
        q[k] = c;
        k = child;
      }
      q[k] = x;
    }
    return result;
  }

  all(): Vbox[] {
    return this.items;
  }
}

class Quantizer {
  hist = new Int32Array(1 << 15);
  colors: Int32Array;
  swatches: Swatch[];

  constructor(rgba: ArrayLike<number>, maxColors: number) {
    const { hist } = this;
    for (let i = 0; i + 3 < rgba.length; i += 4) {
      const c = (((rgba[i] as number) >> 3) << (W + W)) | (((rgba[i + 1] as number) >> 3) << W) | ((rgba[i + 2] as number) >> 3);
      hist[c] = (hist[c] as number) + 1;
    }
    const distinct: number[] = [];
    for (let c = 0; c < hist.length; c++) {
      if (!hist[c]) continue;
      if (ignored(to888(qr(c), qg(c), qb(c)))) hist[c] = 0;
      else distinct.push(c);
    }
    this.colors = Int32Array.from(distinct);
    if (distinct.length <= maxColors) {
      this.swatches = distinct.map((c) => ({ rgb: to888(qr(c), qg(c), qb(c)), population: hist[c] as number }));
      return;
    }
    const pq = new Heap();
    pq.offer(new Vbox(this, 0, distinct.length - 1));
    while (pq.size < maxColors) {
      const box = pq.poll();
      if (!box || !box.canSplit) break;
      pq.offer(box.split());
      pq.offer(box);
    }
    this.swatches = pq.all().map((b) => b.average()).filter((s) => !ignored(s.rgb));
  }
}

interface Target {
  sat: [number, number, number];
  light: [number, number, number];
}

const LIGHT = [0.55, 0.74, 1] as [number, number, number];
const NORMAL = [0.3, 0.5, 0.7] as [number, number, number];
const DARK = [0, 0.26, 0.45] as [number, number, number];
const VIBRANT = [0.35, 1, 1] as [number, number, number];
const MUTED = [0, 0.3, 0.4] as [number, number, number];
/** In the order Palette.Builder adds them: each takes its swatch before the next may. */
const TARGETS: Target[] = [
  { light: LIGHT, sat: VIBRANT },
  { light: NORMAL, sat: VIBRANT },
  { light: DARK, sat: VIBRANT },
  { light: LIGHT, sat: MUTED },
  { light: NORMAL, sat: MUTED },
  { light: DARK, sat: MUTED },
];

/** Palette.from(pixels).maximumColorCount([maxColors]).generate(), from RGBA pixels. */
export function palette(rgba: ArrayLike<number>, maxColors = 16): Palette {
  const { swatches } = new Quantizer(rgba, maxColors);
  let dominant: Swatch | undefined;
  for (const s of swatches) if (!dominant || s.population > dominant.population) dominant = s;
  const maxPop = dominant ? dominant.population : 1;
  // Taken colours by RGB, as Palette's mUsedColors: two boxes may average to the same colour.
  const used = new Set<number>();
  const key = (c: Rgb) => (c.r << 16) | (c.g << 8) | c.b;
  const picked = TARGETS.map((t) => {
    let best: Swatch | undefined;
    let bestScore = 0;
    for (const s of swatches) {
      const [, sat, light] = hsl(s.rgb);
      if (sat < t.sat[0] || sat > t.sat[2] || light < t.light[0] || light > t.light[2] || used.has(key(s.rgb))) continue;
      const score = 0.24 * (1 - Math.abs(sat - t.sat[1])) + 0.52 * (1 - Math.abs(light - t.light[1])) + 0.24 * (s.population / maxPop);
      if (!best || score > bestScore) {
        best = s;
        bestScore = score;
      }
    }
    if (best) used.add(key(best.rgb));
    return best;
  });
  return { swatches, dominant, vibrant: picked[1], muted: picked[4] };
}

/** ArtworkColors.seedFrom's choice: the vibrant swatch, else the dominant, else the muted. */
export function paletteSeed(rgba: ArrayLike<number>): Rgb | undefined {
  const p = palette(rgba);
  return (p.vibrant ?? p.dominant ?? p.muted)?.rgb;
}

/** ArtworkColors.seedFor: a stable hue from [id]'s Java hash, at 55% saturation and lightness. */
export function seedFor(id: string): Rgb {
  let hash = 0;
  for (let i = 0; i < id.length; i++) hash = (Math.imul(hash, 31) + id.charCodeAt(i)) | 0;
  return hslToRgb(Math.abs(hash) % 360, 0.55, 0.55);
}

/** ColorUtils.HSLToColor. */
export function hslToRgb(h: number, s: number, l: number): Rgb {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const m = l - 0.5 * c;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const seg = Math.trunc(h / 60);
  const sectors: [number, number, number][] = [[c, x, 0], [x, c, 0], [0, c, x], [0, x, c], [x, 0, c], [c, 0, x]];
  const [r, g, b] = sectors[seg] ?? [0, 0, 0];
  const ch = (v: number) => Math.min(255, Math.max(0, Math.round(255 * (v + m))));
  return { r: ch(r), g: ch(g), b: ch(b) };
}
