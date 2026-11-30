// Main window shell: server setup as the entire first screen, otherwise the
// sidebar / content / right panel / player bar layout.
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import type { Command } from "@core/api";
import { parseDeepLink, type CoordinatorJoinLink } from "@shared/deep-link";
import { t } from "@shared/strings";
import { showToast } from "./lib/ui-toast";
import { SIDEBAR_RAIL, useApp, useOfflineReason } from "./store/app";
import { SK } from "@shared/settings-keys";
import { useGlobalKeyboard } from "./store/keyboard";
import { bridge } from "./core/bridge";
import { Sidebar } from "./components/Sidebar";
import { EditPinsPanel } from "./components/EditPinsPanel";
import { BareTitleBar, TopBar } from "./components/TopBar";
import { PlayerBar } from "./components/PlayerBar";
import { NowPlayingSidebar } from "./components/NowPlayingSidebar";
import { PlaylistPicker } from "./components/PlaylistPicker";
import { ContextMenu } from "./components/ContextMenu";
import { CommandPalette } from "./components/CommandPalette";
import { Toasts } from "./components/Toasts";
import { Dialogs } from "./components/Dialogs";
import { Router } from "./views/Router";
import { Setup, useSetupSummary } from "./views/Setup";
import { executeAction } from "./store/actions";
import { nowPlayingAnnouncement } from "./lib/a11y";
import { NARROW, useMediaQuery } from "./lib/media";
import { Icon } from "./components/Icon";
import { isOfflineNotice, noticeText } from "./lib/notice";
import { useQueueDropReveal } from "./lib/queue-drag";
import { useTheme } from "./lib/theme";
import { handOnFocus } from "./lib/focus";
import { loadAmll } from "./lib/amll";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { ReportUploadBar } from "./components/ReportUploadBar";
import { LoginBanner } from "./components/SignInAgain";
import { PageSwipe } from "./components/PageSwipe";
import { useHeadphoneWatch } from "./lib/headphone-watch";

// One retry: React.lazy keeps a failed import for good, which would leave fullscreen broken.
const loadFullscreen = () => import("./views/FullscreenPlayer").then((m) => ({ default: m.FullscreenPlayer }));
const FullscreenPlayer = lazy(() => loadFullscreen().catch(loadFullscreen));

export function App() {
  const ready = useApp((s) => s.ready);
  const main = useRef<HTMLElement>(null);
  // The core probes before installing: ServersChanged only arrives once a server is real.
  const hasServer = useApp((s) => !!s.account);
  const setupSummary = useSetupSummary();
  const coreKind = useApp((s) => s.meta?.coreKind);
  const panels = useApp((s) => s.panels);
  const queueDropReveal = useApp((s) => s.queueDropReveal);
  // A modal (dialog, palette, fullscreen player) makes the rest of the window inert:
  // no focus, no pointer, hidden from assistive tech.
  const fullscreen = useApp((s) => s.fullscreen);
  // A palette stepped aside for a drag out of it (paletteHidden) leaves the window live for the drop.
  const modal = useApp((s) => !!s.dialog || (s.paletteOpen && !s.paletteHidden) || s.fullscreen);
  const narrow = useMediaQuery(NARROW);
  const loadedFs = useFullscreenChunk(ready, fullscreen);
  useLyricPlayerPreload();
  useHeadphoneWatch();
  // The fullscreen player makes the rest of the window inert: if it fails it closes (the
  // window works again) and the next open starts afresh.
  const [fsFailures, setFsFailures] = useState(0);
  const onFullscreenError = () => {
    setFsFailures((n) => n + 1);
    useApp.getState().setFullscreen(false);
  };
  useTheme();
  useWindowChrome(fullscreen);
  useGlobalKeyboard(true);
  useDeepLinks();
  useQueueDropReveal();
  // A coordinator join link that arrived before sign-in (a cold start from the link): asked about
  // once this device is set up and the dialogs show.
  const pendingJoin = useApp((s) => s.pendingCoordinatorJoin);
  useEffect(() => {
    if (!ready || !hasServer || setupSummary || !pendingJoin) return;
    useApp.getState().setPendingCoordinatorJoin(undefined);
    confirmCoordinatorJoin(pendingJoin);
  }, [ready, hasServer, setupSummary, pendingJoin]);

  if (!ready) return <div className="setup-shell"><BareTitleBar /><div className="setup" role="main"><div className="muted" role="status">{t("app.loading")}</div></div></div>;
  if (!hasServer || setupSummary) return <Setup />;
  const skip = (e: React.MouseEvent) => {
    e.preventDefault();
    document.getElementById("main")?.focus();
  };
  return (
    <div className={`app ${narrow ? "narrow" : ""} ${fullscreen ? "player-open" : ""}`} data-testid="app">
      <header className="app-header" inert={modal}>
        <a href="#main" className="skip-link" onClick={skip} data-testid="skip-link">{t("a11y.skipToContent")}</a>
        {coreKind === "fake" ? <div className="dev-banner" data-testid="dev-banner">{t("app.devBanner")}</div> : null}
        <OfflineBanner />
        <LoginBanner />
        <ReportUploadBar />
        <TopBar />
      </header>
        <div className="app-body" inert={modal} style={{ "--sidebar-w": `${panels.sidebarCollapsed ? SIDEBAR_RAIL : panels.sidebarWidth}px`, "--right-w": (panels.rightOpen || queueDropReveal) && !narrow ? `${panels.rightWidth}px` : "0px" } as CSSProperties} data-testid="app-body">
        <Sidebar />
        <main ref={main} className="content" id="main" tabIndex={-1} data-testid="content">
          <PageSwipe target={main} />
          {/* Edit pins opens at the content's leading edge, beside the sidebar it edits. */}
          <EditPinsPanel />
          <Router />
        </main>
        <ErrorBoundary name="side panel"><NowPlayingSidebar /></ErrorBoundary>
      </div>
      <PlayerBar inert={modal} />
      <NowPlayingAnnouncer />
      {/* Covers the whole window (sidebar, panels and player bar included). Kept mounted after first open so the close fade still runs. */}
      {loadedFs ? <ErrorBoundary key={fsFailures} name="fullscreen player" fallback={null} onError={onFullscreenError}><Suspense fallback={null}><FullscreenPlayer /></Suspense></ErrorBoundary> : null}
      <ContextMenu />
      <PlaylistPicker />
      <CommandPalette />
      <Dialogs />
      <Toasts />
    </div>
  );
}

