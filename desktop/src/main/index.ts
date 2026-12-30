// Electron main process entry. Owns the one core, the windows, the tray, the
// media session and the OS signals the core needs (visibility, power,
// network). No business logic lives here: everything is forwarded to the core.
import { app, dialog, net, powerMonitor, protocol, session, webContents } from "electron";
import { randomUUID } from "node:crypto";
import { mkdirSync, realpathSync } from "node:fs";
import { hostname } from "node:os";
import { join, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import type { Command, CoreConfig, Event } from "@core/api";
import { API_SCHEMA_VERSION, APP_SCHEME, ART_HOST, ART_SCHEME, DEV_SERVER_URL } from "@shared/constants";
import { IPC } from "@shared/bridge-types";
import { snapshotOf } from "@shared/core-handle";
import { formatDeepLink, parseDeepLink } from "@shared/deep-link";
import { PositionTickFilter } from "@shared/transport";
import { SK } from "@shared/settings-keys";
import { ArtworkRegistry } from "./artwork";
import { createCore, loadNative, NativeCoreUnavailable } from "./core-host";
import { DevLog } from "./devlog";
import { ServerCredentialStore } from "./credentials";
import { LoginWatch } from "./login-watch";
import { deepLinkFromArgv, registerDeepLinks } from "./deep-link";
import { errataOrigin, installIpc } from "./ipc";
import { MediaSessionHost } from "./media-session";
import { installAppMenu, type AppMenuState } from "./menu";
import { linkWatcher, networkReporter, wakeLookups } from "./network";
import { StoreFile } from "./store-file";
import { AppTray, appIcon } from "./tray";
import { installUpdater } from "./updater";
import { Windows } from "./windows";
import { openHiddenPage, YtmJsHost } from "./ytm-js-host";
import { isSignInContents } from "./ytm-signin";

// Chromium must not grab the media keys or publish its own media session:
// audio comes out of Rust and the OS session is playwire's (design.md).
// CalculateNativeWinOcclusion treats an unfocused fullscreen window as hidden
// and starts/stops compositing — the fluid background flickers (#45).
app.commandLine.appendSwitch("disable-features", "HardwareMediaKeyHandling,MediaSessionService,CalculateNativeWinOcclusion");

const isDev = !app.isPackaged && process.env.HOCKET_DEV === "1";
const appRoot = app.isPackaged ? app.getAppPath() : resolve(__dirname, "..", "..");
const forceFake = process.env.HOCKET_FAKE_CORE === "1";
const userData = process.env.HOCKET_USER_DATA ? resolve(process.env.HOCKET_USER_DATA) : app.getPath("userData");
if (process.env.HOCKET_USER_DATA) app.setPath("userData", userData);

protocol.registerSchemesAsPrivileged([
  { scheme: APP_SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: false } },
  // corsEnabled: the renderer reads artwork pixels (fluid background, accent picker) through
  // crossOrigin <img>s, and Chromium 156 refuses cross-origin requests to a scheme without it.
  { scheme: ART_SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true, stream: true, corsEnabled: true } },
]);

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  void main();
}

// A stray rejected promise is logged, not fatal: the process holds the core and every window.
process.on("unhandledRejection", (reason) => console.error("[main] unhandled promise rejection", reason));

