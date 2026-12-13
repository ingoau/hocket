import { type CSSProperties, type KeyboardEvent, type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Command, Toast } from "@core/api";
import { t as str } from "@shared/strings";
import { useApp } from "../store/app";
import { usePresenceList } from "../lib/presence";
import { type BusyToast, UI_UNDO, runUiUndo } from "../lib/ui-toast";
import { Icon } from "./Icon";

/** Toasts drawn in the collapsed deck; any more wait, unseen, behind them. */
const VISIBLE = 3;
/** Space between toasts when the deck spreads out. */
const GAP = 8;
/** How far each toast behind shows above the one in front of it, collapsed. */
const PEEK = 10;
/** A toast dragged sideways this far goes. */
const SWIPE_DISMISS = 64;
/** A toast's height before it has been measured: one line. */
const ONE_LINE = 48;
/** The deck's distance from the content pane's left edge (and the window's, with no pane). */
const INSET = 16;

/**
 * How long a toast stays up: long enough to read, longer with an action to reach. An error stays
 * until it is dismissed, and a busy toast until its work ends.
 */
export function toastDuration(t: Toast & BusyToast): number {
  if (t.kind === "error") return Infinity;
  if (t.busy) return t.durationMs;
  const reading = Math.min(3000 + t.message.length * 50, 10_000);
  return Math.max(t.durationMs, t.actionLabel ? 6000 : 4000, reading);
}

/**
 * The toasts: a deck in the bottom-left corner of the content pane, newest in front and up to two
 * peeking out behind it. Hovering or focusing it spreads them out and holds them all (WCAG 2.2.1: an
 * Undo must stay reachable). A toast goes when its time is up, from its ×, from Escape, or swiped aside.
 */
export function Toasts() {
  const toasts = useApp((s) => s.toasts);
  const dismiss = useApp((s) => s.dismissToast);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [pageHidden, setPageHidden] = useState(() => document.hidden);
  const expanded = hovered || focused;
  const held = expanded || pageHidden;
  // A dismissed toast stays mounted, inert, while it leaves.
  const entries = usePresenceList<Toast, HTMLDivElement>(toasts, (t) => t.id);
  const heights = useHeights();
  const left = useContentLeft(toasts);

  useEffect(() => {
    const onChange = () => setPageHidden(document.hidden);
    document.addEventListener("visibilitychange", onChange);
    return () => document.removeEventListener("visibilitychange", onChange);
  }, []);
  // The last toast gone from under the pointer: there is nothing left to leave.
  useEffect(() => {
    if (!entries.length) setHovered(false);
  }, [entries.length]);

  // When each toast's time started: its arrival (a toast raised again under its id is a new one), or
  // the end of a hold. Another toast arriving doesn't restart the others' time, so a deck clears
  // from the oldest.
  const since = useRef(new WeakMap<object, number>());
  useEffect(() => {
    if (held) {
      // Letting go gives every toast its full time again.
      since.current = new WeakMap();
      return;
    }
    const now = Date.now();
    const timers = toasts.flatMap((t) => {
      const duration = toastDuration(t);
      if (!Number.isFinite(duration)) return [];
      const from = since.current.get(t) ?? now;
      since.current.set(t, from);
      return [setTimeout(() => dismiss(t.id), Math.max(0, from + duration - now))];
    });
    return () => timers.forEach(clearTimeout);
  }, [toasts, dismiss, held]);

  // Place in the deck: 0 in front (the newest). A leaving toast keeps the place it had.
  const live = entries.filter((e) => e.motion !== "closing");
  const places = useRef(new Map<string, number>());
  const placeOf = new Map<string, number>();
  live.forEach((e, i) => placeOf.set(e.key, live.length - 1 - i));
  for (const e of entries) {
    const place = placeOf.get(e.key) ?? places.current.get(e.key) ?? 0;
    placeOf.set(e.key, place);
  }
  useEffect(() => {
    places.current = new Map(entries.map((e) => [e.key, placeOf.get(e.key) ?? 0]));
  });
  const newestFirst = [...live].reverse();
  const heightOf = (key: string) => heights.of[key] ?? ONE_LINE;
  const frontHeight = newestFirst[0] ? heightOf(newestFirst[0].key) : 0;
  // Spread out, a toast sits on top of every newer one.
  const lift = (place: number) => newestFirst.slice(0, place).reduce((sum, e) => sum + heightOf(e.key) + GAP, 0);
  const deckHeight = expanded ? Math.max(0, lift(newestFirst.length) - GAP) : frontHeight;

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "Escape") return;
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-toast-id]");
    if (!el?.dataset.toastId) return;
    e.stopPropagation();
    dismiss(el.dataset.toastId);
    // Focus goes back to the page rather than to nowhere.
    document.getElementById("main")?.focus();
  };

  // Always mounted: a live region must exist before its content changes to be announced.
  return (
    <div
      className="toasts"
      role="status"
      aria-live="polite"
      aria-label={str("toast.region")}
      data-testid="toasts"
      data-expanded={expanded || undefined}
      style={{ "--toasts-left": `${left}px`, "--deck-h": `${deckHeight}px` } as CSSProperties}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={() => setFocused(true)}
      onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocused(false); }}
      onKeyDown={onKeyDown}
    >
      {entries.map(({ item: t, key, motion, exitProps }) => {
        const place = placeOf.get(key) ?? 0;
        const natural = heightOf(key);
        const style = {
          "--y": `${expanded ? -lift(place) : -place * PEEK}px`,
          "--scale": expanded ? 1 : 1 - place * 0.05,
          // Collapsed, the toasts behind take the front one's height: a neat stack of cards.
          "--h": `${expanded || place === 0 ? natural : frontHeight}px`,
          zIndex: VISIBLE + 1 - place,
        } as CSSProperties;
        return (
          <div key={key} className="toast-slot" style={style} data-front={place === 0 || undefined} data-hidden={(!expanded && place >= VISIBLE) || undefined}>
            <ToastCard toast={t} motion={motion} exitProps={exitProps} measure={heights.measure(key)} onDismiss={() => dismiss(t.id)} />
          </div>
        );
      })}
    </div>
  );
}

