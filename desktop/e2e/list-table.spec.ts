// The track tables' columns (a header's menu shows, hides, moves and resets them; an edge drags to
// resize, a header drags to move; per view, across a restart), header sort on album and playlist
// tables (a view sort, "#" back to the list's order, reorder only in that order), quiet rows, and the
// Songs toolbar (Play / Shuffle of the list or the selection, filters as chips, find, the stuck bar).
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Locator, Page } from "@playwright/test";
import { completeSetup, expect, launchFake, openPlace, test } from "./fixtures";

/** The queue's length and its current song's title. */
async function queue(page: Page): Promise<{ total: number; title?: string }> {
  const s = (await page.evaluate(() => window.hocket.query({ type: "snapshot" }))) as { data: { queue: { total: number; current?: { track: { title: string } } } } };
  return { total: s.data.queue.total, title: s.data.queue.current?.track.title };
}

const headers = (table: Locator) => table.locator(".table-head [data-col]").evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset.col));

async function titles(page: Page, table: string, n: number): Promise<string[]> {
  const rows = page.getByTestId(table).getByTestId("track-row");
  await expect(rows.nth(n - 1)).toBeVisible();
  return (await rows.locator(".td.title").allTextContents()).slice(0, n).map((s) => s.trim());
}

test.describe("track table columns", () => {
  test("the header menu hides, shows, moves and resets columns, per view and after a restart", async () => {
    const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-cols-"));
    try {
      let { app, page } = await launchFake(userData);
      await completeSetup(page);
      await openPlace(page, "songs");
      const table = page.getByTestId("songs-table");
      await expect(table.getByTestId("track-row").first()).toBeVisible();
      const before = await headers(table);
      expect(before).toContain("genre");
      // Right-click a header: the columns as checks (the title is always shown, so not offered).
      await table.getByRole("columnheader", { name: "Artist" }).click({ button: "right" });
      const menu = page.getByRole("menu");
      await expect(menu.getByRole("menuitemcheckbox", { name: "Genre" })).toHaveAttribute("aria-checked", "true");
      await expect(menu.getByRole("menuitemcheckbox", { name: "Added" })).toHaveAttribute("aria-checked", "false");
      await expect(menu.getByRole("menuitemcheckbox", { name: "Title" })).toHaveCount(0);
      await menu.getByRole("menuitemcheckbox", { name: "Genre" }).click();
      await expect.poll(() => headers(table)).not.toContain("genre");
      // Shown again, a column goes back to its place.
      await table.getByRole("columnheader", { name: "Artist" }).click({ button: "right" });
      await menu.getByRole("menuitemcheckbox", { name: "Added" }).click();
      await expect.poll(async () => { const h = await headers(table); return h.indexOf("added") === h.indexOf("plays") + 1; }).toBe(true);
      // By keys: Shift+F10 on a focused header opens the same menu; Move column left moves it.
      await table.getByRole("columnheader", { name: "Album" }).getByRole("button").focus();
      await page.keyboard.press("Shift+F10");
      await expect(menu).toBeVisible();
      await menu.getByRole("menuitem", { name: "Move column left" }).click();
      await expect.poll(async () => { const h = await headers(table); return h.indexOf("album") < h.indexOf("artist"); }).toBe(true);
      // Another view keeps its own columns.
      await openPlace(page, "albums");
      await page.getByTestId("grid-tile").first().dblclick();
      await expect(page.getByTestId("album-tracks").getByTestId("track-row").first()).toBeVisible();
      expect(await headers(page.getByTestId("album-tracks"))).not.toContain("added");
      await app.close();
      // After a restart Songs has the columns as left.
      ({ app, page } = await launchFake(userData));
      await expect(page.getByTestId("app").or(page.getByTestId("setup"))).toBeVisible({ timeout: 15_000 });
      if (await page.getByTestId("setup").isVisible()) await completeSetup(page);
      await openPlace(page, "songs");
      const again = page.getByTestId("songs-table");
      await expect(again.getByTestId("track-row").first()).toBeVisible();
      const kept = await headers(again);
      expect(kept).not.toContain("genre");
      expect(kept).toContain("added");
      expect(kept.indexOf("album")).toBeLessThan(kept.indexOf("artist"));
      // Reset columns puts the view's own back.
      await again.getByRole("columnheader", { name: "Title" }).click({ button: "right" });
      await page.getByRole("menu").getByRole("menuitem", { name: "Reset columns" }).click();
      await expect.poll(() => headers(again)).toEqual(before);
      await app.close();
    } finally {
      rmSync(userData, { recursive: true, force: true });
    }
  });

  test("a header's edge drags to resize its column; a header drags to move it, without sorting", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "songs");
    const table = page.getByTestId("songs-table");
    await expect(table.getByTestId("track-row").first()).toBeVisible();
    const album = table.getByRole("columnheader", { name: "Album" });
    const w0 = (await album.boundingBox())!.width;
    const handle = (await album.getByTestId("column-resize").boundingBox())!;
    await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
    await page.mouse.down();
    await page.mouse.move(handle.x + 80, handle.y + handle.height / 2, { steps: 5 });
    await page.mouse.up();
    await expect.poll(async () => (await album.boundingBox())!.width).toBeGreaterThan(w0 + 40);
    // The rows' cells follow their header.
    const cell = table.getByTestId("track-row").first().locator(".td").nth((await headers(table)).indexOf("album"));
    expect(Math.abs((await cell.boundingBox())!.width - (await album.boundingBox())!.width)).toBeLessThan(2);
    // Drag Year before Title: moved, and the sort is unchanged.
    const sortBefore = await page.getByTestId("songs-sort").getAttribute("data-sort");
    const year = (await table.getByRole("columnheader", { name: "Year" }).boundingBox())!;
    const title = (await table.getByRole("columnheader", { name: "Title" }).boundingBox())!;
    await page.mouse.move(year.x + year.width / 2, year.y + year.height / 2);
    await page.mouse.down();
    await page.mouse.move(title.x + 20, title.y + title.height / 2, { steps: 8 });
    await expect(table.locator(".table-head .th.drop-before")).toHaveCount(1);
    await page.mouse.up();
    await expect.poll(async () => { const h = await headers(table); return h.indexOf("year") < h.indexOf("title"); }).toBe(true);
    await expect(page.getByTestId("songs-sort")).toHaveAttribute("data-sort", sortBefore!);
  });

  test("an unset heart and rating show only on a row's hover, selection or focus; loved and rated always", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "songs");
    const rows = page.getByTestId("songs-table").getByTestId("track-row");
    await expect(rows.first()).toBeVisible();
    // A quiet cell and a set one, somewhere among the first rows.
    const opacityOf = (loc: Locator) => loc.evaluate((el) => getComputedStyle(el).opacity);
    const quiet = page.locator(".tr .td.quiet:not(.set) > *").first();
    await page.mouse.move(2, 2);
    await expect.poll(() => opacityOf(quiet)).toBe("0");
    const set = page.locator(".tr .td.quiet.set > *").first();
    if (await set.count()) expect(await opacityOf(set)).toBe("1");
    const row = quiet.locator("xpath=ancestor::*[@data-testid='track-row']");
    await row.hover();
    await expect.poll(() => opacityOf(quiet)).toBe("1");
    // The cell keeps its width either way: nothing shifts.
    await page.mouse.move(2, 2);
    await row.click({ position: { x: 200, y: 10 } });
    await page.mouse.move(2, 2);
    await expect.poll(() => opacityOf(quiet)).toBe("1");
  });
});

