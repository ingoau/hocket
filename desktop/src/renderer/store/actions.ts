// Executes an action id against a target. Ids are the registry's canonical
// ids (aliases are normalised first). Actions that need UI — a dialog, a
// navigation, a window — run here; everything else goes to the core through
// Command.RunAction so the registry stays the single source of truth.
import type { ActionTarget, MenuScreen } from "@core/api";
import { NAV_VIEWS, canonicalActionId } from "@shared/keymap";
import { SK } from "@shared/settings-keys";
import { t } from "@shared/strings";
import { bridge } from "../core/bridge";
import { isNarrow, showSideView, toggleSideView, useApp, type DialogState, type ViewName } from "./app";
import { settingValue } from "./reducer";
import { explicitIds } from "./selection";
import { entryByKey } from "../lib/queue-view";
import { refOf } from "../lib/track-ref";
import { playlistNamer } from "../lib/playlist-names";
import type { TrackRef } from "@core/api";

export interface ActionContext {
  /** Where an item menu opens (the player, an album or artist page, an editable playlist); a list otherwise. */
  screen?: MenuScreen;
  playlistId?: string;
  /** Row indices for PlaylistRemove. */
  indices?: number[];
  savedQueueId?: string;
  /** New playlist from inside a playlist folder (its path): the playlist goes in it. */
  folder?: string[];
  /** The button that ran it, for surfaces that open beside it (the playlist picker). */
  anchor?: HTMLElement;
}

/** Ids the renderer executes itself (they need UI); everything else is RunAction. */
const RENDERER_HANDLED = new Set([
  "openCommandPalette", "findInList", "toggleQueuePanel", "toggleLyrics", "toggleFullscreen", "toggleMiniPlayer",
  "navigateRecent", "ui.back", "ui.forward", "ui.toggleSidebar", "ui.escape", "selectAll", "remove", "handoff", "sleepTimer", "copyDiagnostics",
  "goToAlbum", "goToArtist", "ui.info", "addToPlaylist", "removeFromPlaylist",
  "deletePlaylist", "unpin", "saveQueueAsPlaylist", "ui.errata", "ui.developerDiagnostics", "openStash",
  "newPlaylist", "editPlaylist", "changePlaylistCover", "moveToFolder", "sortPlaylist",
]);

