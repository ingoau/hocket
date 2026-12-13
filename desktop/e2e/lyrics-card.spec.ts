// Share lyrics as an image: the card dialog opens from Lyrics options (on the line being sung) and
// from a right-click on a lyric line (on that line), its options redraw the preview, and Save /
// Copy image export a 1080-pixel PNG. With HOCKET_SCREENSHOT_DIR it also writes screenshots of
// the dialog for reviewing by eye:
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a -s "-screen 0 2000x1600x24" pnpm test:e2e lyrics-card
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { completeSetup, expect, resizeWindow, showSideView, stubDialogs, test } from "./fixtures";
import { readPng } from "./png-read";

const out = process.env.HOCKET_SCREENSHOT_DIR;

/** AMLL's main lines (not the group wrappers or background vocals). */
const LINES = '[class*="_lyricLine"]:not([class*="_lyricLineWrapper"]):not([class*="_lyricBgLine"])';

async function playShowcase(page: Page): Promise<void> {
  const servers = await page.evaluate(async () => (await window.hocket.query({ type: "account" })) as { type: string; data: { id: string } });
  await page.evaluate((sid) => window.hocket.dispatch({ type: "playTracks", data: { tracks: [{ source: sid, id: "tr-1" }], start_index: 0, label: "e2e", shuffle: false } }), servers.data.id);
  await expect(page.getByTestId("player-bar").locator(".now .title")).toContainText("Word by Word");
  await showSideView(page, "lyrics");
  await expect(page.getByTestId("lyrics-view")).toBeVisible();
}

/** The dialog, once its preview is drawn. */
async function cardDialog(page: Page) {
  const dialog = page.getByTestId("dialog-lyricsCard");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("lyrics-card-preview")).not.toHaveClass(/loading/);
  return dialog;
}

