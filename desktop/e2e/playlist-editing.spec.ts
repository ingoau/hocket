// Playlist editing: Edit details (from the header, the title and the menu), New playlist (the
// Playlists button and the palette), Move to folder, a folder tile's menu (rename, ungroup), Sort
// playlist and Change cover. The screenshots run only with HOCKET_SCREENSHOT_DIR:
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a pnpm exec playwright test e2e/playlist-editing.spec.ts
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { chooseOption, completeSetup, expect, launchFake, openPlace, resizeWindow, stubDialogs, test } from "./fixtures";

interface Row { id: string; title: string }

/** Creates a playlist per name, each with a few of the library's songs. */
async function createPlaylists(page: Page, names: string[]): Promise<void> {
  await page.evaluate(async (names) => {
    const s = (await window.hocket.query({ type: "account" })) as { data: { id: string } };
    const r = (await window.hocket.query({ type: "tracks", data: { server_id: s.data.id, filter: undefined, sort: "title", descending: false, page: { offset: 0, limit: 40 } } })) as unknown as { data: { items: { id: string; source: string }[] } };
    for (const [i, name] of names.entries()) {
      // Every other song, from the end: not in title order to begin with.
      const tracks = r.data.items.slice(i * 6, i * 6 + 6).reverse().map((x) => ({ source: x.source, id: x.id }));
      await window.hocket.dispatch({ type: "createPlaylist", data: { name, tracks } });
      await new Promise((r) => setTimeout(r, 20));
    }
  }, names);
}

async function setFolders(page: Page, on: boolean): Promise<void> {
  await page.evaluate((on) => window.hocket.dispatch({ type: "setSetting", data: { key: "library.playlistFolders", value: JSON.stringify(on) } }), on);
}

/** The account's playlists' raw names, but for the fake library's own ones (`except`). */
async function playlistNames(page: Page, except: string[] = []): Promise<string[]> {
  const all = await page.evaluate(async () => {
    const r = (await window.hocket.query({ type: "playlists", data: { server_id: "" } })) as unknown as { data: { name: string }[] };
    return r.data.map((p) => p.name).sort();
  });
  return all.filter((n) => !except.includes(n));
}

async function playlistByName(page: Page, name: string): Promise<{ id: string; name: string; comment?: string; public: boolean; coverArt?: string }> {
  return page.evaluate(async (name) => {
    const r = (await window.hocket.query({ type: "playlists", data: { server_id: "" } })) as unknown as { data: { id: string; name: string; comment?: string; public: boolean; coverArt?: string }[] };
    const p = r.data.find((x) => x.name === name);
    if (!p) throw new Error(`no playlist ${name}`);
    return p;
  }, name);
}

async function playlistRows(page: Page, id: string): Promise<Row[]> {
  return page.evaluate(async (id) => {
    const r = (await window.hocket.query({ type: "playlistTracks", data: { id, page: { offset: 0, limit: 100 } } })) as unknown as { data: { items: Row[] } };
    return r.data.items.map((t) => ({ id: t.id, title: t.title }));
  }, id);
}

const folder = (page: Page, name: string) => page.getByTestId("playlists-grid").getByTestId("grid-folder").filter({ has: page.locator(".t1", { hasText: new RegExp(`^${name}$`) }) });
const tile = (page: Page, name: string) => page.getByTestId("playlists-grid").getByTestId("grid-tile").filter({ has: page.locator(".t1", { hasText: new RegExp(`^${name}$`) }) });
const menuItem = (page: Page, id: string) => page.getByTestId("context-menu").locator(`[data-action="${id}"]`);

