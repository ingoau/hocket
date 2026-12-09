// The sidebar: its places (Home, Recently added, the lists), then Your library (the pins first, then
// every playlist and the albums and artists played lately, newest first) with its chips, filter and
// sort; and the top bar's toggle that folds it to a rail of icons and covers. Folders: playlist-folders.spec.ts.
import type { Page } from "@playwright/test";
import type { AccountInfo } from "../src/core/api";
import { completeSetup, expect, resizeWindow, test } from "./fixtures";

async function playAlbum(page: Page, id: string): Promise<void> {
  const servers = (await page.evaluate(() => window.hocket.query({ type: "account" }))) as { data: AccountInfo };
  const serverId = servers.data.id;
  await page.evaluate(({ serverId, id }) => window.hocket.dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "album", data: { id } }, label: "Album", sort: "default" }, shuffle: false, saveOutgoing: true } } } as never), { serverId, id });
  await expect.poll(async () => ((await page.evaluate(() => window.hocket.query({ type: "snapshot" }))) as { data: { queue: { current?: { track: { albumId?: string } } } } }).data.queue.current?.track.albumId).toBe(id);
}

const entries = (page: Page) => page.getByTestId("sidebar-library-item").evaluateAll((els) => els.map((el) => el.getAttribute("data-entry")));

