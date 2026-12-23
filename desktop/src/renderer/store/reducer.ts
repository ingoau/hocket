// Pure event reducer: mirrors the pieces of the snapshot the UI renders.
// No business logic — the core owns the truth; this is view state.
import type {
  AudioSettings, BatterySaver, ConnectionState, DeviceInfo, Event, Filter, Job, Lyrics, MediaSessionState, OutputDevice, Pin, PreviewState, Problem, QueueEntry, QueueView, ReportUploadStatus, ResumeOffer, RoomDiagnosticsStatus, SavedQueue, AccountInfo, StashItem, SessionDocument, Setting, Shortcut, SleepTimer, Snapshot, StorageSummary, SyncProgress, Toast, TransportState, UndoState, NetworkState, SearchResults, LibraryItemState, AlbumResumePoint, SaverFeature,
} from "@core/api";
import { snapshotOf } from "@shared/core-handle";
import { isPositionTick } from "@shared/transport";
import type { PlayerNotice } from "../lib/notice";
import { emptyLibraryLog, recordLibraryChange, type LibraryChangeLog } from "./library-changes";

export const SAVER_OFF: BatterySaver = { level: "off", automatic: false, features: [] };

/** Whether battery saver currently turns off `feature`. */
export const saverHas = (saver: BatterySaver, feature: SaverFeature): boolean => saver.features.includes(feature);

/** Whether battery saver is engaged at all (some level that turns something off). */
export const saverEngaged = (saver: BatterySaver): boolean => saver.features.length > 0;

export interface CoreState {
  ready: boolean;
  /** The one account this install is signed in to; undefined until setup (or after logging out). */
  account: AccountInfo | undefined;
  session: SessionDocument | undefined;
  queue: QueueView;
  transport: TransportState;
  /** A song preview playing beside the queue, or none. */
  preview: PreviewState | undefined;
  nowPlaying: QueueEntry | undefined;
  connection: ConnectionState;
  devices: DeviceInfo[];
  handoff: { open: boolean; targets: DeviceInfo[] };
  jobs: Job[];
  problems: Problem[];
  undo: UndoState;
  settings: Record<string, Setting>;
  audio: AudioSettings;
  outputDevices: OutputDevice[];
  mediaSession: MediaSessionState;
  resumeOffer: ResumeOffer | undefined;
  sleepTimer: SleepTimer | undefined;
  network: NetworkState | undefined;
  /** Battery saver as the core has it engaged; components test `features` ({@link saverHas}). */
  batterySaver: BatterySaver;
  syncProgress: SyncProgress | undefined;
  savedQueues: SavedQueue[];
  /** The song stash, in order (core's `StashChanged`). */
  stash: StashItem[];
  /** Albums that offer resume (core's `AlbumResumesChanged`). */
  albumResumes: AlbumResumePoint[];
  pins: Pin[];
  storage: StorageSummary | undefined;
  filters: Filter[];
  shortcuts: Shortcut[];
  /** Lyrics for the current track (or the last one that was current). */
  lyrics: { trackId: string; lyrics: Lyrics | undefined } | undefined;
  /** The player-bar notice (code, detail and the core's English text); undefined when cleared. */
  playerNotice: PlayerNotice | undefined;
  toasts: Toast[];
  /** Recent LibraryChanged events (and finished syncs), for views to refetch what they touch. */
  libraryChanges: LibraryChangeLog;
  /** Bumped on ActionsChanged. */
  actionsVersion: number;
  lastServerSearch: SearchResults | undefined;
  lastError: { kind: string; message: string; detail?: string; at: number } | undefined;
  /** The last Google sign-in to YouTube Music that didn't go through (YtmSignInFailed): what to show where it waits. */
  ytmSignInFailed: { message: string; at: number } | undefined;
  /** The last YouTube Music sign-in the core checked and took (YtmSignedIn): the answer tied to that sign-in. */
  ytmSignedIn: { accountId: string; at: number } | undefined;
  /** Undo entry ids already announced with a toast (the core only emits UndoChanged for a fresh mutation). */
  announcedUndo: string[];
  /** Undo entry ids whose action replaced or cleared the queue: the only ones that get toasts. */
  queueReplacingUndo: string[];
  exported: { kind: "nsp" | "config"; document: string; path?: string; at: number } | undefined;
  /** The newest room diagnostics collection, for the developer diagnostics page. */
  roomDiagnostics: RoomDiagnosticsStatus | undefined;
  /** The Save to Coordinator upload, for the bar across the top of the window. */
  reportUpload: ReportUploadStatus | undefined;
}

export const EMPTY_QUEUE: QueueView = { contextLabel: undefined, entries: [], windowStart: 0, total: 0, historyCount: 0, currentIndex: undefined, groupCount: 0, totalUpcoming: 0, current: undefined, shuffle: false, repeat: "off", autoplay: false };