/**
 * The window chrome around the app: the platform on the root (Windows keeps the fullscreen player's
 * buttons clear of its caption buttons), and main told when the fullscreen player covers the window.
 */
function useWindowChrome(playerOpen: boolean): void {
  const platform = useApp((s) => s.meta?.platform);
  useEffect(() => {
    if (platform) document.documentElement.dataset.platform = platform;
  }, [platform]);
  useEffect(() => {
    bridge().window.setPlayerOpen(playerOpen);
  }, [playerOpen]);
}

/**
 * Offline: the core skips what isn't downloaded or fully cached and says so
 * with a PlayerNotice; show it (or why it's offline: offline mode, or no
 * connection) with the way to the list of what plays, and in offline mode the
 * way out. The live region stays mounted so a new notice is announced.
 */
function OfflineBanner() {
  const reason = useOfflineReason();
  const notice = useApp((s) => (isOfflineNotice(s.playerNotice) ? noticeText(s.playerNotice) : undefined));
  const navigate = useApp((s) => s.navigate);
  const setSetting = useApp((s) => s.setSetting);
  const show = !!reason || !!notice;
  return (
    <div role="status" className="offline-live" data-testid="offline-live">
      {show ? (
        <div className="offline-banner" data-testid="offline-banner" data-reason={reason}>
          <Icon name="offline" size={12} />
          <span data-testid="offline-banner-text">{notice ?? t(reason === "offlineMode" ? "misc.offlineMode" : "misc.noConnection")}</span>
          <button type="button" className="link-button" onClick={() => navigate({ view: "downloads", param: "offline" })} data-testid="offline-banner-show">{t("misc.offlineShow")}</button>
          {reason === "offlineMode" ? <button type="button" className="link-button" onClick={() => setSetting(SK.networkOfflineMode, false)} data-testid="offline-mode-off">{t("misc.offlineModeOff")}</button> : null}
        </div>
      ) : null}
    </div>
  );
}

/**
 * A polite live region that announces the track when it changes, and nothing
 * else (never position ticks, lyrics lines or buffering).
 */
function NowPlayingAnnouncer() {
  const id = useApp((s) => s.nowPlaying?.track.id);
  const title = useApp((s) => s.nowPlaying?.track.title);
  const artist = useApp((s) => s.nowPlaying?.track.artist);
  const [text, setText] = useState("");
  // What was already playing when the window opened is not a change: stay quiet.
  const last = useRef<string | undefined>(id);
  useEffect(() => {
    if (id === last.current) return;
    last.current = id;
    if (id) setText(nowPlayingAnnouncement(title, artist));
  }, [id, title, artist]);
  return <div className="sr-only" role="status" aria-live="polite" aria-atomic="true" data-testid="now-playing-announcer">{text}</div>;
}

/**
 * Whether to mount the lazily loaded fullscreen player: once the window is idle after startup
 * (so it is normally loaded before the first open), or at once when it opens first.
 */