test.describe("header sort on album and playlist tables", () => {
  test("an album's table sorts by a header and back to track order by #, remembered for albums", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "albums");
    await page.getByTestId("grid-tile").first().dblclick();
    const table = page.getByTestId("album-tracks");
    await expect(table.getByTestId("track-row").first()).toBeVisible();
    const own = await titles(page, "album-tracks", 3);
    await table.getByRole("columnheader", { name: "Title" }).getByRole("button").click();
    await expect(table.getByRole("columnheader", { name: "Title" })).toHaveAttribute("aria-sort", "ascending");
    const sorted = await titles(page, "album-tracks", 3);
    const all = (await table.getByTestId("track-row").locator(".td.title").allTextContents()).map((s) => s.trim());
    expect(all).toEqual([...all].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base", numeric: true })));
    // Another album opens sorted the same way.
    await openPlace(page, "albums");
    await page.getByTestId("grid-tile").nth(1).dblclick();
    await expect(page.getByTestId("album-tracks").getByRole("columnheader", { name: "Title" })).toHaveAttribute("aria-sort", "ascending");
    await openPlace(page, "albums");
    await page.getByTestId("grid-tile").first().dblclick();
    expect(await titles(page, "album-tracks", 3)).toEqual(sorted);
    // "#" is the album's own order again.
    await page.getByTestId("album-tracks").getByRole("columnheader", { name: "#" }).getByRole("button").click();
    await expect(page.getByTestId("album-tracks").getByRole("columnheader", { name: "#" })).toHaveAttribute("aria-sort", "ascending");
    expect(await titles(page, "album-tracks", 3)).toEqual(own);
  });

  test("a playlist sorted by a header plays in that order, and # puts the playlist order back", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "playlists");
    await page.getByTestId("playlists-grid").getByTestId("grid-tile").first().dblclick();
    const table = page.getByTestId("playlist-tracks");
    await expect(table.getByTestId("track-row").first()).toBeVisible();
    await table.getByRole("columnheader", { name: "Title" }).getByRole("button").click();
    await expect(table.getByRole("columnheader", { name: "Title" })).toHaveAttribute("aria-sort", "ascending");
    const shown = await titles(page, "playlist-tracks", 2);
    // The "#" column still shows each song's place in the playlist, so it is no longer 1, 2, 3….
    await expect.poll(async () => (await table.getByTestId("track-row").locator(".td.index .n").allTextContents()).slice(0, 3)).not.toEqual(["1", "2", "3"]);
    // A double-click plays from that row in the order shown.
    await table.getByTestId("track-row").first().locator(".td.title").dblclick();
    await expect.poll(async () => (await queue(page)).title).toBe(shown[0]);
    await table.getByRole("columnheader", { name: "#" }).getByRole("button").click();
    await expect(table.getByRole("columnheader", { name: "#" })).toHaveAttribute("aria-sort", "ascending");
    await expect.poll(async () => (await table.getByTestId("track-row").locator(".td.index .n").allTextContents()).slice(0, 3)).toEqual(["1", "2", "3"]);
  });
});

