// IPC between the renderer(s) and main. Every channel validates that the
// sender is one of our windows and the shape of its payload; nothing a
// renderer sends can throw out of a handler (a bad payload is logged and
// dropped), and the renderer never names a filesystem path: files are read
// and written inside the dialog handlers, and the one core command that
// writes a file (ExportNsp) may only target a path a save dialog just chose;
// likewise the one that reads a file (SetPlaylistCover) only a path an open
// dialog just chose.
import { app, BrowserWindow, clipboard, dialog, ipcMain, shell, ShareMenu } from "electron";
import { copyFile, mkdir, readdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative } from "node:path";
import type { AccountInfo, ArtworkLayout, Command, Query, QueryResult, RoomDiagnosticsStatus } from "@core/api";
import { snapshotOf } from "@shared/core-handle";
import type { CoreHandle } from "@shared/core-handle";
import type { AppMeta, AppPrefs, CredentialStorage, DiagnosticsOptions, DiagnosticsSummary, LoginProblem, OpenDialogRequest, OpenedTextFile, SaveDialogRequest, WindowControl, YtmSignInResult } from "@shared/bridge-types";
import { ARTWORK_LAYOUT_MAX_SIDE, HAPTIC_PATTERNS, IPC } from "@shared/bridge-types";
import { t } from "@shared/strings";
import { SK } from "@shared/settings-keys";
import { accountIdFor } from "./account-id";
import type { ArtworkRegistry } from "./artwork";
import { extractSecrets, parseConfigDocument, resolveSecretReferences } from "./config-secrets";
import { showOpenDialog, showSaveDialog } from "./file-dialog";
import { signInToYouTubeMusic } from "./ytm-signin";
import type { DevLog, DiagnosticsBundle } from "./devlog";
import { installShareImageIpc } from "./share-image";
import type { Windows } from "./windows";

export interface IpcDeps {
  core: CoreHandle;
  windows: Windows;
  artwork: ArtworkRegistry;
  meta: () => Omit<AppMeta, "windowKind">;
  /** Waits for the credential store to open. */
  credentialStorage: () => Promise<CredentialStorage>;
  /** Whether the account's login has to be entered again (main's LoginWatch). */
  loginProblem: () => Promise<LoginProblem | undefined>;
  /** Observers of commands on their way to the core (credential capture, mirrored settings). */
  onCommand: (command: Command) => void;
  /** A window's page visibility (document.visibilityState), with the window's contents it is for. */
  onVisibilityReport: (visible: boolean, contents: Electron.WebContents) => void;
  onNetworkReport: (online: boolean) => void;
  prefs: { get(): AppPrefs; set(patch: Partial<AppPrefs>): AppPrefs };
  credentials: { passwordFor(url: string, username: string): string | undefined };
  /** Log capture behind the developer diagnostics page. */
  devlog: DevLog;
  /** Where "show in folder" and the share sheet write bundles (`<userData>/logs/diagnostics`). */
  diagnosticsDir: string;
  /** Host facts for the bundle's header (core kind, media session, windows…). */
  diagnosticsExtra: () => Record<string, string>;
  /** The core's immersive-artwork classifier (JSON in and out), when the native core has it. */
  artworkLayout?: (rgba: Buffer, width: number, height: number, requestJson: string) => string;
  /** Trackpad haptics (macOS with the native addon). */
  haptic?: (pattern: string) => void;
  /** The private trackpad actuator (macOS, experimental): whether it opened, and fire it. */
  actuatorAvailable?: () => boolean;
  actuate?: (actuation: number, arg1: number, arg2: number) => boolean;
}

/** A side for `artworkLayout`: a whole number of pixels from 1 to ARTWORK_LAYOUT_MAX_SIDE. */
function isSide(v: unknown): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= 1 && v <= ARTWORK_LAYOUT_MAX_SIDE;
}

