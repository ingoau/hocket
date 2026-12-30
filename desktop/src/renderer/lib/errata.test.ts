import { expect, it } from "vitest";
import { logFile } from "./errata";

it("keeps device files separate even with duplicate or path-like names", async () => {
  const used = new Set<string>();
  const first = logFile("../Pixel 8", 0, "first", used);
  const second = logFile("Pixel 8", 0, "second", used);
  expect(first.name).toBe("pixel-8.log");
  expect(second.name).toBe("pixel-8-2.log");
  expect(await second.text()).toContain("second");
  expect(await second.text()).not.toContain("first");
});
