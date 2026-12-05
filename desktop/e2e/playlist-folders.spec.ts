// Playlist folders (library.playlistFolders): off, names show whole; on, Playlists shows folders to
// open, each playlist goes by its last segment (detail, sidebar, toasts), Add to playlist opens a
// folder as a submenu and searches flat. The screenshots run only with HOCKET_SCREENSHOT_DIR:
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a pnpm exec playwright test e2e/playlist-folders.spec.ts
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { completeSetup, expect, launchFake, openPlace, resizeWindow, test } from "./fixtures";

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
  await expect(page.getByTestId("playlists-pinned")).toHaveCount(0);
  await folder(page, "90s").dblclick();
  await expect(page.getByTestId("playlists-title")).toHaveText("90s");
  await expect(tile(page, "Britpop")).toBeVisible();
  await expect(tile(page, "Grunge")).toBeVisible();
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

  // A playlist in a folder: its own name in the header and the sidebar, its folders beside it there.
  await folder(page, "Rock").dblclick();
  await folder(page, "90s").dblclick();
  await tile(page, "Grunge").dblclick();
  await expect(page.getByTestId("view-playlist").locator("h1")).toHaveText("Grunge");
  const side = page.getByTestId("sidebar-library-item").filter({ hasText: "Grunge" });
  await expect(side).toContainText("Rock › 90s");
  await expect(page.getByTestId("sidebar-library-item").filter({ hasText: "Rock/90s" })).toHaveCount(0);

  // The palette's Add to playlist page starts in the open playlist's folder, on its row; Escape climbs out.
  await page.keyboard.press("Control+k");
  await page.getByTestId("palette-input").fill("s");
  await expect(page.getByTestId("palette").getByTestId("palette-group-track").getByTestId("palette-item").first()).toBeVisible();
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
      // All playlists (the folders first) at the top, Recent above it scrolled away.
      await page.locator("#playlists-all").evaluate((el) => el.scrollIntoView({ block: "start" }));
      await shot("root");

      await folder(page, "Rock").dblclick();
      await expect(folder(page, "90s")).toBeVisible();
      await shot("rock");

      await folder(page, "90s").dblclick();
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
