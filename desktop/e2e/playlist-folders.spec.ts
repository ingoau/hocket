// Playlist folders (library.playlistFolders): off, names show whole; on, Playlists shows folders to
// open (a trail back up inside one), each playlist goes by its last segment (detail, sidebar, toasts),
// the sidebar's Your library is a tree of folders that open in place, a playlist dragged onto a
// folder moves into it, New folder makes one with a first playlist, and Add to playlist opens a
// folder as a submenu and searches flat. The screenshots run only with HOCKET_SCREENSHOT_DIR:
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a pnpm exec playwright test e2e/playlist-folders.spec.ts
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { completeSetup, expect, html5DragEnd, html5DragOver, html5DragStart, html5Drop, launchFake, openPlace, resizeWindow, test } from "./fixtures";

const NAMES = ["Rock/90s/Grunge", "Rock/90s/Britpop", "Rock/Classics", "Chill/Late night", "AC\\/DC essentials"];

/** Creates a playlist per name, each with a few of the library's songs. */
async function createPlaylists(page: Page, names: string[]): Promise<void> {
  await page.evaluate(async (names) => {
    const s = (await window.hocket.query({ type: "account" })) as { data: { id: string } };
    const r = (await window.hocket.query({ type: "tracks", data: { server_id: s.data.id, filter: undefined, sort: "title", descending: false, page: { offset: 0, limit: 40 } } })) as unknown as { data: { items: { id: string; source: string }[] } };
    for (const [i, name] of names.entries()) {
      await window.hocket.dispatch({ type: "createPlaylist", data: { name, tracks: r.data.items.slice(i * 3, i * 3 + 4 + i).map((x) => ({ source: x.source, id: x.id })) } });
      // Apart in time, so Recent (the latest changed) is the last ones made, never Grunge.
      await new Promise((r) => setTimeout(r, 20));
    }
  }, names);
}

async function setFolders(page: Page, on: boolean): Promise<void> {
  await page.evaluate((on) => window.hocket.dispatch({ type: "setSetting", data: { key: "library.playlistFolders", value: JSON.stringify(on) } }), on);
}

const folder = (page: Page, name: string) => page.getByTestId("playlists-grid").getByTestId("grid-folder").filter({ has: page.locator(".t1", { hasText: new RegExp(`^${name}$`) }) });
const tile = (page: Page, name: string) => page.getByTestId("playlists-grid").getByTestId("grid-tile").filter({ has: page.locator(".t1", { hasText: new RegExp(`^${name}$`) }) });