export const EMPTY_TRANSPORT: TransportState = { lease: { owner: undefined, epoch: 0, expiresAt: 0 }, position: { positionMs: 0, takenAt: 0, rate: 1, isPlaying: false }, buffering: false, playedMs: 0, volume: 1, muted: false, volumeDevice: undefined };

export const initialCoreState: CoreState = {
  ready: false,
  account: undefined,
  session: undefined,
  queue: EMPTY_QUEUE,
  transport: EMPTY_TRANSPORT,
  preview: undefined,
  nowPlaying: undefined,
  connection: { tier: "local", connected: false, coordinatorUrl: undefined, clockOffsetMs: 0, roundTripMs: undefined, peerCount: 0, error: undefined },
  devices: [],
  handoff: { open: false, targets: [] },
  jobs: [],
  problems: [],
  undo: { canUndo: false, undoLabel: undefined, canRedo: false, redoLabel: undefined, history: [] },
  settings: {},
  audio: { replayGain: "off", replayGainPreampDb: 0, normalisation: false, eq: { enabled: false, preampDb: 0, bands: [], preset: undefined }, gapless: true, outputDevice: undefined, exclusive: false },
  outputDevices: [],
  mediaSession: { metadata: undefined, isPlaying: false, position: { positionMs: 0, takenAt: 0, rate: 1, isPlaying: false }, shuffle: false, repeat: "off", volume: 1, muted: false, actions: [], ownsTransport: false },
  resumeOffer: undefined,
  sleepTimer: undefined,
  network: undefined,
  batterySaver: SAVER_OFF,
  syncProgress: undefined,
  savedQueues: [],
  stash: [],
  albumResumes: [],
  pins: [],
  storage: undefined,
  filters: [],
  shortcuts: [],
  lyrics: undefined,
  playerNotice: undefined,
  toasts: [],
  libraryChanges: emptyLibraryLog,
  actionsVersion: 0,
  lastServerSearch: undefined,
  lastError: undefined,
  ytmSignInFailed: undefined,
  ytmSignedIn: undefined,
  exported: undefined,
  roomDiagnostics: undefined,
  reportUpload: undefined,
  announcedUndo: [],
  queueReplacingUndo: [],
};


export function applySnapshot(state: CoreState, s: Snapshot): CoreState {
  return {
    ...state,
    ready: true,
    account: s.account,
    session: s.session,
    queue: s.queue,
    transport: s.transport,
    nowPlaying: s.queue.current,
    connection: s.connection,
    devices: s.devices,
    jobs: s.jobs,
    problems: s.problems,
    undo: s.undo,
    settings: Object.fromEntries(s.settings.map((x) => [x.key, x])),
    audio: s.audio,
    mediaSession: s.mediaSession,
    resumeOffer: s.resumeOffer,
    sleepTimer: s.sleepTimer,
    network: s.network,
    batterySaver: s.batterySaver,
    syncProgress: s.syncProgress,
    savedQueues: s.session?.savedQueues ?? state.savedQueues,
  };
}

