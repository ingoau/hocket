// Settings search: typing filters to matching settings, picking one opens its
// section with the setting highlighted and focused; Escape and the clear button
// empty the field; Mod+F focuses it on Settings; every setting in the index has
// its anchor on its section's page; Transitions shows the crossfade length only for Crossfade.
import { chooseOption, completeSetup, expect, test } from "./fixtures";
import { SETTINGS_INDEX } from "../src/renderer/lib/settings-index";

test.describe("settings search", () => {
  test.beforeEach(async ({ hocket }) => {
    await completeSetup(hocket.page);
    await hocket.page.getByTestId("nav-settings").click();
    await expect(hocket.page.getByTestId("view-settings")).toBeVisible();
  });

  test("filters to matching settings and jumps to the one picked", async ({ hocket }) => {
    const { page } = hocket;
    const field = page.getByTestId("settings-search");
    await field.fill("dark mode");
    // The sections and account card give way to the results.
    await expect(page.getByTestId("settings-account")).toHaveCount(0);
    await expect(page.getByTestId("settings-nav-audio")).toHaveCount(0);
    const results = page.getByTestId("settings-search-results");
    await expect(results.getByRole("button")).toHaveCount(1);
    await expect(page.getByTestId("settings-hit-theme")).toContainText("Appearance");
    await page.getByTestId("settings-hit-theme").click();
    await expect(field).toHaveValue("");
    await expect(page.getByTestId("settings-nav-appearance")).toHaveAttribute("aria-current", "page");
    await expect(page.locator("#setting-theme")).toHaveClass(/setting-flash/);
    await expect(page.getByTestId("setting-theme")).toBeFocused();
    await expect(page.locator("#setting-theme")).toBeInViewport();
  });

  test("keyboard: Enter picks the first result, arrows move through them, Escape clears", async ({ hocket }) => {
    const { page } = hocket;
    const field = page.getByTestId("settings-search");
    await field.fill("cache");
    await field.press("ArrowDown");
    await expect(page.getByTestId("settings-search-results").getByRole("button").first()).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(field).toHaveValue("");
    await expect(field).toBeFocused();
    await expect(page.getByTestId("settings-account")).toBeVisible();
    await field.fill("gapless");
    await field.press("Enter");
    await expect(page.getByTestId("settings-nav-audio")).toHaveAttribute("aria-current", "page");
    await expect(page.locator("#setting-gapless [role=switch], #setting-gapless input").first()).toBeFocused();
  });

  test("Transitions: found by \"automix\"; the crossfade length shows only for Crossfade", async ({ hocket }) => {
    const { page } = hocket;
    const field = page.getByTestId("settings-search");
    await field.fill("automix");
    await field.press("Enter");
    await expect(page.getByTestId("settings-nav-audio")).toHaveAttribute("aria-current", "page");
    const mode = page.getByTestId("setting-transitions");
    await expect(mode).toBeFocused();
    await expect(page.getByTestId("setting-crossfadeSeconds")).toHaveCount(0);
    await chooseOption(mode, "crossfade");
    await expect(page.getByTestId("setting-crossfadeSeconds")).toBeVisible();
    await chooseOption(mode, "autoMix");
    await expect(page.getByTestId("setting-crossfadeSeconds")).toHaveCount(0);
    await expect(page.locator("#setting-transitions")).toContainText("never within albums");
    const style = page.getByTestId("setting-mixStyle");
    await expect(style).toHaveAttribute("data-value", "seamless");
    await style.click();
    const menu = page.getByTestId("setting-mixStyle-menu");
    await expect(menu.getByRole("option", { name: /DJ \(experimental\)/ })).toContainText("beat loops");
    await menu.getByRole("option", { name: /Subtle/ }).click();
    await expect(page.locator("#setting-mixStyle")).toContainText("leave room for vocals");
    await chooseOption(mode, "off");
    await expect(style).toHaveCount(0);
    await chooseOption(mode, "autoMix");
    await expect(style).toHaveAttribute("data-value", "subtle");
  });

  test("\"join key\" lands on the Coordinator section, on its address field", async ({ hocket }) => {
    const { page } = hocket;
    const field = page.getByTestId("settings-search");
    await field.fill("join key");
    await page.getByTestId("settings-hit-coordinator").click();
    await expect(page.getByTestId("settings-nav-connect")).toHaveAttribute("aria-current", "page");
    await expect(page.locator("#setting-coordinator")).toHaveClass(/setting-flash/);
    await expect(page.getByTestId("coordinator-url")).toBeFocused();
    await expect(page.locator("#setting-coordinator")).toBeInViewport();
  });

  test("a pasted join link sets the coordinator and its join key; a bad one says so", async ({ hocket }) => {
    const { page } = hocket;
    await page.getByTestId("settings-nav-connect").click();
    const link = page.getByTestId("coordinator-link");
    await link.fill("hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws&key=nothex");
    await page.getByTestId("coordinator-link-paste").click();
    await expect(page.getByTestId("coordinator-link-error")).toBeVisible();
    await expect(page.getByTestId("coordinator-join-key")).toHaveCount(0);
    await link.fill(`hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws&key=${"ab".repeat(32)}`);
    await expect(page.getByTestId("coordinator-link-error")).toHaveCount(0);
    await page.getByTestId("coordinator-link-paste").click();
    await expect(page.getByTestId("coordinator-url")).toHaveValue("wss://c.example/ws");
    await expect(page.getByTestId("coordinator-join-key-status")).toHaveText("Join key: set");
    await expect(link).toHaveValue("");
    // Forgetting the key keeps the address.
    await page.getByTestId("coordinator-forget-key").click();
    await expect(page.getByTestId("coordinator-join-key-status")).toContainText("No join key");
    await expect(page.getByTestId("coordinator-url")).toHaveValue("wss://c.example/ws");
  });

  test("a join link opened from outside says it was saved only when the core takes it", async ({ hocket }) => {
    const { app, page } = hocket;
    const open = (url: string) => app.evaluate(({ BrowserWindow }, link) => {
      for (const w of BrowserWindow.getAllWindows()) w.webContents.send("hocket:deep-link", link);
    }, `hocket://coordinator?url=${encodeURIComponent(url)}&key=${"ab".repeat(32)}`);
    await page.getByTestId("settings-nav-connect").click();
    // ws:// off the local network: the core refuses it with its own toast, and nothing claims success.
    await open("ws://203.0.113.5/ws");
    await page.getByTestId("dialog-confirm").getByTestId("confirm-ok").click();
    await expect(page.getByTestId("toasts")).toContainText("That coordinator address can't be used");
    await expect(page.getByTestId("toasts")).not.toContainText("Coordinator join key saved");
    await expect(page.getByTestId("coordinator-url")).toHaveValue("");
    // A wss:// link is taken, and then it says so.
    await open("wss://c.example/ws");
    await page.getByTestId("dialog-confirm").getByTestId("confirm-ok").click();
    await expect(page.getByTestId("toasts")).toContainText("Coordinator join key saved");
    await expect(page.getByTestId("coordinator-url")).toHaveValue("wss://c.example/ws");
    await expect(page.getByTestId("coordinator-join-key-status")).toHaveText("Join key: set");
  });

  test("shows an empty state, and the clear button resets", async ({ hocket }) => {
    const { page } = hocket;
    await page.getByTestId("settings-search").fill("zzzz nothing");
    await expect(page.getByTestId("settings-search-empty")).toContainText("zzzz nothing");
    await page.getByTestId("settings-search-clear").click();
    await expect(page.getByTestId("settings-search")).toHaveValue("");
    await expect(page.getByTestId("settings-nav-general")).toBeVisible();
  });

  test("Mod+F focuses the settings search on Settings", async ({ hocket }) => {
    const { page } = hocket;
    await page.getByTestId("settings-nav-audio").click();
    await page.keyboard.press("ControlOrMeta+f");
    await expect(page.getByTestId("settings-search")).toBeFocused();
  });

  test("every indexed setting has its anchor on its section's page", async ({ hocket }) => {
    const { page } = hocket;
    const sections = [...new Set(SETTINGS_INDEX.map((e) => e.section))];
    for (const section of sections) {
      await page.getByTestId(`settings-nav-${section}`).click();
      await expect(page.getByTestId(`settings-nav-${section}`)).toHaveAttribute("aria-current", "page");
      for (const e of SETTINGS_INDEX.filter((x) => x.section === section)) {
        await expect(page.locator(`#setting-${e.id}`), `${section}: ${e.id}`).toHaveCount(1);
      }
    }
  });
});

// For review: the results for a query, and the setting a result jumps to. Only with an output directory:
//   pnpm build && HOCKET_SCREENSHOT_DIR=/tmp/shots xvfb-run -a pnpm test:e2e settings-search
test("screenshots: settings search", async ({ hocket }) => {
  const out = process.env.HOCKET_SCREENSHOT_DIR;
  test.skip(!out, "set HOCKET_SCREENSHOT_DIR to write screenshots");
  const { page } = hocket;
  await completeSetup(page);
  await page.getByTestId("nav-settings").click();
  await page.getByTestId("settings-search").fill("cache");
  await page.screenshot({ path: `${out}/desktop-settings-search.png` });
  await page.getByTestId("settings-hit-cacheBudget").click();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${out}/desktop-settings-search-jump.png` });
});