test("playlist folders: the list, the detail, the sidebar and Add to playlist", async ({ hocket }) => {
  const { page } = hocket;
  await completeSetup(page);
  await createPlaylists(page, NAMES);

  // Off: every name whole, no folders.
  await openPlace(page, "playlists");
  await expect(tile(page, "Rock/90s/Grunge")).toBeVisible();
  await expect(tile(page, "AC\\\\/DC essentials")).toBeVisible();
  await expect(page.getByTestId("grid-folder")).toHaveCount(0);

  // The setting, from Settings.
  await page.getByTestId("nav-settings").click();
  const toggle = page.getByTestId("setting-library.playlistFolders");
  await toggle.scrollIntoViewIfNeeded();
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();

  // On: the top level is the folders, then the playlists in none.
  await openPlace(page, "playlists");
  await expect(folder(page, "Rock")).toContainText("3 playlists");
  await expect(folder(page, "Chill")).toContainText("1 playlist");
  await expect(tile(page, "AC/DC essentials")).toBeVisible();
  await expect(tile(page, "Rock/90s/Grunge")).toHaveCount(0);
  const grid = page.getByTestId("playlists-grid");
  // Folders come first, by name.
  await expect(grid.locator("[data-testid=grid-folder] .t1")).toHaveText(["Chill", "Rock"]);

  // Into Rock, into 90s, and Back out again.
  await folder(page, "Rock").dblclick();
  await expect(page.getByTestId("playlists-title")).toHaveText("Rock");
  await expect(folder(page, "90s")).toBeVisible();
  await expect(tile(page, "Classics")).toBeVisible();
  await folder(page, "90s").dblclick();
  await expect(page.getByTestId("playlists-title")).toHaveText("90s");
  await expect(tile(page, "Britpop")).toBeVisible();
  await expect(tile(page, "Grunge")).toBeVisible();
  // The trail back up: Playlists › Rock › 90s, each folder above a link.
  const trail = page.getByTestId("playlists-breadcrumb");
  await expect(trail.getByRole("listitem")).toHaveText(["Playlists", "Rock", "90s"]);
  await expect(trail.getByRole("link")).toHaveText(["Playlists", "Rock"]);
  await trail.getByRole("link", { name: "Rock" }).click();
  await expect(page.getByTestId("playlists-title")).toHaveText("Rock");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByTestId("playlists-title")).toHaveText("90s");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByTestId("playlists-title")).toHaveText("Rock");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByTestId("playlists-title")).toHaveText("Playlists");

  // New playlist from inside a folder makes it there.
  await folder(page, "Rock").dblclick();
  await page.getByRole("button", { name: "New playlist" }).click();
  await expect(page.getByTestId("new-playlist-folder")).toHaveText("In Rock");
  await page.getByTestId("prompt-input").fill("Fresh");
  await page.getByTestId("prompt-input").press("Enter");
  await expect(tile(page, "Fresh")).toBeVisible();
  await expect(page.getByTestId("playlists-title")).toHaveText("Rock");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(folder(page, "Rock")).toContainText("4 playlists");

  // A playlist in a folder: its own name in the header.
  await folder(page, "Rock").dblclick();
  await folder(page, "90s").dblclick();
  await tile(page, "Grunge").dblclick();
  await expect(page.getByTestId("view-playlist").locator("h1")).toHaveText("Grunge");

  // The sidebar: folders in Your library, closed; the chevron opens one in place, remembered.
  const sideFolder = (name: string) => page.getByTestId("sidebar-folder").filter({ has: page.locator(".lib-title", { hasText: new RegExp(`^${name}$`) }) });
  const sideItem = (name: string) => page.getByTestId("sidebar-library-item").filter({ has: page.locator(".lib-title", { hasText: new RegExp(`^${name}$`) }) });
  await expect(sideFolder("Rock")).toHaveAttribute("aria-expanded", "false");
  await expect(sideItem("Grunge")).toHaveCount(0);
  await expect(page.getByTestId("sidebar-library-item").filter({ hasText: "Rock/90s" })).toHaveCount(0);
  await sideFolder("Rock").getByTestId("sidebar-folder-toggle").click();
  await expect(sideFolder("Rock")).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByTestId("view-playlist")).toBeVisible();
  await expect(sideFolder("90s")).toHaveAttribute("aria-level", "2");
  await sideFolder("90s").getByTestId("sidebar-folder-toggle").click();
  await expect(sideItem("Grunge")).toHaveAttribute("aria-level", "3");
  // Its row in the folder doesn't repeat the folders; the open playlist is the highlighted row.
  await expect(sideItem("Grunge")).not.toContainText("Rock › 90s");
  await expect(sideItem("Grunge")).toHaveAttribute("aria-current", "page");
  // From the keyboard: Left steps out to the folder, Left again closes it, Right opens it, Right steps in.
  await sideItem("Grunge").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(sideFolder("90s")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(sideFolder("90s")).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.press("ArrowRight");
  await expect(sideFolder("90s")).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("ArrowRight");
  await expect(page.locator(":focus .lib-title")).toHaveText(/Britpop|Grunge/);
  // The palette's Add to playlist page starts in the open playlist's folder, on its row; Escape climbs out.
  await page.keyboard.press("Control+k");
  await page.getByTestId("palette-input").fill("word by word");
  await expect(page.getByTestId("palette").locator('[data-testid="palette-item"][data-kind="track"]').first()).toBeVisible();
  await page.keyboard.press("Control+k");
  const actions = page.getByTestId("palette-actions");
  await page.getByTestId("palette-actions-filter").fill("pl");
  await actions.getByTestId("palette-action").filter({ hasText: "Add to playlist" }).click();
  const pageSub = actions.getByTestId("playlist-submenu");
  await expect(pageSub.locator(".pa-title")).toHaveText("90s");
  const grunge = pageSub.getByTestId("playlist-row").filter({ hasText: "Grunge" });
  await expect(pageSub.getByTestId("playlist-search")).toHaveAttribute("aria-activedescendant", (await grunge.getAttribute("id")) ?? "-");
  await page.keyboard.press("Escape");
  await expect(pageSub.locator(".pa-title")).toHaveText("Rock");
  await page.keyboard.press("Escape");
  await expect(pageSub.locator(".pa-title")).toHaveText("Add to playlist");
  for (let k = 0; k < 3; k++) await page.keyboard.press("Escape");
  await expect(page.getByTestId("palette")).toHaveCount(0);

  // Add to playlist: Rock opens beside its row; 90s inside it; a playlist there takes the song.
  await openPlace(page, "songs");
  await page.getByTestId("track-row").nth(2).click({ button: "right" });
  const menu = page.getByTestId("context-menu");
  await menu.locator('[data-action="addToPlaylist"]').hover();
  const sub = page.getByTestId("playlist-submenu");
  await expect(sub).toBeVisible();
  await expect(sub.getByTestId("playlist-folder-row")).toHaveCount(2);
  await sub.getByTestId("playlist-folder-row").filter({ hasText: "Rock" }).click();
  const rock = page.getByTestId("playlist-folder-menu");
  await expect(rock).toBeVisible();
  await expect(rock.getByTestId("playlist-row")).toHaveText(["Classics", "Fresh"]);
  await rock.getByTestId("playlist-folder-row").filter({ hasText: "90s" }).hover();
  await expect(rock.nth(1).getByTestId("playlist-row")).toHaveText(["Britpop", "Grunge"]);
  await expect(rock.nth(1).getByTestId("playlist-row").filter({ hasText: "Britpop" })).toHaveAttribute("aria-checked", "false");
  await rock.nth(1).getByTestId("playlist-row").filter({ hasText: "Britpop" }).click();
  await expect(page.getByTestId("toast").filter({ hasText: "Added to Britpop" })).toBeVisible();
  const britpop = rock.nth(1).getByTestId("playlist-row").filter({ hasText: "Britpop" });
  await expect(britpop).toHaveAttribute("aria-checked", "true");
  // Held twice there, unticking asks Remove both / Remove one: drawn over the folder's submenu (a click reaches it).
  await rock.nth(1).locator(".cm-prow").filter({ hasText: "Britpop" }).getByTestId("playlist-add-copy").click();
  await expect(page.getByTestId("toast").filter({ hasText: "Added again to Britpop" })).toBeVisible();
  await expect(britpop).toContainText("×2");
  await britpop.click();
  await expect(page.getByTestId("playlist-ask")).toBeVisible();
  await page.getByTestId("playlist-remove-one").click();
  await expect(page.getByTestId("toast").filter({ hasText: "Removed one from Britpop" })).toBeVisible();
  await expect(britpop).not.toContainText("×2");
  await expect(britpop).toHaveAttribute("aria-checked", "true");
  // ← from the field closes the innermost folder; Escape the next.
  await expect(page.getByTestId("playlist-search")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(rock).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(rock).toHaveCount(0);
  await expect(sub).toBeVisible();
  // Searching lists every match flat, with its folders.
  await page.getByTestId("playlist-search").fill("90s");
  await expect(sub.getByTestId("playlist-folder-row")).toHaveCount(0);
  await expect(sub.getByTestId("playlist-row")).toHaveCount(2);
  await expect(sub.getByTestId("playlist-row").filter({ hasText: "Grunge" })).toContainText("Rock › 90s");
  for (let k = 0; k < 3 && await page.getByTestId("context-menu").count(); k++) await page.keyboard.press("Escape");
  await expect(page.getByTestId("context-menu")).toHaveCount(0);

  // Remembered on the device.
  await page.reload();
  await expect(sideFolder("90s")).toHaveAttribute("aria-expanded", "true");
  // Typing in the filter flattens it, each playlist naming its folders.
  await page.getByTestId("side-lib-search").click();
  await page.getByTestId("side-lib-filter").fill("grunge");
  await expect(page.getByTestId("sidebar-folder")).toHaveCount(0);
  await expect(sideItem("Grunge")).toContainText("Rock › 90s");
  await page.keyboard.press("Escape");
  // A folder's name opens its page.
  await sideFolder("Chill").click();
  await expect(page.getByTestId("playlists-title")).toHaveText("Chill");
  await expect(sideFolder("Chill")).toHaveAttribute("aria-current", "page");

  // Dragging a playlist onto a folder moves it in (renamed on the server).
  await html5DragStart(page, sideItem("AC/DC essentials"));
  await html5DragOver(page, sideFolder("Chill"));
  await html5Drop(page, sideFolder("Chill"));
  await html5DragEnd(page);
  await expect(tile(page, "AC/DC essentials")).toBeVisible();
  await expect(sideItem("AC/DC essentials")).toHaveCount(0);

  // New folder: its name and a first playlist's.
  await openPlace(page, "playlists");
  await page.getByTestId("new-folder").click();
  await page.getByTestId("new-folder-name").fill("Jazz");
  await page.getByTestId("prompt-input").fill("Blue notes");
  await page.getByTestId("new-playlist-ok").click();
  await expect(folder(page, "Jazz")).toContainText("1 playlist");
  await expect(sideFolder("Jazz")).toBeVisible();
});