test.describe("Your library in the sidebar", () => {
  test("the places, in order, each opening its page", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    const places = page.getByTestId("sidebar").locator(".sidebar-places .nav-item");
    await expect(places).toHaveText(["Home", "Recently added", "Songs", "Albums", "Artists", "Genres", "Playlists"]);
    // Plain icon and text rows: no artwork among them.
    await expect(page.locator(".sidebar-places .art")).toHaveCount(0);
    await page.getByTestId("nav-recentlyAdded").click();
    await expect(page.getByTestId("view-recentlyAdded")).toBeVisible();
    await expect(page.getByTestId("nav-recentlyAdded")).toHaveAttribute("aria-current", "page");
    // Albums and playlists, newest first; the chips narrow it to one, remembered.
    await expect(page.getByTestId("recent-album").first()).toBeVisible();
    await page.getByTestId("recent-chip-playlist").click();
    await expect(page.getByTestId("recent-album")).toHaveCount(0);
    await page.getByTestId("recent-chip-album").click();
    await expect(page.getByTestId("recent-album").first()).toBeVisible();
    await expect(page.getByTestId("recent-playlist")).toHaveCount(0);
    await page.reload();
    await page.getByTestId("nav-recentlyAdded").click();
    await expect(page.getByTestId("recent-chip-album")).toHaveAttribute("aria-pressed", "true");
    // No Library page any more: the phone's Library place opens Recently added.
    await expect(page.getByTestId("nav-library")).toHaveCount(0);
  });

  test("lists what was just played first, puts pins first, and narrows by kind, by name and by sort", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await playAlbum(page, "al-3");
    await playAlbum(page, "al-1");
    const list = page.getByTestId("sidebar-library-item");
    await expect(list.first()).toHaveAttribute("data-entry", "album:al-1");
    // The playing album is marked.
    await expect(list.first()).toHaveClass(/playing/);
    // The rows are virtualised: what is near the top is drawn.
    expect(await entries(page)).toContain("album:al-3");

    // A pinned album moves to the top of the list, marked with a pin, and isn't listed twice.
    await page.evaluate(() => window.hocket.dispatch({ type: "setSetting", data: { key: "library.pins", value: JSON.stringify([{ kind: "album", id: "al-3", tap: "open" }]) } }));
    const pin = page.locator('[data-testid="sidebar-pin"][data-pin="album:al-3"]');
    await expect(pin).toBeVisible();
    await expect(pin.locator(".pin-mark")).toBeVisible();
    await expect(page.locator('[data-testid="sidebar-library-item"][data-entry="album:al-3"]')).toHaveCount(0);
    await expect(page.getByTestId("side-lib-tree").locator('[role="treeitem"]').first()).toHaveAttribute("data-pin", "album:al-3");

    // Albums only, then back to everything.
    await page.getByTestId("side-lib-chip-album").click();
    await expect(page.getByTestId("side-lib-chip-album")).toHaveAttribute("aria-pressed", "true");
    expect((await entries(page)).every((e) => e?.startsWith("album:"))).toBe(true);
    await page.getByTestId("side-lib-chip-artist").click();
    await expect(list.first()).toBeVisible();
    expect((await entries(page)).every((e) => e?.startsWith("artist:"))).toBe(true);
    await page.getByTestId("side-lib-chip-playlist").click();
    await expect(list.first()).toBeVisible();
    expect((await entries(page)).every((e) => e?.startsWith("playlist:"))).toBe(true);
    // Remembered on the device.
    await page.reload();
    await expect(page.getByTestId("side-lib-chip-playlist")).toHaveAttribute("aria-pressed", "true");
    await page.getByTestId("side-lib-chip-playlist").click();

    // A–Z from the sort menu.
    await page.getByTestId("side-lib-sort").click();
    await page.getByRole("menuitemradio", { name: "Alphabetical" }).click();
    const titles = await page.locator('[data-testid="sidebar-library-item"] .lib-title').allTextContents();
    expect(titles).toEqual([...titles].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" })));

    // The filter field: matching names only, and a line when nothing matches.
    await page.getByTestId("side-lib-search").click();
    const field = page.getByTestId("side-lib-filter");
    await expect(field).toBeFocused();
    const first = titles[0]!;
    await field.fill(first);
    await expect(page.locator('[data-testid="sidebar-library-item"] .lib-title').first()).toHaveText(first);
    await field.fill("zzz nothing like this");
    await expect(page.getByTestId("side-lib-empty")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(field).toHaveCount(0);
    await expect(page.getByTestId("sidebar-library-item").first()).toBeVisible();
  });

  test("an item opens its page, and right-click gives its menu", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await playAlbum(page, "al-2");
    const item = page.locator('[data-testid="sidebar-library-item"][data-entry="album:al-2"]');
    await item.click();
    await expect(page.getByTestId("view-album")).toBeVisible();
    await expect(item).toHaveAttribute("aria-current", "page");
    await item.click({ button: "right" });
    await expect(page.getByRole("menu")).toBeVisible();
    await page.keyboard.press("Escape");
  });

  test("one scrolling column: the places scroll away and Your library's header sticks at the top", async ({ hocket }) => {
    const { app, page } = hocket;
    await completeSetup(page);
    // The shortest window (its minimum height), so the column overflows.
    await resizeWindow(app, page, 1200, 600);
    const scroller = page.locator(".sidebar-scroll");
    const head = page.locator(".side-lib-head");
    const rows = page.getByTestId("sidebar-library-item");
    await expect(rows.first()).toBeVisible();
    await expect(page.locator(".sidebar-scroll .sidebar-places")).toHaveCount(1);
    await expect.poll(() => scroller.evaluate((el) => el.scrollHeight - el.clientHeight)).toBeGreaterThan(0);
    await expect(head).not.toHaveClass(/stuck/);
    await expect.poll(() => scroller.evaluate((el) => { el.scrollTop = el.scrollHeight; return el.querySelector(".side-lib-head")!.classList.contains("stuck"); })).toBe(true);
    const box = () => scroller.evaluate((el) => ({
      top: el.getBoundingClientRect().top,
      head: document.querySelector(".side-lib-head")!.getBoundingClientRect(),
      lastPlace: document.querySelector('[data-testid="nav-playlists"]')!.getBoundingClientRect().bottom,
      focused: document.activeElement?.getBoundingClientRect().top ?? -1,
    }));
    const end = await box();
    // The places have gone up out of view; the header holds flush at the top.
    expect(end.lastPlace).toBeLessThanOrEqual(end.top);
    expect(Math.abs(end.head.top - end.top)).toBeLessThan(2);
    // Home from the keyboard brings the first row back into view below the stuck header, not under it.
    await rows.last().focus();
    await page.keyboard.press("Home");
    await expect.poll(async () => (await page.evaluate(() => document.activeElement?.getAttribute("aria-posinset")))).toBe("1");
    const home = await box();
    expect(home.focused).toBeGreaterThanOrEqual(home.head.bottom - 1);
    await scroller.evaluate((el) => { el.scrollTop = 0; });
    await expect(head).not.toHaveClass(/stuck/);
    await expect(page.getByTestId("nav-home")).toBeInViewport();
  });
});