export function reduce(state: CoreState, e: Event): CoreState {
  // `started` (once, when Start completes) and `snapshot` (the answer to
  // RequestSnapshot) both carry a full snapshot; older cores answer
  // RequestSnapshot with a second `started`.
  const snapshot = snapshotOf(e);
  if (snapshot) return applySnapshot(state, snapshot);
  switch (e.type) {
    case "started":
    case "snapshot":
      // Handled above (snapshotOf); kept so the exhaustiveness check below stays.
      return applySnapshot(state, e.data.snapshot);
    case "accountChanged":
      return { ...state, account: e.data.account };
    case "syncProgress":
      // A finished sync is followed by a LibraryChanged for everything; views refetch on that.
      return { ...state, syncProgress: e.data.progress };
    case "libraryChanged":
      return { ...state, libraryChanges: recordLibraryChange(state.libraryChanges, { tables: e.data.tables, ids: e.data.ids }) };
    case "libraryItemsChanged": {
      // A rating or love set here or on another signed-in device. Lists refetch on the
      // libraryChanged that follows; copies held in view state are patched now.
      const items = e.data.items;
      const nowPlaying = state.nowPlaying && patchEntry(state.nowPlaying, items);
      const queue = patchQueue(state.queue, items);
      const lastServerSearch = state.lastServerSearch && patchSearch(state.lastServerSearch, items);
      if (nowPlaying === state.nowPlaying && queue === state.queue && lastServerSearch === state.lastServerSearch) return state;
      return { ...state, nowPlaying, queue, lastServerSearch };
    }
    case "playlistChanged":
      // Views refetch on the libraryChanged that follows.
      return state;
    case "searchResults":
      return { ...state, lastServerSearch: e.data.results };
    case "sessionChanged":
      return { ...state, session: e.data.document, savedQueues: e.data.document.savedQueues };
    case "queueChanged":
      return { ...state, queue: e.data.queue, nowPlaying: e.data.queue.current ?? state.nowPlaying };
    case "transportChanged":
      return isPositionTick(state.transport, e.data.transport) ? state : { ...state, transport: e.data.transport };
    case "previewChanged":
      return { ...state, preview: e.data.preview };
    case "nowPlayingChanged":
      return { ...state, nowPlaying: e.data.entry };
    case "savedQueuesChanged":
      return { ...state, savedQueues: e.data.queues };
    case "stashChanged":
      return { ...state, stash: e.data.items };
    case "albumResumesChanged":
      return { ...state, albumResumes: e.data.points };
    case "undoChanged": {
      // design.md "Global undo": a fresh mutation that throws the queue away gets
      // one toast with the single Undo action; everything else stays quiet (the
      // undo button and history still cover it). The core emits only UndoChanged
      // for it (its own toasts are "Undid …/Redid …"), so announce the newest
      // entry here, once per id.
      // Freshness is keyed on the top entry's id, never on the history length:
      // the core caps the history it sends (HISTORY_SHEET_LIMIT, byte budget),
      // so the length stops growing long before the user stops mutating.
      const top = e.data.state.history[0];
      const fresh = top && e.data.state.canUndo && !state.announcedUndo.includes(top.id) && top.id !== state.undo.history[0]?.id;
      // Its Undo names its entry: it takes the queue back to before it, along with anything done
      // since (the core's UndoEntry walks back to it), and once that entry is gone it does nothing
      // rather than undo something else.
      const toasts = fresh && top.replacesQueue ? addToast(state.toasts, { id: UNDO_TOAST, message: top.label, actionLabel: "Undo", actionCommand: JSON.stringify({ type: "undoEntry", data: { id: top.id } }), durationMs: 5000 }) : state.toasts;
      const announced = fresh ? [...state.announcedUndo, top.id].slice(-500) : state.announcedUndo;
      const replacing = e.data.state.history.filter((h) => h.replacesQueue && !state.queueReplacingUndo.includes(h.id)).map((h) => h.id);
      const queueReplacingUndo = replacing.length ? [...state.queueReplacingUndo, ...replacing].slice(-500) : state.queueReplacingUndo;
      return { ...state, undo: e.data.state, toasts, announcedUndo: announced, queueReplacingUndo };
    }
    case "toast": {
      const toast = e.data.toast;
      // "Undid …/Redid …" only for an entry that replaced the queue, in the undo slot: it takes the
      // place of the Undo it answers, which would otherwise still offer to undo.
      if (toast.undoEntryId && !state.queueReplacingUndo.includes(toast.undoEntryId)) return state;
      return { ...state, toasts: addToast(state.toasts, toast.undoEntryId ? { ...toast, id: UNDO_TOAST } : toast) };
    }
    case "playerNotice":
      return { ...state, playerNotice: e.data.message || e.data.code ? { message: e.data.message ?? undefined, code: e.data.code ?? undefined, detail: e.data.detail ?? undefined } : undefined };
    case "jobsChanged":
      return { ...state, jobs: e.data.jobs };
    case "problemsChanged":
      return { ...state, problems: e.data.problems };
    case "connectionChanged":
      return { ...state, connection: e.data.state };
    case "networkChanged":
      return { ...state, network: e.data.network ?? undefined };
    case "batterySaverChanged":
      return { ...state, batterySaver: e.data.saver };
    case "devicesChanged":
      return { ...state, devices: e.data.devices };
    case "handoffPickerChanged":
      return { ...state, handoff: { open: e.data.open, targets: e.data.targets } };
    case "resumeOfferChanged":
      return { ...state, resumeOffer: e.data.offer };
    case "lyricsChanged":
      return { ...state, lyrics: { trackId: e.data.track_id, lyrics: e.data.lyrics } };
    case "lyricsCacheCleared":
      // What we hold is stale; the playing track's follow in a lyricsChanged.
      return { ...state, lyrics: undefined };
    case "pinsChanged":
      return { ...state, pins: e.data.pins };
    case "storageChanged":
      return { ...state, storage: e.data.storage };
    case "filtersChanged":
      return { ...state, filters: e.data.filters };
    case "settingChanged":
      return { ...state, settings: { ...state.settings, [e.data.setting.key]: e.data.setting } };
    case "audioSettingsChanged":
      return { ...state, audio: e.data.settings };
    case "outputDevicesChanged":
      return { ...state, outputDevices: e.data.devices };
    case "sleepTimerChanged":
      return { ...state, sleepTimer: e.data.timer };
    case "shortcutsChanged":
      return { ...state, shortcuts: e.data.shortcuts };
    case "actionsChanged":
      return { ...state, actionsVersion: state.actionsVersion + 1 };
    case "nspExported":
      return { ...state, exported: { kind: "nsp", document: e.data.document, path: e.data.path, at: Date.now() } };
    case "configExported":
      return { ...state, exported: { kind: "config", document: e.data.document, at: Date.now() } };
    case "roomDiagnosticsChanged":
      return { ...state, roomDiagnostics: e.data.status };
    case "reportUploadChanged":
      return { ...state, reportUpload: e.data.status };
    // ytmJsRequest: main answers it (a hidden window: ytm-js-host.ts). ytmSignInExpired: the
    // core toasts it itself.
    case "backend":
    case "diagnosticsRequested": // main answers it
    case "ytmJsRequest":
    case "ytmSignInExpired":
    case "lanKeyDerived": // never forwarded by the main process
      return state;
    case "mediaSession":
      // OS media session is owned by the main process; the renderer uses transport / nowPlaying.
      return state;
    case "ytmSignInFailed":
      return { ...state, ytmSignInFailed: { message: e.data.message, at: Date.now() } };
    case "ytmSignedIn":
      return { ...state, ytmSignedIn: { accountId: e.data.account_id, at: Date.now() } };
    case "error":
      return { ...state, lastError: { kind: e.data.kind, message: e.data.message, detail: e.data.detail, at: Date.now() } };
    case "log":
      return state;
    default: {
      const never: never = e;
      void never;
      return state;
    }
  }
}

