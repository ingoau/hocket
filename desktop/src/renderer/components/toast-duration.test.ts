import { describe, expect, it } from "vitest";
import type { Toast } from "@core/api";
import { toastDuration } from "./Toasts";

const toast = (over: Partial<Toast & { busy: true }> = {}): Toast & { busy?: true } => ({ id: "t", message: "Copied", actionLabel: undefined, actionCommand: undefined, durationMs: 4000, ...over });

describe("toastDuration", () => {
  it("gives a short toast four seconds, and one with an action six", () => {
    expect(toastDuration(toast())).toBe(4000);
    expect(toastDuration(toast({ actionLabel: "Undo", actionCommand: "{}" }))).toBe(6000);
  });

  it("gives a long message time to be read, up to ten seconds", () => {
    expect(toastDuration(toast({ message: "x".repeat(60) }))).toBe(6000);
    expect(toastDuration(toast({ message: "x".repeat(500) }))).toBe(10_000);
  });

  it("never cuts short the time a toast asked for", () => {
    expect(toastDuration(toast({ durationMs: 8000 }))).toBe(8000);
  });

  it("keeps an error up until it is dismissed, and a busy toast as long as its work", () => {
    expect(toastDuration(toast({ kind: "error" }))).toBe(Infinity);
    expect(toastDuration(toast({ busy: true, durationMs: 120_000 }))).toBe(120_000);
  });
});
