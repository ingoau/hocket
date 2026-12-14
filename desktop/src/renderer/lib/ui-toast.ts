// A toast the renderer raises itself (Unpinned …, Hid …), through the same list the core's toasts use.
// [undo] runs when its Undo button is pressed. It re-applies just that one change to the current
// value, so edits made since (here or on another device) are kept.
import type { ToastKind } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { noteUndo } from "./palette-telemetry";

let seq = 0;
const undos = new Map<string, () => void>();

/** The marker a renderer toast carries in place of a core command. */
export const UI_UNDO = "ui-undo";

/** Returns the toast's id, for taking it down early (the store's dismissToast). */
export function showToast(message: string, undo?: () => void): string {
  return raise(message, "info", undo);
}

/** A toast saying something failed: it stays until it is dismissed. */
export function showError(message: string): string {
  return raise(message, "error");
}

function raise(message: string, kind: ToastKind, undo?: () => void): string {
  // Straight after a busy toast, the answer takes its place.
  const id = handoffs.pop() ?? `ui-${Date.now()}-${++seq}`;
  if (undo) {
    undos.set(id, undo);
    // Kept as long as its toast is up, however long a hold (or a hidden window) keeps it there.
    const stop = useApp.subscribe((s) => {
      if (s.toasts.some((x) => x.id === id && x.actionCommand === UI_UNDO)) return;
      if (undos.get(id) === undo) undos.delete(id);
      stop();
    });
  }
  useApp.getState().applyEvent({
    type: "toast",
    data: { toast: { id, message, actionLabel: undo ? t("toast.undo") : undefined, actionCommand: undo ? UI_UNDO : undefined, durationMs: 5000, kind } },
  } as never);
  return id;
}

/** Busy toasts that have just ended, whose place the next toast raised takes (so it turns into the answer). */
const handoffs: string[] = [];

/** A renderer toast that shows a spinner: it says work is under way, and stays until that work ends. */
export interface BusyToast {
  busy?: true;
}

/**
 * Runs [work] with a spinner toast saying [message], shown only if it takes longer than a beat (a cached
 * answer never flashes it). When [work] settles, a toast raised straight after ("Link copied") takes
 * its place, in place; with none, it goes.
 */
export async function withBusyToast<T>(message: string, work: () => Promise<T>): Promise<T> {
  const id = `ui-busy-${Date.now()}-${++seq}`;
  let shown = false;
  const timer = setTimeout(() => {
    shown = true;
    useApp.getState().applyEvent({ type: "toast", data: { toast: { id, message, busy: true, durationMs: 120_000 } } } as never);
  }, BUSY_DELAY_MS);
  try {
    return await work();
  } finally {
    clearTimeout(timer);
    if (shown) {
      handoffs.push(id);
      // The caller's toast comes in the continuation after this await; past that, nothing came.
      setTimeout(() => {
        const at = handoffs.indexOf(id);
        if (at < 0) return;
        handoffs.splice(at, 1);
        useApp.getState().dismissToast(id);
      }, 0);
    }
  }
}

const BUSY_DELAY_MS = 300;

/** Runs a renderer toast's Undo; false when [id] is not one (its action is a core command). */
export function runUiUndo(id: string): boolean {
  const undo = undos.get(id);
  if (!undo) return false;
  undos.delete(id);
  noteUndo("uiUndo");
  undo();
  return true;
}

/**
 * A toast for a change the core records on its undo stack (a rating, a playlist edit): [apply] makes
 * the change, and the toast's Undo undoes that entry. Most of the time it is still the newest one
 * (the core's plain Undo); when something was done since, the core's UndoEntry walks back to it.
 */
export function toastUndoable(message: string, apply: () => void): void {
  const before = useApp.getState().undo.history[0]?.id;
  let mine: string | undefined;
  const stop = useApp.subscribe((s) => {
    const top = s.undo.history[0]?.id;
    if (top && top !== before) {
      mine = top;
      stop();
    }
  });
  setTimeout(stop, 10_000);
  apply();
  showToast(message, () => {
    stop();
    const top = useApp.getState().undo.history[0]?.id;
    useApp.getState().dispatch(mine && top !== mine ? { type: "undoEntry", data: { id: mine } } : { type: "undo" });
  });
}