const out = process.env.HOCKET_SCREENSHOT_DIR;

async function settle(page: Page): Promise<void> {
  await page.waitForTimeout(300);
  await page.evaluate(() => Promise.race([
    Promise.all(document.getAnimations().filter((a) => a.effect?.getTiming().iterations !== Number.POSITIVE_INFINITY).map((a) => a.finished.catch(() => undefined))),
    new Promise((r) => setTimeout(r, 2000)),
  ]));
}

test("playlist folders screenshots", async () => {
  test.skip(!out, "set HOCKET_SCREENSHOT_DIR");
  test.setTimeout(0);
  mkdirSync(out!, { recursive: true });
  for (const theme of ["dark", "light"] as const) {
    const userData = mkdtempSync(join(tmpdir(), "hocket-folder-shots-"));
    const { app, page } = await launchFake(userData);
    const shot = async (name: string) => {
      await settle(page);
      await page.screenshot({ path: join(out!, `desktop-${theme}-playlist-folders-${name}.png`) });
    };
    try {
      await completeSetup(page);
      await page.addStyleTag({ content: '[data-testid="toasts"], [data-testid="dev-banner"] { display: none !important; }' });
      await resizeWindow(app, page, 1280, 800);
      await page.evaluate((theme) => window.hocket.dispatch({ type: "setSetting", data: { key: "display.theme", value: JSON.stringify(theme) } }), theme);
      await createPlaylists(page, NAMES);
      await setFolders(page, true);

      await openPlace(page, "playlists");
      await expect(folder(page, "Rock")).toBeVisible();
      // The folders first; in the sidebar, Rock and 90s open.
      await page.getByTestId("sidebar-folder").filter({ hasText: "Rock" }).getByTestId("sidebar-folder-toggle").click();
      await page.getByTestId("sidebar-folder").filter({ hasText: "90s" }).getByTestId("sidebar-folder-toggle").click();
      await shot("root");

      await folder(page, "Rock").dblclick();
      await expect(folder(page, "90s")).toBeVisible();
      await shot("rock");

      await folder(page, "90s").dblclick();
      await expect(page.getByTestId("playlists-breadcrumb")).toBeVisible();
      await shot("90s");
      await tile(page, "Grunge").dblclick();
      await expect(page.getByTestId("view-playlist").locator("h1")).toHaveText("Grunge");
      await shot("detail");

      // Near the row's start, so the menu and the submenus have room to cascade right.
      await page.getByTestId("track-row").first().click({ button: "right", position: { x: 30, y: 10 } });
      await page.getByTestId("context-menu").locator('[data-action="addToPlaylist"]').hover();
      const sub = page.getByTestId("playlist-submenu");
      await sub.getByTestId("playlist-folder-row").filter({ hasText: "Rock" }).click();
      await page.getByTestId("playlist-folder-menu").getByTestId("playlist-folder-row").filter({ hasText: "90s" }).click();
      await expect(page.getByTestId("playlist-folder-menu")).toHaveCount(2);
      await page.getByTestId("playlist-folder-menu").nth(1).getByTestId("playlist-row").first().hover();
      await shot("add-to-playlist");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");

      await page.getByTestId("nav-settings").click();
      await expect(page.getByTestId("view-settings")).toBeVisible();
      await page.locator("#setting-playlistFolders").scrollIntoViewIfNeeded();
      await shot("setting");
    } finally {
      await app.close();
    }
  }
});