const MAX_TEXT_FILE = 16 * 1024 * 1024;
/** Lines of log the page previews. */
const PREVIEW_LINES = 400;
/** How the core (and this file) start the text of a collection that asked nobody. */
const NOT_COLLECTED = "Other devices: not collected";
/** A room diagnostics collection this recent is reused rather than asked again (the room's limit is one per 10 s). */
export const REUSE_COLLECTION_MS = 15_000;
/** Bundles kept in the diagnostics folder; older ones are removed when a new one is written. */
const KEEP_BUNDLES = 5;

function isOurs(windows: Windows, sender: Electron.WebContents): boolean {
  return windows.all().some((w) => w.webContents.id === sender.id);
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** A `Command`/`Query` envelope: `type` is a string and `data`, when present, is a plain object. */
function isEnvelope(v: unknown): v is { type: string; data?: Record<string, unknown> } {
  return isObject(v) && typeof v.type === "string" && (v.data === undefined || isObject(v.data));
}

function filtersOf(v: unknown): Electron.FileFilter[] | undefined {
  if (!Array.isArray(v)) return undefined;
  const out: Electron.FileFilter[] = [];
  for (const f of v) {
    if (!isObject(f) || typeof f.name !== "string" || !Array.isArray(f.extensions)) continue;
    const extensions = f.extensions.filter((x): x is string => typeof x === "string" && /^[A-Za-z0-9]{1,16}$/.test(x));
    if (extensions.length) out.push({ name: f.name.slice(0, 64), extensions });
  }
  return out.length ? out : undefined;
}

function saveRequest(v: unknown): SaveDialogRequest | undefined {
  if (!isObject(v) || typeof v.title !== "string") return undefined;
  const defaultPath = typeof v.defaultPath === "string" && /^[^/\\:\0]{1,128}$/.test(v.defaultPath) ? v.defaultPath : undefined;
  return { title: v.title.slice(0, 128), defaultPath, filters: filtersOf(v.filters) };
}

function openRequest(v: unknown): OpenDialogRequest | undefined {
  if (!isObject(v) || typeof v.title !== "string") return undefined;
  return { title: v.title.slice(0, 128), filters: filtersOf(v.filters) };
}

export function installIpc(deps: IpcDeps): void {
  const { core, windows } = deps;

  /** Paths a save dialog handed out for a core-written file; consumed by the one ExportNsp that uses them. */
  const allowedExportPaths = new Set<string>();
  /** Paths an open dialog handed out for a core-read image; consumed by the one SetPlaylistCover that uses them. */
  const allowedCoverPaths = new Set<string>();

  const dispatch = (command: Command): void => {
    try {
      deps.onCommand(command);
    } catch (err) {
      console.error(`[ipc] command observer failed on ${command.type}`, err);
    }
    try {
      core.dispatch(command);
    } catch (err) {
      console.error(`[ipc] core rejected ${command.type}`, err);
    }
  };

  ipcMain.on(IPC.dispatch, (e, command: unknown) => {
    if (!isOurs(windows, e.sender) || !isEnvelope(command)) return;
    if (command.type === "exportNsp") {
      const path = command.data?.path;
      if (path !== undefined && (typeof path !== "string" || !allowedExportPaths.delete(path))) {
        console.warn("[ipc] exportNsp refused: path was not chosen in a save dialog");
        return;
      }
    }
    if (command.type === "setPlaylistCover") {
      const path = command.data?.path;
      if (path !== undefined && path !== null && (typeof path !== "string" || !allowedCoverPaths.delete(path))) {
        console.warn("[ipc] setPlaylistCover refused: path was not chosen in an open dialog");
        return;
      }
    }
    dispatch(command as Command);
  });

  ipcMain.handle(IPC.query, async (e, query: unknown): Promise<QueryResult> => {
    if (!isOurs(windows, e.sender) || !isEnvelope(query)) throw new Error("rejected");
    // The file's path stays in main (shareAudio). A page must not ask for it.
    if (query.type === "exportAudio") throw new Error("rejected");
    const result = await core.query(query as Query);
    if (query.type === "artwork" && result.type === "path") {
      // Never hand a path to the page: it gets a token the protocol resolves.
      const token = typeof result.data === "string" ? await deps.artwork.register(result.data) : undefined;
      return { type: "path", data: token };
    }
    return result;
  });

  ipcMain.handle(IPC.shareAudio, async (e, trackId: unknown): Promise<"shared" | "saved" | "cancelled" | "failed"> => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender) || typeof trackId !== "string" || trackId.length === 0 || trackId.length > 512) return "failed";
    try {
      const result = await core.query({ type: "exportAudio", data: { track_id: trackId } });
      if (result.type !== "audioFile" || !result.data?.path) return "failed";
      const path = await realpath(result.data.path);
      const roots = [app.getPath("userData"), app.getPath("sessionData")];
      if (process.env.HOCKET_CACHE_DIR) roots.push(process.env.HOCKET_CACHE_DIR);
      if (!(await pathWithin(roots, path))) return "failed";
      if (process.platform === "darwin") {
        const named = join(dirname(path), shareDisplayName(result.data.fileName));
        if (named !== path) await copyFile(path, named);
        const shared = await realpath(named);
        if (!(await pathWithin(roots, shared))) return "failed";
        new ShareMenu({ filePaths: [shared] }).popup({ window: win });
        return "shared";
      }
      const saved = await showSaveDialog(win, { title: t("menu.shareFileDialog"), defaultPath: result.data.fileName });
      if (saved.canceled || !saved.filePath) return "cancelled";
      const again = await realpath(path);
      if (!(await pathWithin(roots, again))) return "failed";
      await copyFile(again, saved.filePath);
      return "saved";
    } catch (err) {
      console.error("[ipc] shareAudio failed", err);
      return "failed";
    }
  });

  ipcMain.handle(IPC.hapticsAvailable, (e) => isOurs(windows, e.sender) && !!deps.haptic);
  ipcMain.on(IPC.haptic, (e, pattern: unknown) => {
    if (!isOurs(windows, e.sender) || !deps.haptic || !HAPTIC_PATTERNS.includes(pattern as never)) return;
    try {
      deps.haptic(pattern as string);
    } catch (err) {
      console.error("[ipc] haptic failed", err);
    }
  });

  ipcMain.handle(IPC.actuatorAvailable, (e) => isOurs(windows, e.sender) && !!deps.actuatorAvailable?.());
  ipcMain.on(IPC.actuate, (e, actuation: unknown, arg1: unknown, arg2: unknown) => {
    if (!isOurs(windows, e.sender)) return;
    if (!Number.isInteger(actuation) || typeof arg1 !== "number" || typeof arg2 !== "number" || !Number.isFinite(arg1) || !Number.isFinite(arg2)) return;
    const id = actuation as number;
    if (id < 0 || id > 64) return;
    try {
      if (!deps.actuate?.(id, Math.max(-10, Math.min(10, arg1)), Math.max(-10, Math.min(10, arg2)))) deps.haptic?.("generic");
    } catch (err) {
      console.error("[ipc] actuate failed", err);
    }
  });

  ipcMain.handle(IPC.artworkLayout, (e, rgba: unknown, width: unknown, height: unknown, request: unknown): ArtworkLayout | undefined => {
    if (!isOurs(windows, e.sender) || !deps.artworkLayout) return undefined;
    if (!(rgba instanceof Uint8Array) || !isSide(width) || !isSide(height) || rgba.length !== width * height * 4 || !isObject(request)) return undefined;
    try {
      return JSON.parse(deps.artworkLayout(Buffer.from(rgba.buffer, rgba.byteOffset, rgba.byteLength), width, height, JSON.stringify(request))) as ArtworkLayout;
    } catch (err) {
      console.error("[ipc] artworkLayout failed", err);
      return undefined;
    }
  });

  ipcMain.handle(IPC.meta, (e): AppMeta | undefined => {
    if (!isOurs(windows, e.sender)) return undefined;
    const win = BrowserWindow.fromWebContents(e.sender);
    const kind = win && windows.mini && win.id === windows.mini.id ? "mini" : "main";
    return { ...deps.meta(), windowKind: kind };
  });

  ipcMain.handle(IPC.credentialStorage, (e): Promise<CredentialStorage> | undefined => (isOurs(windows, e.sender) ? deps.credentialStorage() : undefined));
  ipcMain.handle(IPC.loginProblem, (e): Promise<LoginProblem | undefined> | undefined => (isOurs(windows, e.sender) ? deps.loginProblem() : undefined));

  ipcMain.on(IPC.windowControl, (e, control: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender)) return;
    try {
      applyWindowControl(windows, win, control);
    } catch (err) {
      console.error("[ipc] window control failed", err);
    }
  });

  ipcMain.handle(IPC.windowState, (e) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    return win && isOurs(windows, e.sender) ? windows.stateOf(win) : undefined;
  });

  ipcMain.on(IPC.visibility, (e, visible: unknown) => {
    if (isOurs(windows, e.sender)) deps.onVisibilityReport(!!visible, e.sender);
  });

  ipcMain.on(IPC.network, (e, online: unknown) => {
    if (isOurs(windows, e.sender)) deps.onNetworkReport(!!online);
  });

  ipcMain.on(IPC.shellShowItem, (e, path: unknown) => {
    if (isOurs(windows, e.sender) && typeof path === "string" && path.length < 4096) shell.showItemInFolder(path);
  });

  ipcMain.on(IPC.shellOpenExternal, (e, url: unknown) => {
    if (!isOurs(windows, e.sender) || typeof url !== "string" || url.length > 4096) return;
    if (/^https?:\/\//.test(url)) void shell.openExternal(url);
  });

  ipcMain.handle(IPC.dialogSave, async (e, raw: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const req = saveRequest(raw);
    if (!win || !isOurs(windows, e.sender) || !req) return undefined;
    const r = await showSaveDialog(win, { title: req.title, defaultPath: req.defaultPath, filters: req.filters });
    if (r.canceled || !r.filePath) return undefined;
    allowedExportPaths.add(r.filePath);
    return r.filePath;
  });

  ipcMain.handle(IPC.dialogSaveText, async (e, raw: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const req = saveRequest(raw);
    const text = isObject(raw) ? raw.text : undefined;
    if (!win || !isOurs(windows, e.sender) || !req || typeof text !== "string" || text.length > MAX_TEXT_FILE) throw new Error("rejected");
    const r = await showSaveDialog(win, { title: req.title, defaultPath: req.defaultPath, filters: req.filters });
    if (r.canceled || !r.filePath) return undefined;
    await writeFile(r.filePath, text, "utf8");
    return r.filePath;
  });

  ipcMain.handle(IPC.dialogOpenText, async (e, raw: unknown): Promise<OpenedTextFile | undefined> => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const req = openRequest(raw);
    if (!win || !isOurs(windows, e.sender) || !req) throw new Error("rejected");
    const r = await showOpenDialog(win, { title: req.title, filters: req.filters, properties: ["openFile"] });
    const path = r.filePaths[0];
    if (r.canceled || !path) return undefined;
    return { path, text: await readFile(path, "utf8") };
  });

  ipcMain.handle(IPC.dialogOpenImage, async (e, raw: unknown): Promise<string | undefined> => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const req = openRequest(raw);
    if (!win || !isOurs(windows, e.sender) || !req) throw new Error("rejected");
    const r = await showOpenDialog(win, { title: req.title, filters: req.filters, properties: ["openFile"] });
    const path = r.filePaths[0];
    if (r.canceled || !path) return undefined;
    allowedCoverPaths.add(path);
    return path;
  });

  // Config backup: the core writes keystore references for passwords; main
  // resolves them here (never in the page) and only after a plain-text
  // warning, and turns them back into AddServer on import.
  ipcMain.handle(IPC.configExport, async (e, raw: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender) || typeof raw !== "string" || raw.length > MAX_TEXT_FILE) throw new Error("rejected");
    let text = raw;
    try {
      const doc = parseConfigDocument(raw);
      if (doc.secrets) {
        const { document, resolved, unresolved } = resolveSecretReferences(doc, (url, username) => deps.credentials.passwordFor(url, username));
        if (unresolved) console.warn(`[ipc] config export: ${unresolved} server password(s) are not in the credential store and were left out`);
        if (resolved) {
          const warn = await dialog.showMessageBox(win, {
            type: "warning",
            buttons: [t("config.exportSecretsConfirm"), t("dialog.cancel")],
            defaultId: 1,
            cancelId: 1,
            message: t("config.exportSecretsTitle"),
            detail: t("config.exportSecretsDetail", { n: resolved }),
          });
          if (warn.response !== 0) return undefined;
        }
        text = JSON.stringify(document, null, 2);
      }
    } catch (err) {
      console.error("[ipc] config export: not a config document", err);
      throw new Error("rejected", { cause: err });
    }
    const r = await showSaveDialog(win, { title: t("dialog.exportConfig"), defaultPath: "hocket-config.json", filters: [{ name: "JSON", extensions: ["json"] }] });
    if (r.canceled || !r.filePath) return undefined;
    await writeFile(r.filePath, text, { encoding: "utf8", mode: 0o600 });
    return r.filePath;
  });

  // One sign-in at a time: while one is open, another request focuses it and answers "busy".
  ipcMain.handle(IPC.ytmSignIn, async (e): Promise<YtmSignInResult | undefined> => {
    if (!isOurs(windows, e.sender)) return undefined;
    const parent = BrowserWindow.fromWebContents(e.sender) ?? undefined;
    const cookies = await signInToYouTubeMusic(parent);
    if (cookies === "busy") return "busy";
    if (!cookies) return "cancelled";
    dispatch({ type: "signIn", data: { setup: { type: "youtubeMusic", data: { cookies, js_host: true } } } });
    return "signedIn";
  });

  ipcMain.handle(IPC.configImport, async (e): Promise<boolean> => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender)) throw new Error("rejected");
    const r = await showOpenDialog(win, { title: t("dialog.importConfig"), filters: [{ name: "JSON", extensions: ["json"] }], properties: ["openFile"] });
    const path = r.filePaths[0];
    if (r.canceled || !path) return false;
    let servers: ReturnType<typeof extractSecrets>["servers"];
    let document: string;
    try {
      const text = await readFile(path, "utf8");
      if (text.length > MAX_TEXT_FILE) throw new Error("file too large");
      const parsed = extractSecrets(parseConfigDocument(text));
      servers = parsed.servers;
      document = JSON.stringify(parsed.document);
    } catch (err) {
      console.error("[ipc] config import: unreadable document", err);
      await dialog.showMessageBox(win, { type: "error", message: t("config.importInvalid"), detail: String(err) });
      return false;
    }
    // One account per install: the document's first server signs in when nothing is signed in, or
    // signs the account in again when it is that account (a changed password). Any other account
    // is left out, as the core would refuse it ("log out first"); the settings still import. The
    // credential store keeps the password only once the core accepts it.
    const server = servers[0];
    let account: AccountInfo | undefined;
    if (server) {
      try {
        const r = await core.query({ type: "account" });
        if (r.type === "account") account = r.data;
      } catch (err) {
        console.error("[ipc] config import: couldn't ask the core for its account", err);
        await dialog.showMessageBox(win, { type: "error", message: t("config.importFailed"), detail: String(err) });
        return false;
      }
    }
    const signIn = server && (!account || (account.kind === "navidrome" && accountIdFor(server.url, server.username) === account.id)) ? server : undefined;
    const confirm = await dialog.showMessageBox(win, {
      type: "question",
      buttons: [t("config.importConfirm"), t("dialog.cancel")],
      defaultId: 0,
      cancelId: 1,
      message: t("settings.importConfirm"),
      detail: !server ? undefined : !signIn ? t("config.importServerOther", { server: server.name ?? server.url, account: account?.name ?? "" }) : account ? t("config.importServerAgain", { server: account.name }) : t("config.importServer", { server: server.name ?? server.url }),
    });
    if (confirm.response !== 0) return false;
    if (signIn) dispatch({ type: "signIn", data: { setup: { type: "navidrome", data: { url: signIn.url, username: signIn.username, password: signIn.password, name: signIn.name } } } });
    dispatch({ type: "importConfig", data: { document } });
    return true;
  });

  ipcMain.handle(IPC.prefsGet, (e) => (isOurs(windows, e.sender) ? deps.prefs.get() : undefined));
  ipcMain.handle(IPC.prefsSet, (e, patch: unknown) => {
    if (!isOurs(windows, e.sender) || !isObject(patch)) throw new Error("rejected");
    const clean: Partial<AppPrefs> = {};
    if (typeof patch.closeToTray === "boolean") clean.closeToTray = patch.closeToTray;
    if (typeof patch.errataOrigin === "string") {
      if (e.sender !== windows.main?.webContents) throw new Error("rejected");
      clean.errataOrigin = errataOrigin(patch.errataOrigin);
    }
    const saved = deps.prefs.set(clean);
    // Renderer-initiated navigations are denied. Reload from main to pick up the new CSP.
    if (clean.errataOrigin) e.sender.reload();
    return saved;
  });

  ipcMain.on(IPC.clipboardWrite, (e, text: unknown) => {
    if (isOurs(windows, e.sender) && typeof text === "string") clipboard.writeText(text).catch((err: unknown) => console.warn("[ipc] couldn't write the clipboard", err));
  });

  installDiagnosticsIpc(deps);
}

