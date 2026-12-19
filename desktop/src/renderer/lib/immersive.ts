// Immersive artwork (docs/design.md, "Immersive artwork"): the fullscreen
// player's artwork edge to edge, carried on past its edge by a reflection or by
// its own colours, or the usual card. The core decides which
// (hocket_core::artwork, over IPC); this side reads the cover's pixels from a
// canvas and draws the continuation, once per track and window size, as a
// still on a canvas: nothing redraws per frame.
import { useEffect, useMemo, useRef, useState } from "react";
import type { ArtworkEdge, ArtworkLayout, ImmersiveArtwork } from "@core/api";
import { bridge } from "../core/bridge";
import { resolveArtwork } from "../components/Artwork";
import { useApp } from "../store/app";
import { largeArtworkSize } from "./artwork-size";
import { BLACK, composite, contrast, mix, roundRgb, WHITE, type Rgb } from "./contrast";

/** What the classifier gets: the cover at this side (it resamples to 128 itself). */
const SIDE = 256;
const CLASSIFY_CACHE_CAP = 32;
const cache = new Map<string, ArtworkLayout | undefined>();

export function loadImage(url: string): Promise<HTMLImageElement | undefined> {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.decoding = "async";
  img.src = url;
  return img.decode().then(() => (img.width ? img : undefined), () => undefined);
}

