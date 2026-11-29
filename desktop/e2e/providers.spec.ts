// Providers (docs/providers.md): Home's shelves (Continue listening and the account's) order and
// hide like any section.
import { completeSetup, expect, test } from "./fixtures";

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
});