test("edit details: name in its folder, description and public, from the header, the title and the menu", async ({ hocket }) => {
  const { page } = hocket;
  await completeSetup(page);
  const lib = await playlistNames(page);
  await createPlaylists(page, ["Rock/Grunge"]);
  await setFolders(page, true);

  await openPlace(page, "playlists");
  await folder(page, "Rock").dblclick();
  await tile(page, "Grunge").dblclick();
  const head = page.getByTestId("view-playlist");
  await expect(head.locator("h1")).toHaveText("Grunge");

  await page.getByTestId("playlist-edit").click();
  const dialog = page.getByTestId("dialog-editPlaylist");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("edit-playlist-folder")).toHaveText("Folder: Rock");
  await expect(page.getByTestId("edit-playlist-name")).toHaveValue("Grunge");
  await page.getByTestId("edit-playlist-name").fill("Seattle");
  await page.getByTestId("edit-playlist-comment").fill("Flannel and feedback");
  await page.getByTestId("edit-playlist-public").check();
  await page.getByTestId("edit-playlist-save").click();
  await expect(dialog).toHaveCount(0);

  // The folder is kept: only the playlist's own name changed.
  await expect(head.locator("h1")).toHaveText("Seattle");
  await expect(head.locator(".detail-note")).toHaveText("Flannel and feedback");
  await expect(head.locator(".eyebrow")).toHaveText("Public");
  const p = await playlistByName(page, "Rock/Seattle");
  expect(p.comment).toBe("Flannel and feedback");
  expect(p.public).toBe(true);

  // The title opens it too; Cancel leaves everything as it was.
  await page.getByTestId("playlist-title-edit").click();
  await expect(page.getByTestId("edit-playlist-name")).toHaveValue("Seattle");
  await expect(page.getByTestId("edit-playlist-comment")).toHaveValue("Flannel and feedback");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);

  // And the playlist's menu, from the Playlists page.
  await openPlace(page, "playlists");
  await folder(page, "Rock").dblclick();
  await tile(page, "Seattle").click({ button: "right" });
  await menuItem(page, "editPlaylist").click();
  await expect(page.getByTestId("edit-playlist-name")).toHaveValue("Seattle");
  await page.getByTestId("edit-playlist-name").fill("Grunge");
  await page.getByTestId("edit-playlist-name").press("Enter");
  await expect(tile(page, "Grunge")).toBeVisible();
  expect(await playlistNames(page, lib)).toEqual(["Rock/Grunge"]);
});

test("new playlist: the Playlists button, in the open folder, and the palette", async ({ hocket }) => {
  const { page } = hocket;
  await completeSetup(page);
  const lib = await playlistNames(page);
  await createPlaylists(page, ["Rock/Grunge"]);
  await setFolders(page, true);

  await openPlace(page, "playlists");
  await page.getByRole("button", { name: "New playlist" }).click();
  await expect(page.getByTestId("dialog-newPlaylist")).toBeVisible();
  await expect(page.getByTestId("new-playlist-folder")).toHaveCount(0);
  await page.getByTestId("prompt-input").fill("Top");
  await page.getByTestId("prompt-input").press("Enter");
  await expect(tile(page, "Top")).toBeVisible();

  // A folder tile's menu makes one in that folder.
  await folder(page, "Rock").click({ button: "right" });
  await menuItem(page, "newPlaylistHere").click();
  await expect(page.getByTestId("new-playlist-folder")).toHaveText("In Rock");
  await page.getByTestId("prompt-input").fill("Classics");
  await page.getByTestId("prompt-input").press("Enter");
  await expect(page.getByTestId("dialog-newPlaylist")).toHaveCount(0);

  // The palette's New playlist command.
  await page.getByTestId("content").click();
  await page.keyboard.press("Control+k");
  await page.getByTestId("palette-input").fill("new playlist");
  await page.getByTestId("palette").getByTestId("palette-group-action").getByTestId("palette-item").filter({ hasText: "New playlist" }).first().click();
  await expect(page.getByTestId("dialog-newPlaylist")).toBeVisible();
  await page.getByTestId("prompt-input").fill("From the palette");
  await page.getByTestId("prompt-input").press("Enter");
  await expect.poll(() => playlistNames(page, lib)).toEqual(["From the palette", "Rock/Classics", "Rock/Grunge", "Top"]);
});

