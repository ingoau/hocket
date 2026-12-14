// YouTube Music in setup (docs/providers.md, Phase 4): the "Where's your
// music?" card offers signing in with Google or carrying on without an
// account; either way it is the install's one account and survives a restart
// (the sign-in's cookies stay in the OS-encrypted store on this device).
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, launchFake, test } from "./fixtures";

test.describe("YouTube Music setup", () => {
  test("continue without an account adds anonymous YouTube Music", async ({ hocket }) => {
    const { page } = hocket;
    await expect(page.getByTestId("setup")).toBeVisible();
    await page.getByTestId("setup-source-ytm").click();
    await expect(page.getByTestId("setup-ytm")).toBeVisible();
    await page.getByTestId("setup-ytm-anon").click();
    await expect(page.getByTestId("setup-summary")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("setup-ytm-who")).toContainText("Not signed in");
    // Personalised recommendations are opt-in.
    await expect(page.locator(".setup-cap", { hasText: "Personalised recommendations" })).not.toHaveClass(/\bok\b/);
    await page.getByTestId("setup-continue").click();
    await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
    // Settings names the account's kind (not "Navidrome").
    await page.getByTestId("nav-settings").click();
    await expect(page.getByTestId("server-row-kind")).toHaveText(/^YouTube Music/);
  });

  test("without an account, personalised recommendations can be turned on", async ({ hocket }) => {
    const { page } = hocket;
    await page.getByTestId("setup-source-ytm").click();
    const personalise = page.getByTestId("setup-ytm-personalise");
    await expect(personalise).not.toBeChecked();
    await personalise.check();
    await page.getByTestId("setup-ytm-anon").click();
    await expect(page.getByTestId("setup-summary")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".setup-cap", { hasText: "Personalised recommendations" })).toHaveClass(/\bok\b/);
  });

  test("a Google sign-in the core can't use stops waiting and says why", async () => {
    const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-"));
    try {
      const { app, page } = await launchFake(userData, { HOCKET_FAKE_YTM_SIGNIN: "refused", HOCKET_INSECURE_CREDENTIAL_STORE: "1" });
      await page.getByTestId("setup-source-ytm").click();
      await page.getByTestId("setup-ytm-signin").click();
      await expect(page.getByTestId("setup-error")).toContainText("Google didn't accept that sign-in", { timeout: 15_000 });
      await expect(page.getByTestId("setup-ytm-signin")).toBeEnabled();
      await expect(page.getByTestId("setup-summary")).toHaveCount(0);
      // Nothing was stored for the refused cookies.
      expect(existsSync(join(userData, "credentials.json")) ? readFileSync(join(userData, "credentials.json"), "utf8") : "[]").toBe("[]");
      await app.close();
    } finally {
      rmSync(userData, { recursive: true, force: true });
    }
  });

  test("signing in with Google from setup is replayed after a restart", async () => {
    const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-"));
    const env = { HOCKET_FAKE_YTM_SIGNIN: "1", HOCKET_INSECURE_CREDENTIAL_STORE: "1" };
    const account = async (p: Page) => (await p.evaluate(() => window.hocket.query({ type: "account" }))) as unknown as { data?: { kind: string; username: string } };
    try {
      let { app, page } = await launchFake(userData, env);
      await page.getByTestId("setup-source-ytm").click();
      await page.getByTestId("setup-ytm-signin").click();
      await expect(page.getByTestId("setup-ytm-who")).toContainText("Test User", { timeout: 15_000 });
      await page.getByTestId("setup-continue").click();
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      await expect.poll(() => account(page)).toMatchObject({ data: { kind: "youtubeMusic", username: "Test User" } });
      await app.close();
      ({ app, page } = await launchFake(userData, env));
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      await expect.poll(() => account(page), { timeout: 15_000 }).toMatchObject({ data: { kind: "youtubeMusic", username: "Test User" } });
      await app.close();
    } finally {
      rmSync(userData, { recursive: true, force: true });
    }
  });

  test("signing in to the same Google account again waits for the core's answer to it", async () => {
    const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-"));
    const account = async (p: Page) => (await p.evaluate(() => window.hocket.query({ type: "account" }))) as unknown as { data?: { kind: string; username: string } };
    try {
      let { app, page } = await launchFake(userData, { HOCKET_FAKE_YTM_SIGNIN: "1", HOCKET_INSECURE_CREDENTIAL_STORE: "1" });
      await page.getByTestId("setup-source-ytm").click();
      await page.getByTestId("setup-ytm-signin").click();
      await expect(page.getByTestId("setup-ytm-who")).toContainText("Test User", { timeout: 15_000 });
      await page.getByTestId("setup-continue").click();
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      await app.close();
      // Google answers with cookies the core refuses, slowly enough (no time scaling) for an
      // account update to come first: that update is not the sign-in's answer.
      ({ app, page } = await launchFake(userData, { HOCKET_FAKE_YTM_SIGNIN: "refused", HOCKET_INSECURE_CREDENTIAL_STORE: "1", HOCKET_FAKE_TIMESCALE: "1" }));
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      await expect.poll(() => account(page), { timeout: 15_000 }).toMatchObject({ data: { kind: "youtubeMusic", username: "Test User" } });
      await page.getByTestId("nav-settings").click();
      await page.getByTestId("settings-nav-general").click();
      await page.getByTestId("account-signin-again").click();
      const dialog = page.getByTestId("dialog-signInAgain");
      await dialog.getByTestId("signin-again-ytm").click();
      await page.evaluate(() => window.hocket.dispatch({ type: "requestSnapshot" }));
      await expect(dialog.getByTestId("signin-again-error")).toContainText("expired", { timeout: 15_000 });
      await expect(dialog).toBeVisible();
      await expect(page.getByText(/^Signed in to/)).toHaveCount(0);
      await app.close();
      // The refused cookies were never stored: the account's own sign-in is replayed as before.
      ({ app, page } = await launchFake(userData, { HOCKET_FAKE_YTM_SIGNIN: "1", HOCKET_INSECURE_CREDENTIAL_STORE: "1" }));
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      await expect.poll(() => account(page), { timeout: 15_000 }).toMatchObject({ data: { kind: "youtubeMusic", username: "Test User" } });
      await expect(page.getByTestId("login-banner")).toHaveCount(0);
      // And a sign-in the core takes closes the dialog.
      await page.getByTestId("nav-settings").click();
      await page.getByTestId("settings-nav-general").click();
      await page.getByTestId("account-signin-again").click();
      await page.getByTestId("signin-again-ytm").click();
      await expect(page.getByTestId("dialog-signInAgain")).toHaveCount(0, { timeout: 15_000 });
      await expect(page.getByTestId("toasts")).toContainText("Signed in to");
      await app.close();
    } finally {
      rmSync(userData, { recursive: true, force: true });
    }
  });

  test("anonymous YouTube Music may sign in to Google later; another account is refused", async () => {
    const userData = mkdtempSync(join(tmpdir(), "hocket-e2e-"));
    try {
      const { app, page } = await launchFake(userData, { HOCKET_FAKE_YTM_SIGNIN: "1", HOCKET_INSECURE_CREDENTIAL_STORE: "1" });
      await page.getByTestId("setup-source-ytm").click();
      await page.getByTestId("setup-ytm-anon").click();
      await page.getByTestId("setup-continue").click({ timeout: 15_000 });
      await expect(page.getByTestId("app")).toBeVisible({ timeout: 15_000 });
      // A Navidrome server while signed in: the core says to log out first, and nothing changes.
      await page.evaluate(() => window.hocket.dispatch({ type: "signIn", data: { setup: { type: "navidrome", data: { url: "https://music.example.org", username: "alice", password: "pw", name: undefined } } } }));
      await expect(page.getByTestId("toasts")).toContainText("Log out first");
      // The refused password is never stored (the store is persisted here: HOCKET_INSECURE_CREDENTIAL_STORE).
      await page.waitForTimeout(300);
      expect(existsSync(join(userData, "credentials.json")) ? readFileSync(join(userData, "credentials.json"), "utf8") : "").not.toContain("music.example.org");
      // Google, from anonymous: allowed, from Settings' account card.
      await page.getByTestId("nav-settings").click();
      await page.getByTestId("settings-nav-general").click();
      await expect(page.getByTestId("account-signin-again")).toHaveText("Sign in with Google");
      await page.getByTestId("account-signin-again").click();
      await page.getByTestId("signin-again-ytm").click();
      await expect(page.getByTestId("dialog-signInAgain")).toHaveCount(0, { timeout: 15_000 });
      await expect
        .poll(async () => ((await page.evaluate(() => window.hocket.query({ type: "account" }))) as unknown as { data?: { username: string } }).data?.username, { timeout: 15_000 })
        .toBe("Test User");
      await app.close();
    } finally {
      rmSync(userData, { recursive: true, force: true });
    }
  });
});