async function main(): Promise<void> {
  await app.whenReady();
  app.setName("Hocket");
  if (process.platform === "linux") app.setAppUserModelId("app.hocket.desktop");

  const store = new StoreFile(join(userData, "main-state.json"));
  let deviceId = store.get("deviceId");
  if (!deviceId) {
    deviceId = randomUUID().replace(/-/g, "");
    store.set("deviceId", deviceId);
  }
  const dataDir = join(userData, "core");
  const logDir = join(userData, "logs");
  const cacheDir = process.env.HOCKET_CACHE_DIR ?? join(app.getPath("sessionData"), "stream-cache");
  const platform: CoreConfig["platform"] = process.platform === "darwin" ? "macOs" : process.platform === "win32" ? "windows" : "linux";
  const config: CoreConfig = {
    dataDir,
    cacheDir,
    deviceId,
    deviceName: process.env.HOCKET_DEVICE_NAME ?? hostname(),
    platform,
    appVersion: app.getVersion(),
    audio: "native",
    coordinatorListen: undefined,
  };

  let created: ReturnType<typeof createCore>;
  try {
    // A packaged build never simulates: without the addon it says so and exits.
    created = createCore(config, { appRoot, forceFake, requireNative: app.isPackaged, fakeTimeScale: Number(process.env.HOCKET_FAKE_TIMESCALE ?? "1") || 1, logDir });
  } catch (err) {
    const message = err instanceof NativeCoreUnavailable ? err.message : `The Hocket core failed to start:\n${String(err)}`;
    console.error("[core] fatal:", err);
    dialog.showErrorBox("Hocket can't start", message);
    app.exit(1);
    return;
  }
  const { core, native } = created;
  // From here on main's console and every window's console and crashes are captured for the
  // developer diagnostics page (with the native core, into the core's own buffer).
  const devlog = new DevLog(native?.module);
  devlog.captureConsole();
  for (const contents of webContents.getAllWebContents()) devlog.watch(contents);
  app.on("web-contents-created", (_e, contents) => devlog.watch(contents));
  process.on("uncaughtExceptionMonitor", (err, origin) => {
    devlog.append("error", "main", `${origin}: ${err.stack ?? String(err)}`);
    devlog.flush();
  });
  // Opening the store asks the OS keystore (a Keychain prompt, a locked keyring), so it must not
  // hold up the window or the core: anything that needs it waits on this promise instead.
  // Callbacks chained on it run in order, so commands still reach it in the order they were sent.
  const credentialsOpen = ServerCredentialStore.open(userData);
  let credentials: ServerCredentialStore | undefined;
  void credentialsOpen.then((c) => (credentials = c));
  // Whether the account's login has to be entered again; every window hears when that changes.
  const loginWatch = credentialsOpen.then(
    (c) =>
      new LoginWatch(c, {
        needsLogin: core.kind !== "fake",
        onChange: (problem) => {
          for (const w of windows.all()) if (!w.isDestroyed()) w.webContents.send(IPC.loginProblemChanged, problem);
        },
      }),
  );
  mkdirSync(cacheDir, { recursive: true });
  const artwork = new ArtworkRegistry(realpathSync(cacheDir));

  const windows = new Windows({
    appRoot,
    isDev,
    store,
    shouldHideOnClose: () => store.get("closeToTray") ?? true,
    onVisibility: (visible, focused) => {
      rendererVisible = visible;
      pushVisibility(focused);
    },
  });

  let rendererVisible = true;
  // Each window's page visibility, by webContents id: the mini player's report must not overwrite
  // the main window's. The app is visible while the main window is shown and its page visible, or
  // another window (the mini player) says its page is.
  const pageVisible = new Map<number, boolean>();
  const pushVisibility = (focused: boolean) => {
    const mainId = windows.main?.webContents.id;
    const main = rendererVisible && (mainId === undefined || (pageVisible.get(mainId) ?? true));
    const other = [...pageVisible].some(([id, v]) => v && id !== mainId);
    core.dispatch({ type: "setVisibility", data: { visible: main || other, focused } });
  };

  installProtocols(appRoot, artwork);
  installCsp(isDev, () => store.get("errataOrigin"));
  registerDeepLinks(isDev, appRoot);

  const tray = new AppTray({
    show: () => windows.showMain(),
    togglePlay: () => core.dispatch({ type: "togglePlay" }),
    next: () => core.dispatch({ type: "next" }),
    previous: () => core.dispatch({ type: "previous" }),
    setOfflineMode: (on) => setOfflineMode(on),
    quit: () => shutdown(),
  });
  tray.install();
  // Offline mode's checkbox in the tray and the macOS app menu: set through the core, shown as the
  // core has it (settingChanged), so the settings page and the banner stay in step with it.
  let offlineMode = false;
  let historyLabels: Pick<AppMenuState, "undoLabel" | "redoLabel"> = {};
  let updateAppMenu: (state: AppMenuState) => void = () => {};
  const setOfflineMode = (on: boolean) => core.dispatch({ type: "setSetting", data: { key: SK.networkOfflineMode, value: JSON.stringify(on) } });
  const showOfflineMode = (on: boolean) => {
    offlineMode = on;
    tray.setOfflineMode(on);
    updateAppMenu({ offlineMode: on, ...historyLabels });
  };

  const mediaSession = new MediaSessionHost({
    core,
    native: native?.module,
    hwnd: windows.anchorHandle(),
    onRaise: () => windows.showMain(),
    onQuit: () => shutdown(),
    onOpenUri: (uri) => broadcastDeepLink(uri),
  });

  // The immersive-artwork classifier is a pure function of the addon: the native core's, or (for
  // screenshots against the fake core, HOCKET_FAKE_COVERS) the addon loaded for it alone.
  const classifier = native?.module ?? (forceFake && process.env.HOCKET_FAKE_COVERS ? loadNative(appRoot)?.module : undefined);
  const classify = classifier?.artworkLayout?.bind(classifier);
  // Trackpad swipes: haptics and scroll phases, from the addon whichever core runs (macOS only).
  const gestureAddon = process.platform === "darwin" ? (native?.module ?? loadNative(appRoot)?.module) : undefined;
  const haptic = gestureAddon?.hapticsAvailable?.() ? gestureAddon.haptic?.bind(gestureAddon) : undefined;
  if (gestureAddon?.ScrollPhaseMonitor) {
    const monitor = new gestureAddon.ScrollPhaseMonitor((json) => {
      let phase: unknown;
      try {
        phase = JSON.parse(json);
      } catch {
        return;
      }
      for (const w of windows.all()) if (!w.isDestroyed()) w.webContents.send(IPC.scrollPhase, phase);
    });
    app.once("will-quit", () => monitor.stop());
  }
  installIpc({
    core,
    windows,
    artwork,
    credentials: { passwordFor: (url, username) => credentials?.passwordFor(url, username) },
    artworkLayout: classify,
    haptic,
    actuatorAvailable: gestureAddon?.actuatorAvailable?.bind(gestureAddon),
    actuate: gestureAddon?.actuate?.bind(gestureAddon),
    devlog,
    diagnosticsDir: join(logDir, "diagnostics"),
    diagnosticsExtra: () => ({
      core: core.kind === "native" ? `native addon ${native?.module.coreVersion() ?? "?"} (${native?.path ?? "?"})` : "fake core",
      "media session": mediaSession.status,
      credentials: credentials?.storageKind ?? "still opening",
      windows: windows
        .all()
        .filter((w) => !w.isDestroyed())
        .map((w) => `#${w.id} ${w.getBounds().width}x${w.getBounds().height}${w.isVisible() ? "" : " hidden"}${w.isFocused() ? " focused" : ""}`)
        .join(", "),
      "gpu features": Object.entries(app.getGPUFeatureStatus())
        .filter(([, v]) => !String(v).startsWith("enabled"))
        .map(([k, v]) => `${k}=${v}`)
        .join(" ") || "all enabled",
      "data dir": dataDir,
      "log dir": logDir,
    }),
    credentialStorage: async () => (await credentialsOpen).storageKind,
    loginProblem: async () => (await loginWatch).current,
    meta: () => ({
      version: app.getVersion(),
      platform,
      coreKind: core.kind,
      mediaSession: mediaSession.status,
      deviceName: config.deviceName,
      dataDir,
      cacheDir,
    }),
    onCommand: (command: Command) => {
      void credentialsOpen.then((c) => c.intercept(command));
    },
    prefs: {
      get: () => ({ closeToTray: store.get("closeToTray") ?? true, errataOrigin: store.get("errataOrigin") }),
      set: (patch) => {
        if (patch.closeToTray !== undefined) store.set("closeToTray", patch.closeToTray);
        if (patch.errataOrigin) store.set("errataOrigin", patch.errataOrigin);
        return { closeToTray: store.get("closeToTray") ?? true, errataOrigin: store.get("errataOrigin") };
      },
    },
    onVisibilityReport: (visible, contents) => {
      if (!pageVisible.has(contents.id)) {
        contents.once("destroyed", () => {
          pageVisible.delete(contents.id);
          // Quitting destroys every window after the core has shut down: nothing to tell it then.
          if (shuttingDown) return;
          pushVisibility(windows.main?.isFocused() ?? false);
        });
      }
      pageVisible.set(contents.id, visible);
      pushVisibility(windows.main?.isFocused() ?? false);
    },
    onNetworkReport: (online) => reportNetwork(online),
  });

  // Fan events out to every renderer window; keep the tray in step.
  // mediaSession / backend / log are main-process only (OS session, player, tracing).
  // The mini player only paints now-playing + transport; skip queue/library/lyrics/sync there.
  const miniEvents = new Set<Event["type"]>([
    "started",
    "snapshot",
    "nowPlayingChanged",
    "transportChanged",
    "connectionChanged",
    "settingChanged",
    "libraryItemsChanged",
    "batterySaverChanged",
  ]);
  // Position reports (~1 Hz while playing) stay here: every window extrapolates from the stamp it has.
  const ticks = new PositionTickFilter();
  // YouTube Music's web client puzzles (signature, n, PO token) in a hidden window.
  const ytmJs = new YtmJsHost(
    openHiddenPage,
    async () => {
      const r = await core.query({ type: "ytmJsHostScript" });
      if (r.type !== "text") throw new Error("the core has no JS host script");
      return r.data;
    },
    (c) => core.dispatch(c),
  );
  core.onEvent((event: Event) => {
    if (event.type === "ytmJsRequest") {
      void ytmJs.handle(event.data.request_id, event.data.request);
      return;
    }
    // A secret for the platform to keep with the login (Android does); this app derives the key
    // again each start, and the windows never see it.
    if (event.type === "lanKeyDerived") return;
    if (event.type !== "mediaSession" && event.type !== "backend" && event.type !== "log" && event.type !== "diagnosticsRequested" && ticks.pass(event)) {
      for (const w of windows.all()) {
        if (w.isDestroyed()) continue;
        if (windows.mini && w === windows.mini && !miniEvents.has(event.type)) continue;
        w.webContents.send(IPC.event, event);
      }
    }
    if (event.type === "nowPlayingChanged") {
      const t = event.data.entry?.track;
      tray.update(t ? `${t.title} · ${t.artist ?? ""}` : undefined, lastPlaying);
    }
    if (event.type === "transportChanged") {
      lastPlaying = event.data.transport.position.isPlaying;
      tray.update(lastNowPlaying, lastPlaying);
    }
    if (event.type === "nowPlayingChanged") lastNowPlaying = event.data.entry ? `${event.data.entry.track.title} · ${event.data.entry.track.artist ?? ""}` : undefined;
    const snapshot = snapshotOf(event);
    const history = event.type === "undoChanged" ? event.data.state : snapshot?.undo;
    if (history) {
      historyLabels = {
        undoLabel: history.canUndo ? history.undoLabel ?? "" : undefined,
        redoLabel: history.canRedo ? history.redoLabel ?? "" : undefined,
      };
      updateAppMenu({ offlineMode, ...historyLabels });
    }
    // Every snapshot (an imported configuration answers with one) is the core's word on offline mode
    // and also populates the tray since Started/Snapshot no longer re-emit nowPlayingChanged/transportChanged.
    if (snapshot) {
      showOfflineMode(snapshot.settings.some((s) => s.key === SK.networkOfflineMode && s.value === "true"));
      const t = snapshot.queue.current?.track;
      lastNowPlaying = t ? `${t.title} · ${t.artist ?? ""}` : undefined;
      lastPlaying = snapshot.transport.position.isPlaying;
      tray.update(lastNowPlaying, lastPlaying);
    }
    if (snapshot && !replayed) {
      // Replay the stored credential once per process: the core never persists
      // passwords. Only the account the core reports is signed in again; any
      // other stored credential is pruned. Later snapshots (RequestSnapshot from
      // a re-attaching renderer, whether the core answers with `snapshot` or a
      // second `started`) must not sign in again.
      replayed = true;
      const account = snapshot.account;
      void credentialsOpen.then(async (c) => {
        for (const cmd of c.replayFor(account)) core.dispatch(cmd);
        (await loginWatch).started(account);
      });
      applySettingsFromSnapshot(snapshot.settings);
      applyBattery();
      reportNetwork(net.isOnline(), true);
    }
    // A sign-in the core accepted is stored now, a refused one never; the rest of the stored logins go.
    if (event.type === "accountChanged" || event.type === "error" || event.type === "ytmSignInExpired" || event.type === "ytmSignInFailed" || event.type === "ytmSignedIn") void loginWatch.then((w) => w.onEvent(event));
    if (event.type === "settingChanged") applySettingsFromSnapshot([event.data.setting]);
  });
  let lastPlaying = false;
  let lastNowPlaying: string | undefined;
  let replayed = false;

  const applySettingsFromSnapshot = (settings: { key: string; value: string }[]) => {
    for (const s of settings) {
      try {
        if (s.key === "developer.mode") devlog.setDetailed(JSON.parse(s.value) === true);
        if (s.key === SK.networkOfflineMode) showOfflineMode(JSON.parse(s.value) === true);
      } catch {
        /* ignore */
      }
    }
  };

  // Power: running on battery is this device's power-save state. The core
  // decides what it engages (battery.autoEngage / battery.autoLevel).
  const applyBattery = () => core.dispatch({ type: "setPowerSave", data: { enabled: powerMonitor.isOnBatteryPower() } });
  powerMonitor.on("on-battery", applyBattery);
  powerMonitor.on("on-ac", applyBattery);
  powerMonitor.on("suspend", () => core.dispatch({ type: "setVisibility", data: { visible: false, focused: false } }));
  // The network may have changed while asleep (same addresses, another Wi-Fi): look again now, and
  // once more when Wi-Fi has had a few seconds to join again (the first look often finds none of it).
  const lookAfterWake = wakeLookups(() => reportNetwork(net.isOnline(), true));
  powerMonitor.on("resume", () => {
    pushVisibility(windows.main?.isFocused() ?? false);
    lookAfterWake();
  });
  powerMonitor.on("unlock-screen", lookAfterWake);

  // Network: the renderer reports online/offline transitions; main polls as a backstop and looks
  // the link up (kind, id, metered) when the interfaces change. Only changes reach the core.
  const pushNetwork = networkReporter((state) => core.dispatch({ type: "setNetworkState", data: { state } }));
  const lookUpLink = linkWatcher();
  let networkAsk = 0;
  const reportNetwork = (online: boolean, force = false) => {
    const ask = ++networkAsk;
    if (!online) {
      pushNetwork(false);
      return;
    }
    // Only the latest report counts: an older lookup landing late must not undo it.
    void lookUpLink(force).then((link) => {
      if (ask === networkAsk) pushNetwork(true, link);
    });
  };
  setInterval(() => reportNetwork(net.isOnline()), 30_000).unref();

  updateAppMenu = installAppMenu({ history: (type) => core.dispatch({ type }), showMain: () => windows.showMain(), openSettings: () => sendUiAction("ui.settings"), setOfflineMode: (on) => setOfflineMode(on), quit: () => shutdown() });
  updateAppMenu({ offlineMode, ...historyLabels });
  installUpdater({ onStatus: (s) => console.log(`[updater] ${s}`) });

  const sendUiAction = (id: string) => {
    windows.showMain();
    windows.main?.webContents.send(IPC.uiAction, id);
  };
  // Deep links (argv, open-url, MPRIS OpenUri) are parsed here; only a
  // well-formed hocket:// link with a known host reaches a renderer, in
  // canonical form. The renderer confirms before it touches the queue.
  const broadcastDeepLink = (url: string) => {
    const link = parseDeepLink(url);
    if (!link) {
      console.warn("[main] ignoring malformed deep link", String(url).slice(0, 200));
      return;
    }
    windows.showMain();
    const canonical = formatDeepLink(link);
    for (const w of windows.all()) w.webContents.send(IPC.deepLink, canonical);
  };

  app.on("second-instance", (_e, argv) => {
    windows.showMain();
    const link = deepLinkFromArgv(argv);
    if (link) broadcastDeepLink(link);
  });
  app.on("open-url", (e, url) => {
    e.preventDefault();
    broadcastDeepLink(url);
  });
  app.on("activate", () => windows.showMain());
  // The Now Playing widget activates the app without a reopen event, so `activate` never fires.
  if (process.platform === "darwin") app.on("did-become-active", () => windows.revealOnActivate());
  app.on("window-all-closed", () => {
    // Close-to-tray keeps the process alive; explicit quit comes from the tray/menu.
    if (!(store.get("closeToTray") ?? true)) shutdown();
  });

  // Quit is an awaited round trip: the core flushes (session document,
  // position, settings, sync base) before the process exits. CoreHandle's
  // shutdown() bounds the wait itself (SHUTDOWN_TIMEOUT_MS), so a stuck core
  // can't hang the quit. Every quit path (tray, menu, window-all-closed,
  // OS-initiated app.quit) funnels through before-quit.
  let shuttingDown = false;
  let flushed = false;
  const shutdown = () => {
    if (shuttingDown) return;
    shuttingDown = true;
    windows.quitting = true;
    ytmJs.close();
    mediaSession.dispose();
    tray.destroy();
    void core
      .shutdown()
      .catch((err: unknown) => console.error("[core] shutdown failed", err))
      .finally(() => {
        flushed = true;
        windows.destroyAll();
        app.exit(0);
      });
  };
  app.on("before-quit", (e) => {
    windows.quitting = true;
    if (flushed) return;
    e.preventDefault();
    shutdown();
  });

  // Dev builds only: a packaged app has its icon in the bundle, and replacing it here would
  // swap the Liquid Glass icon for a flat one.
  if (process.platform === "darwin" && !app.isPackaged) app.dock?.setIcon(appIcon(512));
  windows.ensureAnchor();
  windows.createMain();
  core.dispatch({ type: "start" });

  const initialLink = deepLinkFromArgv(process.argv);
  if (initialLink) windows.main?.webContents.once("did-finish-load", () => broadcastDeepLink(initialLink));

  console.log(`[main] Hocket ${app.getVersion()} · core=${core.kind} · schema=${API_SCHEMA_VERSION} · mediaSession=${mediaSession.status}`);
}

