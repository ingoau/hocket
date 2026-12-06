// The fake core's action registry. Mirrors what the real registry
// (crates/hocket-core/src/actions) exposes through Query.Actions: menus, the
// palette, media-session buttons and sidebar items are all generated from it.
// Ids prefixed `ui.` are executed by the renderer (they need a dialog, a
// navigation or a window), everything else by the core via RunAction.
import type { ActionDescriptor, ActionTarget } from "@core/api";

export type TargetKind = ActionTarget["type"];
export type Surface = "contextMenu" | "palette" | "sidebar" | "mediaSession" | "playerBar";

export interface RegistryEntry {
  id: string;
  label: string;
  icon: string;
  category: string;
  targets: TargetKind[];
  surfaces: Surface[];
  undoable?: boolean;
  destructive?: boolean;
  defaultShortcut?: string;
}

export const REGISTRY: RegistryEntry[] = [
  // Item actions
  { id: "play", label: "Play", icon: "play", category: "playback", targets: ["tracks", "albums", "artists", "playlists"], surfaces: ["contextMenu"] },
  { id: "playShuffled", label: "Shuffle play", icon: "shuffle", category: "playback", targets: ["tracks", "albums", "artists", "playlists"], surfaces: ["contextMenu"] },
  { id: "playNext", label: "Play next", icon: "playNext", category: "queue", targets: ["tracks", "albums", "artists", "playlists", "queueItems"], surfaces: ["contextMenu"], undoable: true },
  { id: "addToQueue", label: "Add to queue", icon: "queue_music", category: "queue", targets: ["tracks", "albums", "artists", "playlists", "queueItems"], surfaces: ["contextMenu"], undoable: true },
  { id: "playLater", label: "Play later", icon: "playLater", category: "queue", targets: ["tracks", "albums", "artists", "playlists", "queueItems"], surfaces: ["contextMenu"], undoable: true },
  { id: "preview", label: "Preview", icon: "headphones", category: "playback", targets: ["tracks", "queueItems"], surfaces: ["contextMenu"] },
  { id: "addToPlaylist", label: "Add to playlist…", icon: "playlistAdd", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true },
  { id: "stash", label: "Stash", icon: "stash", category: "queue", targets: ["none", "tracks", "albums", "artists", "playlists", "queueItems"], surfaces: ["contextMenu", "palette", "mediaSession"], defaultShortcut: "Mod+S" },
  { id: "openStash", label: "Open stash", icon: "stash", category: "view", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+Shift+S" },
  { id: "removeFromStash", label: "Remove from stash", icon: "remove", category: "queue", targets: ["tracks"], surfaces: ["palette"], undoable: true },
  { id: "clearStash", label: "Clear stash", icon: "clear_all", category: "queue", targets: ["none"], surfaces: ["palette"] },
  { id: "love", label: "Love", icon: "favorite", category: "library", targets: ["none", "tracks", "albums", "artists", "queueItems"], surfaces: ["contextMenu", "palette", "mediaSession"], undoable: true, defaultShortcut: "Mod+L" },
  { id: "unlove", label: "Unlove", icon: "heart_minus", category: "library", targets: ["none", "tracks", "albums", "artists", "queueItems"], surfaces: ["contextMenu", "palette"], undoable: true },
  { id: "rate5", label: "Rate 5 stars", icon: "star", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "5" },
  { id: "rate4", label: "Rate 4 stars", icon: "star", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "4" },
  { id: "rate3", label: "Rate 3 stars", icon: "star", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "3" },
  { id: "rate2", label: "Rate 2 stars", icon: "star", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "2" },
  { id: "rate1", label: "Rate 1 star", icon: "star", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "1" },
  { id: "rate0", label: "Clear rating", icon: "starOff", category: "library", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"], undoable: true, defaultShortcut: "0" },
  { id: "download", label: "Download", icon: "download", category: "offline", targets: ["tracks", "albums", "playlists"], surfaces: ["contextMenu"] },
  { id: "unpin", label: "Remove download", icon: "downloadOff", category: "offline", targets: ["tracks", "albums", "playlists"], surfaces: ["contextMenu"], destructive: true },
  { id: "goToAlbum", label: "Go to album", icon: "album", category: "navigate", targets: ["tracks", "queueItems"], surfaces: ["contextMenu"] },
  { id: "pinToLibrary", label: "Pin to Library", icon: "push_pin", category: "library", targets: ["tracks", "albums", "artists", "playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "unpinFromLibrary", label: "Unpin from Library", icon: "keep_off", category: "library", targets: ["tracks", "albums", "artists", "playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "goToArtist", label: "Go to artist", icon: "artist", category: "navigate", targets: ["tracks", "albums", "queueItems"], surfaces: ["contextMenu"] },
  { id: "ui.info", label: "Details", icon: "info", category: "navigate", targets: ["tracks"], surfaces: ["contextMenu"] },
  { id: "removeFromQueue", label: "Remove from queue", icon: "remove", category: "queue", targets: ["queueItems"], surfaces: ["contextMenu"], undoable: true },
  { id: "removeFromPlaylist", label: "Remove from playlist", icon: "remove", category: "library", targets: ["tracks"], surfaces: ["contextMenu"], undoable: true },
  { id: "deletePlaylist", label: "Delete playlist", icon: "trash", category: "library", targets: ["playlists"], surfaces: ["contextMenu"], destructive: true },
  { id: "editPlaylist", label: "Edit details", icon: "edit", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "changePlaylistCover", label: "Change cover", icon: "image", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "moveToFolder", label: "Move to folder", icon: "drive_file_move", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "sortPlaylist", label: "Sort playlist", icon: "sort", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "removePlaylistDuplicates", label: "Remove duplicates", icon: "filter_none", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"], undoable: true },
  { id: "duplicatePlaylist", label: "Duplicate playlist", icon: "content_copy", category: "library", targets: ["playlists"], surfaces: ["contextMenu", "palette"] },
  { id: "restoreSavedQueue", label: "Restore", icon: "restore", category: "queue", targets: ["savedQueue"], surfaces: ["contextMenu"], undoable: true },
  { id: "pinSavedQueue", label: "Pin", icon: "pin", category: "queue", targets: ["savedQueue"], surfaces: ["contextMenu"] },
  { id: "unpinSavedQueue", label: "Unpin", icon: "pinOff", category: "queue", targets: ["savedQueue"], surfaces: ["contextMenu"] },
  { id: "saveQueueAsPlaylist", label: "Save as playlist…", icon: "playlistAdd", category: "queue", targets: ["savedQueue"], surfaces: ["contextMenu"] },
  { id: "deleteSavedQueue", label: "Delete", icon: "trash", category: "queue", targets: ["savedQueue"], surfaces: ["contextMenu"], destructive: true },

  // Global actions (palette)
  { id: "togglePlay", label: "Play / pause", icon: "play_pause", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"], defaultShortcut: "Space" },
  { id: "next", label: "Next track", icon: "skip_next", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"], defaultShortcut: "Shift+ArrowRight" },
  { id: "previous", label: "Previous track", icon: "skip_previous", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"], defaultShortcut: "Shift+ArrowLeft" },
  { id: "seekBackward", label: "Seek back 10 s", icon: "rewind", category: "playback", targets: ["none"], surfaces: ["palette"], defaultShortcut: "ArrowLeft" },
  { id: "seekForward", label: "Seek forward 10 s", icon: "forward", category: "playback", targets: ["none"], surfaces: ["palette"], defaultShortcut: "ArrowRight" },
  { id: "shuffle", label: "Shuffle", icon: "shuffle", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"], undoable: true },
  { id: "repeat", label: "Repeat", icon: "repeat", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"] },
  { id: "autoplay", label: "Toggle autoplay", icon: "autoplay", category: "playback", targets: ["none"], surfaces: ["palette"] },
  { id: "volumeUp", label: "Volume up", icon: "volume", category: "playback", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+ArrowUp" },
  { id: "volumeDown", label: "Volume down", icon: "volume", category: "playback", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+ArrowDown" },
  { id: "resumeHere", label: "Resume here", icon: "resume", category: "connect", targets: ["none"], surfaces: ["palette"] },
  { id: "stop", label: "Stop", icon: "stop", category: "playback", targets: ["none"], surfaces: ["palette", "mediaSession"] },
  { id: "clearQueueGroup", label: "Clear next in queue", icon: "playlist_remove", category: "queue", targets: ["none"], surfaces: ["palette"], undoable: true },
  { id: "stashQueueGroup", label: "Stash next in queue", icon: "stash", category: "queue", targets: ["none"], surfaces: ["palette"], undoable: true },
  { id: "clearQueue", label: "Clear queue", icon: "trash", category: "queue", targets: ["none"], surfaces: ["palette"], undoable: true },
  { id: "undo", label: "Undo", icon: "undo", category: "edit", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+Z" },
  { id: "redo", label: "Redo", icon: "redo", category: "edit", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+Shift+Z" },
  { id: "openCommandPalette", label: "Command palette", icon: "command", category: "app", targets: ["none"], surfaces: [], defaultShortcut: "Mod+K" },
  { id: "findInList", label: "Search", icon: "search", category: "app", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+F" },
  { id: "toggleQueuePanel", label: "Toggle queue panel", icon: "queue", category: "view", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Q" },
  { id: "toggleLyrics", label: "Toggle lyrics panel", icon: "lyrics", category: "view", targets: ["none"], surfaces: ["palette"], defaultShortcut: "L" },
  { id: "toggleFullscreen", label: "Fullscreen player", icon: "fullscreen", category: "view", targets: ["none"], surfaces: ["palette"], defaultShortcut: "F" },
  { id: "toggleMiniPlayer", label: "Mini player", icon: "mini", category: "view", targets: ["none"], surfaces: ["palette"], defaultShortcut: "M" },
  { id: "handoff", label: "Play on…", icon: "devices", category: "connect", targets: ["none"], surfaces: ["palette"] },
  { id: "sleepTimer", label: "Sleep timer", icon: "sleep", category: "playback", targets: ["none"], surfaces: ["palette"] },
  { id: "navigateSettings", label: "Settings", icon: "settings", category: "app", targets: ["none"], surfaces: ["palette"], defaultShortcut: "Mod+," },
  { id: "ui.newFilter", label: "New filter", icon: "filterAdd", category: "library", targets: ["none"], surfaces: ["palette"] },
  { id: "newPlaylist", label: "New playlist", icon: "playlist_add", category: "library", targets: ["none"], surfaces: ["palette"] },
  { id: "copyDiagnostics", label: "Copy diagnostics", icon: "bug", category: "app", targets: ["none"], surfaces: ["palette"] },
  { id: "selectAll", label: "Select all", icon: "selectAll", category: "edit", targets: ["none"], surfaces: [], defaultShortcut: "Mod+A" },
  { id: "remove", label: "Remove from playlist or queue", icon: "remove", category: "edit", targets: ["none"], surfaces: [], defaultShortcut: "Delete" },
  { id: "ui.back", label: "Back", icon: "back", category: "view", targets: ["none"], surfaces: [], defaultShortcut: "Alt+ArrowLeft" },
  { id: "ui.forward", label: "Forward", icon: "forward", category: "view", targets: ["none"], surfaces: [], defaultShortcut: "Alt+ArrowRight" },
  { id: "ui.toggleSidebar", label: "Collapse or expand the sidebar", icon: "left_panel_close", category: "view", targets: ["none"], surfaces: [], defaultShortcut: "Mod+B" },
  { id: "ui.escape", label: "Close / clear selection", icon: "close", category: "app", targets: ["none"], surfaces: [], defaultShortcut: "Escape" },

  // Sidebar items (choose-and-order)
  { id: "navigateHome", label: "Home", icon: "home", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateLibrary", label: "Library", icon: "library", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateAlbums", label: "Albums", icon: "album", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateArtists", label: "Artists", icon: "artist", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigatePlaylists", label: "Playlists", icon: "playlist", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateTracks", label: "Songs", icon: "song", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateGenres", label: "Genres", icon: "genre", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateDownloads", label: "Downloads", icon: "download", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateFilters", label: "Filters", icon: "filter", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },
  { id: "navigateStats", label: "Stats", icon: "stats", category: "sidebar", targets: ["none"], surfaces: ["sidebar", "palette"] },

];

export const DEFAULT_ORDERS: Record<string, string[]> = {
  sidebar: ["navigateHome", "navigateLibrary"],
  mediaSession: ["previous", "togglePlay", "next", "shuffle", "repeat", "love"],
};

export interface ActionContext {
  hasCurrent: boolean;
  /** The `queue.section` setting: "Add to queue" is enabled only with it on. */
  queueSection?: boolean;
  /** Entries in the "Next in queue" group (Clear / Stash next in queue need some). */
  queueGroupCount?: number;
  canUndo: boolean;
  canRedo: boolean;
  hasResumeOffer: boolean;
  currentLoved?: boolean;
  /** For tracks/albums: whether all targets are already loved / downloaded etc. */
  allLoved?: boolean;
  anyDownloaded?: boolean;
  savedQueuePinned?: boolean;
  inPlaylist?: boolean;
  /** A song of the target is in the stash (the core's `in_stash`). */
  inStash?: boolean;
  /** One album, artist, playlist or song: whether it's pinned to the Library (undefined otherwise). */
  libraryPinned?: boolean;
  /** `library.pins` is at its limit (the core's LIBRARY_PINS_MAX). */
  libraryFull?: boolean;
  /** A Playlists target: how many, whether all are the user's own, whether one is smart. */
  playlistCount?: number;
  playlistsMine?: boolean;
  playlistsSmart?: boolean;
  /** The `library.playlistFolders` setting. */
  playlistFolders?: boolean;
}

export function describeActions(surface: string, target: ActionTarget, order: string[] | undefined, ctx: ActionContext): ActionDescriptor[] {
  const kind = target.type;
  const applicable = REGISTRY.filter((e) => {
    if (surface === "palette") return e.surfaces.includes("palette") && (e.targets.includes("none") || e.targets.includes(kind));
    if (surface === "sidebar" || surface === "mediaSession") return e.surfaces.includes(surface);
    if (surface === "contextMenu") return e.surfaces.includes("contextMenu") && e.targets.includes(kind);
    return e.surfaces.includes(surface as Surface) && e.targets.includes(kind);
  });
  const sequence = order ?? DEFAULT_ORDERS[surface];
  const sorted = sequence
    ? [...applicable].sort((a, b) => {
        const ia = sequence.indexOf(a.id);
        const ib = sequence.indexOf(b.id);
        return (ia === -1 ? 1e6 : ia) - (ib === -1 ? 1e6 : ib);
      })
    : applicable;
  // Like the core, a choose-and-order surface offers only what its order holds.
  const filtered = sequence && (surface === "sidebar" || surface === "mediaSession") ? sorted.filter((e) => sequence.includes(e.id)) : sorted;
  return filtered
    .filter((e) => {
      if (e.id === "preview") {
        const n = target.type === "tracks" ? target.data.tracks.length : target.type === "queueItems" ? target.data.keys.length : 0;
        if (n !== 1) return false;
      }
      if (e.id === "love" && (ctx.allLoved || (kind === "none" && ctx.currentLoved))) return false;
      if (e.id === "unlove" && (ctx.allLoved === false || (kind === "none" && ctx.currentLoved === false))) return false;
      if (e.id === "unpin" && !ctx.anyDownloaded) return false;
      if (e.id === "download" && ctx.anyDownloaded && kind !== "playlists") return false;
      if (e.id === "pinSavedQueue" && ctx.savedQueuePinned) return false;
      if (e.id === "unpinSavedQueue" && !ctx.savedQueuePinned) return false;
      if (e.id === "removeFromPlaylist" && !ctx.inPlaylist) return false;
      if (e.id === "removeFromStash" && !ctx.inStash) return false;
      // Like the core: offered for one album, artist, playlist or song; the one that doesn't apply is disabled.
      if ((e.id === "pinToLibrary" || e.id === "unpinFromLibrary") && ctx.libraryPinned === undefined) return false;
      if (e.id === "resumeHere" && !ctx.hasResumeOffer) return false;
      // Like the core's `visible` hook: hidden, not just disabled, with the Queue section off.
      if (e.id === "addToQueue" && ctx.queueSection === false) return false;
      // Like the core: shuffling one song is just playing it.
      if (e.id === "playShuffled" && target.type === "tracks" && target.data.tracks.length === 1) return false;
      return true;
    })
    .map((e) => ({
      id: e.id,
      label: e.label,
      icon: e.icon,
      category: e.category,
      enabled: enabledFor(e.id, ctx),
      defaultShortcut: e.defaultShortcut,
      undoable: e.undoable ?? false,
      destructive: e.destructive ?? false,
    }));
}

function enabledFor(id: string, ctx: ActionContext): boolean {
  if (["next", "previous", "seekBackward", "seekForward", "shuffle", "repeat", "autoplay", "volumeUp", "volumeDown", "stop", "clearQueue"].includes(id)) return ctx.hasCurrent;
  if (id === "togglePlay") return true;
  if (id === "addToQueue") return ctx.queueSection !== false;
  if (id === "clearQueueGroup" || id === "stashQueueGroup") return (ctx.queueGroupCount ?? 0) > 0;
  if (id === "undo") return ctx.canUndo;
  if (id === "redo") return ctx.canRedo;
  if (id === "pinToLibrary") return ctx.libraryPinned === false && !ctx.libraryFull;
  if (id === "unpinFromLibrary") return ctx.libraryPinned === true;
  // Like the core's playlist editing guards (defs.rs): your own playlists only.
  const one = ctx.playlistCount === 1;
  if (id === "deletePlaylist") return !!ctx.playlistsMine;
  if (id === "editPlaylist" || id === "changePlaylistCover") return !!ctx.playlistsMine && one;
  if (id === "moveToFolder") return !!ctx.playlistsMine && !!ctx.playlistFolders;
  if (id === "sortPlaylist" || id === "removePlaylistDuplicates") return !!ctx.playlistsMine && one && !ctx.playlistsSmart;
  if (id === "duplicatePlaylist") return one;
  return true;
}

/** All actions that carry a default shortcut, for Query.Shortcuts. */
export function shortcutDefaults(): { actionId: string; shortcut: string }[] {
  return REGISTRY.filter((e) => e.defaultShortcut).map((e) => ({ actionId: e.id, shortcut: e.defaultShortcut as string }));
}
