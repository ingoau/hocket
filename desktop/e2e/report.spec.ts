import { completeSetup, expect, test } from "./fixtures";
import { expectNoViolations } from "./a11y-helpers";

test("Errata on LAN offers just the selected device to the real SDK", async ({ hocket }) => {
  const { page } = hocket;
  await completeSetup(page);
  await page.getByTestId("nav-settings").click();
  await page.getByTestId("settings-nav-advanced").click();
  const mode = page.getByTestId("setting-developer.mode");
  if (!(await mode.isChecked())) await mode.click();
  const mod = process.platform === "darwin" ? "Meta" : "Control";
  await page.keyboard.press(`${mod}+Shift+D`);
  await page.getByTestId("errata-enable").click();
  await page.getByLabel("Errata server URL").fill("https://errata.invalid");
  await Promise.all([page.waitForEvent("domcontentloaded"), page.getByRole("button", { name: "Save and reload" }).click({ noWaitAfter: true })]);
  await expect(page.getByTestId("view-developer")).toHaveCount(0);
  // An offline paired device. No live account or server needed.
  await page.evaluate(() => {
    const server = "https://errata.invalid";
    localStorage.setItem("errata.connection", JSON.stringify({
      connection: { server, token: "ed_test" },
      target: { server, userId: "user", projectId: "project", device: "Desktop", project: "Hocket", maxAttachmentBytes: 50000000 },
    }));
  });
  await page.getByTestId("nav-home").click();
  await page.keyboard.press("Alt+Shift+f");
  const picker = page.getByTestId("dialog-errata");
  await expect(picker).toBeVisible();
  await expect(picker.getByRole("checkbox", { name: /This device/ })).toBeChecked();
  const peer = picker.getByRole("checkbox", { name: /Pixel 8/ });
  await expect(peer).not.toBeChecked();
  await peer.check();
  await picker.getByRole("checkbox", { name: /This device/ }).uncheck();
  await expect(picker.getByText(/Received/)).toBeVisible();
  await expectNoViolations(page, "Errata picker");
  await picker.getByRole("button", { name: "Continue with 1" }).click();
  await expect(page.getByRole("button", { name: "Remove pixel-8.log" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Remove desktop.log" })).toHaveCount(0);
  const capture = await page.locator("errata-dialog").evaluate((element) => {
    const { screen, attachments } = (element as HTMLElement & {
      capture: { screen: string; attachments: File[] };
    }).capture;
    return { screen, files: attachments.map((file) => file.name) };
  });
  expect(capture).toEqual({ screen: "home", files: ["pixel-8.log"] });
});