/** app:// serves the renderer bundle; hocket-art:// serves artwork by token, only from the image cache. */
function installProtocols(appRoot: string, artwork: ArtworkRegistry): void {
  const rendererDir = join(appRoot, "out", "renderer");
  protocol.handle(APP_SCHEME, (req) => {
    const url = new URL(req.url);
    let path = decodeURIComponent(url.pathname);
    if (path === "/" || path === "") path = "/index.html";
    const file = resolve(rendererDir, `.${path}`);
    if (!file.startsWith(rendererDir + sep) && file !== rendererDir) return new Response("forbidden", { status: 403 });
    return net.fetch(pathToFileURL(file).toString());
  });
  protocol.handle(ART_SCHEME, async (req) => {
    const url = new URL(req.url);
    if (url.host !== ART_HOST) return new Response("forbidden", { status: 403 });
    const file = await artwork.resolve(url.pathname.replace(/^\/+/, ""));
    if (!file) return new Response("not found", { status: 404 });
    const res = await net.fetch(pathToFileURL(file).toString());
    // Any origin may read it: a token only exists once main handed it to one of our windows.
    const headers = new Headers(res.headers);
    headers.set("Cache-Control", "max-age=3600");
    headers.set("Access-Control-Allow-Origin", "*");
    return new Response(res.body, { status: res.status, headers });
  });
}

