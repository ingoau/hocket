// Preload: installs the typed `window.hocket` bridge. contextIsolation is on,
// sandbox is on, nothing from Node reaches the page.
import { contextBridge, ipcRenderer } from "electron";
import type { ArtworkLayout, ArtworkLayoutRequest, Command, Event, Query, QueryResult } from "@core/api";
import type { RoomDiagnosticsStatus } from "@core/api";
import type { AppMeta, AppPrefs, CredentialStorage, DiagnosticsOptions, LoginProblem, DiagnosticsSummary, HapticPattern, HocketBridge, OpenDialogRequest, OpenedTextFile, PickedRecording, ReportSendRequest, SaveDialogRequest, ScrollPhase, ShareImageAction, ShareImageResult, StagedScreenshot, UndecodedImage, ThemeChoice, WindowControl, WindowState, YtmSignInResult } from "@shared/bridge-types";
import { IPC } from "@shared/bridge-types";

function subscribe<T>(channel: string, listener: (payload: T) => void): () => void {
  const handler = (_e: Electron.IpcRendererEvent, payload: T) => listener(payload);
  ipcRenderer.on(channel, handler);
  return () => ipcRenderer.removeListener(channel, handler);
}

const bridge: HocketBridge = {
  prefs: {
    get: () => ipcRenderer.invoke(IPC.prefsGet) as Promise<AppPrefs>,
    set: (patch: Partial<AppPrefs>) => ipcRenderer.invoke(IPC.prefsSet, patch) as Promise<AppPrefs>,
  },
  dispatch(command: Command) {
    ipcRenderer.send(IPC.dispatch, command);
  },
  query(query: Query): Promise<QueryResult> {
    return ipcRenderer.invoke(IPC.query, query) as Promise<QueryResult>;
  },
  onEvent(listener: (event: Event) => void) {
    return subscribe<Event>(IPC.event, listener);
  },
  meta(): Promise<AppMeta> {
    return ipcRenderer.invoke(IPC.meta) as Promise<AppMeta>;
  },
  credentialStorage(): Promise<CredentialStorage> {
    return ipcRenderer.invoke(IPC.credentialStorage) as Promise<CredentialStorage>;
  },
  login: {
    problem: () => ipcRenderer.invoke(IPC.loginProblem) as Promise<LoginProblem | undefined>,
    onProblem: (listener) => subscribe<LoginProblem | undefined>(IPC.loginProblemChanged, listener),
  },
  window: {
    minimize: () => ipcRenderer.send(IPC.windowControl, "minimize" satisfies WindowControl),
    maximize: () => ipcRenderer.send(IPC.windowControl, "maximize" satisfies WindowControl),
    unmaximize: () => ipcRenderer.send(IPC.windowControl, "unmaximize" satisfies WindowControl),
    close: () => ipcRenderer.send(IPC.windowControl, "close" satisfies WindowControl),
    setAlwaysOnTop: (flag: boolean) => ipcRenderer.send(IPC.windowControl, { alwaysOnTop: flag } satisfies WindowControl),
    openFullscreen: (flag: boolean) => ipcRenderer.send(IPC.windowControl, { fullscreen: flag } satisfies WindowControl),
    openMiniPlayer: () => ipcRenderer.send(IPC.windowControl, "openMiniPlayer" satisfies WindowControl),
    closeMiniPlayer: () => ipcRenderer.send(IPC.windowControl, "closeMiniPlayer" satisfies WindowControl),
    showMain: () => ipcRenderer.send(IPC.windowControl, "showMain" satisfies WindowControl),
    setTheme: (theme: ThemeChoice) => ipcRenderer.send(IPC.windowControl, { theme } satisfies WindowControl),
    setPlayerOpen: (open: boolean) => ipcRenderer.send(IPC.windowControl, { playerOpen: open } satisfies WindowControl),
    getState: () => ipcRenderer.invoke(IPC.windowState) as Promise<WindowState>,
    onState: (listener) => subscribe<WindowState>(IPC.windowStateChanged, listener),
    reportVisibility: (visible: boolean) => ipcRenderer.send(IPC.visibility, visible),
    reportNetwork: (online: boolean) => ipcRenderer.send(IPC.network, online),
  },
  shell: {
    showItemInFolder: (path: string) => ipcRenderer.send(IPC.shellShowItem, path),
    openExternal: (url: string) => ipcRenderer.send(IPC.shellOpenExternal, url),
  },
  dialog: {
    save: (req: SaveDialogRequest) => ipcRenderer.invoke(IPC.dialogSave, req) as Promise<string | undefined>,
    saveText: (req: SaveDialogRequest & { text: string }) => ipcRenderer.invoke(IPC.dialogSaveText, req) as Promise<string | undefined>,
    openText: (req: OpenDialogRequest) => ipcRenderer.invoke(IPC.dialogOpenText, req) as Promise<OpenedTextFile | undefined>,
    openImage: (req: OpenDialogRequest) => ipcRenderer.invoke(IPC.dialogOpenImage, req) as Promise<string | undefined>,
  },
  ytm: {
    signIn: () => ipcRenderer.invoke(IPC.ytmSignIn) as Promise<YtmSignInResult>,
  },
  config: {
    export: (document: string) => ipcRenderer.invoke(IPC.configExport, document) as Promise<string | undefined>,
    import: () => ipcRenderer.invoke(IPC.configImport) as Promise<boolean>,
  },
  clipboard: {
    writeText: (text: string) => ipcRenderer.send(IPC.clipboardWrite, text),
  },
  shareAudio: (trackId: string) => ipcRenderer.invoke(IPC.shareAudio, trackId) as Promise<"shared" | "saved" | "cancelled" | "failed">,
  shareImage: (png: Uint8Array, name: string, action: ShareImageAction) => ipcRenderer.invoke(IPC.shareImage, png, name, action) as Promise<ShareImageResult>,
  diagnostics: {
    summary: () => ipcRenderer.invoke(IPC.diagnosticsSummary) as Promise<DiagnosticsSummary>,
    collect: (options?: { force?: boolean }) => ipcRenderer.invoke(IPC.diagnosticsCollect, options) as Promise<RoomDiagnosticsStatus | undefined>,
    save: (options?: DiagnosticsOptions) => ipcRenderer.invoke(IPC.diagnosticsSave, options) as Promise<string | undefined>,
    copy: (options?: DiagnosticsOptions) => ipcRenderer.invoke(IPC.diagnosticsCopy, options) as Promise<void>,
    reveal: (options?: DiagnosticsOptions) => ipcRenderer.invoke(IPC.diagnosticsReveal, options) as Promise<string | undefined>,
    share: (options?: DiagnosticsOptions) => ipcRenderer.invoke(IPC.diagnosticsShare, options) as Promise<boolean>,
  },
  report: {
    pickScreenshots: (room: number) => ipcRenderer.invoke(IPC.reportPickScreenshots, room) as Promise<(StagedScreenshot | UndecodedImage)[]>,
    pasteScreenshot: () => ipcRenderer.invoke(IPC.reportPasteScreenshot) as Promise<StagedScreenshot | undefined>,
    stageImage: (bytes: Uint8Array, name: string) => ipcRenderer.invoke(IPC.reportStageImage, bytes, name) as Promise<StagedScreenshot | undefined>,
    pickRecording: () => ipcRenderer.invoke(IPC.reportPickRecording) as Promise<PickedRecording | undefined>,
    discard: (ids: string[]) => ipcRenderer.invoke(IPC.reportDiscard, ids) as Promise<void>,
    send: (request: ReportSendRequest) => ipcRenderer.invoke(IPC.reportSend, request) as Promise<boolean>,
  },
  onDeepLink: (listener) => subscribe<string>(IPC.deepLink, listener),
  onUiAction: (listener) => subscribe<string>(IPC.uiAction, listener),
  artworkLayout: (rgba: Uint8Array, width: number, height: number, request: ArtworkLayoutRequest) =>
    ipcRenderer.invoke(IPC.artworkLayout, rgba, width, height, request) as Promise<ArtworkLayout | undefined>,
  gestures: {
    hapticsAvailable: () => ipcRenderer.invoke(IPC.hapticsAvailable) as Promise<boolean>,
    haptic: (pattern: HapticPattern) => ipcRenderer.send(IPC.haptic, pattern),
    actuatorAvailable: () => ipcRenderer.invoke(IPC.actuatorAvailable) as Promise<boolean>,
    actuate: (actuation: number, arg1: number, arg2: number) => ipcRenderer.send(IPC.actuate, actuation, arg1, arg2),
    onScrollPhase: (listener) => subscribe<ScrollPhase>(IPC.scrollPhase, listener),
  },
};

contextBridge.exposeInMainWorld("hocket", bridge);
