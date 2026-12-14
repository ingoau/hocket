// AMLL lyric renderer wrapper. Drives currentTime from the extrapolated
// position each frame, honours the performance budget (stopped when hidden,
// reduced rate unfocused, 30 fps cap in battery saver), tap-to-seek and the
// per-track offset. The same component, with the same behaviour (springs,
// blur, the word sweep, alignment, click-to-seek), renders the side panel's
// lyrics view and the fullscreen player's: the variant only picks the type size
// (compact for the side panel, large for fullscreen), and the side panel's
// colours come from the theme (styles/m3-shell.css).
//
// Accessibility: the AMLL canvas of word spans is decorative (aria-hidden);
// screen readers get a labelled list of whole lines with the active line
// marked aria-current, and nothing here is a live region (no announcement per
// line or syllable). With reduced motion, more contrast or forced colours the
// synced lyrics render as that same list, visible, with static highlighting:
// no syllable sweep, blur, springs or scaling.
import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import type { DomLyricPlayer, LyricLineMouseEvent } from "@applemusic-like-lyrics/core";
import type { Lyrics } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { saverHas } from "../store/reducer";
import { extrapolate, frameDue, ticker } from "../store/position";
import { mapLyrics, activeLineIndex, type AmllLine } from "../lib/lyrics-map";
import { bridge } from "../core/bridge";
import { loadAmll } from "../lib/amll";
import { LYRICS_SCALE, LYRICS_SIZES, setLyricsSize, useLyricsSize, type LyricsSize } from "../lib/lyrics-size";
import { SK } from "@shared/settings-keys";
import { usePlainLyrics } from "../lib/media";
import { openItemsMenu } from "./ContextMenu";
import { openLyricsCard } from "./LyricsCardDialog";

/**
 * A right-click on lyric line [index] of [lines]: a menu to share it as an image (the card dialog
 * starts on it, unless the song has changed by the time the item is picked).
 */
function lineMenu(e: { clientX: number; clientY: number; preventDefault(): void }, lines: readonly AmllLine[], index: number): void {
  const trackId = useApp.getState().nowPlaying?.track.id;
  if (!trackId || index < 0 || index >= lines.length) return;
  openItemsMenu(e, [{ id: "lyricsShareCard", label: t("lyrics.shareCard"), icon: "image", enabled: true, run: () => openLyricsCard({ trackId, lines, line: index }) }]);
}