export async function executeAction(rawId: string, given: ActionTarget = { type: "none" }, ctx: ActionContext = {}): Promise<void> {
  let target = given;
  const actionId = canonicalActionId(rawId);
  const app = useApp.getState();
  const b = bridge();
  const view = NAV_VIEWS[actionId];
  if (view) {
    app.navigate({ view: view as ViewName });
    return;
  }
  if (!RENDERER_HANDLED.has(actionId)) {
    // List rows by query go as they are: the core resolves them.
    app.runAction(actionId, target);
    return;
  }
  // What the renderer does itself needs the items: list rows by query, resolved by the core.
  if (target.type === "rows") target = await resolveTarget(target);
  switch (actionId) {
    case "openCommandPalette":
      app.setPaletteOpen(!app.paletteOpen);
      return;
    case "openStash":
      app.setStashOpen(!app.stashOpen);
      return;
    case "findInList": {
      // On Settings, Find searches the settings; everywhere else, the library.
      const settingsSearch = app.route.view === "settings" ? document.querySelector<HTMLInputElement>('[data-testid="settings-search"]') : null;
      if (settingsSearch) { settingsSearch.focus(); settingsSearch.select(); return; }
      app.focusSearch();
      return;
    }
    case "toggleQueuePanel":
      // In the fullscreen player Q and L switch its stage instead of the hidden side panel.
      if (app.fullscreen) {
        app.setNowPlayingMode(app.nowPlayingMode === "queue" ? "art" : "queue");
        return;
      }
      toggleSideView("queue");
      return;
    case "toggleLyrics":
      if (app.fullscreen) {
        app.setNowPlayingMode(app.nowPlayingMode === "lyrics" ? "art" : "lyrics");
        return;
      }
      toggleSideView("lyrics");
      return;
    case "toggleFullscreen":
      app.setFullscreen(!app.fullscreen);
      return;
    case "toggleMiniPlayer":
      b.window.openMiniPlayer();
      return;
    case "navigateRecent":
      showSideView("recent");
      return;
    case "ui.back":
      app.back();
      return;
    case "ui.forward":
      app.forward();
      return;
    case "ui.toggleSidebar":
      // A narrow window is always a rail: nothing to toggle (and nothing to flip behind it).
      if (isNarrow()) return;
      app.setPanels({ sidebarCollapsed: !app.panels.sidebarCollapsed });
      return;
    case "ui.escape":
      if (app.contextMenu) app.closeContextMenu();
      else if (app.dialog) app.closeDialog();
      else if (app.paletteOpen) app.setPaletteOpen(false);
      else if (app.stashOpen) app.setStashOpen(false);
      else if (app.fullscreen) app.setFullscreen(false);
      else if (app.drawerOpen && isNarrow()) app.setDrawerOpen(false);
      else app.clearSelection();
      return;
    case "selectAll":
    case "remove":
      // Handled by the focused list (it knows the count / the containing list).
      return;
    case "handoff":
      b.dispatch({ type: "openHandoffPicker" });
      app.openDialog({ kind: "connect" });
      return;
    case "sleepTimer":
      app.openDialog({ kind: "sleepTimer" });
      return;
    case "ui.errata":
      if (localStorage.getItem("errata.enabled") === "1") {
        if (!app.prefs.errataOrigin) app.navigate({ view: "developer" });
        else app.openDialog({ kind: "errata", screen: app.fullscreen ? "player" : app.route.view, at: Date.now() });
      }
      return;
    case "ui.developerDiagnostics":
      // The shortcut is developer mode's; the page itself is always in Settings → Advanced.
      if (settingValue<boolean>(app, SK.developerMode, false)) app.navigate({ view: "developer" });
      return;
    case "copyDiagnostics": {
      const r = await b.query({ type: "diagnostics" });
      if (r.type === "text") b.clipboard.writeText(r.data);
      return;
    }
    case "goToAlbum": {
      const id = target.type === "none" ? app.nowPlaying?.track.albumId : await firstTrackField(target, "albumId");
      if (id) app.navigate({ view: "album", id });
      return;
    }
    case "goToArtist": {
      if (target.type === "none") {
        if (app.nowPlaying?.track.artistId) app.navigate({ view: "artist", id: app.nowPlaying.track.artistId });
        return;
      }
      if (target.type === "albums" && target.data.ids[0]) {
        const r = await b.query({ type: "album", data: { id: target.data.ids[0] } });
        if (r.type === "albumDetail" && r.data?.artistId) app.navigate({ view: "artist", id: r.data.artistId });
        return;
      }
      const id = await firstTrackField(target, "artistId");
      if (id) app.navigate({ view: "artist", id });
      return;
    }
    case "ui.info": {
      if (target.type === "albums") {
        if (target.data.ids[0]) app.openDialog({ kind: "albumInfo", albumId: target.data.ids[0] });
        return;
      }
      const refs = await resolveTrackRefs(target);
      if (refs[0]) app.openDialog({ kind: "trackInfo", track: refs[0] });
      return;
    }
    case "addToPlaylist": {
      // The + again closes the picker it opened.
      if (ctx.anchor && app.playlistPicker) {
        app.closePlaylistPicker();
        return;
      }
      const refs = target.type === "none" && app.nowPlaying ? [refOf(app.nowPlaying.track)] : await resolveTrackRefs(target);
      if (refs.length) app.openPlaylistPicker({ tracks: refs, anchor: pickerAnchor(ctx.anchor) });
      return;
    }
    case "newPlaylist": {
      const tracks = await resolveTrackRefs(target);
      if (!app.account) return;
      app.openDialog({ kind: "newPlaylist", tracks, folder: ctx.folder?.length ? ctx.folder : undefined });
      return;
    }
    case "editPlaylist":
    case "changePlaylistCover":
    case "sortPlaylist": {
      const id = target.type === "playlists" ? target.data.ids[0] : ctx.playlistId;
      if (!id) return;
      app.openDialog(actionId === "editPlaylist" ? { kind: "editPlaylist", playlistId: id } : actionId === "sortPlaylist" ? { kind: "sortPlaylist", playlistId: id } : { kind: "playlistCover", playlistId: id });
      return;
    }
    case "moveToFolder": {
      if (target.type !== "playlists" || !target.data.ids.length) return;
      app.openDialog({ kind: "moveToFolder", playlistIds: target.data.ids });
      return;
    }
    case "removeFromPlaylist": {
      if (!ctx.playlistId || !ctx.indices?.length) return;
      b.dispatch({ type: "playlistRemove", data: { playlist_id: ctx.playlistId, indices: ctx.indices } });
      return;
    }
    case "deletePlaylist": {
      if (target.type !== "playlists" || !target.data.ids.length) return;
      // One confirm for the whole selection (a dialog per id would replace
      // the previous one and only the last playlist would be deleted).
      const names: string[] = [];
      const namer = playlistNamer();
      for (const id of target.data.ids) {
        const r = await b.query({ type: "playlist", data: { id } });
        names.push(r.type === "playlistDetail" && r.data ? namer.name(r.data.name) : id);
      }
      app.openDialog(deletePlaylistsDialog(target.data.ids, names, (id) => b.dispatch({ type: "deletePlaylist", data: { playlist_id: id } })));
      return;
    }
    case "unpin": {
      // One confirm for everything selected; the core's unpin then removes each one's download.
      const n = target.type === "albums" || target.type === "playlists" || target.type === "artists" ? target.data.ids.length : target.type === "tracks" ? target.data.tracks.length : 0;
      if (!n) return;
      const name = n === 1 ? await itemName(target) : "";
      const message = n === 1 ? t("dialog.deleteDownload", { name }) : t("dialog.deleteDownloads", { n });
      const what = target;
      app.openDialog({ kind: "confirm", title: t("action.removeDownload"), message, confirmLabel: t("dialog.delete"), destructive: true, onConfirm: () => useApp.getState().runAction("unpin", what) });
      return;
    }
    case "saveQueueAsPlaylist": {
      const sq = ctx.savedQueueId ?? (target.type === "savedQueue" ? target.data.id : undefined);
      app.openDialog({ kind: "prompt", title: t("dialog.saveQueueAsPlaylist"), label: t("dialog.playlistName"), onConfirm: (name) => b.dispatch({ type: "saveQueueAsPlaylist", data: { saved_queue_id: sq, name } }) });
      return;
    }
    default:
      console.warn("[actions] unhandled ui action", actionId);
  }
}

