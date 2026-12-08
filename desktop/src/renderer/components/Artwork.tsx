// Resolves cover art through Query.Artwork (fixed cache sizes) and renders it
// via the hocket-art:// protocol. Falls back to a neutral block.
import { useCallback, useEffect, useRef, useState } from "react";
import { artworkUrl, ARTWORK_SIZES } from "@shared/constants";
import { bridge } from "../core/bridge";
import { useActiveMix, useMixAlpha } from "../lib/automix-fade";
import { Icon } from "./Icon";

const ARTWORK_CACHE_CAP = 400;
const cache = new Map<string, Promise<string | undefined>>();
/**
 * The urls `cache` has settled on, read synchronously: a cover already resolved shows on a
 * remount's first render instead of a placeholder for one frame (the AutoMix fade swaps the
 * player's artwork for its two layers and back).
 */
const settled = new Map<string, string>();

/**
 * Forget every resolved cover. Offline (or with the server away) the core answers with whatever
 * size it kept, and the renderer only sees an opaque token, so it can't tell a stand-in from the
 * real size: everything is asked for again when the network or a server's reachability changes,
 * mounted covers included (one that found nothing offline gets its cover when the network is back).
 */
export function forgetArtwork(): void {
  cache.clear();
  settled.clear();
  for (const l of forgotten) l();
}

/** Mounted covers, told when everything is forgotten so they ask again (a placeholder from offline gets its cover). */
const forgotten = new Set<() => void>();

export function resolveArtwork(id: string | undefined, size: number): Promise<string | undefined> {
  if (!id) return Promise.resolve(undefined);
  const key = `${id}@${size}`;
  let p = cache.get(key);
  if (p) {
    cache.delete(key);
    cache.set(key, p);
    return p;
  }
  const asked: Promise<string | undefined> = bridge()
    .query({ type: "artwork", data: { id, size } })
    .then((r) => (r.type === "path" ? artworkUrl(r.data) : undefined))
    .catch(() => undefined)
    .then((u) => {
      // "No file" (offline, a failed fetch) is not remembered: the next view asks again.
      if (u === undefined && cache.get(key) === asked) cache.delete(key);
      if (u !== undefined && cache.get(key) === asked) settled.set(key, u);
      return u;
    });
  p = asked;
  cache.set(key, p);
  while (cache.size > ARTWORK_CACHE_CAP) {
    const oldest = cache.keys().next().value as string | undefined;
    if (oldest === undefined) break;
    cache.delete(oldest);
    settled.delete(oldest);
  }
  return p;
}

/**
 * How long a cover in a virtualised list (`dwell`) the renderer hasn't asked for yet waits before
 * it is asked for. A fast scroll mounts (and unmounts) hundreds of rows, and a core query, once
 * sent, can't be called back. Everything else (the player, the mini player, the now-playing
 * sidebar) asks at once: a wait there is a placeholder flashing on every track change.
 */
export const ARTWORK_DWELL_MS = 150;

/** Whether a cover waits `ARTWORK_DWELL_MS` before it is asked for: only in a list that asked to, and only for one not asked for yet. */
export function artworkWaits(dwell: boolean, id: string | undefined, asked: boolean): boolean {
  return dwell && !!id && !asked;
}