/** Strict CSP on every renderer response (dev server and app://). */
function installCsp(isDev: boolean, origin: () => string | undefined): void {
  const csp = [
    `default-src 'self'`,
    `script-src 'self'${isDev ? " 'unsafe-inline'" : ""}`,
    `style-src 'self' 'unsafe-inline'`,
    `img-src 'self' ${ART_SCHEME}: data: blob:`,
    `font-src 'self' data:`,
    `connect-src 'self'${isDev ? ` ${DEV_SERVER_URL} ws://localhost:5178` : ""}`,
    `worker-src 'self' blob:`,
    `object-src 'none'`,
    `base-uri 'none'`,
    `form-action 'none'`,
  ].join("; ");
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    const headers = { ...details.responseHeaders };
    if (details.resourceType === "mainFrame" || details.resourceType === "subFrame") {
      let policy = csp;
      const server = origin();
      if (server && details.resourceType === "mainFrame" && new URL(details.url).searchParams.get("window") === "main") {
        try {
          policy = csp.replace("connect-src 'self'", `connect-src 'self' ${errataOrigin(server)}`);
        } catch { /* Ignore invalid preferences. */ }
      }
      headers["Content-Security-Policy"] = [policy];
    }
    callback({ responseHeaders: headers });
  });
  session.defaultSession.setPermissionRequestHandler((_wc, _permission, cb) => cb(false));
  app.on("web-contents-created", (_e, contents) => {
    contents.on("will-attach-webview", (e) => e.preventDefault());
    // The YouTube Music sign-in window replaces this with its own (Google's pages only).
    contents.setWindowOpenHandler(() => ({ action: "deny" }));
    // No app window (main, mini, anchor, the hidden JS host) ever navigates away from where it
    // was loaded. The sign-in window has its own rule: Google's sign-in redirects must go ahead.
    contents.on("will-navigate", (e) => {
      if (!isSignInContents(contents)) e.preventDefault();
    });
  });
}