/** The single confirm dialog for deleting `ids` (named `names`); confirming deletes every one. */
export function deletePlaylistsDialog(ids: string[], names: string[], deleteOne: (id: string) => void): Extract<DialogState, { kind: "confirm" }> {
  const message = ids.length === 1 ? t("dialog.deletePlaylist", { name: names[0] ?? ids[0] ?? "" }) : t("dialog.deletePlaylists", { n: ids.length, names: names.map((n) => `“${n}”`).join(", ") });
  return { kind: "confirm", title: t("action.deletePlaylist"), message, confirmLabel: t("dialog.delete"), destructive: true, onConfirm: () => ids.forEach(deleteOne) };
}

/** The songs a target stands for (an album's, a playlist's, the queue items'), by id. */
export async function resolveTrackIds(target: ActionTarget): Promise<string[]> {
  return (await resolveTrackRefs(target)).map((r) => r.id);
}

/** The concrete target list rows by query stand for (songs, albums or artists, in list order); any other target as it is. */
export async function resolveTarget(target: ActionTarget): Promise<ActionTarget> {
  if (target.type !== "rows") return target;
  const r = await bridge().query({ type: "resolveTarget", data: { target } });
  return r.type === "target" ? r.data : { type: "none" };
}

/** A one-item target's name for a dialog: the song's, album's or playlist's title (its id when unknown). */
async function itemName(target: ActionTarget): Promise<string> {
  const b = bridge();
  try {
    if (target.type === "tracks" && target.data.tracks[0]) {
      const r = await b.query({ type: "track", data: { track: target.data.tracks[0] } });
      return (r.type === "trackDetail" && r.data?.title) || target.data.tracks[0].id;
    }
    if (target.type === "albums" && target.data.ids[0]) {
      const r = await b.query({ type: "album", data: { id: target.data.ids[0] } });
      return (r.type === "albumDetail" && r.data?.name) || target.data.ids[0];
    }
    if (target.type === "playlists" && target.data.ids[0]) {
      const r = await b.query({ type: "playlist", data: { id: target.data.ids[0] } });
      return r.type === "playlistDetail" && r.data ? playlistNamer().name(r.data.name) : target.data.ids[0];
    }
  } catch {
    // The id below.
  }
  return target.type === "tracks" ? (target.data.tracks[0]?.id ?? "") : target.type === "albums" || target.type === "playlists" ? (target.data.ids[0] ?? "") : "";
}