function useResolvedArtwork(id: string | undefined, size: number, dwell: boolean): { url: string | undefined; onError: () => void } {
  const key = `${id}@${size}`;
  // The url with the id and size it is for: on a change the last one is never returned, not even
  // for the render before the effect runs (that is another track's cover, #147).
  const [resolved, setResolved] = useState<{ key: string; url: string | undefined }>({ key: "", url: undefined });
  const [attempt, setAttempt] = useState(0);
  const retried = useRef<string | undefined>(undefined);
  const [epoch, setEpoch] = useState(0);
  useEffect(() => {
    const l = () => setEpoch((n) => n + 1);
    forgotten.add(l);
    return () => {
      forgotten.delete(l);
    };
  }, []);
  useEffect(() => {
    let alive = true;
    const ask = () => void resolveArtwork(id, size).then((u) => alive && setResolved({ key, url: u }));
    if (!artworkWaits(dwell, id, cache.has(key))) {
      ask();
      return () => {
        alive = false;
      };
    }
    const timer = setTimeout(ask, ARTWORK_DWELL_MS);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [id, size, key, attempt, epoch, dwell]);
  // The file behind a url can go (the core's image budget evicts covers the renderer still holds):
  // forget it and ask the core again, which fetches it anew. Once per cover; a second failure
  // leaves the placeholder.
  const onError = useCallback(() => {
    cache.delete(key);
    settled.delete(key);
    setResolved({ key, url: undefined });
    if (retried.current === key) return;
    retried.current = key;
    setAttempt((n) => n + 1);
  }, [key]);
  return { url: resolved.key === key ? resolved.url : settled.get(key), onError };
}

export function useArtwork(id: string | undefined, size: number): string | undefined {
  return useResolvedArtwork(id, size, false).url;
}

/** `dwell`: for virtualised rows and grids, see `ARTWORK_DWELL_MS`. */
export function Artwork({ id, size = ARTWORK_SIZES.grid, className = "art", alt = "", round = false, dwell = false }: { id: string | undefined; size?: number; className?: string; alt?: string; round?: boolean; dwell?: boolean }) {
  const { url, onError } = useResolvedArtwork(id, size, dwell);
  const cls = `${className}${round ? " round" : ""}`;
  if (!url) return <div className={`${cls} placeholder`} aria-hidden="true"><Icon name="music" size={size > 100 ? 28 : 14} /></div>;
  // A new element per url: one handed a new src keeps showing the old image until it decodes.
  return <FadeInImg key={url} className={cls} src={url} alt={alt} onError={onError} />;
}

/**
 * A cover that fades in (panes.css `art-in`) once it has loaded, over the placeholder's colour
 * while it loads, instead of popping in. One already decoded (the browser's cache) shows at once.
 */
function FadeInImg({ className, src, alt, onError }: { className: string; src: string; alt: string; onError: () => void }) {
  const [state, setState] = useState<"loading" | "in" | "shown">("loading");
  const ref = useCallback((img: HTMLImageElement | null) => {
    if (img?.complete && img.naturalWidth > 0) setState("shown");
  }, []);
  return <img ref={ref} className={className} src={src} alt={alt} loading="lazy" draggable={false} data-art={state === "shown" ? undefined : state} onLoad={() => setState((s) => (s === "loading" ? "in" : s))} onError={onError} />;
}

/**
 * Now-playing artwork slot that cross-dissolves gradually across an active
 * AutoMix / crossfade transition (driven by `--mix-alpha` on the shared ticker),
 * falling back to plain `<Artwork>` when no mix is active.
 */
export function AutomixArtwork({ id, size = ARTWORK_SIZES.grid, className = "art", alt = "", round = false }: { id: string | undefined; size?: number; className?: string; alt?: string; round?: boolean }) {
  const { mix, clockOffsetMs } = useActiveMix();
  const wrap = useRef<HTMLDivElement>(null);
  useMixAlpha(wrap, mix, clockOffsetMs);
  const from = useResolvedArtwork(mix?.fromCoverArt, size, false);
  const to = useResolvedArtwork(mix?.toCoverArt, size, false);
  if (!mix) return <Artwork id={id} size={size} className={className} alt={alt} round={round} />;
  const cls = `${className}${round ? " round" : ""} automix-art`;
  const iconSize = size > 100 ? 28 : 14;
  return (
    <div ref={wrap} className={cls} data-automix-fade="true">
      {from.url ? <img key={from.url} className="automix-layer" src={from.url} alt="" draggable={false} onError={from.onError} /> : <div className="automix-layer placeholder" aria-hidden="true"><Icon name="music" size={iconSize} /></div>}
      {to.url ? <img key={to.url} className="automix-layer automix-in" src={to.url} alt={alt} draggable={false} onError={to.onError} /> : <div className="automix-layer automix-in placeholder" aria-hidden="true"><Icon name="music" size={iconSize} /></div>}
    </div>
  );
}