export function LyricsView({ lyrics, variant }: { lyrics: Lyrics; variant: "compact" | "large" }) {
  const stamp = useApp((s) => s.transport.position);
  const clockOffset = useApp((s) => s.connection.clockOffsetMs);
  const duration = useApp((s) => s.nowPlaying?.track.durationMs);
  const perf = useApp((s) => s.perf);
  // Battery saver: lighter lyrics run at the battery frame rate without spring or blur;
  // simple lyrics light whole lines (a syllable document drawn as its line tier).
  const lighter = useApp((s) => saverHas(s.batterySaver, "lighterLyrics"));
  const simple = useApp((s) => saverHas(s.batterySaver, "simpleLyrics"));
  const fpsCap = useApp((s) => Number(JSON.parse(s.settings[SK.displayLyricsFps]?.value ?? "30")) || 30);
  const batteryFps = useApp((s) => Number(JSON.parse(s.settings[SK.batteryLyricsFps]?.value ?? "30")) || 30);
  const host = useRef<HTMLDivElement>(null);
  const player = useRef<DomLyricPlayer | undefined>(undefined);
  const mapped = useMemo(() => mapLyrics(simple && lyrics.tier === "syllable" ? { ...lyrics, tier: "line" } : lyrics), [lyrics, simple]);
  const size = useLyricsSize();
  const plain = usePlainLyrics();
  const animated = mapped.synced && !plain;
  const stampRef = useRef(stamp);
  stampRef.current = stamp;
  const mappedRef = useRef(mapped);
  mappedRef.current = mapped;

  // Create/destroy the DOM player for synced tiers. AMLL loads on demand (lib/amll.ts); until it
  // has, the pane holds the screen-reader list only, and `loaded` re-runs the effects below
  // that hand the player its lines and time.
  const [loaded, setLoaded] = useState(0);
  useEffect(() => {
    const el = host.current;
    if (!animated || !el) return;
    let p: DomLyricPlayer | undefined;
    let alive = true;
    // AMLL re-dispatches DOM clicks on a line as "line-click" (not "click").
    const onClick = (e: Event) => {
      const ev = e as LyricLineMouseEvent;
      const m = mappedRef.current;
      const line = m.lines[ev.lineIndex];
      // startTime already includes the user's offset (lyrics-map). Seeking there
      // is the same audio position the core uses: line start plus offset.
      if (line) bridge().dispatch({ type: "seekTo", data: { position_ms: Math.max(0, line.startTime) } });
    };
    const onContextMenu = (e: Event) => {
      const ev = e as LyricLineMouseEvent;
      ev.preventDefault();
      lineMenu(ev, mappedRef.current.lines, ev.lineIndex);
    };
    loadAmll().then((amll) => {
      if (!alive) return;
      p = new amll.DomLyricPlayer();
      configurePlayer(p, lighter);
      el.replaceChildren(p.getElement());
      player.current = p;
      p.addEventListener("line-click", onClick);
      p.addEventListener("line-contextmenu", onContextMenu);
      setLoaded((n) => n + 1);
    }, (err: unknown) => console.error("[lyrics] the lyric player failed to load", err));
    return () => {
      alive = false;
      if (!p) return;
      p.removeEventListener("line-click", onClick);
      p.removeEventListener("line-contextmenu", onContextMenu);
      p.dispose();
      player.current = undefined;
    };
    // `lighter` is applied by the effect below without recreating the player.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [animated]);

  useEffect(() => {
    const p = player.current;
    if (!p || !animated) return;
    configurePlayer(p, lighter);
    p.setLyricLines(mapped.lines as never, extrapolate(stampRef.current, Date.now(), clockOffset, duration));
    p.setCurrentTime(extrapolate(stampRef.current, Date.now(), clockOffset, duration), true);
    p.update(0);
    if (stampRef.current.isPlaying) p.resume();
    else p.pause();
  }, [mapped, lighter, animated, loaded]);

  // Seek detection: a jump in the stamp means isSeek=true so AMLL relayouts.
  const lastStamp = useRef(stamp);
  useEffect(() => {
    const p = player.current;
    if (!p) return;
    const prev = lastStamp.current;
    lastStamp.current = stamp;
    const jumped = Math.abs(extrapolate(stamp, Date.now(), clockOffset, duration) - extrapolate(prev, Date.now(), clockOffset, duration)) > 1500;
    if (jumped) {
      p.setCurrentTime(extrapolate(stamp, Date.now(), clockOffset, duration), true);
      p.update(0);
    }
    if (stamp.isPlaying) p.resume();
    else p.pause();
  }, [stamp, clockOffset, duration]);

  // Frame loop: explicit stop when hidden; ~24 fps in the background; the battery fps cap with lighter lyrics.
  // On the shared position ticker, so the lyrics, the seek bar and the background paint in the
  // same frames instead of each loop adding frames of its own. With springs AMLL only moves lines
  // in update() with a time step, so while paused the loop still runs for a moment after a seek, a
  // pause, new lines or the player loading, to let the lines glide to their places, then stops.
  const settleKey = stamp.isPlaying ? undefined : stamp;
  useEffect(() => {
    if (!animated || perf === "stopped") return;
    const fps = perf === "background" ? Math.min(24, fpsCap) : lighter ? Math.min(batteryFps, fpsCap) : fpsCap;
    let last = performance.now();
    const until = stampRef.current.isPlaying ? Number.POSITIVE_INFINITY : last + SETTLE_MS;
    const unsubscribe = ticker.subscribe(() => {
      const now = ticker.now;
      if (now > until) {
        unsubscribe();
        return;
      }
      const step = now - last;
      if (!frameDue(step, fps)) return;
      last = now;
      const p = player.current;
      if (!p) return;
      p.setCurrentTime(extrapolate(stampRef.current, Date.now(), clockOffset, duration));
      p.update(step);
    });
    return unsubscribe;
  }, [animated, perf, lighter, fpsCap, batteryFps, clockOffset, duration, stamp.isPlaying, settleKey, mapped, loaded]);

  return (
    <div className="lyrics-pane" data-testid="lyrics-view" data-tier={lyrics.tier} data-mode={animated ? "animated" : "plain"}>
      {animated ? (
        <>
          <div ref={host} className={`amll-host ${variant}`} style={{ "--lyrics-scale": LYRICS_SCALE[size] } as CSSProperties} aria-hidden="true" data-testid="amll-host" data-size={size} />
          <LyricsList lines={mapped.lines} synced visuallyHidden variant={variant} size={LYRICS_SCALE[size]} />
        </>
      ) : (
        <LyricsList lines={mapped.lines} synced={mapped.synced} variant={variant} size={LYRICS_SCALE[size]} />
      )}
    </div>
  );
}

/**
 * One look for every lyrics view: spring-driven scrolling, distant lines
 * blurred, the current line scaled up and held in the middle, a soft word
 * sweep. Battery saver's lighter lyrics drop the springs and blur.
 */
function configurePlayer(p: DomLyricPlayer, lighter: boolean): void {
  p.setEnableSpring(!lighter);
  p.setEnableBlur(!lighter);
  p.setEnableScale(true);
  p.setAlignPosition(0.5);
  p.setWordFadeWidth(0.5);
}

/**
 * The lyrics as a list of whole lines (focusable when shown, so the keyboard
 * can scroll it). Synced: the active line carries
 * aria-current and (when shown) a static highlight, scrolled to without
 * animation. Background vocals are sub-lines of the line before them.
 */
function LyricsList({ lines, synced, visuallyHidden = false, variant, size }: { lines: AmllLine[]; synced: boolean; visuallyHidden?: boolean; variant: "compact" | "large"; size: number }) {
  const active = useActiveLine(synced ? lines : NO_LINES);
  const ref = useRef<HTMLOListElement>(null);
  /** When the reader last scrolled the list themselves: it leaves them be for a moment. */
  const readAt = useRef(Number.NEGATIVE_INFINITY);
  const reading = () => { readAt.current = performance.now(); };
  useEffect(() => {
    if (visuallyHidden || active < 0 || performance.now() - readAt.current < FOLLOW_PAUSE_MS) return;
    const list = ref.current;
    const li = list?.querySelector<HTMLElement>(`[data-line="${active}"]`);
    if (!list || !li) return;
    // The list's own scroll only (scrollIntoView would move every scrolling box around it too).
    list.scrollTop += li.getBoundingClientRect().top - list.getBoundingClientRect().top - (list.clientHeight - li.offsetHeight) / 2;
  }, [active, visuallyHidden]);
  // A right-click on a line: share it as an image.
  const onContextMenu = (e: React.MouseEvent<HTMLOListElement>) => {
    const li = (e.target as HTMLElement).closest<HTMLElement>("li[data-line]");
    if (!li || !ref.current?.contains(li)) return;
    lineMenu(e, lines, Number(li.dataset.line));
  };
  const bgText = (i: number) => lines[i]?.words.map((w) => w.word).join("").trim() ?? "";
  // A background line belongs to the active main line it follows.
  let owner = -1;
  const owners = lines.map((l, i) => (l.isBG ? owner : (owner = i)));
  return (
    <ol ref={ref} className={visuallyHidden ? "sr-only" : `lyrics-static ${variant}`} style={visuallyHidden ? undefined : { fontSize: `calc(${variant === "large" ? 24 : 15}px * ${size})` }} aria-label={t("a11y.lyricsList")} tabIndex={visuallyHidden ? undefined : 0} onWheel={reading} onPointerDown={reading} onKeyDown={reading} onContextMenu={visuallyHidden ? undefined : onContextMenu} data-testid={visuallyHidden ? "lyrics-sr-list" : "lyrics-plain"}>
      {lines.map((l, i) => {
        const current = synced && (i === active || (l.isBG && owners[i] === active));
        return (
          <li key={i} data-line={i} className={`${l.isBG ? "bg" : ""} ${l.isDuet ? "duet" : ""} ${current ? "active" : ""}`} aria-current={current && !l.isBG ? "true" : undefined}>
            {l.isBG ? <><span className="sr-only">{t("a11y.backgroundVocal")}</span>{bgText(i)}</> : l.words.map((w) => w.word).join("")}
          </li>
        );
      })}
    </ol>
  );
}

const NO_LINES: AmllLine[] = [];
/** How long the plain list leaves the reader's own scrolling be before it follows the song again. */
const FOLLOW_PAUSE_MS = 4000;
/** How long the lines keep moving after a change while paused (AMLL's springs settle well within it). */
const SETTLE_MS = 2000;

/** Small / medium / large, device-local; shared by every lyrics view in this window. */
export function LyricsSizeControl() {
  const size = useLyricsSize();
  const onKey = (e: React.KeyboardEvent) => {
    const i = LYRICS_SIZES.indexOf(size);
    const d = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!d) return;
    e.preventDefault();
    e.stopPropagation();
    const next = LYRICS_SIZES[(i + d + LYRICS_SIZES.length) % LYRICS_SIZES.length] as LyricsSize;
    setLyricsSize(next);
    (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-testid="lyrics-size-${next}"]`)?.focus();
  };
  return (
    <span className="lyrics-size" role="radiogroup" aria-label={t("lyrics.size")} onKeyDown={onKey} data-testid="lyrics-size">
      {LYRICS_SIZES.map((s) => (
        <button key={s} type="button" role="radio" aria-checked={size === s} tabIndex={size === s ? 0 : -1} className={`btn icon sm ${size === s ? "on" : ""}`} title={t(`lyrics.size.${s}` as never)} aria-label={t(`lyrics.size.${s}` as never)} onClick={() => setLyricsSize(s)} data-testid={`lyrics-size-${s}`}>
          <span aria-hidden="true">{s === "small" ? "S" : s === "medium" ? "M" : "L"}</span>
        </button>
      ))}
    </span>
  );
}

/** Line index helper for compact views that want a "current line" without AMLL. */
export function useActiveLine(lines: AmllLine[]): number {
  const stamp = useApp((s) => s.transport.position);
  const [idx, setIdx] = useState(-1);
  const offset = useApp((s) => s.connection.clockOffsetMs);
  useEffect(() => {
    const tick = () => setIdx(activeLineIndex(lines, extrapolate(stamp, Date.now(), offset)));
    tick();
    if (!stamp.isPlaying) return;
    return ticker.subscribe(tick);
  }, [lines, stamp, offset]);
  return idx;
}
