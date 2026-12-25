// AutoMix: the album art cross-dissolves into the next song's over the fade, while the title
// switches at the handover. The fake core reports the transition the way the core does (it plays
// no audio): with AutoMix on, an 8 s fade starts 8 s before the end and hands over halfway.
//
// With HOCKET_SCREENSHOT_DIR (and HOCKET_FAKE_COVERS, a folder of covers, so the albums' covers
// differ) it records a video of the player bar with the side panel, then the fullscreen player,
// through one transition each instead (not an assertion test):
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/automix HOCKET_FAKE_COVERS=/path/to/covers \
//     xvfb-run -a -s "-screen 0 2000x1600x24" pnpm test:e2e automix-art
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import type { AccountInfo, Track } from "../src/core/api";
import { completeSetup, expect, launchFake, resizeWindow, test } from "./fixtures";

const FADE_MS = 8_000;
const out = process.env.HOCKET_SCREENSHOT_DIR;

/** AutoMix on, then the first songs of three albums, `leadMs` before the first one's fade starts. */
async function playMix(page: Page, leadMs: number): Promise<Track[]> {
  await page.evaluate(() => window.hocket.dispatch({ type: "setTransitionSettings", data: { settings: { mode: "autoMix", style: "seamless", crossfadeSeconds: 6 } } }));
  const account = (await page.evaluate(() => window.hocket.query({ type: "account" }))) as { data: AccountInfo };
  const tracks: Track[] = [];
  for (const id of ["al-1", "al-2", "al-3"]) {
    const list = (await page.evaluate((id) => window.hocket.query({ type: "albumTracks", data: { id } }), id)) as { data: Track[] };
    tracks.push(list.data[0]!);
  }
  const start = Math.max(0, tracks[0]!.durationMs - FADE_MS - leadMs);
  await page.evaluate(({ refs, start }) => window.hocket.dispatch({ type: "playTracks", data: { tracks: refs, start_index: 0, label: "Mix", shuffle: false, start_position_ms: start } }),
    { refs: tracks.map((t) => ({ source: account.data.id, id: t.id })), start });
  await expect(page.getByTestId("bar-now")).toContainText(tracks[0]!.title);
  return tracks;
}

/** The player bar's `--mix-alpha` (the incoming cover's opacity), or undefined with no fade on. */
async function barAlpha(page: Page): Promise<number | undefined> {
  return page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[data-testid="bar-now"] [data-automix-fade]');
    if (!el) return undefined;
    return Number(el.style.getPropertyValue("--mix-alpha") || "0");
  });
}

test.describe("AutoMix artwork", () => {
  test("the cover fades in over the fade while the title switches at the handover", async ({ hocket }) => {
    test.skip(!!out, "recording run");
    test.setTimeout(60_000);
    const { page } = hocket;
    await completeSetup(page);
    const tracks = await playMix(page, 3_000);
    const bar = page.getByTestId("bar-now");

    // Before the fade: the plain cover.
    expect(await barAlpha(page)).toBeUndefined();

    // Early in the fade: both covers, the incoming one faint, the outgoing song's title.
    await expect.poll(() => barAlpha(page), { timeout: 7_000, intervals: [50] }).toBeGreaterThan(0.05);
    const early = (await barAlpha(page))!;
    expect(early).toBeLessThan(0.5);
    await expect(bar).toContainText(tracks[0]!.title);
    await expect(bar.locator(".automix-layer")).toHaveCount(2);

    // Past the handover: the incoming song's title at once (no fade on it), the cover still fading.
    await expect(bar).toContainText(tracks[1]!.title, { timeout: FADE_MS });
    const later = (await barAlpha(page))!;
    expect(later).toBeGreaterThan(early);
    expect(later).toBeLessThan(1);
    await expect(bar.locator(".title")).toHaveCSS("opacity", "1");

    // After the fade: back to a plain cover, the incoming one.
    await expect.poll(() => barAlpha(page), { timeout: FADE_MS }).toBeUndefined();
    await expect(bar.locator(".automix-layer")).toHaveCount(0);
    await expect(bar).toContainText(tracks[1]!.title);
  });

  test("a seek during the fade cuts it", async ({ hocket }) => {
    test.skip(!!out, "recording run");
    const { page } = hocket;
    await completeSetup(page);
    await playMix(page, 500);
    await expect.poll(() => barAlpha(page), { timeout: 5_000, intervals: [50] }).toBeGreaterThan(0);
    await page.evaluate(() => window.hocket.dispatch({ type: "seekTo", data: { position_ms: 10_000 } }));
    await expect.poll(() => barAlpha(page)).toBeUndefined();
  });
});

test("AutoMix artwork recording", async () => {
  test.skip(!out, "set HOCKET_SCREENSHOT_DIR");
  test.setTimeout(0);
  mkdirSync(out!, { recursive: true });
  const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-"));
  const { app, page } = await launchFake(userData, { HOCKET_FAKE_TIMESCALE: "1" });
  try {
    await resizeWindow(app, page, 1280, 800);
    const bw = await app.browserWindow(page);
    const b = (await bw.evaluate((w) => {
      w.setPosition(0, 0);
      return w.getContentBounds();
    })) as { x: number; y: number; width: number; height: number };
    await completeSetup(page);
    // The screen itself (Playwright's recordVideo doesn't start with Electron here), cropped to the window.
    const ffmpeg = spawn("ffmpeg", ["-loglevel", "error", "-y", "-f", "x11grab", "-framerate", "30", "-video_size", `${b.width}x${b.height}`, "-i", `${process.env.DISPLAY}+${b.x},${b.y}`,
      "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", join(out!, "desktop.mp4")], { stdio: ["pipe", "inherit", "inherit"] });
    const done = new Promise((r) => ffmpeg.on("exit", r));
    try {
      // The player bar and the side panel's overview (its default view).
      await playMix(page, 2_000);
      await page.waitForTimeout(FADE_MS + 3_000);
      // The fullscreen player.
      await page.keyboard.press("f");
      const fs = page.getByTestId("fullscreen-player");
      await expect(fs).toBeVisible();
      // On the artwork (clicking the pill that is on goes back to it).
      const mode = await fs.getAttribute("data-mode");
      if (mode && mode !== "art") await fs.getByTestId(`fs-mode-${mode}`).click();
      await expect(fs).toHaveAttribute("data-mode", "art");
      await page.waitForTimeout(1_000);
      await playMix(page, 2_000);
      await page.waitForTimeout(FADE_MS + 3_000);
    } finally {
      ffmpeg.stdin.write("q");
      await done;
    }
  } finally {
    await app.close().catch(() => undefined);
    rmSync(userData, { recursive: true, force: true });
  }
});