test("move to folder, then rename and ungroup a folder from its tile's menu", async ({ hocket }) => {
  const { page } = hocket;
  await completeSetup(page);
  const lib = await playlistNames(page);
  await createPlaylists(page, ["Rock/Grunge", "Chill", "Late night"]);
  await setFolders(page, true);

  await openPlace(page, "playlists");
  // Into a new folder inside an existing one.
  await tile(page, "Chill").click({ button: "right" });
  await menuItem(page, "moveToFolder").click();
  const dialog = page.getByTestId("dialog-moveToFolder");
  await expect(dialog).toBeVisible();
  await chooseOption(page.getByTestId("move-folder-select"), "new");
  await page.getByTestId("move-folder-new").fill("Rock/90s");
  await page.getByTestId("move-folder-ok").click();
  await expect(dialog).toHaveCount(0);
  await expect(tile(page, "Chill")).toHaveCount(0);
  await expect(folder(page, "Rock")).toContainText("2 playlists");

  // Into an existing folder, picked from the list.
  await tile(page, "Late night").click({ button: "right" });
  await menuItem(page, "moveToFolder").click();
  await chooseOption(page.getByTestId("move-folder-select"), JSON.stringify(["Rock"]));
  await page.getByTestId("move-folder-ok").click();
  await expect(folder(page, "Rock")).toContainText("3 playlists");
  expect(await playlistNames(page, lib)).toEqual(["Rock/90s/Chill", "Rock/Grunge", "Rock/Late night"]);

  // Rename the folder: every playlist in it, all the way down, moves with it.
  await folder(page, "Rock").click({ button: "right" });
  await menuItem(page, "renameFolder").click();
  await expect(page.getByTestId("prompt-input")).toHaveValue("Rock");
  await page.getByTestId("prompt-input").fill("Guitars");
  await page.getByTestId("prompt-input").press("Enter");
  await expect(folder(page, "Guitars")).toContainText("3 playlists");
  await expect(folder(page, "Rock")).toHaveCount(0);
  expect(await playlistNames(page, lib)).toEqual(["Guitars/90s/Chill", "Guitars/Grunge", "Guitars/Late night"]);

  // Ungroup 90s: what was in it moves up into Guitars.
  await folder(page, "Guitars").dblclick();
  await folder(page, "90s").click({ button: "right" });
  await menuItem(page, "ungroupFolder").click();
  await expect(folder(page, "90s")).toHaveCount(0);
  await expect(tile(page, "Chill")).toBeVisible();
  expect(await playlistNames(page, lib)).toEqual(["Guitars/Chill", "Guitars/Grunge", "Guitars/Late night"]);
});

test("sort playlist from the detail's More menu, and change its cover", async ({ hocket }) => {
  const { app, page } = hocket;
  await completeSetup(page);
  await createPlaylists(page, ["Mix"]);
  const p = await playlistByName(page, "Mix");

  await openPlace(page, "playlists");
  await tile(page, "Mix").dblclick();
  await expect(page.getByTestId("view-playlist").locator("h1")).toHaveText("Mix");

  await page.getByTestId("playlist-more").click();
  await menuItem(page, "sortPlaylist").click();
  const dialog = page.getByTestId("dialog-sortPlaylist");
  await expect(dialog).toBeVisible();
  await chooseOption(page.getByTestId("sort-playlist-by"), "title");
  await chooseOption(page.getByTestId("sort-playlist-order"), "desc");
  await page.getByTestId("sort-playlist-ok").click();
  await expect(dialog).toHaveCount(0);
  const before = await playlistRows(page, p.id);
  const want = [...before].sort((a, b) => (a.title.toLowerCase() < b.title.toLowerCase() ? 1 : a.title.toLowerCase() > b.title.toLowerCase() ? -1 : 0)).map((r) => r.title);
  await expect.poll(async () => (await playlistRows(page, p.id)).map((r) => r.title)).toEqual(want);
  await expect(page.getByTestId("playlist-tracks").getByTestId("track-row").first()).toContainText(want[0]!);

  // Change cover: the image main's open dialog picked.
  await stubDialogs(app, "/tmp/cover.png");
  await page.getByTestId("playlist-more").click();
  await menuItem(page, "changePlaylistCover").click();
  await expect(page.getByTestId("dialog-playlistCover")).toBeVisible();
  await page.getByTestId("cover-choose").click();
  await expect(page.getByTestId("dialog-playlistCover")).toHaveCount(0);
  await expect.poll(async () => (await playlistByName(page, "Mix")).coverArt ?? "").toMatch(/^pl-cover-/);
  // Remove custom cover goes back to the server's own.
  await page.getByTestId("playlist-more").click();
  await menuItem(page, "changePlaylistCover").click();
  await page.getByTestId("cover-remove").click();
  await expect.poll(async () => (await playlistByName(page, "Mix")).coverArt ?? "").not.toMatch(/^pl-cover-/);
});