/** The songs a target stands for (an album's, a playlist's, the queue items', list rows'). */
export async function resolveTrackRefs(target: ActionTarget): Promise<TrackRef[]> {
  const b = bridge();
  switch (target.type) {
    case "rows":
      return resolveTrackRefs(await resolveTarget(target));
    case "tracks":
      return target.data.tracks;
    case "albums": {
      const out: TrackRef[] = [];
      for (const id of target.data.ids) out.push(...(await albumTrackRefs(id)));
      return out;
    }
    case "artists": {
      // As the core resolves an artist: its albums oldest first, each in track order.
      const out: TrackRef[] = [];
      for (const id of target.data.ids) {
        const r = await b.query({ type: "albums", data: { server_id: "", artist_id: id, genre: undefined, sort: "year", descending: false, page: { offset: 0, limit: 10_000 } } });
        if (r.type !== "albums") continue;
        for (const a of r.data.items) out.push(...(await albumTrackRefs(a.id)));
      }
      return out;
    }
    case "playlists": {
      const out: TrackRef[] = [];
      for (const id of target.data.ids) {
        const r = await b.query({ type: "playlistTracks", data: { id, page: { offset: 0, limit: 10_000 } } });
        if (r.type === "tracks") out.push(...r.data.items.map(refOf));
      }
      return out;
    }
    case "queueItems": {
      const q = useApp.getState().queue;
      return target.data.keys.map((k) => entryByKey(q, k)?.item.track).filter((x): x is TrackRef => !!x);
    }
    default:
      return [];
  }
}

/**
 * An album's songs. An album that can't be fetched (a catalogue album the
 * service didn't answer for) contributes nothing, so the other albums of a
 * multi-album action still go through.
 */
async function albumTrackRefs(id: string): Promise<TrackRef[]> {
  try {
    const r = await bridge().query({ type: "albumTracks", data: { id } });
    return r.type === "trackList" ? r.data.map(refOf) : [];
  } catch (e) {
    console.warn("[actions] album tracks", id, e);
    return [];
  }
}

async function firstTrackField(target: ActionTarget, field: "albumId" | "artistId"): Promise<string | undefined> {
  const refs = await resolveTrackRefs(target);
  if (!refs[0]) return undefined;
  const r = await bridge().query({ type: "track", data: { track: refs[0] } });
  return r.type === "trackDetail" ? r.data?.[field] : undefined;
}

/** Build the ActionTarget for the current selection in a list of tracks. */
export function selectionTarget(kind: "albums" | "artists" | "playlists", fallbackId?: string): ActionTarget | undefined {
  const sel = useApp.getState().selection;
  const ids = explicitIds(sel);
  if (ids && ids.length) return { type: kind, data: { ids } } as ActionTarget;
  if (fallbackId) return { type: kind, data: { ids: [fallbackId] } } as ActionTarget;
  return undefined;
}

/**
 * Where the playlist picker opens: beside the button that ran it, else the focused item (a shortcut
 * on a row), else the player bar's own +, else the middle of the window.
 */
function pickerAnchor(el?: HTMLElement) {
  const focused = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
  const from = [el, focused, document.querySelector<HTMLElement>('[data-testid="bar-add"]')].find((e) => e?.isConnected && e.getClientRects().length);
  if (from) {
    const r = from.getBoundingClientRect();
    return { left: r.left, right: r.right, top: r.top, bottom: r.bottom };
  }
  const x = window.innerWidth / 2;
  const y = window.innerHeight / 3;
  return { left: x, right: x, top: y, bottom: y };
}
