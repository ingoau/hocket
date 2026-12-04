// Visual progress for an active AutoMix / crossfade transition: follows the
// core's `TransportState.transition` stamp on the shared frame ticker so album
// art dissolves smoothly across `startMs..endMs` without React re-renders.
import { useLayoutEffect, useRef, type RefObject } from "react";
import type { ActiveTransition } from "@core/api";
import { useApp } from "../store/app";
import { ticker } from "../store/position";

const MAX_EXTRAPOLATE_GAP_MS = 3_600_000;

/**
 * Fade fraction in `[0, 1]` for an active transition at `nowMs` (local wall
 * clock, comparable with `takenAt` after `clockOffsetMs`).
 */
export function transitionProgress(t: ActiveTransition, nowMs: number, clockOffsetMs = 0): number {
  const span = t.endMs - t.startMs;
  if (span <= 0) return 1;
  let elapsed = t.elapsedMs;
  if (t.isPlaying) {
    const dt = nowMs + clockOffsetMs - t.takenAt;
    if (dt >= 0 && dt <= MAX_EXTRAPOLATE_GAP_MS) {
      elapsed = Math.min(t.endMs, t.elapsedMs + dt);
    }
  } else {
    elapsed = Math.min(t.endMs, elapsed);
  }
  return Math.max(0, Math.min(1, (elapsed - t.startMs) / span));
}

/**
 * Returns `transition` only when it applies to the currently displayed track
 * (`fromKey` before handover, `toKey` after handover), spans a positive fade,
 * and actually changes the cover art.
 */
export function activeMixFor(
  transition: ActiveTransition | undefined,
  nowPlayingKey: string | undefined,
): ActiveTransition | undefined {
  if (!transition || !nowPlayingKey) return undefined;
  if (nowPlayingKey !== transition.fromKey && nowPlayingKey !== transition.toKey) return undefined;
  if (transition.endMs <= transition.startMs) return undefined;
  if (transition.fromCoverArt === transition.toCoverArt) return undefined;
  return transition;
}

/** Current automix transition for the now-playing track, plus session clock offset. */
export function useActiveMix(): { mix: ActiveTransition | undefined; clockOffsetMs: number } {
  const nowKey = useApp((s) => s.nowPlaying?.item.key);
  const transition = useApp((s) => s.transport.transition);
  const clockOffsetMs = useApp((s) => s.connection.clockOffsetMs);
  return { mix: activeMixFor(transition, nowKey), clockOffsetMs };
}

/**
 * Drives CSS variable `cssVar` (`0`..`1`) on `ref` across an active transition
 * using the shared frame ticker (zero React re-renders per frame). Progress is
 * clamped monotonically per `(fromKey, toKey)` transition so minor wall-clock
 * resyncs at handover never flicker backwards.
 */
export function useMixAlpha(
  ref: RefObject<HTMLElement | null>,
  mix: ActiveTransition | undefined,
  clockOffsetMs: number,
  cssVar = "--mix-alpha",
): void {
  const monotonic = useRef<{ id: string; max: number } | undefined>(undefined);
  const pairId = mix ? `${mix.fromKey}\0${mix.toKey}` : undefined;

  useLayoutEffect(() => {
    const el = ref.current;
    if (!mix || !pairId) {
      monotonic.current = undefined;
      el?.style.removeProperty(cssVar);
      return;
    }
    if (monotonic.current?.id !== pairId) {
      monotonic.current = { id: pairId, max: 0 };
    }
    const paint = () => {
      const target = ref.current;
      if (!target) return 0;
      const raw = transitionProgress(mix, Date.now(), clockOffsetMs);
      const next = Math.max(monotonic.current?.max ?? 0, raw);
      if (monotonic.current) monotonic.current.max = next;
      target.style.setProperty(cssVar, next.toFixed(4));
      return next;
    };
    const initial = paint();
    if (!mix.isPlaying || initial >= 1) return;
    let unsub: (() => void) | undefined;
    unsub = ticker.subscribe(() => {
      if (paint() >= 1) {
        unsub?.();
        unsub = undefined;
      }
    });
    return () => {
      unsub?.();
    };
  }, [ref, mix, pairId, clockOffsetMs, cssVar]);
}