function useFullscreenChunk(ready: boolean, fullscreen: boolean): boolean {
  const [load, setLoad] = useState(false);
  useEffect(() => {
    if (load || !ready) return;
    const id = requestIdleCallback(() => setLoad(true), { timeout: 5000 });
    return () => cancelIdleCallback(id);
  }, [ready, load]);
  // Opened before the chunk arrived: the shell turns inert (and drops focus) before the player
  // mounts, so hand it the opener now for the player to return focus to on close.
  useLayoutEffect(() => {
    if (!fullscreen || load) return;
    const a = document.activeElement;
    // From a menu, the menu has already handed its trigger on.
    if (a instanceof HTMLElement && a !== document.body && !a.closest("[role=menu]")) handOnFocus(a);
    setLoad(true);
  }, [fullscreen, load]);
  return load || fullscreen;
}

/** Synced lyrics have arrived for what is playing: load the lyric player when idle, ahead of a lyrics view. */
function useLyricPlayerPreload(): void {
  const synced = useApp((s) => !!s.lyrics?.lyrics && s.lyrics.lyrics.tier !== "unsynced");
  useEffect(() => {
    if (!synced) return;
    const id = requestIdleCallback(() => void loadAmll().catch(() => undefined), { timeout: 3000 });
    return () => cancelIdleCallback(id);
  }, [synced]);
}

/** A `hocket://track/<id>` link becomes a toast with a Play-next action when the id is one of the account's tracks. */
async function confirmDeepLinkTrack(id: string): Promise<void> {
  const b = bridge();
  // Where the account's track ids are valid (`ytm` for YouTube Music, not its account id).
  const source = useApp.getState().account?.source;
  if (!source) return;
  try {
    const r = await b.query({ type: "track", data: { track: { source, id } } });
    if (r.type !== "trackDetail" || !r.data || r.data.serverId !== source) return;
    const command: Command = { type: "playNext", data: { tracks: [{ source, id }] } };
    useApp.getState().applyEvent({ type: "toast", data: { toast: { id: `deeplink-${id}`, message: t("toast.deepLinkTrack", { title: r.data.title }), actionLabel: t("toast.deepLinkPlay"), actionCommand: JSON.stringify(command), durationMs: 8000 } } });
  } catch (err) {
    console.warn("deep link track lookup failed", err);
  }
}

/** A join link opened from outside: never switches coordinator without asking. */
function confirmCoordinatorJoin(link: CoordinatorJoinLink) {
  useApp.getState().openDialog({
    kind: "confirm",
    title: t("coordinator.joinTitle"),
    message: t("coordinator.joinBody", { url: link.url }),
    confirmLabel: t("coordinator.joinConfirm"),
    onConfirm: () => {
      // Saved only once the core says so: it refuses an address it can't use (ws:// off the local
      // network, say) with a toast of its own, and then the connection state never names it.
      const off = whenJoinApplied(link.url, () => showToast(t("coordinator.joinSaved")));
      bridge().dispatch({ type: "setCoordinatorJoin", data: { url: link.url, join_key: link.key } });
      window.setTimeout(off, JOIN_APPLY_WAIT_MS);
    },
  });
}

/** How long a join link's confirmation waits for the core's ConnectionChanged before it gives up. */
const JOIN_APPLY_WAIT_MS = 10_000;

/**
 * Calls `applied` once, when a ConnectionChanged after now names `url` (as the core trims it) with a
 * join key. Returns the unsubscribe.
 */
function whenJoinApplied(url: string, applied: () => void): () => void {
  const want = url.trim();
  const off = useApp.subscribe((s, prev) => {
    if (s.connection === prev.connection || s.connection.coordinatorUrl !== want || !s.connection.joinKey) return;
    off();
    applied();
  });
  return off;
}

function useDeepLinks() {
  const navigate = useApp((s) => s.navigate);
  useEffect(() => {
    const b = bridge();
    const offLink = b.onDeepLink((url) => {
      // Main already validated and canonicalised the link.
      const link = parseDeepLink(url);
      if (!link || link.kind === "open") return;
      if (link.kind === "coordinator") {
        if (!useApp.getState().account) return useApp.getState().setPendingCoordinatorJoin(link);
        confirmCoordinatorJoin(link);
        return;
      }
      if (link.kind === "track") {
        // Never mutate the queue on an external request: confirm with a
        // toast, and only for a track the current server knows.
        void confirmDeepLinkTrack(link.id);
        return;
      }
      navigate({ view: link.kind, id: link.id });
    });
    const offAction = b.onUiAction((id) => void executeAction(id));
    return () => { offLink(); offAction(); };
  }, [navigate]);
}
