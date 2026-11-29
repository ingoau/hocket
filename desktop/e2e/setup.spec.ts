import { completeSetup, expect, test } from "./fixtures";

test.describe("first run", () => {
  test("server setup is the entire first screen and leads to the library", async ({ hocket }) => {
    const { page } = hocket;
    await expect(page.getByTestId("setup")).toBeVisible();
    await expect(page.getByTestId("sidebar")).toHaveCount(0);
    await expect(page.getByTestId("player-bar")).toHaveCount(0);
    // Validation names the fix.
    await page.getByTestId("setup-connect").click();
    await expect(page.getByTestId("setup-error")).toBeVisible();
    await completeSetup(page);
    await expect(page.getByTestId("dev-banner")).toBeVisible();
    await expect(page.getByTestId("sidebar")).toBeVisible();
    await expect(page.getByTestId("player-bar")).toBeVisible();
    // Library sync shows up as activity, not a blocking screen.
    await page.getByTestId("jobs-button").click();
    await expect(page.getByTestId("jobs-popover")).toBeVisible();
    await expect(page.getByTestId("sync-summary").first()).toBeVisible();
    // One row per server: the live sync, then when it finished; never a row per run.
    await expect(page.getByTestId("sync-summary").first()).toContainText("Synced just now", { timeout: 20_000 });
    await expect(page.getByTestId("job-row")).toHaveCount(0);
  });

  test("a wrong password surfaces as an inline error", async ({ hocket }) => {
    const { page } = hocket;
    await page.getByTestId("setup-url").fill("https://music.example.org");
    await page.getByTestId("setup-username").fill("wrong");
    await page.getByTestId("setup-password").fill("x");
    await page.getByTestId("setup-connect").click();
    await expect(page.getByTestId("setup-error")).toContainText("Wrong username or password");
    await expect(page.getByTestId("setup")).toBeVisible();
  });

  test("logging out confirms what goes, then returns to setup", async ({ hocket }) => {
    const { page } = hocket;
    await completeSetup(page);
    await page.getByTestId("nav-settings").click();
    await page.getByTestId("settings-nav-general").click();
    // One account, no way to add another beside it.
    await expect(page.getByTestId("server-row")).toHaveCount(1);
    await page.getByTestId("account-logout").click();
    const dialog = page.getByTestId("dialog-confirm");
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText("Log out of");
    // The fake starts with downloaded albums: the dialog says how many songs go, and their size.
    await expect(dialog).toContainText(/\d+ downloaded songs \([\d.]+ [KMG]?B\) will be deleted/);
    await expect(dialog).not.toContainText("haven't reached the server");
    // Cancel keeps everything.
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("app")).toBeVisible();
    await page.getByTestId("account-logout").click();
    await dialog.getByRole("button", { name: "Log out" }).click();
    await expect(page.getByTestId("setup")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("setup-sources")).toBeVisible();
    expect(((await page.evaluate(() => window.hocket.query({ type: "account" }))) as { data?: unknown }).data).toBeUndefined();
    // And setup works again.
    await completeSetup(page);
  });
});