/** The layout for the cover at `url` (cached per URL and preference). */
export async function classify(url: string, preference: ImmersiveArtwork, dark: boolean): Promise<ArtworkLayout | undefined> {
  const key = `${url}|${preference}|${dark}`;
  if (cache.has(key)) {
    const hit = cache.get(key);
    cache.delete(key);
    cache.set(key, hit);
    return hit;
  }
  const img = await loadImage(url);
  let layout: ArtworkLayout | undefined;
  if (img) {
    const scale = Math.min(1, SIDE / Math.max(img.width, img.height));
    const w = Math.max(1, Math.round(img.width * scale));
    const h = Math.max(1, Math.round(img.height * scale));
    const c = document.createElement("canvas");
    c.width = w;
    c.height = h;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    if (ctx) {
      ctx.drawImage(img, 0, 0, w, h);
      const data = ctx.getImageData(0, 0, w, h).data;
      c.width = c.height = 0;
      // No face detection on the desktop yet: faces only rule a mirror out, so a portrait may mirror.
      layout = await bridge().artworkLayout(new Uint8Array(data.buffer, data.byteOffset, data.byteLength), w, h, { faces: [], preference, theme: dark ? "dark" : "light" }).catch(() => undefined);
    }
  }
  if (cache.has(key)) cache.delete(key);
  cache.set(key, layout);
  while (cache.size > CLASSIFY_CACHE_CAP) {
    const oldest = cache.keys().next().value as string | undefined;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
  return layout;
}

/**
 * Everything the fullscreen player shows of one cover, ready to draw: the artwork (decoded at
 * full size) and its layout. The player switches to a cover only once its scene is ready, and
 * switches the artwork, the layout and the continuation together, so they never disagree on
 * screen (a new cover beside the old continuation, or beside one still fading in).
 */
export interface Scene {
  coverArt: string;
  url: string | undefined;
  img: HTMLImageElement | undefined;
  /** Undefined without the native core (or for a cover that could not be read): a card. */
  layout: ArtworkLayout | undefined;
  /** Still being prepared: the last scene's layout around no image (a placeholder), see [useScene]. */
  pending?: boolean;
}

/** A React key for a scene on screen (a pending one and the ready one it becomes are both there while it fades in). */
export const sceneKey = (s: Scene) => (s.pending ? `${s.coverArt}~pending` : s.coverArt);

/** Scenes being prepared or ready, most recent last; a few are kept (the current, the next, the last). */
const scenes = new Map<string, Promise<Scene>>();
const ready = new Map<string, Scene>();
const KEEP = 3;

/** The scene for `coverArt`, prepared once and cached (call it ahead of time for the next track). */
export function prepareScene(coverArt: string, preference: ImmersiveArtwork, dark: boolean): Promise<Scene> {
  const size = largeArtworkSize(useApp.getState().batterySaver);
  const key = `${coverArt}|${preference}|${dark}|${size}`;
  let p = scenes.get(key);
  if (p) {
    scenes.delete(key);
    scenes.set(key, p);
    return p;
  }
  p = Promise.all([
    resolveArtwork(coverArt, size).then(async (url) => ({ url, img: url ? await loadImage(url) : undefined })),
    resolveArtwork(coverArt, 300).then((url) => (url ? classify(url, preference, dark) : undefined)),
  ]).then(([{ url, img }, layout]) => {
    const scene = { coverArt, url, img, layout };
    if (scenes.has(key)) ready.set(key, scene);
    return scene;
  });
  scenes.set(key, p);
  for (const old of [...scenes.keys()].slice(0, Math.max(0, scenes.size - KEEP))) {
    scenes.delete(old);
    const gone = ready.get(old);
    if (gone) gone.img = undefined;
    ready.delete(old);
  }
  return p;
}

/**
 * The scene to show for `coverArt`, once ready (at once for one prepared ahead, the next track's).
 * Until then a pending one: the last ready scene's layout (so the layout does not jump to a card and
 * back) with no image, a placeholder, never the last cover itself (#147). Undefined without a cover,
 * or before the first.
 */
export function useScene(coverArt: string | undefined, preference: ImmersiveArtwork, dark: boolean): Scene | undefined {
  const key = coverArt ? `${coverArt}|${preference}|${dark}` : undefined;
  const [scene, setScene] = useState<Scene | undefined>(() => (key ? ready.get(key) : undefined));
  const cached = key ? ready.get(key) : undefined;
  if (cached && cached !== scene) setScene(cached);
  useEffect(() => {
    if (!coverArt) {
      setScene(undefined);
      return;
    }
    let alive = true;
    void prepareScene(coverArt, preference, dark).then((s) => alive && setScene(s));
    return () => {
      alive = false;
    };
  }, [coverArt, preference, dark]);
  const current = coverArt && scene?.coverArt === coverArt ? scene : undefined;
  const last = useRef<Scene | undefined>(undefined);
  if (!coverArt) last.current = undefined;
  else if (current) last.current = current;
  const held = last.current;
  // One object while it waits: the consumers compare scenes by identity.
  const pending = useMemo<Scene | undefined>(
    () => (coverArt && !current && held ? { coverArt, url: undefined, img: undefined, layout: held.layout, pending: true } : undefined),
    [coverArt, current, held],
  );
  return current ?? pending;
}

/**
 * Which way the continuation runs from the artwork: "bottom" (artwork on top, full width),
 * "right" (artwork on the left, full height) or "left" (artwork on the right, full height; with
 * "right", centred artwork carried on both ways).
 */
export type Orientation = "bottom" | "right" | "left";

/** A `0xRRGGBB` colour as CSS. */
export const hex = (c: number) => `#${(c & 0xffffff).toString(16).padStart(6, "0")}`;

/** `colors` averaged over a window of 2·radius + 1: the same edge, blurred sideways. */
export function soften(colors: number[], radius: number): number[] {
  return colors.map((_, i) => {
    const span = colors.slice(Math.max(0, i - radius), i + radius + 1);
    const ch = (shift: number) => Math.round(span.reduce((a, c) => a + ((c >> shift) & 255), 0) / span.length);
    return (ch(16) << 16) | (ch(8) << 8) | ch(0);
  });
}

/**
 * One colour carried on: the artwork already ends in it, so no fade and no blur at the seam. The
 * core says so ("extend:flat"); a plain but textured edge ("extend:plain") may smooth into one
 * colour too, yet fades in like any other extension.
 */
export function isFlat(edge: ArtworkEdge): boolean {
  return edge.style === "extend" && edge.reason === "extend:flat";
}

const DARK_FG: Rgb = { r: 0x1c, g: 0x1b, b: 0x1f };
const rgbOf = (c: number): Rgb => ({ r: (c >> 16) & 255, g: (c >> 8) & 255, b: c & 255 });

/**
 * The scrim (white under dark controls, black under light ones) that `light` controls need over
 * `edge`'s colours to reach 4.5:1: what the core works out for its own choice, for the other one.
 */
export function scrimFor(edge: ArtworkEdge, light: boolean, textAlpha = 1): number {
  const fg = light ? DARK_FG : WHITE;
  const under = light ? WHITE : BLACK;
  /** The text (at `textAlpha`, like muted text) against what it is drawn on. */
  const ok = (bg: Rgb) => contrast(composite(fg, textAlpha, bg), bg) >= 4.5;
  let need = 0;
  for (const c of [...edge.edgeColors, edge.baseColor].map(rgbOf)) {
    if (ok(c)) continue;
    let lo = 0;
    let hi = 1;
    for (let i = 0; i < 12; i++) {
      const mid = (lo + hi) / 2;
      if (ok(composite(under, mid, c))) hi = mid;
      else lo = mid;
    }
    need = Math.max(need, hi);
  }
  return Math.min(0.85, need);
}

/** Muted text's alpha (--fg-muted): what a view over the extension holds at 4.5:1 too. */
const MUTED_ALPHA = 0.8;

/**
 * Whether a view can sit on `edge`'s colour, carried on to the window's edge, rather than on the
 * moving blur: a crisp flat edge whose colour holds text in its tone, muted text included, at
 * 4.5:1 with no scrim (so nothing tints the colour, over the artwork's end or past it).
 */
export function carriesBehindView(edge: ArtworkEdge): boolean {
  return isFlat(edge) && edge.scrim === 0 && scrimFor(edge, edge.light, MUTED_ALPHA) === 0;
}

/** The lowest alpha of text in `edge`'s tone that still reaches 4.5:1 on its colours (dimmed lyrics). */
export function dimFor(edge: ArtworkEdge): number {
  const fg = edge.light ? DARK_FG : WHITE;
  let need = 0;
  for (const c of [...edge.edgeColors, edge.baseColor].map(rgbOf)) {
    let lo = 0;
    let hi = 1;
    for (let i = 0; i < 12; i++) {
      const mid = (lo + hi) / 2;
      if (contrast(composite(fg, mid, c), c) >= 4.5) hi = mid;
      else lo = mid;
    }
    need = Math.max(need, hi);
  }
  return Math.ceil(need * 100) / 100;
}

const ends = new WeakMap<HTMLImageElement, Rgb>();
/**
 * Where a reflection ends up: the average of the cover's bottom strip (what the reflection's
 * blur, carried far enough, comes to). Cached per image.
 */
export function endColour(img: HTMLImageElement): Rgb | undefined {
  const known = ends.get(img);
  if (known) return known;
  const c = document.createElement("canvas");
  c.width = 32;
  c.height = 4;
  const ctx = c.getContext("2d", { willReadFrequently: true });
  if (!ctx || !img.width) return undefined;
  const strip = Math.max(1, Math.round(img.height * 0.12));
  ctx.drawImage(img, 0, img.height - strip, img.width, strip, 0, 0, 32, 4);
  const d = ctx.getImageData(0, 0, 32, 4).data;
  c.width = c.height = 0;
  let r = 0;
  let g = 0;
  let b = 0;
  for (let i = 0; i < d.length; i += 4) {
    r += d[i]!;
    g += d[i + 1]!;
    b += d[i + 2]!;
  }
  const n = d.length / 4;
  const end = { r: Math.round(r / n), g: Math.round(g / n), b: Math.round(b / n) };
  ends.set(img, end);
  return end;
}

/**
 * `bg` darkened (under light text) or lightened (under dark text, `light`), keeping its hue, just
 * enough that text at `textAlpha` over it reaches 4.5:1.
 */
export function toneForText(bg: Rgb, light: boolean, textAlpha = 1): Rgb {
  const fg = light ? DARK_FG : WHITE;
  const toward = light ? WHITE : BLACK;
  for (let t = 0; t <= 1.0001; t += 0.01) {
    const c = roundRgb(mix(bg, toward, t));
    if (contrast(composite(fg, textAlpha, c), c) >= 4.6) return c;
  }
  return toward;
}

/**
 * After a draw: the scrim (white under dark text when `light`, black under light text) that text
 * at `textAlpha` needs over what the canvas shows between rows `from` and `to` (device px), so the
 * part nearest the artwork (where a reflection, or an extension's bridge, still shows the
 * artwork's own detail) reads as well as the colours along the edge. Sampled every 4 px.
 */
export function scrimOver(canvas: HTMLCanvasElement, from: number, to: number, light: boolean, textAlpha: number, max = 0.7): number {
  const ctx = canvas.getContext("2d");
  const y0 = Math.max(0, Math.floor(from));
  const h = Math.min(canvas.height, Math.ceil(to)) - y0;
  if (!ctx || h <= 0) return 0;
  const d = ctx.getImageData(0, y0, canvas.width, h).data;
  const fg = light ? DARK_FG : WHITE;
  const under = light ? WHITE : BLACK;
  const ok = (bg: Rgb) => contrast(composite(fg, textAlpha, bg), bg) >= 4.6;
  let need = 0;
  for (let y = 0; y < h; y += 4) {
    for (let x = 0; x < canvas.width; x += 4) {
      const i = (y * canvas.width + x) * 4;
      if (d[i + 3]! < 200) continue;
      const c = { r: d[i]!, g: d[i + 1]!, b: d[i + 2]! };
      if (ok(composite(under, need, c))) continue;
      let lo = need;
      let hi = max;
      for (let k = 0; k < 10; k++) {
        const mid = (lo + hi) / 2;
        if (ok(composite(under, mid, c))) hi = mid;
        else lo = mid;
      }
      need = hi;
      if (need >= max) return max;
    }
  }
  return need;
}

const toned = new WeakMap<ArtworkEdge, Map<string, ArtworkEdge>>();
/**
 * `edge` under controls that are `light` (dark text) or not, whatever the core chose for it alone:
 * where two continuations share the controls (centred artwork) and disagree, both follow the app's
 * theme, and the one that did not gets the scrim that choice needs. With `textAlpha` below 1 the
 * scrim is enough for text that faint too (muted text over the side panel's continuation). The
 * same object for the same edge and choice, so it draws once.
 */
export function withTone(edge: ArtworkEdge, light: boolean, textAlpha = 1): ArtworkEdge {
  if (edge.light === light && textAlpha === 1) return edge;
  const key = `${light}|${textAlpha}`;
  let byKey = toned.get(edge);
  if (!byKey) toned.set(edge, (byKey = new Map()));
  let t = byKey.get(key);
  if (!t) {
    const own = edge.light === light ? edge.scrim : 0;
    t = { ...edge, light, scrim: Math.max(own, scrimFor(edge, light, textAlpha)) };
    byKey.set(key, t);
  }
  return t;
}

/** The share of the artwork that fades into the continuation (the CSS mask on .np-art matches it). */
export const FEATHER = 0.3;
/** The share of the artwork that fades into a flat extension (its colour, not a blurred copy). */
export const CRISP_FEATHER = 0.04;
/**
 * A frame of the carried-on colour at least this deep (a share of the cover, the core's
 * [ArtworkMetrics.frame]) ends the art in a hard edge of its own: beside a view only the frame fades.
 */
export const FRAME_MIN = 0.02;

/**
 * How much of the artwork stays solid beside a view, as a share of its side (the CSS mask on .np-art
 * then fades the rest): all but its last FEATHER, so the view's text keeps off its detail; but
 * where the art sits in a frame of the colour carried on, all but that frame (at most all but its
 * last CRISP_FEATHER, as with the artwork alone), so the art keeps the hard edge it has on its
 * other sides rather than dissolving into its own frame, even where a view's edge reaches over it
 * (at about 3:2). The player asks only when that colour carries on under the view (data-carry).
 */
export function solidBesideView(edge: ArtworkEdge): number {
  const frame = edge.metrics.frame ?? 0;
  if (!isFlat(edge) || frame < FRAME_MIN) return 1 - FEATHER;
  return Math.min(1 - CRISP_FEATHER, Math.max(1 - FEATHER, 1 - frame));
}
/** Blur at the seam and far from it, as shares of the artwork's side. */
// Strong enough at the seam that a thin strip along the artwork's edge (a shadow, a border)
// averages away instead of reading, doubled by its own reflection, as a band.
const BLUR_NEAR = 0.07;
const BLUR_MID = 0.1;
const BLUR_FAR = 0.14;

/**
 * The artwork with its reflection below it, padded on every side by reflection too, blurred by
 * `blur` px: what both sides of the seam are cut from. Blurring the two together keeps the seam
 * continuous, and the padding keeps the canvas edges from blurring into transparency.
 */
function mirrored(source: CanvasImageSource, W: number, S: number, blur: number): { canvas: HTMLCanvasElement; pad: number } {
  const pad = Math.ceil(blur * 3);
  const c = scratch();
  c.width = W + 2 * pad;
  c.height = 2 * S + pad;
  const ctx = c.getContext("2d");
  if (!ctx) return { canvas: c, pad };
  const tile = scratch();
  tile.width = c.width;
  tile.height = c.height;
  const t = tile.getContext("2d");
  if (t) {
    for (const [sx, dx] of [[1, pad], [-1, pad], [-1, pad + 2 * W]] as const) {
      // The artwork, then flipped below it; the side copies are mirrored horizontally.
      t.save();
      t.translate(dx, 0);
      t.scale(sx, 1);
      t.drawImage(source, 0, 0, W, S);
      t.translate(0, 2 * S);
      t.scale(1, -1);
      t.drawImage(source, 0, 0, W, S);
      t.restore();
    }
  }
  ctx.filter = blur > 0 ? `blur(${blur}px)` : "none";
  ctx.drawImage(tile, 0, 0);
  // A large blur comes back a few percent see-through even where the artwork is opaque; the same
  // blur again on top makes it opaque without changing its colour (else whatever lies beneath
  // shows through, more on one side of the seam than the other).
  if (blur > 0) ctx.drawImage(tile, 0, 0);
  return { canvas: c, pad };
}

/**
 * Draws the continuation into `canvas` (sized to the player, in CSS px × dpr): for
 * "bottom", from the artwork's lower part down (the full width at the top); for
 * "right", from its right part rightwards (the full height at the left). The seam
 * never cuts over: the artwork fades out over its last FEATHER (a CSS mask) onto a
 * blurred copy of itself drawn here, and the continuation starts at that same blur.
 * Except a flat extension ([isFlat]): the artwork already ends in that one colour, so
 * only its last CRISP_FEATHER fades, onto that colour, which carries on with the cover's
 * grain drawn over it (so a texture does not stop dead at the seam).
 * Mirror: the reflection, blurring further with distance. Extend: a short blurred
 * reflection bridging into the colours along the edge, softening sideways with
 * distance. Both fade out (to the fluid background beneath) except over a light
 * continuation or one flat colour, which carry on in their own colour. Then the
 * scrim the core worked out for 4.5:1, and from the controls down a partial fade to
 * black under light controls or white under dark ones (the controls follow the app's
 * theme unless the cover is almost all dark or light).
 * "left" is "right" mirrored: from the artwork's left part leftwards (the full height at the
 * right), the artwork flipped before it is carried on. With `split` (centred artwork, carried on
 * both ways) the blurred copy under the artwork covers only this side's half of it, so the other
 * side's copy shows under the other half. Without `bottomFade` (the side panel, where the
 * continuation carries on in its base colour past the canvas) no fade over the controls; with
 * `baseFill` the continuation always lies on its base colour (never on what is beneath), so the
 * canvas ends in exactly the colour that carries on past it.
 */
export function drawContinuation(...args: Parameters<typeof draw>): void {
  try {
    draw(...args);
  } finally {
    // The working canvases are large (the artwork's side and more, twice or three times over, per
    // side); give their memory back now rather than at the next collection.
    for (const c of temps.splice(0)) c.width = c.height = 0;
  }
}

/** Working canvases made during a draw, released when it ends. */
const temps: HTMLCanvasElement[] = [];
function scratch(): HTMLCanvasElement {
  const c = document.createElement("canvas");
  temps.push(c);
  return c;
}

function draw(canvas: HTMLCanvasElement, img: HTMLImageElement | undefined, edge: ArtworkEdge, orientation: Orientation, controls?: { top: number; bottom: number }, { split = false, bottomFade = true, baseFill = false }: { split?: boolean; bottomFade?: boolean; baseFill?: boolean } = {}): void {
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  // Work in "bottom" terms: for "right", transpose the canvas (x↔y) and the image; for "left",
  // mirror both left to right first.
  const side = orientation !== "bottom";
  const left = orientation === "left";
  const W = side ? canvas.height : canvas.width;
  const H = side ? canvas.width : canvas.height;
  const S = W; // the artwork's side: the full width (or, beside it, the full height)
  if (H <= S) return;
  let source: CanvasImageSource | undefined = img;
  if (img && side) {
    const t = scratch();
    t.width = img.height;
    t.height = img.width;
    const tc = t.getContext("2d");
    if (tc) {
      if (left) tc.setTransform(0, -1, 1, 0, 0, img.width);
      else tc.setTransform(0, 1, 1, 0, 0, 0);
      tc.drawImage(img, 0, 0);
      source = t;
    }
  }
  if (left) ctx.setTransform(0, 1, -1, 0, canvas.width, 0);
  else if (side) ctx.setTransform(0, 1, 1, 0, 0, 0);
  const region = H - S;
  const flat = isFlat(edge);
  const band0 = Math.round(S * (1 - (flat ? CRISP_FEATHER : FEATHER)));
  // A flat edge's colour starts under the artwork's last FEATHER, not only its last CRISP_FEATHER:
  // beside a view the artwork fades out over that, onto its own colour (no band where it starts).
  const fill0 = flat ? Math.round(S * (1 - FEATHER)) : band0;
  if (flat || edge.light || baseFill) {
    ctx.fillStyle = hex(edge.baseColor);
    ctx.fillRect(0, fill0, W, H - fill0);
  }
  if (flat) {
    const pattern = ctx.createPattern(grainTile(edge.metrics.grain ?? 0), "repeat");
    if (pattern) {
      ctx.fillStyle = pattern;
      ctx.fillRect(0, fill0, W, H - fill0);
    }
  }
  /** Draws `paint` into a layer below the seam, masked to `stops` ([fraction of S from the seam, alpha]). */
  const band = (stops: [number, number][], paint: (c: CanvasRenderingContext2D) => void) => {
    const layer = scratch();
    layer.width = W;
    layer.height = region;
    const lc = layer.getContext("2d");
    if (!lc) return;
    paint(lc);
    lc.globalCompositeOperation = "destination-in";
    const g = lc.createLinearGradient(0, 0, 0, region);
    for (const [y, a] of stops) g.addColorStop(Math.min(1, (y * S) / region), `rgba(0,0,0,${a})`);
    lc.fillStyle = g;
    lc.fillRect(0, 0, W, region);
    ctx.drawImage(layer, 0, S);
  };
  const near = source && !flat ? mirrored(source, W, S, BLUR_NEAR * S) : undefined;
  const reflection = (m: { canvas: HTMLCanvasElement; pad: number }) => (c: CanvasRenderingContext2D) => c.drawImage(m.canvas, m.pad, S, W, region, 0, 0, W, region);
  /**
   * The artwork blurred, under all of it (its fading, vignetted edge shows it) and on past the
   * seam as one image, so nothing meets at the seam; masked past it to `after` ([fraction of S
   * from the seam, alpha]).
   */
  const nearAcross = (after: [number, number][]) => {
    if (!near) return;
    const h = Math.min(H, near.canvas.height);
    const layer = scratch();
    layer.width = W;
    layer.height = h;
    const lc = layer.getContext("2d");
    if (!lc) return;
    lc.drawImage(near.canvas, near.pad, 0, W, h, 0, 0, W, h);
    lc.globalCompositeOperation = "destination-in";
    const g = lc.createLinearGradient(0, 0, 0, h);
    if (split) {
      g.addColorStop(0, "rgba(0,0,0,0)");
      g.addColorStop((0.4 * S) / h, "rgba(0,0,0,0)");
      g.addColorStop((0.55 * S) / h, "rgba(0,0,0,1)");
    } else {
      g.addColorStop(0, "rgba(0,0,0,1)");
    }
    for (const [y, a] of after) g.addColorStop(Math.min(1, (S + y * S) / h), `rgba(0,0,0,${a})`);
    lc.fillStyle = g;
    lc.fillRect(0, 0, W, h);
    ctx.drawImage(layer, 0, 0);
  };
  if (edge.style === "mirror" && near && source) {
    band([[0, 1], [0.5, 1], [0.9, 0]], reflection(mirrored(source, W, S, BLUR_FAR * S)));
    band([[0, 1], [0.08, 1], [0.3, 0]], reflection(mirrored(source, W, S, BLUR_MID * S)));
    nearAcross([[0, 1], [0.03, 1], [0.14, 0]]);
  } else if (edge.style === "extend") {
    const across = (colors: number[]) => (c: CanvasRenderingContext2D) => {
      const g = c.createLinearGradient(0, 0, W, 0);
      colors.forEach((col, i) => g.addColorStop(colors.length > 1 ? i / (colors.length - 1) : 0, hex(col)));
      c.fillStyle = g;
      c.fillRect(0, 0, W, region);
    };
    if (!flat) {
      band([[0, 1], [0.5, 1], [0.9, 0]], across(soften(edge.edgeColors, 6)));
      band([[0, 1], [0.15, 1], [0.45, 0]], across(soften(edge.edgeColors, 2)));
    }
    if (near && source) band([[0, 1], [0.1, 1], [0.25, 0]], reflection(mirrored(source, W, S, BLUR_MID * S)));
    nearAcross([[0, 1], [0.08, 0]]);
  }
  // Where the scrim is at full strength: the controls start right at the seam below the artwork,
  // but a little way past it beside the artwork, so there it can come in more gently.
  const full = flat ? S + 0.12 * S : side ? S + 0.06 * S : S;
  // The scrim the controls need: it comes in under the artwork's fading edge (or, past a crisp
  // flat edge, just after it).
  if (edge.scrim > 0) {
    const rgb = edge.light ? "255,255,255" : "0,0,0";
    const from = flat ? S : band0;
    const g = ctx.createLinearGradient(0, from, 0, full);
    eased(g, rgb, 0, edge.scrim);
    ctx.fillStyle = g;
    ctx.fillRect(0, from, W, H - from);
  }
  // Back to screen terms (mirrored for "left").
  if (left) ctx.setTransform(-1, 0, 0, 1, canvas.width, 0);
  else ctx.setTransform(1, 0, 0, 1, 0, 0);
  if (!bottomFade) {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    return;
  }
  // Over the controls (`controls`: their top and bottom in canvas px; in screen terms, whichever
  // way the continuation runs) it fades part of the way to the controls' opposite: black under
  // light controls, white under dark ones. It comes in a little above them and is at full
  // strength by their bottom, so it covers all of them. Beside the artwork it comes in across
  // the seam too, under the artwork's fading edge.
  const rgb = edge.light ? "255,255,255" : "0,0,0";
  const x0 = side ? (flat ? S : band0) : 0;
  const lead = 0.08 * canvas.height;
  const top = Math.max(side ? 0 : band0, Math.min(controls ? controls.top - lead : side ? canvas.height * 0.3 : S, canvas.height - 1));
  const end = controls ? Math.max(top + 1, Math.min(controls.bottom, canvas.height)) : canvas.height;
  const layer = scratch();
  layer.width = canvas.width - x0;
  layer.height = canvas.height - top;
  const lc = layer.getContext("2d");
  if (!lc) return;
  const down = lc.createLinearGradient(0, 0, 0, end - top);
  eased(down, rgb, 0, BOTTOM_FADE);
  lc.fillStyle = down;
  lc.fillRect(0, 0, layer.width, layer.height);
  if (side) {
    lc.globalCompositeOperation = "destination-in";
    // Centred, the fade sits in both bottom corners: it comes in more slowly there, so the two
    // read as one vignette rather than as edges beside the artwork.
    const across = lc.createLinearGradient(0, 0, Math.max(1, (split ? S + 0.3 * S : full) - x0), 0);
    eased(across, "0,0,0", 0, 1);
    lc.fillStyle = across;
    lc.fillRect(0, 0, layer.width, layer.height);
  }
  ctx.drawImage(layer, x0, top);
}

/** Grain tiles by amplitude (sRGB levels), kept: the same few serve every cover. */
const grainTiles = new Map<number, HTMLCanvasElement>();
/**
 * A tile of grain about `grain` levels (the core's [ArtworkMetrics.grain], at least a faint one,
 * which also dithers the flat colour): each pixel lightens or darkens a little, from a fixed seed
 * so a cover always draws the same.
 */
export function grainTile(grain: number): HTMLCanvasElement {
  const amp = Math.round(Math.min(6, Math.max(1.5, grain * 2)) * 2) / 2;
  const hit = grainTiles.get(amp);
  if (hit) return hit;
  const T = 128;
  const c = document.createElement("canvas");
  c.width = c.height = T;
  const ctx = c.getContext("2d");
  if (ctx) {
    const d = ctx.createImageData(T, T);
    let seed = 0x2545f491;
    for (let i = 0; i < T * T; i++) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      // Triangular noise in [-1, 1]: grain-like, rarely at full amplitude.
      const n = ((seed & 0xffff) + (seed >>> 16)) / 65535 - 1;
      const v = n > 0 ? 255 : 0;
      d.data.set([v, v, v, Math.round((Math.abs(n) * amp * 255) / 128)], i * 4);
    }
    ctx.putImageData(d, 0, 0);
  }
  grainTiles.set(amp, c);
  return c;
}

/**
 * Fills `g` from alpha `from` to `to` along a smoothstep: a straight ramp has a kink where it
 * starts and where it ends, and the eye reads that kink as an edge.
 */
function eased(g: CanvasGradient, rgb: string, from: number, to: number): void {
  for (let i = 0; i <= 8; i++) {
    const t = i / 8;
    g.addColorStop(t, `rgba(${rgb},${from + (to - from) * t * t * (3 - 2 * t)})`);
  }
}

/** How far the bottom of the window fades to black or white. */
const BOTTOM_FADE = 0.6;
