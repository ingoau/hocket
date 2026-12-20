// Shared links (Settings → General → Shared links): the account's public links, live ones first and
// the expired apart; copying one, a new description, a later expiry, and revoking after a
// confirmation; axe over the page. With HOCKET_SCREENSHOT_DIR it also saves the page (both themes),
// a row's menu and the revoke confirmation.
//
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a -s "-screen 0 2000x1600x24" pnpm test:e2e shares

import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expectNoViolations, setTheme, settleAnimations } from "./a11y-helpers";
import { completeSetup, expect, resizeWindow, test } from "./fixtures";

const out = process.env.HOCKET_SCREENSHOT_DIR;

test("shared links list, copy, describe, extend and revoke", async ({ hocket }) => {
  const { app, page } = hocket;
  const shot = async (name: string) => {
    if (!out) return;
    mkdirSync(out, { recursive: true });
    await settleAnimations(page);
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(out, `desktop-${name}.png`) });
  };
  await completeSetup(page);
  await resizeWindow(app, page, 1280, 820);

  await page.getByTestId("nav-settings").click();
  await page.getByTestId("open-shares").click();
  const view = page.getByTestId("view-shares");
  await expect(view).toBeVisible();
  const rows = view.getByTestId("share-row");
  await expect(rows).toHaveCount(5);
  await expect(rows.first()).toContainText("For Sam's road trip");
  await expect(rows.first()).toContainText("Opened 12 times");
  await expect(view.getByRole("heading", { name: "Expired" })).toBeVisible();
  await expect(view.locator("section").getByTestId("share-row")).toHaveCount(2);
  await expectNoViolations(page, "shares");
  for (const theme of ["light", "dark"] as const) {
    await setTheme(page, theme);
    await shot(`${theme}-shares`);
  }

  const bulk = view.getByRole("button", { name: "Revoke unopened links" });
  await bulk.click();
  await expect(page.getByText("Revoke 2 unopened links?")).toBeVisible();
  await shot("dark-shares-revoke-unopened");
  await page.keyboard.press("Escape");
  await expect(rows).toHaveCount(5);

  // Copy puts the link on the clipboard.
  await rows.nth(1).getByTestId("share-copy").click();
  await expect(page.getByTestId("toast").getByText("Link copied")).toBeVisible();
  const copied = await app.evaluate(({ clipboard }) => clipboard.readText());
  expect(copied).toMatch(/^https:\/\/navidrome\.example\/share\//);

  // A new description names the row.
  await rows.nth(1).getByTestId("share-more").click();
  const menu = page.getByTestId("context-menu");
  await expect(menu).toBeVisible();
  await shot("dark-shares-menu");
  await menu.locator('[data-action="describeShare"]').click();
  await page.getByTestId("prompt-input").fill("Mixtape for Jo");
  await page.getByTestId("prompt-input").press("Enter");
  await expect(rows.nth(1)).toContainText("Mixtape for Jo");

  // A week on from "Expires in 5 days".
  await expect(rows.nth(1)).toContainText("Expires in 5 days");
  await rows.nth(1).getByTestId("share-more").click();
  await page.getByTestId("context-menu").locator('[data-action="extendShare7"]').click();
  await expect(rows.nth(1)).toContainText("Expires in 12 days");

  // Revoking asks first.
  await rows.nth(1).getByTestId("share-more").click();
  await page.getByTestId("context-menu").locator('[data-action="revokeShare"]').click();
  await expect(page.getByTestId("confirm-ok")).toBeVisible();
  await shot("dark-shares-revoke");
  await page.getByTestId("confirm-ok").click();
  await expect(rows).toHaveCount(4);
  await expect(view).not.toContainText("Mixtape for Jo");

  await bulk.click();
  await page.getByTestId("confirm-ok").click();
  await expect(rows).toHaveCount(2);
  await expect(view).not.toContainText("Not opened yet");
  await expect(rows.first()).toContainText("For Sam's road trip");
  await expect(bulk).toHaveCount(0);
});
