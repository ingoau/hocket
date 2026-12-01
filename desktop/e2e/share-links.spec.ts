// Sharing several items: a Navidrome link each, put together in the share dialog (on their own lines
// or one line, named or bare, remembered in the synced settings) and copied. From the stash, songs
// that make up a whole album share as the album's one link. With HOCKET_SCREENSHOT_DIR it saves the dialog.
import { join } from "node:path";
import { mkdirSync } from "node:fs";
import { completeSetup, expect, openPlace, test } from "./fixtures";

const onTitle = { x: 130, y: 12 };
const out = process.env.HOCKET_SCREENSHOT_DIR;

test.describe("share links", () => {
  test("the stash shares a whole album as its link, and the dialog puts the links together", async ({ hocket }) => {
    const { app, page } = hocket;
    const shot = async (name: string) => {
      if (!out) return;
      mkdirSync(out, { recursive: true });
      await page.waitForTimeout(400);
      await page.screenshot({ path: join(out, `desktop-${name}.png`) });
    };
    await completeSetup(page);

    // A whole album (from its tile's menu), then one song of another.
    await openPlace(page, "albums");
    const tiles = page.getByTestId("grid-tile");
    await tiles.first().click({ button: "right" });
    await page.getByTestId("context-menu").locator('[data-action="stash"]').click();
    await expect(page.getByTestId("stash-chip")).toBeVisible();
    const songs = Number(await page.getByTestId("stash-count").textContent());
    expect(songs).toBeGreaterThan(1);
    await tiles.nth(1).dblclick();
    await expect(page.getByTestId("view-album")).toBeVisible();
    await page.getByTestId("track-row").first().click({ position: onTitle, button: "right" });
    await page.getByTestId("context-menu").locator('[data-action="stash"]').click();
    await expect(page.getByTestId("stash-count")).toHaveText(String(songs + 1));

    await page.getByTestId("stash-chip").click();
    await page.getByTestId("stash-popover").getByTestId("stash-share").click();
    const dialog = page.getByTestId("dialog-shareLinks");
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole("heading")).toHaveText("Share 2 links");
    const preview = dialog.getByTestId("share-preview");
    const bare = (await preview.inputValue()).split("\n");
    expect(bare).toHaveLength(2);
    expect(bare.every((l) => l.startsWith("https://navidrome.example/share/"))).toBe(true);
    await shot("share-links-new-lines");

    // Names: "Title – Artist: link".
    await dialog.getByTestId("share-labels").check();
    await expect(preview).toHaveValue(/^.+ – .+: https:\/\/navidrome\.example\/share\/\S+\n.+ – .+: https:\/\/navidrome\.example\/share\/\S+$/);
    await shot("share-links-names");

    // One line, then Copy: the clipboard has what the preview shows.
    await dialog.getByTestId("share-space").click();
    await expect(preview).not.toHaveValue(/\n/);
    const text = await preview.inputValue();
    await shot("share-links-one-line");
    await dialog.getByTestId("share-copy").click();
    await expect(page.getByTestId("toast").filter({ hasText: "Links copied" })).toBeVisible();
    expect(await app.evaluate(({ clipboard }) => clipboard.readText())).toBe(text);

    // The choices stay for the next share (the stash is still open behind the dialog).
    await page.getByTestId("stash-popover").getByTestId("stash-share").click();
    await expect(dialog.getByTestId("share-preview")).toHaveValue(text);
    await page.keyboard.press("Escape");
  });

  test("several albums share a link each from the context menu", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await openPlace(page, "albums");
    const tiles = page.getByTestId("grid-tile");
    await tiles.nth(0).click();
    await tiles.nth(1).click({ modifiers: ["Control"] });
    await tiles.nth(2).click({ modifiers: ["Control"] });
    await tiles.nth(2).click({ button: "right" });
    const menu = page.getByTestId("context-menu");
    await menu.locator('[data-action="share"]').hover();
    await page.getByTestId("share-submenu").getByRole("menuitem", { name: "Navidrome" }).click();
    const dialog = page.getByTestId("dialog-shareLinks");
    await expect(dialog.getByRole("heading")).toHaveText("Share 3 links");
    expect((await dialog.getByTestId("share-preview").inputValue()).split("\n")).toHaveLength(3);
  });
});