test.describe("lyrics card", () => {
  test("opens from Lyrics options and the line's menu, and saves and copies a 1080-pixel PNG", async ({ hocket }) => {
    const { app, page } = hocket;
    await completeSetup(page);
    await playShowcase(page);

    // From Lyrics options: the dialog opens on a line with words, checked.
    await page.getByTestId("lyrics-options").click();
    await page.getByTestId("lyrics-share-card").click();
    let dialog = await cardDialog(page);
    await expect(dialog.getByRole("heading", { name: "Share lyrics" })).toBeVisible();
    // The options popover closes behind it; focus starts on the chosen line, and Escape closes the dialog.
    await expect(page.getByTestId("lyrics-tools")).toHaveCount(0);
    await expect(dialog.getByTestId("lyrics-card-lines").locator("input:checked")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("dialog-lyricsCard")).toHaveCount(0);
    await page.getByTestId("lyrics-options").click();
    await page.getByTestId("lyrics-share-card").click();
    dialog = await cardDialog(page);
    const checked = dialog.getByTestId("lyrics-card-lines").locator("input:checked");
    await expect(checked).toHaveCount(1);
    // The only line can't be unchecked; another one joins it.
    await checked.first().click();
    await expect(checked).toHaveCount(1);
    const unchecked = dialog.getByTestId("lyrics-card-lines").locator("input:not(:checked)");
    await unchecked.first().click();
    await expect(checked).toHaveCount(2);
    // Shift-click picks a run, up to six: the rest can't be checked.
    await unchecked.last().click({ modifiers: ["Shift"] });
    await expect(checked).toHaveCount(6);
    await expect(dialog.getByTestId("lyrics-card-lines").locator("input:not(:checked)").first()).toBeDisabled();
    // The preview names its lines for screen readers.
    await expect(dialog.getByTestId("lyrics-card-preview")).toHaveAttribute("aria-label", /rank and title/);

    // Options: tall, colour, centred.
    await dialog.getByTestId("lyrics-card-shape-tall").click();
    await expect(dialog.getByTestId("lyrics-card-shape-tall")).toHaveAttribute("aria-pressed", "true");
    await expect(dialog.getByTestId("lyrics-card-preview")).toHaveAttribute("data-shape", "tall");
    await dialog.getByTestId("lyrics-card-background-colour").click();
    await dialog.getByTestId("lyrics-card-align-centre").click();

    // Save writes the PNG where the dialog says: 1080 wide, 9:16, and not blank.
    const dir = mkdtempSync(join(tmpdir(), "hocket-card-"));
    try {
      const path = join(dir, "card.png");
      await stubDialogs(app, path);
      await dialog.getByTestId("lyrics-card-save").click();
      await expect(page.getByTestId("dialog-lyricsCard")).toHaveCount(0);
      await expect(page.getByTestId("toast").filter({ hasText: "Image saved" })).toBeVisible();
      const png = readPng(readFileSync(path));
      expect([png.width, png.height]).toEqual([1080, 1920]);
      // The middle is opaque and drawn; the corners are rounded off (transparent).
      const at = (x: number, y: number) => Array.from(png.data.slice((y * png.width + x) * 4, (y * png.width + x) * 4 + 4));
      expect(at(540, 960)[3]).toBe(255);
      expect(at(0, 0)[3]).toBe(0);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }

    // From a right-click on a sung line: its menu, then the dialog on that line.
    const line = page.getByTestId("amll-host").locator(LINES).filter({ hasText: "rank and title" }).first();
    await line.click({ button: "right" });
    const menu = page.getByTestId("context-menu");
    await expect(menu).toBeVisible();
    await menu.getByRole("menuitem", { name: "Share as image…" }).click();
    dialog = await cardDialog(page);
    await expect(dialog.getByTestId("lyrics-card-lines").locator("input:checked")).toHaveCount(1);
    await expect(dialog.getByTestId("lyrics-card-lines").locator("label:has(input:checked)")).toContainText("rank and title");
    // A new dialog starts from the default style.
    await expect(dialog.getByTestId("lyrics-card-shape-square")).toHaveAttribute("aria-pressed", "true");

    // Copy image: a PNG on the clipboard, square this time.
    await dialog.getByTestId("lyrics-card-copy").click();
    await expect(page.getByTestId("toast").filter({ hasText: "Image copied" })).toBeVisible();
    const size = await app.evaluate(async ({ clipboard, nativeImage }) => {
      for (const item of await clipboard.read()) {
        if (item.types.includes("image/png")) return nativeImage.createFromBuffer(Buffer.from(await (await item.getType("image/png")).arrayBuffer())).getSize();
      }
      return undefined;
    });
    expect(size).toEqual({ width: 1080, height: 1080 });
  });

  test("screenshots", async ({ hocket }) => {
    test.skip(!out, "HOCKET_SCREENSHOT_DIR not set");
    const dir = out as string;
    mkdirSync(dir, { recursive: true });
    const { app, page } = hocket;
    await resizeWindow(app, page, 1440, 900);
    await completeSetup(page);
    await playShowcase(page);
    await page.waitForTimeout(2500);
    await page.getByTestId("lyrics-options").click();
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(dir, "lyrics-card-options.png") });
    await page.getByTestId("lyrics-share-card").click();
    const dialog = await cardDialog(page);
    const lines = dialog.getByTestId("lyrics-card-lines").locator("input:not(:checked)");
    await lines.first().click();
    await page.waitForTimeout(600);
    await page.screenshot({ path: join(dir, "lyrics-card-square-artwork.png") });
    await dialog.getByTestId("lyrics-card-shape-tall").click();
    await dialog.getByTestId("lyrics-card-background-colour").click();
    await dialog.getByTestId("lyrics-card-align-centre").click();
    await page.waitForTimeout(300);
    await page.screenshot({ path: join(dir, "lyrics-card-tall-colour.png") });
    await dialog.getByTestId("lyrics-card-close").click();
    const line = page.getByTestId("amll-host").locator(LINES).filter({ hasText: "rank and title" }).first();
    await line.click({ button: "right" });
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(dir, "lyrics-card-line-menu.png") });
    await page.keyboard.press("Escape");
    // The exported images themselves.
    for (const [shape, file] of [["square", "lyrics-card-export-square.png"], ["tall", "lyrics-card-export-tall.png"]] as const) {
      await page.getByTestId("lyrics-options").click();
      await page.getByTestId("lyrics-share-card").click();
      const d = await cardDialog(page);
      await d.getByTestId("lyrics-card-lines").locator("input:not(:checked)").nth(0).click({ modifiers: ["Shift"] });
      if (shape === "tall") await d.getByTestId("lyrics-card-shape-tall").click();
      await stubDialogs(app, join(dir, file));
      await d.getByTestId("lyrics-card-save").click();
      await expect(page.getByTestId("dialog-lyricsCard")).toHaveCount(0);
    }
  });
});