/** `{ allDevices: true }` from the page; anything else is this device only. */
function allDevices(options: unknown): boolean {
  return typeof options === "object" && options !== null && (options as DiagnosticsOptions).allDevices === true;
}

/**
 * The developer diagnostics page: every call builds a fresh bundle; files are only written where main
 * decides. The other devices' bundles are collected once, when the page asks (as it opens), and kept
 * for the bundles it saves, copies or shares after. Also answers the other devices of the Connect
 * room, which ask the core for this device's bundle (the core only passes their requests on while
 * developer mode is on here).
 */
function installDiagnosticsIpc(deps: IpcDeps): void {
  const { core, windows, devlog } = deps;
  /**
   * The newest collection from the other devices (and when it finished), and the one running. The
   * core reports progress as events; this is the only place that asks, so the newest event is
   * always this collection's.
   */
  let others: { text: string; at: number } | undefined;
  let collecting: Promise<string> | undefined;
  /** The newest collection's status (for a page that opens after its events went by). */
  let lastStatus: RoomDiagnosticsStatus | undefined;
  let accountId: string | undefined;
  core.onEvent((event) => {
    if (event.type === "roomDiagnosticsChanged") lastStatus = event.data.status;
    const snapshot = snapshotOf(event);
    const nextId = event.type === "accountChanged" ? event.data.account?.id : snapshot ? snapshot.account?.id : accountId;
    const changed = nextId !== accountId;
    accountId = nextId;
    if (changed || (event.type === "settingChanged" &&
      (event.data.setting.key === SK.connectCoordinatorUrl || (event.data.setting.key === SK.developerMode && event.data.setting.value !== "true")))) {
      lastStatus = undefined;
      others = undefined;
      collecting = undefined;
    }
  });
  /**
   * The room turns away a second request within 10 s (the core then answers with the collection
   * before), so unless `force`d (Refresh) a collection that recent is reused. Only the room's
   * answers count: "not collected" (developer mode off, Connect not running, a failed query) is
   * asked again next time.
   */
  const collectOthers = (force = false): Promise<string> => {
    if (!force && !collecting && others && Date.now() - others.at < REUSE_COLLECTION_MS) return Promise.resolve(others.text);
    if (collecting) return collecting;
    const request = core
      .query({ type: "roomDiagnostics" })
      .then(
        (r) => (r.type === "text" ? r.data : `(unexpected answer: ${r.type})`),
        (err: unknown) => `${NOT_COLLECTED} (${String(err)})`,
      )
      .then((text) => {
        if (collecting !== request) return "";
        others = { text, at: text.startsWith(NOT_COLLECTED) ? 0 : Date.now() };
        collecting = undefined;
        return text;
      });
    collecting = request;
    return request;
  };
  const build = async (withOtherDevices = false): Promise<DiagnosticsBundle> => {
    let coreDiagnostics: string;
    try {
      const r = await core.query({ type: "diagnostics" });
      coreDiagnostics = r.type === "text" ? r.data : `(unexpected answer: ${r.type})`;
    } catch (err) {
      coreDiagnostics = `(the core didn't answer: ${String(err)})`;
    }
    let extra: Record<string, string>;
    try {
      extra = deps.diagnosticsExtra();
    } catch (err) {
      extra = { host: `(unavailable: ${String(err)})` };
    }
    // What the page collected (waiting for it if it is still running); a first collection otherwise.
    const otherDevices = withOtherDevices ? await (collecting ?? (others !== undefined ? Promise.resolve(others.text) : collectOthers())) : undefined;
    return devlog.bundle({ coreDiagnostics, extra, otherDevices });
  };
  core.onEvent((event) => {
    if (event.type !== "diagnosticsRequested") return;
    const { request_id, from_device } = event.data;
    devlog.append("info", "diagnostics", `${from_device} asked for this device's diagnostics`);
    void build()
      .then((b) => core.dispatch({ type: "answerDiagnosticsRequest", data: { request_id, text: b.text } }))
      .catch((err: unknown) => devlog.append("warn", "diagnostics", `couldn't build the bundle for ${from_device}: ${String(err)}`));
  });
  const writeToFolder = async (bundle: DiagnosticsBundle): Promise<string> => {
    await mkdir(deps.diagnosticsDir, { recursive: true });
    const path = join(deps.diagnosticsDir, bundle.fileName);
    await writeFile(path, bundle.text, "utf8");
    const old = (await readdir(deps.diagnosticsDir)).filter((f) => /^hocket-diagnostics-.*\.txt$/.test(f)).sort().slice(0, -KEEP_BUNDLES);
    await Promise.all(old.map((f) => rm(join(deps.diagnosticsDir, f), { force: true })));
    return path;
  };

  installShareImageIpc({ isOurs: (sender) => isOurs(windows, sender), shareDir: join(app.getPath("userData"), "shared-images") });

  ipcMain.handle(IPC.diagnosticsLocal, async (e) => {
    if (e.sender !== windows.main?.webContents) throw new Error("rejected");
    return (await build()).text;
  });

  ipcMain.handle(IPC.diagnosticsSummary, async (e): Promise<DiagnosticsSummary> => {
    if (!isOurs(windows, e.sender)) throw new Error("rejected");
    const b = await build();
    const lines = b.log.split("\n");
    if (lines[lines.length - 1] === "") lines.pop();
    return {
      fileName: b.fileName,
      generatedAt: b.generatedAt,
      head: b.head,
      tail: lines.slice(-PREVIEW_LINES).join("\n"),
      logLines: b.logLines,
      logBytes: b.logBytes,
      windowMs: b.windowMs,
      canShare: process.platform === "darwin",
    };
  });

  ipcMain.handle(IPC.diagnosticsCollect, async (e, options: unknown) => {
    if (!isOurs(windows, e.sender)) throw new Error("rejected");
    await collectOthers(isObject(options) && options.force === true);
    return lastStatus;
  });

  ipcMain.handle(IPC.diagnosticsSave, async (e, options: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender)) throw new Error("rejected");
    const bundle = await build(allDevices(options));
    const r = await showSaveDialog(win, { title: t("developer.saveTitle"), defaultPath: bundle.fileName, filters: [{ name: t("developer.fileFilter"), extensions: ["txt"] }] });
    if (r.canceled || !r.filePath) return undefined;
    await writeFile(r.filePath, bundle.text, "utf8");
    return r.filePath;
  });

  ipcMain.handle(IPC.diagnosticsCopy, async (e, options: unknown) => {
    if (!isOurs(windows, e.sender)) throw new Error("rejected");
    await clipboard.writeText((await build(allDevices(options))).text);
  });

  ipcMain.handle(IPC.diagnosticsReveal, async (e, options: unknown) => {
    if (!isOurs(windows, e.sender)) throw new Error("rejected");
    const path = await writeToFolder(await build(allDevices(options)));
    shell.showItemInFolder(path);
    return path;
  });

  ipcMain.handle(IPC.diagnosticsShare, async (e, options: unknown) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || !isOurs(windows, e.sender) || process.platform !== "darwin") return false;
    const path = await writeToFolder(await build(allDevices(options)));
    new ShareMenu({ filePaths: [path] }).popup({ window: win });
    return true;
  });
}