function ToastCard({ toast: t, motion, exitProps, measure, onDismiss }: {
  toast: Toast & BusyToast;
  motion: string;
  exitProps: ReturnType<typeof usePresenceList<Toast, HTMLDivElement>>[number]["exitProps"];
  measure: (el: HTMLDivElement | null) => void;
  onDismiss: () => void;
}) {
  const error = t.kind === "error";
  const swipe = useSwipe(onDismiss);
  return (
    <div
      {...exitProps}
      className={`toast ${motion}`}
      role={error ? "alert" : undefined}
      data-testid="toast"
      data-kind={t.kind ?? "info"}
      data-toast-id={t.id}
      {...swipe}
    >
      <div ref={measure} className="toast-content">
        {t.busy ? <Icon name="spinner" size={18} className="spin" /> : error ? <Icon name="warn" size={18} className="toast-icon" title={str("toast.error")} /> : null}
        <span className="toast-message">{t.message}</span>
        {t.actionLabel && t.actionCommand ? (
          <button
            type="button"
            className="btn sm"
            data-testid="toast-action"
            onClick={() => {
              try {
                if (t.actionCommand === UI_UNDO) runUiUndo(t.id);
                else useApp.getState().dispatch(JSON.parse(t.actionCommand as string) as Command);
              } catch (err) {
                console.error("bad toast command", err);
              }
              onDismiss();
            }}
          >
            {t.actionLabel}
          </button>
        ) : null}
        {t.busy ? null : (
          <button type="button" className="btn icon toast-close" aria-label={str("toast.dismiss")} title={str("toast.dismiss")} data-testid="toast-close" onClick={onDismiss}>
            <Icon name="close" size={16} />
          </button>
        )}
      </div>
    </div>
  );
}

