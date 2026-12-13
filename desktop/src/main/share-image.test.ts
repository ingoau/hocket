import { beforeEach, describe, expect, it, vi } from "vitest";
import { IPC, SHARE_IMAGE_MAX_BYTES } from "@shared/bridge-types";

type Handler = (e: { sender: { id: number } }, ...args: unknown[]) => unknown;
const handlers = new Map<string, Handler>();
const showSaveDialog = vi.fn();
const clipboardWrite = vi.fn(async (_items: unknown[]) => undefined);
const popup = vi.fn();
const shareMenu = vi.fn();
const fsMock = {
  writeFile: vi.fn(async (..._args: unknown[]) => undefined),
  mkdir: vi.fn(async (..._args: unknown[]) => undefined),
  readdir: vi.fn(async (..._args: unknown[]) => ["123", "999999999999"] as string[]),
  stat: vi.fn(async (path: unknown) => ({ mtimeMs: String(path).endsWith("123") ? 0 : Date.now() })),
  rm: vi.fn(async (..._args: unknown[]) => undefined),
};
let decodes = true;

vi.mock("electron", () => ({
  ipcMain: { handle: (ch: string, h: Handler) => handlers.set(ch, h) },
  BrowserWindow: { fromWebContents: (wc: { id: number }) => (wc.id === 1 ? { id: 1 } : undefined) },
  clipboard: { write: clipboardWrite },
  ClipboardItem: class {
    constructor(public items: Record<string, unknown>) {}
  },
  nativeImage: { createFromBuffer: () => ({ isEmpty: () => !decodes }) },
  ShareMenu: class {
    constructor(opts: unknown) {
      shareMenu(opts);
    }
    popup = popup;
  },
  dialog: { showSaveDialog },
}));
vi.mock("node:fs/promises", () => fsMock);

const { imageFileName, installShareImageIpc, isPng } = await import("./share-image");

const ours = { sender: { id: 1 } };
const stranger = { sender: { id: 99 } };
const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]);

function setup(platform: NodeJS.Platform = "linux"): Handler {
  handlers.clear();
  installShareImageIpc({ isOurs: (s) => s.id === 1, shareDir: "/data/shared-images", platform });
  return handlers.get(IPC.shareImage)!;
}

describe("shareImage", () => {
  beforeEach(() => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    showSaveDialog.mockReset();
    clipboardWrite.mockClear();
    popup.mockClear();
    shareMenu.mockClear();
    fsMock.writeFile.mockClear();
    fsMock.rm.mockClear();
    decodes = true;
  });

  it("only takes a PNG from one of our windows, for a known action", async () => {
    const h = setup();
    expect(await h(stranger, PNG, "a.png", "copy")).toBe("failed");
    expect(await h(ours, new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9]), "a.png", "copy")).toBe("failed");
    expect(await h(ours, "not bytes", "a.png", "copy")).toBe("failed");
    expect(await h(ours, PNG, "a.png", "upload")).toBe("failed");
    const huge = new Uint8Array(SHARE_IMAGE_MAX_BYTES + 1);
    huge.set(PNG);
    expect(await h(ours, huge, "a.png", "copy")).toBe("failed");
    expect(clipboardWrite).not.toHaveBeenCalled();
  });

  it("copies an image that decodes to the clipboard as a PNG", async () => {
    const h = setup();
    expect(await h(ours, PNG, "a.png", "copy")).toBe("copied");
    const items = clipboardWrite.mock.calls[0]![0] as { items: Record<string, Blob> }[];
    expect(Object.keys(items[0]!.items)).toEqual(["image/png"]);
    decodes = false;
    expect(await h(ours, PNG, "a.png", "copy")).toBe("failed");
  });

  it("saves where the dialog says, suggesting the cleaned name", async () => {
    const h = setup();
    showSaveDialog.mockResolvedValueOnce({ canceled: false, filePath: "/home/u/card.png" });
    expect(await h(ours, PNG, "../Hocket - x.png", "save")).toBe("saved");
    expect(showSaveDialog).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ defaultPath: "_Hocket - x.png", filters: [expect.objectContaining({ extensions: ["png"] })] }));
    expect(fsMock.writeFile).toHaveBeenCalledWith("/home/u/card.png", expect.any(Buffer));
    showSaveDialog.mockResolvedValueOnce({ canceled: true, filePath: "" });
    expect(await h(ours, PNG, "x.png", "save")).toBe("cancelled");
  });

  it("shares through the share sheet on macOS only, in a folder of its own, dropping old copies", async () => {
    expect(await setup("linux")(ours, PNG, "x.png", "share")).toBe("failed");
    const h = setup("darwin");
    expect(await h(ours, PNG, "Hocket - Song.png", "share")).toBe("shared");
    const written = fsMock.writeFile.mock.calls[0]![0] as string;
    expect(written).toMatch(/^\/data\/shared-images\/\d+\/Hocket - Song\.png$/);
    expect(shareMenu).toHaveBeenCalledWith({ filePaths: [written] });
    expect(popup).toHaveBeenCalled();
    // The hour-old folder goes; the fresh one stays.
    expect(fsMock.rm).toHaveBeenCalledTimes(1);
    expect(fsMock.rm.mock.calls[0]![0]).toBe("/data/shared-images/123");
  });

  it("checks the PNG signature and cleans names", () => {
    expect(isPng(PNG)).toBe(true);
    expect(isPng(PNG.slice(0, 8))).toBe(false);
    expect(imageFileName("a/b\\c:d.png")).toBe("a_b_c_d.png");
    expect(imageFileName("..hidden")).toBe("hidden.png");
    expect(imageFileName(42)).toBe("Hocket.png");
    expect(imageFileName("x".repeat(200))).toBe(`${"x".repeat(80)}.png`);
  });
});
