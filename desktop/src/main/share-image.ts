// Images the page drew (a lyrics card) on their way out: saved where the user picks, put on the
// clipboard, or (macOS) handed to the share sheet. The page sends the PNG's bytes and a name it
// would like; it never names a path. Main checks the bytes are a PNG, cleans the name, and on
// macOS writes the file under its own folder (`<userData>/shared-images`) for the share sheet.
import { BrowserWindow, clipboard, ClipboardItem, ipcMain, nativeImage, ShareMenu } from "electron";
import { mkdir, readdir, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { IPC, SHARE_IMAGE_MAX_BYTES, type ShareImageAction, type ShareImageResult } from "@shared/bridge-types";
import { t } from "@shared/strings";
import { showSaveDialog } from "./file-dialog";

export interface ShareImageIpcDeps {
  isOurs: (sender: Electron.WebContents) => boolean;
  /** Where the share sheet's copies go; older ones are dropped as new ones are written. */
  shareDir: string;
  platform?: NodeJS.Platform;
}

const ACTIONS: readonly ShareImageAction[] = ["save", "copy", "share"];
const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
/** A shared copy is kept this long (the target app has long read it), then dropped. */
const KEEP_MS = 60 * 60 * 1000;

export function isPng(bytes: Uint8Array): boolean {
  return bytes.length > PNG_SIGNATURE.length && PNG_SIGNATURE.every((b, i) => bytes[i] === b);
}

/**
 * A file name from the page's suggestion: one path segment, none of the characters file systems
 * refuse, not hidden, at most 80 characters before `.png`.
 */
export function imageFileName(name: unknown): string {
  const raw = typeof name === "string" ? name : "";
  const base = raw
    .replace(/\.png$/i, "")
    .replace(/[\\/:*?"<>|\p{Cc}]/gu, "_")
    .replace(/^[.\s]+/, "")
    .trim()
    .slice(0, 80)
    .trim();
  return `${base || "Hocket"}.png`;
}

export function installShareImageIpc(deps: ShareImageIpcDeps): void {
  const platform = deps.platform ?? process.platform;
  ipcMain.handle(IPC.shareImage, async (e, png: unknown, name: unknown, action: unknown): Promise<ShareImageResult> => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !deps.isOurs(e.sender)) return "failed";
    if (!(png instanceof Uint8Array) || png.length > SHARE_IMAGE_MAX_BYTES || !isPng(png) || !ACTIONS.includes(action as ShareImageAction)) return "failed";
    const bytes = Buffer.from(png.buffer, png.byteOffset, png.byteLength);
    const fileName = imageFileName(name);
    try {
      if (action === "copy") {
        // Only what decodes as an image goes on the clipboard.
        if (nativeImage.createFromBuffer(bytes).isEmpty()) return "failed";
        await clipboard.write([new ClipboardItem({ "image/png": new Blob([new Uint8Array(bytes)], { type: "image/png" }) })]);
        return "copied";
      }
      if (action === "save") {
        const r = await showSaveDialog(win, { title: t("lyricsCard.saveDialog"), defaultPath: fileName, filters: [{ name: t("lyricsCard.pngFilter"), extensions: ["png"] }] });
        if (r.canceled || !r.filePath) return "cancelled";
        await writeFile(r.filePath, bytes);
        return "saved";
      }
      if (platform !== "darwin") return "failed";
      const now = Date.now();
      await mkdir(deps.shareDir, { recursive: true });
      await dropOld(deps.shareDir, now);
      // Its own folder per share, so the name the target app shows is the plain one.
      const dir = join(deps.shareDir, String(now));
      await mkdir(dir, { recursive: true });
      const file = join(dir, fileName);
      await writeFile(file, bytes);
      new ShareMenu({ filePaths: [file] }).popup({ window: win });
      return "shared";
    } catch (err) {
      console.error("[ipc] shareImage failed", err);
      return "failed";
    }
  });
}

async function dropOld(dir: string, now: number): Promise<void> {
  for (const entry of await readdir(dir).catch(() => [] as string[])) {
    const path = join(dir, entry);
    const info = await stat(path).catch(() => undefined);
    if (info && now - info.mtimeMs > KEEP_MS) await rm(path, { recursive: true, force: true }).catch(() => undefined);
  }
}