/** One path segment for the macOS share sheet, which shows the file's own name. */
function shareDisplayName(name: string): string {
  const base = name.split(/[/\\]/).pop()?.replaceAll("\0", "").replace(/^\.+/, "").trim() ?? "";
  return base || "track";
}

/** True when [file] is [root] or a file inside it. Both are resolved, so a symlink can't step out. */
async function pathWithin(roots: string[], file: string): Promise<boolean> {
  for (const root of roots) {
    let base: string;
    try {
      base = await realpath(root);
    } catch {
      continue;
    }
    const rel = relative(base, file);
    if (rel === "" || (!rel.startsWith("..") && !isAbsolute(rel))) return true;
  }
  return false;
}

function applyWindowControl(windows: Windows, win: BrowserWindow, control: unknown): void {
  if (typeof control === "string") {
    switch (control as WindowControl & string) {
      case "minimize":
        win.minimize();
        return;
      case "maximize":
        win.maximize();
        return;
      case "unmaximize":
        win.unmaximize();
        return;
      case "close":
        win.close();
        return;
      case "openMiniPlayer":
        windows.openMini();
        if (windows.main && !windows.main.isDestroyed()) windows.main.hide();
        return;
      case "closeMiniPlayer":
        windows.closeMini();
        windows.showMain();
        return;
      case "showMain":
        windows.showMain();
        return;
      default:
        return;
    }
  }
  if (!isObject(control)) return;
  if ("alwaysOnTop" in control) {
    win.setAlwaysOnTop(!!control.alwaysOnTop, "floating");
    windows.broadcastState();
  } else if ("fullscreen" in control) {
    win.setFullScreen(!!control.fullscreen);
  } else if (win !== windows.main) {
    // The rest is the main window's chrome: only the main window reports it (not the mini player).
    return;
  } else if ("theme" in control && (control.theme === "light" || control.theme === "dark" || control.theme === "system")) {
    windows.setTheme(control.theme);
  } else if ("playerOpen" in control) {
    windows.setPlayerOpen(!!control.playerOpen);
  }
}

/** The renderer can only add one HTTPS origin to its next document's CSP. */
export function errataOrigin(value: string): string {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.username || url.password || url.hostname.includes("*") ||
      url.pathname !== "/" || url.search || url.hash) throw new Error("Expected an HTTPS origin");
  return url.origin;
}