const out = process.env.HOCKET_SCREENSHOT_DIR;

async function settle(page: Page): Promise<void> {
  await page.waitForTimeout(300);
  await page.evaluate(() => Promise.race([
    Promise.all(document.getAnimations().filter((a) => a.effect?.getTiming().iterations !== Number.POSITIVE_INFINITY).map((a) => a.finished.catch(() => undefined))),
    new Promise((r) => setTimeout(r, 2000)),
  ]));
}

test("playlist editing screenshots", async () => {
  test.skip(!out, "set HOCKET_SCREENSHOT_DIR");
  test.setTimeout(0);
  mkdirSync(out!, { recursive: true });
  for (const theme of ["dark", "light"] as const) {
    const userData = mkdtempSync(join(tmpdir(), "hocket-edit-shots-"));
    const { app, page } = await launchFake(userData);
    const shot = async (name: string) => {
      await settle(page);
      await page.screenshot({ path: join(out!, `desktop-${theme}-playlist-editing-${name}.png`) });
    };
    try {
      await completeSetup(page);
      await page.addStyleTag({ content: '[data-testid="toasts"], [data-testid="dev-banner"] { display: none !important; }' });
      await resizeWindow(app, page, 1280, 800);
      await page.evaluate((theme) => window.hocket.dispatch({ type: "setSetting", data: { key: "display.theme", value: JSON.stringify(theme) } }), theme);
      await createPlaylists(page, ["Rock/90s/Grunge", "Rock/Classics", "Chill/Late night", "Road trip"]);
      await setFolders(page, true);
      await openPlace(page, "playlists");
      await page.locator("#playlists-all").evaluate((el) => el.scrollIntoView({ block: "start" }));

      // A playlist's menu: the new rows.
      await tile(page, "Road trip").click({ button: "right" });
      await expect(menuItem(page, "editPlaylist")).toBeVisible();
      await shot("playlist-menu");
      await menuItem(page, "moveToFolder").click();
      await expect(page.getByTestId("dialog-moveToFolder")).toBeVisible();
      await shot("move-to-folder");
      await page.keyboard.press("Escape");

      // A folder's menu.
      await folder(page, "Rock").click({ button: "right" });
      await expect(menuItem(page, "renameFolder")).toBeVisible();
      await shot("folder-menu");
      await page.keyboard.press("Escape");

      // The playlist page: the edit button, Edit details, Sort and Change cover.
      await folder(page, "Rock").dblclick();
      await folder(page, "90s").dblclick();
      await tile(page, "Grunge").dblclick();
      await expect(page.getByTestId("view-playlist").locator("h1")).toHaveText("Grunge");
      await shot("detail");
      await page.getByTestId("playlist-edit").click();
      await page.getByTestId("edit-playlist-comment").fill("Flannel and feedback");
      await shot("edit-details");
      await page.keyboard.press("Escape");
      await page.getByTestId("playlist-more").click();
      await expect(menuItem(page, "sortPlaylist")).toBeVisible();
      await shot("detail-more");
      await menuItem(page, "sortPlaylist").click();
      await expect(page.getByTestId("dialog-sortPlaylist")).toBeVisible();
      await shot("sort");
      await page.keyboard.press("Escape");
      await page.getByTestId("playlist-more").click();
      await menuItem(page, "changePlaylistCover").click();
      await expect(page.getByTestId("dialog-playlistCover")).toBeVisible();
      await shot("cover");
      await page.keyboard.press("Escape");
    } finally {
      await app.close();
    }
  }
});