test.describe("Your library from the keyboard", () => {
  test("one tab stop; arrows, Home and End move along the whole list, drawn or not", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await playAlbum(page, "al-1");
    const rows = page.getByTestId("sidebar-library-item");
    await expect(rows.first()).toBeVisible();
    // A single tab stop in the list.
    expect(await rows.evaluateAll((els) => els.filter((el) => (el as HTMLElement).tabIndex === 0).length)).toBe(1);
    await rows.first().focus();
    const focused = () => page.evaluate(() => {
      const row = document.activeElement;
      return { pos: Number(row?.getAttribute("aria-posinset")), size: Number(row?.getAttribute("aria-setsize")), entry: row?.getAttribute("data-entry") };
    });
    expect((await focused()).pos).toBe(1);
    await page.keyboard.press("ArrowDown");
    await expect.poll(async () => (await focused()).pos).toBe(2);
    await page.keyboard.press("End");
    await expect.poll(async () => { const f = await focused(); return f.pos === f.size && f.size > 1; }).toBe(true);
    await page.keyboard.press("Home");
    await expect.poll(async () => (await focused()).pos).toBe(1);
  });
});

test.describe("the collapsed sidebar", () => {
  test("the top bar's toggle and Mod+B fold it to a rail and back, remembered", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await playAlbum(page, "al-1");
    const sidebar = page.getByTestId("sidebar");
    const wide = (await sidebar.boundingBox())!.width;
    await page.getByTestId("sidebar-toggle").click();
    await expect(sidebar).toHaveAttribute("data-rail", "true");
    const rail = (await sidebar.boundingBox())!.width;
    expect(rail).toBeLessThan(80);
    // Icons and covers only: no resize handle, no chips, the names left for tooltips and screen readers.
    await expect(page.getByTestId("sidebar-resize")).toHaveCount(0);
    await expect(page.getByTestId("side-lib-chip-album")).toHaveCount(0);
    await expect(page.getByTestId("sidebar-library-item").first()).toBeVisible();
    await expect(page.getByTestId("nav-home")).toHaveAccessibleName(/Home/);
    await expect(page.getByTestId("sidebar-toggle")).toHaveAccessibleName("Expand sidebar");
    await page.reload();
    await expect(page.getByTestId("sidebar")).toHaveAttribute("data-rail", "true");
    await page.locator("body").click({ position: { x: 700, y: 400 } });
    await page.keyboard.press("ControlOrMeta+b");
    await expect(page.getByTestId("sidebar")).not.toHaveAttribute("data-rail", "true");
    expect(Math.round((await sidebar.boundingBox())!.width)).toBe(Math.round(wide));
  });

  test("a narrow window is a rail with the covers showing, and Mod+B leaves the remembered state alone", async ({ hocket }) => {
    const { app, page } = hocket;
    await completeSetup(page);
    await playAlbum(page, "al-1");
    await resizeWindow(app, page, 820, 700);
    await expect(page.getByTestId("sidebar")).toHaveAttribute("data-rail", "true");
    await expect(page.getByTestId("sidebar-toggle")).toHaveCount(0);
    const thumb = page.locator('[data-testid="sidebar-library-item"] .lib-thumb').first();
    await expect(thumb).toBeVisible();
    expect((await thumb.boundingBox())!.width).toBeGreaterThan(30);
    await page.locator("body").click({ position: { x: 500, y: 300 } });
    await page.keyboard.press("ControlOrMeta+b");
    await resizeWindow(app, page, 1456, 912);
    // Still expanded: the shortcut did nothing while the window was narrow.
    await expect(page.getByTestId("sidebar")).not.toHaveAttribute("data-rail", "true");
  });
});
