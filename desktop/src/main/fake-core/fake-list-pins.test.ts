import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { Command } from "@core/api";
import { expectResult } from "@shared/core-handle";
import { FakeCore } from "./index";

let dir: string;
let core: FakeCore;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "fake-pins-"));
  process.env.HOCKET_FAKE_CORE_FRESH = "1";
  core = new FakeCore(
    { dataDir: join(dir, "data"), cacheDir: join(dir, "cache"), deviceId: "dev-test", deviceName: "Test", platform: "linux", appVersion: "0.0.0", audio: "native" } as never,
    { trackCount: 300 },
  );
  core.dispatch({ type: "signIn", data: { setup: { type: "navidrome", data: { url: "https://music.test", username: "me", password: "x" } } } } as unknown as Command);
});

afterEach(async () => {
  await core.shutdown();
  rmSync(dir, { recursive: true, force: true });
});

describe("FakeCore album and artist lists with pins first", () => {
  it("leaves the pins out of the query and puts them first in the list's rows", async () => {
    const page = { offset: 0, limit: 1000 };
    const all = expectResult(await core.query({ type: "albums", data: { server_id: "", sort: "title", descending: false, page } }), "albums");
    const pinned = [all.items[5]!.id, all.items[2]!.id];
    const rest = expectResult(await core.query({ type: "albums", data: { server_id: "", sort: "title", descending: false, page, exclude: pinned } }), "albums");
    expect(rest.total).toBe(all.total - 2);
    expect(rest.items.some((a) => pinned.includes(a.id))).toBe(false);
    const list = { type: "albums" as const, data: { server_id: "", sort: "title" as const, descending: false, pinned } };
    // Row indices count the pins first, as the grid shows them.
    const target = expectResult(await core.query({ type: "resolveTarget", data: { target: { type: "rows", data: { list, rows: { ranges: [{ start: 1, end: 3 }] } } } } }), "target");
    expect(target).toEqual({ type: "albums", data: { ids: [pinned[1], rest.items[0]!.id] } });

    const artists = expectResult(await core.query({ type: "artists", data: { server_id: "", page, sort: "default", descending: false } }), "artists");
    const pin = artists.items[3]!.id;
    const others = expectResult(await core.query({ type: "artists", data: { server_id: "", page, sort: "default", descending: false, exclude: [pin] } }), "artists");
    expect(others.items.map((a) => a.id)).not.toContain(pin);
    const every = expectResult(await core.query({ type: "resolveTarget", data: { target: { type: "rows", data: { list: { type: "artists", data: { server_id: "", sort: "default", descending: false, pinned: [pin] } }, rows: { all: true } } } } }), "target");
    expect(every).toEqual({ type: "artists", data: { ids: [pin, ...others.items.map((a) => a.id)] } });
  });
});