// -- libraryItemsChanged: the core's new values onto copies the view already holds ---------------

function findItem(items: LibraryItemState[], kind: LibraryItemState["kind"], id: string): LibraryItemState | undefined {
  return items.find((i) => i.kind === kind && i.id === id);
}

export function patchTrack<T extends { id: string; rating: number; loved: boolean }>(t: T, items: LibraryItemState[]): T {
  const s = findItem(items, "track", t.id);
  return s && (s.rating !== t.rating || s.loved !== t.loved) ? { ...t, rating: s.rating, loved: s.loved } : t;
}

function patchEntry(e: QueueEntry, items: LibraryItemState[]): QueueEntry {
  const track = patchTrack(e.track, items);
  return track === e.track ? e : { ...e, track };
}

function sameEntryRefs(a: QueueEntry[], b: QueueEntry[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

function patchQueue(q: QueueView, items: LibraryItemState[]): QueueView {
  const entries = q.entries.map((e) => patchEntry(e, items));
  const current = q.current && patchEntry(q.current, items);
  if (sameEntryRefs(entries, q.entries) && current === q.current) return q;
  return { ...q, entries, current };
}

/** ~1 Hz position reports: keep the previous object so zustand subscribers do not re-render. */
export { isPositionTick };

export function patchSearch(r: SearchResults, items: LibraryItemState[]): SearchResults {
  return {
    ...r,
    tracks: r.tracks.map((t) => patchTrack(t, items)),
    albums: r.albums.map((a) => {
      const s = findItem(items, "album", a.id);
      return s ? { ...a, rating: s.rating, loved: s.loved } : a;
    }),
    artists: r.artists.map((a) => {
      const s = findItem(items, "artist", a.id);
      return s ? { ...a, loved: s.loved } : a;
    }),
    lyrics: (r.lyrics ?? []).map((h) => {
      const track = patchTrack(h.track, items);
      return track === h.track ? h : { ...h, track };
    }),
  };
}

/** The slot the queue-replacing Undo toast and the core's "Undid …/Redid …" share: one replaces the other. */
export const UNDO_TOAST = "undo";

/** Toasts kept at once; the oldest goes when another comes. */
const MAX_TOASTS = 4;

/**
 * Adds [toast] as the newest. It replaces one under the same id (its slot) and, when neither has an
 * action, one saying the same thing (pressing a refused shortcut three times shows one toast, its
 * time started again). Two with actions both stay: "Removed 1 song from the stash" twice is two
 * different songs, each with its own Undo.
 */
export function addToast(toasts: Toast[], toast: Toast): Toast[] {
  const kind = toast.kind ?? "info";
  const same = (t: Toast) => !t.actionCommand && !toast.actionCommand && t.message === toast.message && (t.kind ?? "info") === kind;
  const rest = toasts.filter((t) => t.id !== toast.id && !same(t));
  return [...rest, toast].slice(-MAX_TOASTS);
}

export function dismissToast(state: CoreState, id: string): CoreState {
  return { ...state, toasts: state.toasts.filter((t) => t.id !== id) };
}

/** Parse a JSON-encoded setting value with a typed default. */
export function settingValue<T>(state: Pick<CoreState, "settings">, key: string, fallback: T): T {
  const s = state.settings[key];
  if (!s) return fallback;
  try {
    const v = JSON.parse(s.value) as unknown;
    return v === null || v === undefined ? fallback : (v as T);
  } catch {
    return fallback;
  }
}