/** Each toast's own height, measured (the deck stacks them by it). */
function useHeights() {
  const [of, setOf] = useState<Record<string, number>>({});
  const observer = useRef<ResizeObserver | null>(null);
  const keys = useRef(new WeakMap<Element, string>());
  useEffect(() => () => observer.current?.disconnect(), []);
  const refs = useRef(new Map<string, (el: HTMLDivElement | null) => void>());
  const measure = (key: string) => {
    let ref = refs.current.get(key);
    if (!ref) {
      let current: HTMLDivElement | null = null;
      ref = (el) => {
        observer.current ??= new ResizeObserver((records) => {
          const next: Record<string, number> = {};
          for (const r of records) {
            const k = keys.current.get(r.target);
            if (k !== undefined) next[k] = Math.ceil(r.borderBoxSize[0]?.blockSize ?? r.contentRect.height);
          }
          setOf((prev) => (Object.entries(next).every(([k, h]) => prev[k] === h) ? prev : { ...prev, ...next }));
        });
        if (current) observer.current.unobserve(current);
        current = el;
        if (el) {
          keys.current.set(el, key);
          observer.current.observe(el);
        } else {
          refs.current.delete(key);
          setOf((prev) => {
            if (!(key in prev)) return prev;
            const rest = { ...prev };
            delete rest[key];
            return rest;
          });
        }
      };
      refs.current.set(key, ref);
    }
    return ref;
  };
  return { of, measure };
}

/** Where the content pane starts, so the deck sits in its corner rather than over the sidebar. */
function useContentLeft(toasts: Toast[]): number {
  const [left, setLeft] = useState(INSET);
  const watched = useRef<HTMLElement | null>(null);
  const observer = useRef<ResizeObserver | null>(null);
  useLayoutEffect(() => {
    const measure = () => {
      const main = document.getElementById("main");
      setLeft(Math.round((main?.getBoundingClientRect().left ?? 0) + INSET));
      if (main !== watched.current) {
        observer.current ??= new ResizeObserver(measure);
        if (watched.current) observer.current.unobserve(watched.current);
        if (main) observer.current.observe(main);
        watched.current = main;
      }
    };
    // Measured whenever a toast comes (the pane may have appeared, moved or been resized since).
    measure();
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [toasts]);
  useEffect(() => () => observer.current?.disconnect(), []);
  return left;
}

/** Drag a toast sideways to dismiss it; let go short of that and it springs back. */
function useSwipe(onDismiss: () => void) {
  const start = useRef<{ x: number; id: number } | null>(null);
  const reset = (el: HTMLElement) => {
    el.style.removeProperty("--swipe-x");
    el.removeAttribute("data-swiping");
  };
  return {
    onPointerDown: (e: PointerEvent<HTMLDivElement>) => {
      if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
      start.current = { x: e.clientX, id: e.pointerId };
      e.currentTarget.setPointerCapture(e.pointerId);
    },
    onPointerMove: (e: PointerEvent<HTMLDivElement>) => {
      if (start.current?.id !== e.pointerId) return;
      const dx = e.clientX - start.current.x;
      e.currentTarget.setAttribute("data-swiping", "");
      e.currentTarget.style.setProperty("--swipe-x", `${dx}px`);
    },
    onPointerUp: (e: PointerEvent<HTMLDivElement>) => {
      if (start.current?.id !== e.pointerId) return;
      const dx = e.clientX - start.current.x;
      start.current = null;
      if (Math.abs(dx) >= SWIPE_DISMISS) {
        // It leaves the way it was thrown, from where it was let go.
        e.currentTarget.setAttribute("data-swiped", dx < 0 ? "left" : "right");
        e.currentTarget.removeAttribute("data-swiping");
        onDismiss();
      } else reset(e.currentTarget);
    },
    onPointerCancel: (e: PointerEvent<HTMLDivElement>) => {
      start.current = null;
      reset(e.currentTarget);
    },
  };
}