test.describe("the Songs toolbar", () => {
  test("filters show as chips and narrow the list; find narrows it too; clear all", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "songs");
    const count = page.getByTestId("songs-count");
    await expect(page.getByTestId("songs-table").getByTestId("track-row").first()).toBeVisible();
    const all = Number(await count.textContent());
    await page.getByTestId("songs-toolbar-filter").click();
    const pop = page.getByTestId("songs-toolbar-filter-pop");
    await expect(pop).toBeVisible();
    await pop.getByTestId("filter-loved").check();
    await page.keyboard.press("Escape");
    await expect(pop).toHaveCount(0);
    await expect(page.getByTestId("songs-toolbar-filter")).toBeFocused();
    await expect(page.getByTestId("filter-chip")).toHaveText("Loved");
    await expect.poll(async () => Number(await count.textContent())).toBeLessThan(all);
    const loved = Number(await count.textContent());
    // Rating at least 1 on top: fewer or the same.
    await page.getByTestId("songs-toolbar-filter").click();
    await pop.getByTestId("filter-rating").selectOption("1");
    await pop.getByTestId("filter-done").click();
    await expect(page.getByTestId("filter-chip")).toHaveCount(2);
    await expect.poll(async () => Number(await count.textContent())).toBeLessThanOrEqual(loved);
    // A chip's ✕ removes that filter; Clear all the rest.
    await page.getByTestId("filter-chip").filter({ hasText: "Loved" }).click();
    await expect(page.getByTestId("filter-chip")).toHaveCount(1);
    await page.getByTestId("filter-clear").click();
    await expect(page.getByTestId("filter-chip")).toHaveCount(0);
    await expect.poll(async () => Number(await count.textContent())).toBe(all);
    // Find in the list: by title (or artist or album).
    const first = (await titles(page, "songs-table", 1))[0]!;
    await page.getByTestId("songs-toolbar-find").fill(first);
    await expect.poll(async () => Number(await count.textContent())).toBeLessThan(all);
    await expect(page.getByTestId("songs-table").getByTestId("track-row").first().locator(".td.title")).toContainText(first);
  });

  test("Play and Shuffle act on the list, or read Play 3 / Shuffle 3 and act on the selected rows; the bar sticks on scroll", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "songs");
    const rows = page.getByTestId("songs-table").getByTestId("track-row");
    await expect(rows.first()).toBeVisible();
    await expect(page.getByTestId("songs-toolbar-play")).toHaveText("Play");
    await rows.nth(1).click({ position: { x: 200, y: 10 } });
    await rows.nth(3).click({ position: { x: 200, y: 10 }, modifiers: ["Shift"] });
    await expect(page.getByTestId("songs-toolbar-play")).toHaveText("Play 3");
    await expect(page.getByTestId("songs-toolbar-shuffle")).toHaveText("Shuffle 3");
    const second = (await rows.nth(1).locator(".td.title").textContent())!.trim();
    await page.getByTestId("songs-toolbar-play").click();
    await expect.poll(() => queue(page)).toEqual({ total: 3, title: second });
    // Nothing selected: the whole list.
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("songs-toolbar-play")).toHaveText("Play");
    await page.getByTestId("songs-toolbar-play").click();
    const total = Number(await page.getByTestId("songs-count").textContent());
    const first = (await rows.first().locator(".td.title").textContent())!.trim();
    await expect.poll(() => queue(page)).toEqual({ total, title: first });
    // Scrolled down, the bar with the title, Play and Shuffle is stuck at the top.
    const bar = page.getByTestId("songs-bar");
    await expect(bar).not.toHaveClass(/stuck/);
    await page.getByTestId("view-songs").evaluate((el) => { el.scrollTop = 1200; });
    await expect(bar).toHaveClass(/stuck/);
    await expect(bar).toContainText("Songs");
    await page.getByTestId("view-songs").evaluate((el) => { el.scrollTop = 0; });
    await expect(bar).not.toHaveClass(/stuck/);
  });
});
