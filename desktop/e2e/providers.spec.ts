// Several accounts (docs/providers.md, Phase 3): Home's shelves (Continue listening and each
// account's) order and hide like any section; and a new playlist asks which account keeps it.
import type { Page } from "@playwright/test";
import { completeSetup, expect, openPlace, test } from "./fixtures";

async function addSecondAccount(page: Page): Promise<void> {
  await page.evaluate(() => window.hocket.dispatch({ type: "addAccount", data: { setup: { type: "navidrome", data: { url: "https://second.example/", username: "bob", password: "pw", name: "Second" } } } }));
  await expect.poll(async () => ((await page.evaluate(() => window.hocket.query({ type: "accounts" }))) as { data: unknown[] }).data.length).toBe(2);
}

test.describe("providers", () => {
  test("Home lists the core's shelves, and they hide and move like any section", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    const added = page.locator('[data-testid^="home-section-shelf:"][data-testid$="/recentlyAdded"]');
    await expect(added).toBeVisible();
    await expect(added.locator("h2")).toHaveText("Recently added");
    await expect(added.getByTestId("home-item").first()).toBeVisible();
    // Most played starts off; Customise lists every shelf.
    await expect(page.locator('[data-testid^="home-section-shelf:"][data-testid$="/mostPlayed"]')).toHaveCount(0);
    await page.getByTestId("home-customise").click();
    const panel = page.getByTestId("home-customise-panel");
    await expect(panel.locator('[data-testid^="customise-shelf:"]')).toHaveCount(4);
    await panel.locator('[data-testid^="customise-switch-shelf:"][data-testid$="/mostPlayed"]').click();
    await expect(page.locator('[data-testid^="home-section-shelf:"][data-testid$="/mostPlayed"]')).toBeVisible();
    await panel.locator('[data-testid^="customise-switch-shelf:"][data-testid$="/recentlyAdded"]').click();
    await expect(added).toHaveCount(0);
    // The layout is the synced setting.
    const stored = (await page.evaluate(() => window.hocket.query({ type: "setting", data: { key: "home.sections" } }))) as { data?: { value: string } };
    expect(stored.data?.value).toContain("/mostPlayed");
  });

  test("a second account: the New playlist dialog asks which account keeps it", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await addSecondAccount(page);
    await openPlace(page, "playlists");
    await page.getByRole("button", { name: "New playlist" }).click();
    const dialog = page.getByTestId("dialog-newPlaylist");
    await expect(dialog).toBeVisible();
    await expect(dialog.getByTestId("new-playlist-account").locator("option")).toHaveText([/music\.example/, "Second"]);
    await page.keyboard.press("Escape");
  });
});
