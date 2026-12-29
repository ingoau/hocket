// FakeCore: a TypeScript stand-in for crates/hocket-node that honours the
// api.rs contract closely enough to build and test the whole UI against.
// Selected with HOCKET_FAKE_CORE=1, and used automatically when the native
// addon is missing (the renderer shows a dev banner in that case).
//
// It is deliberately a simulation, not a reimplementation: queue semantics
// follow docs/design.md "Queue model" (one flat list with a pointer, mirrored
// from the Rust reducer in ./queue.ts), undo is snapshot-based, jobs progress on
// timers, and there is one fake remote device ("Pixel 8") so Connect UI has
// something to show.
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type {
  TrackRef, HomeShelf,
  ActionTarget, ListSource, RowSelection, Album, AlbumResumePoint, BatterySaver, Artist, AudioSettings, RatingTarget, ReportAttachment, ReportUploadStatus, AutoplaySettings, Command, ConfigDocument, ConnectionState, CoreConfig, DeviceInfo, DiagnosticsSourceState, DiagnosticsSourceStatus, Event, Filter, FilterNode, FilterRule, Job, Lyrics, MediaSessionAction, OfflineState, MediaSessionState, OutputDevice, Pin, PlayHistoryEntry, PlayerNoticeCode, PlaylistSort, PreviewClip, PreviewState, Problem, PublicShare, Query, QueryResult, QueueContext, QueueEntry, QueueItem, QueueSource, QueueView, RelatedTrack, RepeatMode, ResumeOffer, RoomDiagnosticsStatus, RoomDiagnosticsUnavailable, SavedQueue, SearchResults, AccountInfo, SessionDocument, Setting, ShareLink, ShareService, Shortcut, SleepTimer, Snapshot, SortOrder, StashItem, StorageSummary, Toast, Track, TrackSummary, TransitionSettings, TransportState, UndoEntry, UndoState, LyricHit,
} from "@core/api";
import type { CoreHandle } from "@shared/core-handle";
import { accountIdFor } from "../account-id";
import { coordinatorUrlCheck } from "./coordinator-url";
import { DEFAULT_KEYMAP, canonicalActionId } from "@shared/keymap";
import { coverPng } from "../png";
import { describeActions, shortcutDefaults, DEFAULT_ORDERS } from "./actions";
import { menuItemsInfo, menuLayout, overridesValid, parseOverrides, withOverride } from "./menu";
import { generateLibrary, summary, coverSeed, type FakeLibrary } from "./library";
import { lyricsFor } from "./lyrics";
import { Rng, hash32 } from "./random";
import { FakeStreamCache, trackBytes } from "./stream-cache";
import { DEFAULT_CUSTOM, parseCustom, parseLevel, resolveSaver } from "./saver";
import * as Q from "./queue";
import { AVAILABLE_OFFLINE_FILTER_ID, OFFLINE_NOTICE_CODES } from "@shared/constants";
import { nameInFolder, samePath, segments } from "@shared/playlist-folders";

const ARTWORK_SIZES = [64, 300, 1000];
const SEEK_STEP_MS = 10_000;
/** The fade an AutoMix transition reports in the fake (the core's comes from the analysis). */
const AUTOMIX_FADE_MS = 8_000;
/** How long a clipped preview (the menu's) plays before it stops by itself, like the core. */
const PREVIEW_CLIP_MS = 30_000;
/** The queue view's window: rows behind the pointer and past the current entry. */
const VIEW_BEFORE = 100;
const VIEW_AFTER = 100;
/** The core's saved-queue snapshot limits (session/saved.rs). */
const SNAPSHOT_HISTORY = 200;
const SNAPSHOT_MAX_ENTRIES = 1000;
/** Played this long (real time), the current track is complete in the stream cache and the next two are prefetched. */
const CACHE_FILL_AFTER_MS = 5000;
/** Items skipped in a row as unavailable offline before playback stops (the core's MAX_OFFLINE_SKIPS). */
const MAX_OFFLINE_SKIPS = 500;
const FREE_BYTES = 120 * 1024 ** 3;

/** The core's built-in filters (crates/hocket-core/src/filters/mod.rs `default_filters`), listed first. */
function builtinFilters(): Filter[] {
  const rule = (field: FilterRule["field"], op: FilterRule["op"], value: FilterRule["value"]): FilterNode => ({ type: "rule", data: { field, op, value } });
  const b = (id: string, name: string, root: FilterNode, sort: SortOrder, descending: boolean, limit?: number): Filter => ({ id: `builtin:${id}`, name, root, sort, descending, limit });
  return [
    b("recently-added", "Recently added", { type: "all", data: [rule("dateAdded", "inTheLast", { type: "days", data: 30 })] }, "dateAdded", true, 500),
    b("never-played", "Never played", { type: "all", data: [rule("playCount", "is", { type: "number", data: 0 }), rule("localPlayCount", "is", { type: "number", data: 0 })] }, "random", false),
    b("top-rated", "Top rated", { type: "all", data: [rule("rating", "gt", { type: "number", data: 3 })] }, "rating", true),
    b("loved", "Loved", { type: "all", data: [rule("loved", "isTrue", { type: "bool", data: true })] }, "dateAdded", true),
    b("downloaded", "Downloaded", { type: "all", data: [rule("downloaded", "isTrue", { type: "bool", data: true })] }, "artist", false),
    { ...b("available-offline", "Available offline", { type: "all", data: [rule("availableOffline", "isTrue", { type: "bool", data: true })] }, "artist", false), id: AVAILABLE_OFFLINE_FILTER_ID },
    b("recently-played", "Recently played", { type: "any", data: [rule("lastPlayed", "inTheLast", { type: "days", data: 14 }), rule("localLastPlayed", "inTheLast", { type: "days", data: 14 })] }, "playCount", true, 200),
  ];
}

interface SessionState extends Q.FlatQueue {
  context?: QueueContext;
  autoplay: boolean;
  revision: number;
}

interface UndoRecord {
  id: string;
  label: string;
  at: number;
  /** Like the core's `replacesQueue`: the action threw the queue away. */
  replacesQueue: boolean;
  undo: () => string | undefined;
  redo: () => void;
  selection?: ActionTarget;
}

interface FakeOptions {
  /** Speed multiplier for timers (e2e uses >1 to make jobs finish faster). */
  timeScale?: number;
  seed?: number;
  trackCount?: number;
}

/** A list's rows as the core gives them: its pins first, in order, then the rest without them. */
function pinsThen(pinned: string[] | undefined, rest: string[]): string[] {
  return [...new Set([...(pinned ?? []), ...rest])];
}

/** The track credits the artist: as its artist or one of its artists. */
function creditsArtist(tr: Track, id: string): boolean {
  return tr.artistId === id || (tr.artists ?? []).some((x) => x.id === id);
}

/** The stretch a clipped preview plays from `startMs`: 30 s, or up to the end of a shorter song. */
function previewClip(startMs: number, durationMs: number): PreviewClip {
  const endMs = startMs + PREVIEW_CLIP_MS;
  return { startMs, endMs: durationMs > 0 ? Math.min(endMs, durationMs) : endMs };
}

function clone<T>(v: T): T {
  return structuredClone(v);
}

let keyCounter = 0;
function newKey(): string {
  keyCounter += 1;
  return `qk-${Date.now().toString(36)}-${keyCounter}`;
}
let idCounter = 0;
function newId(prefix: string): string {
  idCounter += 1;
  return `${prefix}-${Date.now().toString(36)}${idCounter}`;
}

/** A shuffle seed (the fake isn't replicated, so any value will do). */
function newSeed(): number {
  return Date.now() & 0xffff;
}

/** Artwork ids are server-supplied strings; only a safe subset may name a cache file (never `../`). */
export function safeArtworkId(id: string): string {
  const clean = id.replace(/[^A-Za-z0-9._-]/g, "_").replace(/^\.+/, "_").slice(0, 120);
  return clean || "_";
}

/**
 * YouTube Music, anonymous or signed in. The fake has no YouTube Music library (search, home
 * and the catalogue are the real core's).
 */
function ytmAccount(signedIn: boolean, personalised = false): AccountInfo {
  return {
    id: signedIn ? "UCfakeChannel" : "ytm:anon",
    kind: "youtubeMusic",
    source: "ytm",
    features: { librarySync: signedIn, search: true, browse: true, stream: true, download: false, transcode: false, coverArt: true, star: signedIn, rate: false, playlists: signedIn, smartPlaylists: false, reportPlay: signedIn || personalised, lyrics: true, radio: true, homeShelves: true, share: true, libraryEdit: signedIn },
    url: "https://music.youtube.com",
    username: signedIn ? "Test User" : "",
    name: signedIn ? "YouTube Music (Test User)" : "YouTube Music",
    capabilities: { serverVersion: undefined, openSubsonic: false, extensions: [], transcodeOffset: false, formPost: false, songLyrics: false, sonicSimilarity: false, apiKeyAuthentication: false, transcodingExtension: false, nativeApi: false, meetsFloor: false },
    lastSync: undefined,
    reachable: true,
  };
}

export class FakeCore implements CoreHandle {
  readonly kind = "fake" as const;
  private listeners = new Set<(e: Event) => void>();
  private readonly config: CoreConfig;
  private readonly opts: Required<FakeOptions>;
  private lib: FakeLibrary | undefined;
  /** The one account this install is signed in to. */
  private account: AccountInfo | undefined;
  private session: SessionState = { list: [], ptr: 0, shuffle: false, repeat: "off", autoplay: true, revision: 1 };
  private transport: TransportState = { lease: { owner: undefined, epoch: 0, expiresAt: 0 }, position: { positionMs: 0, takenAt: Date.now(), rate: 1, isPlaying: false }, buffering: false, playedMs: 0, volume: 0.8, muted: false, volumeDevice: undefined };
  /** Each device's own volume (Connect: the control drives the device playing). */
  private volumes = new Map<string, { volume: number; muted: boolean }>();
  private savedQueues: SavedQueue[] = [];
  /** The song stash, in order (no sync here: one fake device). */
  private stash: { entryId: string; trackId: string; addedAt: number; removed: boolean }[] = [];
  private savedQueueCap = 10;
  private undoStack: UndoRecord[] = [];
  private redoStack: UndoRecord[] = [];
  private jobs: Job[] = [];
  private problems: Problem[] = [];
  private devices: DeviceInfo[] = [];
  private connection: ConnectionState = { tier: "local", connected: false, coordinatorUrl: undefined, joinKey: false, clockOffsetMs: 0, roundTripMs: undefined, peerCount: 0, error: undefined };
  private settings = new Map<string, Setting>();
  /** Each seeded setting's default (JSON), for setupSettings. */
  private settingDefaults = new Map<string, string>();
  private audio: AudioSettings;
  private transitions: TransitionSettings = { mode: "off", style: "seamless", crossfadeSeconds: 6 };
  /**
   * The AutoMix / crossfade transition playing out (see `mixTick`): started a fade's length before
   * the end, handed over halfway, gone once the outgoing tail has faded out. The fake plays no
   * audio; this only reports what the core would, so the UI can follow the fade.
   */
  private mix: { fromKey: string; toKey: string; fromCoverArt?: string; toCoverArt?: string; fadeMs: number; elapsedMs: number; at: number; handedOver: boolean } | undefined;
  /** Set while `mixTick` moves to the incoming item, so that move keeps `mix`. */
  private handingOver = false;
  private outputDevices: OutputDevice[] = [
    { id: "default", name: "System default", isDefault: true },
    { id: "hdmi", name: "HDMI / DisplayPort", isDefault: false },
    { id: "usb-dac", name: "USB Audio DAC", isDefault: false },
  ];
  private shortcutOverrides = new Map<string, string | undefined>();
  private actionOrders = new Map<string, string[]>();
  private pins: Pin[] = [];
  /** Changes not yet sent to the server (tests set it; the fake sends everything at once). */
  unsentChanges = 0;
  private filters: Filter[] = [];
  private lyricsOffsets = new Map<string, number>();
  private externalLyrics = false;
  private batterySaver: BatterySaver = { level: "off", automatic: false, features: [] };
  /** The device's power-save state (SetPowerSave): on battery, for a laptop. */
  private powerSave = false;
  /** The effective network: what the app reported, or offline while offline mode is on. */
  private network: Snapshot["network"] = { kind: "wifi", metered: false, networkId: "home" };
  /** What the app last reported (SetNetworkState). */
  private reportedNetwork: Snapshot["network"] = { kind: "wifi", metered: false, networkId: "home" };
  private resumeOffer: ResumeOffer | undefined;
  private sleepTimer: SleepTimer | undefined;
  /** The report upload (Save to Coordinator), as the native core's `Query::ReportUpload`. */
  private reportUpload: { status: ReportUploadStatus; attachments: ReportAttachment[]; failOnce: boolean; run: number } | undefined;
  private selection: ActionTarget = { type: "none" };
  private playHistory: PlayHistoryEntry[] = [];
  /** The current PlayerNotice's code (the core's English message goes with it). */
  private playerNotice: PlayerNoticeCode | undefined;
  private cache = new FakeStreamCache();
  /** Items skipped in a row because they can't play offline. */
  private offlineSkips = 0;
  /** The current item has already filled the cache / triggered prefetch. */
  private cacheFilledKey: string | undefined;
  private autoplaySettings: AutoplaySettings = { chain: ["sonicSimilarity", "similarSongs", "topSongs", "random"], seedWindow: 5, minSimilarity: 0.4, exclusionWindow: 50, filterId: undefined };
  private ticker: NodeJS.Timeout | undefined;
  private timers = new Set<NodeJS.Timeout>();
  private started = false;
  private lastPositionEmit = 0;
  private consecutiveFailures = 0;
  private handoffOpen = false;
  private shutDown = false;

  constructor(config: CoreConfig, opts: FakeOptions = {}) {
    this.config = config;
    this.opts = { timeScale: opts.timeScale ?? 1, seed: opts.seed ?? 7, trackCount: opts.trackCount ?? 3200 };
    this.audio = {
      replayGain: "auto",
      replayGainPreampDb: 0,
      normalisation: false,
      eq: { enabled: false, preampDb: 0, bands: [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000].map((f) => ({ frequencyHz: f, gainDb: 0, q: 1.1 })), preset: "flat" },
      gapless: true,
      outputDevice: undefined,
      exclusive: false,
    };
    this.seedSettings();
    mkdirSync(join(config.cacheDir, "images"), { recursive: true });
    mkdirSync(config.dataDir, { recursive: true });
    const stateFile = join(config.dataDir, "fake-core-state.json");
    // Remember only whether a server was added, so restarts skip setup.
    void SEEK_STEP_MS;
    if (existsSync(stateFile) && process.env.HOCKET_FAKE_CORE_FRESH !== "1") {
      try {
        const saved = JSON.parse(readFileSync(stateFile, "utf8")) as { server?: { url: string; username: string; name: string }; ytm?: { signedIn: boolean; personalised?: boolean } };
        if (saved.server) this.addServer(saved.server.url, saved.server.username, saved.server.name, true);
        else if (saved.ytm) this.account = ytmAccount(saved.ytm.signedIn, saved.ytm.personalised);
      } catch {
        /* ignore corrupt state */
      }
    }
  }

  // ---- CoreHandle ------------------------------------------------------
  onEvent(listener: (e: Event) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  async shutdown(): Promise<void> {
    this.shutDown = true;
    if (this.ticker) clearInterval(this.ticker);
    for (const t of this.timers) clearTimeout(t);
    this.timers.clear();
    clearTimeout(this.previewClipTimer);
    for (const resolve of this.roomDiagnosticsWaiting) resolve("Other devices: not collected (the core shut down).\n");
    this.roomDiagnosticsWaiting.clear();
  }

  private emit(e: Event): void {
    if (this.shutDown) return;
    for (const l of this.listeners) {
      try {
        l(e);
      } catch (err) {
        console.error("[fake-core] listener threw", err);
      }
    }
  }

  private later(ms: number, fn: () => void): void {
    const t = setTimeout(() => {
      this.timers.delete(t);
      if (!this.shutDown) fn();
    }, Math.max(0, ms / this.opts.timeScale));
    this.timers.add(t);
  }

  // ---- Commands --------------------------------------------------------
  dispatch(cmd: Command): void {
    if (this.shutDown) return;
    try {
      this.handle(cmd);
    } catch (err) {
      this.emit({ type: "error", data: { kind: "internal", message: `fake core failed on ${cmd.type}`, detail: String(err) } });
    }
  }

  private handle(cmd: Command): void {
    switch (cmd.type) {
      case "start":
        this.start();
        return;
      case "shutdown":
        void this.shutdown();
        return;
      case "requestSnapshot":
        this.emitSnapshot();
        // Like the core's attach: the state the snapshot doesn't carry follows as events.
        this.emit({ type: "pinsChanged", data: { pins: this.shownPins() } });
        this.emit({ type: "storageChanged", data: { storage: this.storage() } });
        this.emit({ type: "filtersChanged", data: { filters: this.filters } });
        this.emit({ type: "networkChanged", data: { network: this.network } });
        this.emit({ type: "batterySaverChanged", data: { saver: this.batterySaver } });
        return;
      case "setNetworkState":
        this.reportedNetwork = cmd.data.state;
        this.applyNetwork();
        return;
      case "firstScreenReady":
      case "setVisibility":
      case "retryFailedFetches":
        return;
      case "setPowerSave":
        this.powerSave = cmd.data.enabled;
        this.refreshSaver();
        return;
      case "signIn": {
        const setup = cmd.data.setup;
        if (setup.type === "youtubeMusic") {
          const signedIn = !!setup.data.cookies;
          if (!this.maySignIn("youtubeMusic", signedIn ? "UCfakeChannel" : "ytm:anon")) {
            // Like the core: a Google sign-in's setup waits for its answer.
            if (signedIn) this.emit({ type: "ytmSignInFailed", data: { message: "You're signed in to another account. Log out first." } });
            return;
          }
          if (setup.data.cookies?.includes("SID=refused")) {
            // Like the core: Google refused the cookies. A new sign-in's setup is told; an
            // existing Google account's sign-in has expired.
            this.later(300, () => {
              const existing = this.account?.kind === "youtubeMusic" && this.account.id !== "ytm:anon" ? this.account.id : undefined;
              const message = existing ? "Your YouTube Music sign-in expired. Sign in again." : "Google didn't accept that sign-in. Try signing in again.";
              this.toast(message, "error");
              this.emit({ type: "ytmSignInFailed", data: { message } });
              if (existing) this.emit({ type: "ytmSignInExpired", data: { account_id: existing } });
            });
            return;
          }
          this.addYoutubeMusic(signedIn, setup.data.personalise);
          return;
        }
        const a = setup.data;
        const id = accountIdFor(a.url, a.username);
        if (!this.maySignIn("navidrome", id)) return;
        if (this.account?.id === id && this.lib) {
          // Re-authentication (a changed password): the data stays. Like the core, the account is
          // installed with the new password at once and checked in the background; "wrong" is
          // refused like a password the server doesn't take.
          const account = this.account;
          account.reachable = false;
          this.emitAccount();
          this.later(300, () => {
            if (this.account !== account) return;
            if (a.password === "wrong") {
              const detail = "authentication failed: Wrong username or password";
              this.toast(`Wrong username or password: ${detail}`, "error");
              this.emit({ type: "error", data: { kind: "auth", message: "Wrong username or password", detail, account_id: id } });
            } else account.reachable = true;
            this.emitAccount();
          });
          return;
        }
        this.addServer(a.url, a.username, a.name ?? new URL(a.url).host, false);
        return;
      }
      case "signOut":
        this.signOut();
        return;
      case "probeAccount":
      case "syncLibrary":
        this.runSyncJob(cmd.type === "syncLibrary" && cmd.data.full);
        return;
      case "refreshFromServer":
        if (cmd.data.library) this.runSyncJob(true);
        if (cmd.data.artwork) {
          this.artworkGeneration++;
          this.libraryChanged("artwork", []);
        }
        return;
      case "setTranscodingProfile":
        return;
      case "play":
        this.setPlaying(true);
        return;
      case "pause":
        this.setPlaying(false);
        return;
      case "togglePlay":
        if (!this.cur() && this.lib) {
          // Nothing loaded: play something sensible rather than nothing.
          return;
        }
        this.setPlaying(!this.transport.position.isPlaying);
        return;
      case "stop":
        this.stop();
        return;
      case "next":
        this.next(true);
        return;
      case "previous":
        this.previous();
        return;
      case "previousTrack":
        this.previous(false);
        return;
      case "seekTo":
        this.seek(cmd.data.position_ms);
        return;
      case "seekBy":
        this.seek(this.positionNow() + cmd.data.delta_ms);
        return;
      case "setVolume":
        this.volumes.set(this.volumeTarget(), { volume: Math.max(0, Math.min(1, cmd.data.volume)), muted: false });
        this.emitTransport();
        return;
      case "setMuted":
        this.volumes.set(this.volumeTarget(), { ...this.volumeOf(this.volumeTarget()), muted: cmd.data.muted });
        this.emitTransport();
        return;
      case "previewStart":
        this.previewStart(cmd.data.track.id, cmd.data.clip ?? false);
        return;
      case "previewToggle":
        this.previewToggle();
        return;
      case "previewSeek":
        this.previewSeek(cmd.data.position_ms);
        return;
      case "previewStop":
        this.previewStop(true);
        return;
      case "playContext":
        this.playContext(cmd.data.args.context, cmd.data.args.startIndex, cmd.data.args.shuffle, cmd.data.args.saveOutgoing);
        return;
      case "resumeAlbum": {
        const albumId = cmd.data.album_id;
        if (this.playingAlbum() === albumId) {
          this.setPlaying(true);
          return;
        }
        const q = this.resumesEnabled() ? this.resumeQueue(albumId) : undefined;
        if (q) {
          this.restoreSavedQueue(q.id);
          this.setPlaying(true);
          return;
        }
        const album = this.lib?.albums.find((x) => x.id === albumId);
        const ctx: QueueContext = { source: this.account?.id ?? "", kind: { type: "album" as const, data: { id: albumId } }, label: album?.name ?? "", sort: "default" as const, tracks: [] };
        this.playContext(ctx, 0, false, true);
        return;
      }
      case "clearAlbumResume":
        // Start over: the album's saved queues go, and with them its place.
        this.savedQueues = this.savedQueues.filter((q) => !(q.context.kind.type === "album" && q.context.kind.data.id === cmd.data.album_id));
        this.emitSavedQueues();
        this.emitQueue();
        return;
      case "playList": {
        const list = cmd.data.list;
        if (list.type === "playlistTracks") {
          const name = this.lib?.playlists.find((p) => p.playlist.id === list.data.id)?.playlist.name ?? "";
          this.handle({ type: "playContext", data: { args: { context: { source: this.lib?.serverId ?? "", kind: { type: "playlist", data: { id: list.data.id } }, label: name, sort: "default", tracks: [] }, startIndex: cmd.data.start_index, shuffle: cmd.data.shuffle ?? false, saveOutgoing: true } } });
          return;
        }
        const tracks = this.targetTrackIds(this.resolveRows({ type: "rows", data: { list, rows: { all: true } } })).map((id) => ({ source: this.lib?.serverId ?? "", id }));
        if (!tracks.length) return;
        const label = list.type === "albums" ? "Albums" : list.type === "artists" ? "Artists" : "Songs";
        // A row of an album or artist list starts at its first song, after the songs of the rows ahead.
        const row = cmd.data.start_index ?? undefined;
        const start =
          row === undefined ? undefined
          : list.type === "tracks" ? row
          : row === 0 ? 0
          : this.targetTrackIds(this.resolveRows({ type: "rows", data: { list, rows: { ranges: [{ start: 0, end: row }] } } })).length;
        // No row chosen: a shuffle starts anywhere in the list, as the core does.
        this.playContext({ source: tracks[0]?.source ?? "", kind: { type: "adHoc", data: { label } }, label, sort: "default", tracks }, start === undefined ? undefined : Math.min(start, tracks.length - 1), cmd.data.shuffle ?? false, true);
        return;
      }
      case "playTracks":
        this.playContext({ source: cmd.data.tracks[0]?.source ?? "", kind: { type: "adHoc", data: { label: cmd.data.label } }, label: cmd.data.label, sort: "default", tracks: cmd.data.tracks }, cmd.data.start_index, cmd.data.shuffle, true);
        if (cmd.data.start_position_ms) this.seek(cmd.data.start_position_ms);
        return;
      case "playNext":
        this.insert(cmd.data.tracks.map((r) => r.id), cmd.data.keys ?? [], "next");
        return;
      case "addToQueue":
        this.insert(cmd.data.tracks.map((r) => r.id), cmd.data.keys ?? [], "group");
        return;
      case "playLater":
        this.insert(cmd.data.tracks.map((r) => r.id), cmd.data.keys ?? [], "later");
        return;
      case "jumpToQueueItem":
        this.jumpTo(cmd.data.key);
        return;
      case "removeQueueItems":
        this.removeItems(cmd.data.keys);
        return;
      case "moveQueueItem":
        this.moveItem(cmd.data.key, cmd.data.after, cmd.data.in_group);
        return;
      case "insertTracks":
        this.insertAfter(cmd.data.tracks.map((r) => r.id), cmd.data.keys ?? [], cmd.data.after, cmd.data.in_group);
        return;
      case "clearQueue":
        this.clearQueue();
        return;
      case "clearQueueGroup":
        if (Q.groupEnd(this.session) > Q.afterCurrent(this.session)) {
          this.withUndo("Clear next in queue", () => {
            Q.clearGroup(this.session);
          });
        }
        return;
      case "stashQueueGroup": {
        const group = this.session.list.slice(Q.afterCurrent(this.session), Q.groupEnd(this.session));
        if (!group.length) return;
        this.stashAdd(group.map((i) => i.track.id));
        // Only what is in the stash now leaves the queue; a song it could not take stays queued.
        const stashed = new Set(this.stash.filter((e) => !e.removed).map((e) => e.trackId));
        const keys = group.filter((i) => stashed.has(i.track.id)).map((i) => i.key);
        if (!keys.length) return;
        this.withUndo("Stash next in queue", () => {
          Q.removeKeys(this.session, keys);
        });
        return;
      }
      case "setShuffle":
        this.setShuffle(cmd.data.enabled);
        return;
      case "setRepeat":
        this.session.repeat = cmd.data.mode;
        this.emitQueue();
        return;
      case "setAutoplay":
        this.session.autoplay = cmd.data.enabled;
        this.emitQueue();
        return;
      case "skipUnavailable":
        this.markUnavailable(cmd.data.key);
        return;
      case "restoreSavedQueue":
        this.restoreSavedQueue(cmd.data.id);
        return;
      case "pinSavedQueue": {
        const q = this.savedQueues.find((s) => s.id === cmd.data.id);
        if (q) {
          q.pinned = cmd.data.pinned;
          q.updatedAt = Date.now();
          this.emitSavedQueues();
        }
        return;
      }
      case "deleteSavedQueue":
        this.savedQueues = this.savedQueues.filter((s) => s.id !== cmd.data.id);
        this.emitSavedQueues();
        this.emitQueue();
        return;
      case "pinCurrentQueue":
        this.pinCurrentQueue(cmd.data.pinned);
        return;
      case "clearSavedQueues":
        this.savedQueues = this.savedQueues.filter((s) => s.pinned);
        this.emitSavedQueues();
        this.emitQueue();
        return;
      case "renameQueue": {
        const label = cmd.data.label.trim();
        if (!label) return;
        if (cmd.data.saved_queue_id) {
          const q = this.savedQueues.find((s) => s.id === cmd.data.saved_queue_id);
          if (!q) return;
          q.label = label;
          q.context = { ...q.context, label };
          q.updatedAt = Date.now();
          this.emitSavedQueues();
        } else if (this.session.context) {
          this.session.context = { ...this.session.context, label };
          this.emitQueue();
        }
        return;
      }
      case "saveQueueAsPlaylist":
        this.saveQueueAsPlaylist(cmd.data.saved_queue_id, cmd.data.name);
        return;
      case "setSavedQueueCap":
        this.setSettingValue("queue.savedCap", JSON.stringify(cmd.data.cap));
        return;
      case "undo":
        this.undo();
        return;
      case "redo":
        this.redo();
        return;
      case "undoEntry": {
        const idx = this.undoStack.findIndex((u) => u.id === cmd.data.id);
        if (idx >= 0) {
          while (this.undoStack.length > idx) this.undo();
        }
        return;
      }
      case "restoreSelection":
        return;
      case "setRating":
        this.setRating(cmd.data.targets, cmd.data.rating);
        return;
      case "setLoved":
        this.setLoved(cmd.data.targets, cmd.data.loved);
        return;
      case "setInLibrary":
        return;
      case "setArtistLoved": {
        const a = this.lib?.artists.find((x) => x.id === cmd.data.artist_id);
        if (a) {
          const prev = a.loved;
          a.loved = cmd.data.loved;
          this.libraryChanged("artists", [a.id]);
          this.pushUndo(cmd.data.loved ? "Love artist" : "Unlove artist", () => {
            a.loved = prev;
            this.libraryChanged("artists", [a.id]);
            return undefined;
          }, () => {
            a.loved = cmd.data.loved;
            this.libraryChanged("artists", [a.id]);
          });
        }
        return;
      }
      case "createPlaylist":
        this.createPlaylist(cmd.data.name, cmd.data.tracks.map((r) => r.id));
        return;
      case "deletePlaylist":
        if (this.lib) {
          this.lib.playlists = this.lib.playlists.filter((p) => p.playlist.id !== cmd.data.playlist_id);
          this.libraryChanged("playlists", [cmd.data.playlist_id]);
        }
        return;
      case "renamePlaylist": {
        const p = this.lib?.playlists.find((x) => x.playlist.id === cmd.data.playlist_id);
        if (p) {
          const prev = { name: p.playlist.name, comment: p.playlist.comment, pub: p.playlist.public };
          p.playlist.name = cmd.data.name;
          if (cmd.data.comment !== undefined) p.playlist.comment = cmd.data.comment;
          if (cmd.data.public !== undefined) p.playlist.public = cmd.data.public;
          p.playlist.changed = Date.now();
          this.libraryChanged("playlists", [p.playlist.id]);
          this.pushUndo("Rename playlist", () => {
            p.playlist.name = prev.name;
            p.playlist.comment = prev.comment;
            p.playlist.public = prev.pub;
            this.libraryChanged("playlists", [p.playlist.id]);
            return undefined;
          }, () => {
            p.playlist.name = cmd.data.name;
            this.libraryChanged("playlists", [p.playlist.id]);
          });
        }
        return;
      }
      case "reorderPlaylist":
        this.reorderPlaylist(cmd.data.playlist_id, cmd.data.track_ids, "Reorder playlist");
        return;
      case "sortPlaylist":
        this.sortPlaylist(cmd.data.playlist_id, cmd.data.by, cmd.data.descending);
        return;
      case "removePlaylistDuplicates":
        this.removePlaylistDuplicates(cmd.data.playlist_id);
        return;
      case "duplicatePlaylist":
        this.duplicatePlaylist(cmd.data.playlist_id);
        return;
      case "movePlaylistsToFolder":
        this.renamePlaylists("Move to folder", (this.lib?.playlists ?? []).filter((p) => cmd.data.playlist_ids.includes(p.playlist.id)).map((p) => [p, joinPath([...cmd.data.folder, segments(p.playlist.name).at(-1) ?? p.playlist.name])]));
        return;
      case "renamePlaylistFolder": {
        const { folder, name } = cmd.data;
        if (!folder.length || !name.trim()) return;
        this.renamePlaylists("Rename folder", this.playlistsInFolder(folder).map(([p, path]) => [p, joinPath(path.map((s, i) => (i === folder.length - 1 ? name.trim() : s)))]));
        return;
      }
      case "ungroupPlaylistFolder": {
        const { folder } = cmd.data;
        if (!folder.length) return;
        this.renamePlaylists("Ungroup folder", this.playlistsInFolder(folder).map(([p, path]) => [p, joinPath(path.filter((_, i) => i !== folder.length - 1))]));
        return;
      }
      case "setPlaylistCover": {
        // The fake has no server to upload to: a custom cover is a fresh generated one, removing it goes back to the first song's.
        const p = this.lib?.playlists.find((x) => x.playlist.id === cmd.data.playlist_id);
        if (!p || !p.playlist.isMine) return;
        p.playlist.coverArt = cmd.data.path ? `pl-cover-${p.playlist.id}-${Date.now()}` : this.lib?.tracksById.get(p.trackIds[0] ?? "")?.coverArt;
        this.refreshPlaylist(p);
        return;
      }
      case "editPlaylists": {
        const edits = cmd.data.edits.filter((edit) => edit.type === "playlistAdd" || edit.type === "playlistRemove");
        const changed = this.lib?.playlists.filter((p) => !p.playlist.isSmart && edits.some((edit) => edit.data.playlist_id === p.playlist.id)) ?? [];
        if (!changed.length) return;
        const prior = changed.map((p) => ({ p, ids: [...p.trackIds] }));
        const apply = () => {
          for (const edit of edits) {
            const p = changed.find((item) => item.playlist.id === edit.data.playlist_id);
            if (!p) continue;
            if (edit.type === "playlistAdd") p.trackIds.splice(edit.data.at_index ?? p.trackIds.length, 0, ...edit.data.tracks.map((track) => track.id));
            else p.trackIds = p.trackIds.filter((_, i) => !edit.data.indices.includes(i));
            this.refreshPlaylist(p);
          }
        };
        apply();
        this.pushUndo("Edit playlists", () => {
          for (const { p, ids } of prior) {
            p.trackIds = [...ids];
            this.refreshPlaylist(p);
          }
          return undefined;
        }, apply, clone(this.selection));
        return;
      }
      case "playlistAdd":
        this.playlistAdd(cmd.data.playlist_id, cmd.data.tracks.map((r) => r.id), cmd.data.at_index);
        return;
      case "playlistRemove":
        this.playlistRemove(cmd.data.playlist_id, cmd.data.indices);
        return;
      case "playlistMove":
        this.playlistMove(cmd.data.playlist_id, cmd.data.from_index, cmd.data.to_index);
        return;
      case "playlistMoveRows": {
        // As the core: one row is a move, several reorder the playlist together.
        const p = this.lib?.playlists.find((x) => x.playlist.id === cmd.data.playlist_id);
        if (!p) return;
        const order = p.trackIds;
        const moving = new Set(cmd.data.indices.filter((i) => i >= 0 && i < order.length));
        const before = Math.min(cmd.data.before, order.length);
        if (moving.size === 1) {
          const from = [...moving][0] as number;
          const to = [...Array(before).keys()].filter((i) => i !== from).length;
          if (to !== from) this.playlistMove(cmd.data.playlist_id, from, to);
          return;
        }
        if (!moving.size) return;
        const at = [...Array(before).keys()].filter((i) => !moving.has(i)).length;
        const rest = order.filter((_, i) => !moving.has(i));
        rest.splice(at, 0, ...[...moving].sort((a, b) => a - b).map((i) => order[i] as string));
        this.reorderPlaylist(cmd.data.playlist_id, rest, "Reorder playlist");
        return;
      }
      case "scrobble":
        return;
      case "pin":
        this.pin(cmd.data.target, cmd.data.transcode);
        return;
      case "unpin":
        this.unpin(cmd.data.target);
        return;
      case "clearStreamCache": {
        const ids = this.lib ? this.cache.clear(this.lib.tracksById) : [];
        this.emit({ type: "storageChanged", data: { storage: this.storage() } });
        this.libraryChanged("tracks", ids);
        this.emitQueue();
        return;
      }
      case "primeAlbum": {
        const first = this.lib?.albumTracks.get(cmd.data.album_id)?.[0];
        this.prime("album", cmd.data.album_id, first);
        return;
      }
      case "primeTrack":
        this.prime("track", cmd.data.track.id, cmd.data.track.id);
        return;
      case "setStorageWarnThreshold":
        this.setSettingValue("storage.warnThresholdBytes", JSON.stringify(cmd.data.bytes ?? 4 * 1024 ** 3));
        this.emit({ type: "storageChanged", data: { storage: this.storage() } });
        return;
      case "cancelJob":
        this.updateJob(cmd.data.id, (j) => (j.state = "cancelled"));
        return;
      case "retryJob":
        this.updateJob(cmd.data.id, (j) => {
          j.state = "running";
          j.failed = 0;
        });
        this.problems = this.problems.filter((p) => p.jobId !== cmd.data.id);
        this.emitProblems();
        return;
      case "pauseJob":
        this.updateJob(cmd.data.id, (j) => (j.state = "paused"));
        return;
      case "resumeJob":
        this.updateJob(cmd.data.id, (j) => (j.state = "running"));
        return;
      case "retryProblem":
      case "dismissProblem":
        this.problems = this.problems.filter((p) => p.id !== cmd.data.id);
        this.emitProblems();
        return;
      case "dismissAllProblems":
        this.problems = [];
        this.emitProblems();
        return;
      case "saveFilter": {
        // A saved filter with a built-in's id overrides it (like the core).
        const idx = this.filters.findIndex((f) => f.id === cmd.data.filter.id);
        if (idx >= 0) this.filters[idx] = cmd.data.filter;
        else this.filters.push(cmd.data.filter);
        this.emit({ type: "filtersChanged", data: { filters: this.filters } });
        return;
      }
      case "deleteFilter":
        // Built-ins stay (deleting one only drops a saved override, which the fake doesn't keep apart).
        if (cmd.data.id.startsWith("builtin:")) return;
        this.filters = this.filters.filter((f) => f.id !== cmd.data.id);
        this.emit({ type: "filtersChanged", data: { filters: this.filters } });
        return;
      case "createSmartPlaylist":
        this.createPlaylist(cmd.data.name, this.evaluateFilter(cmd.data.filter).map((t) => t.id), true, cmd.data.filter);
        return;
      case "createStaticPlaylistFromFilter":
        this.createPlaylist(cmd.data.name, this.evaluateFilter(cmd.data.filter).map((t) => t.id));
        return;
      case "exportNsp": {
        const doc = this.nspDocument(cmd.data.filter);
        if (cmd.data.path) {
          try {
            writeFileSync(cmd.data.path, doc);
          } catch (err) {
            this.emit({ type: "error", data: { kind: "storage", message: "Couldn't write the .nsp file", detail: String(err) } });
            return;
          }
        }
        this.emit({ type: "nspExported", data: { filter_id: cmd.data.filter.id, document: doc, path: cmd.data.path } });
        return;
      }
      case "setAutoplaySettings":
        this.autoplaySettings = cmd.data.settings;
        return;
      case "setLyricsOffset":
        this.lyricsOffsets.set(cmd.data.track_id, cmd.data.offset_ms);
        this.emitLyrics(cmd.data.track_id);
        return;
      case "setExternalLyricsEnabled":
        this.externalLyrics = cmd.data.enabled;
        this.setSettingValue("lyrics.external.enabled", JSON.stringify(cmd.data.enabled));
        if (this.cur()) this.emitLyrics(this.cur()!.track.id);
        return;
      case "fetchLyrics":
        this.emitLyrics(cmd.data.track_id);
        return;
      case "clearLyricsCache":
        // Fake lyrics are made up on the spot (offsets are settings, kept): nothing cached to drop.
        // Like the core: shells drop what they hold, then the playing track's arrive again.
        this.emit({ type: "lyricsCacheCleared" });
        if (this.cur()) this.emitLyrics(this.cur()!.track.id);
        return;
      case "setSetting":
        // Like the core's validator: menu.overrides must be an object of tiers.
        if (cmd.data.key === "menu.overrides" && !overridesValid(parseOrUndefined(cmd.data.value))) return;
        this.setSettingValue(cmd.data.key, cmd.data.value);
        if (cmd.data.key === "storage.cacheMaxBytes") this.applyCacheBudget();
        if (cmd.data.key === "network.offlineMode") this.applyNetwork();
        return;
      case "resetSetting":
        this.seedSettings(cmd.data.key);
        if (cmd.data.key === "storage.cacheMaxBytes") this.applyCacheBudget();
        if (cmd.data.key === "network.offlineMode") this.applyNetwork();
        return;
      case "setSettingsSync":
        this.setSettingValue("sync.enabled", JSON.stringify(cmd.data.enabled));
        return;
      case "exportConfig":
        this.emit({ type: "configExported", data: { document: JSON.stringify(this.configDocument(cmd.data.include_secrets), null, 2) } });
        return;
      case "answerDiagnosticsRequest":
        return;
      case "importConfig":
        this.importConfig(cmd.data.document);
        return;
      case "applySetupSettings":
        this.applySetupSettings(cmd.data.settings);
        return;
      case "setAudioSettings":
        this.audio = cmd.data.settings;
        this.emit({ type: "audioSettingsChanged", data: { settings: this.audio } });
        return;
      case "setOutputDevice":
        this.audio.outputDevice = cmd.data.id;
        this.emit({ type: "audioSettingsChanged", data: { settings: this.audio } });
        return;
      case "refreshOutputDevices":
        this.emit({ type: "outputDevicesChanged", data: { devices: this.outputDevices } });
        return;
      case "setCoordinatorUrl": {
        // As the core: the setting's validator takes ws:// to any private host (the engine then
        // decides whether to use it), and refuses the change with a toast otherwise.
        const url = cmd.data.url || undefined;
        const invalid = url === undefined ? undefined : coordinatorUrlCheck(url, true);
        if (invalid) {
          this.toast(`Couldn't change “Coordinator URL”: ${invalid}`, "error");
          return;
        }
        // A different address forgets the join key (it belonged to the old coordinator).
        if (url !== this.connection.coordinatorUrl) this.connection.joinKey = false;
        this.connection = { ...this.connection, coordinatorUrl: url };
        this.setSettingValue("connect.coordinatorUrl", JSON.stringify(url ?? null));
        this.emit({ type: "connectionChanged", data: { state: this.connection } });
        return;
      }
      case "setCoordinatorJoin": {
        // A join link: this coordinator and its key; no key keeps the address and forgets the key.
        // As the core, an address it can't use is refused with a toast and changes nothing.
        const url = cmd.data.url.trim();
        const invalid = coordinatorUrlCheck(url, this.settings.get("connect.allowInsecureCoordinator")?.value === "true");
        if (invalid) {
          this.toast(`That coordinator address can't be used: ${invalid}`, "error");
          return;
        }
        this.connection = { ...this.connection, coordinatorUrl: url, joinKey: !!cmd.data.join_key };
        this.setSettingValue("connect.coordinatorUrl", JSON.stringify(url));
        this.emit({ type: "connectionChanged", data: { state: this.connection } });
        return;
      }
      case "connectCoordinator":
        // As the core: nothing to connect to without an address.
        if (!this.connection.coordinatorUrl) return;
        this.connection ={ ...this.connection, tier: "coordinator", connected: true, roundTripMs: 48, peerCount: this.devices.length - 1, error: undefined };
        this.emit({ type: "connectionChanged", data: { state: this.connection } });
        return;
      case "disconnectCoordinator":
        this.connection = { ...this.connection, tier: "lan", connected: true, roundTripMs: 4 };
        this.emit({ type: "connectionChanged", data: { state: this.connection } });
        return;
      case "setLanDiscovery":
        this.setSettingValue("connect.lanDiscovery", JSON.stringify(cmd.data.enabled));
        return;
      case "openHandoffPicker":
        this.handoffOpen = true;
        this.emit({ type: "handoffPickerChanged", data: { open: true, targets: this.devices.filter((d) => !d.isSelf) } });
        this.later(700, () => {
          if (!this.handoffOpen) return;
          for (const d of this.devices) if (!d.isSelf) d.ready = true;
          this.emit({ type: "devicesChanged", data: { devices: this.devices } });
          this.emit({ type: "handoffPickerChanged", data: { open: true, targets: this.devices.filter((d) => !d.isSelf) } });
        });
        return;
      case "closeHandoffPicker":
        this.handoffOpen = false;
        for (const d of this.devices) if (!d.isSelf) d.ready = false;
        this.emit({ type: "handoffPickerChanged", data: { open: false, targets: [] } });
        return;
      case "headphonesConnected":
        return;
      case "handoffTo":
        this.handoffTo(cmd.data.device_id);
        return;
      case "resumeHere":
        this.resumeHere();
        return;
      case "dismissResumeOffer":
        this.resumeOffer = undefined;
        this.emit({ type: "resumeOfferChanged", data: { offer: undefined } });
        return;
      case "setSleepTimer":
        this.sleepTimer = cmd.data.timer;
        this.emit({ type: "sleepTimerChanged", data: { timer: this.sleepTimer } });
        return;
      case "startReportUpload":
        this.startReportUpload(cmd.data.note, cmd.data.bundle, cmd.data.attachments);
        return;
      case "retryReportUpload":
        if (this.reportUpload?.status.state === "failed") this.runReportUpload();
        return;
      case "dismissReportUpload":
        this.finishReportUpload();
        return;
      case "backendReport":
        return;
      case "mediaSessionCommand":
        this.mediaSessionCommand(cmd.data.action, cmd.data.value);
        return;
      case "runAction":
        this.runAction(cmd.data.action_id, this.resolveRows(cmd.data.target));
        return;
      case "setShortcut":
        this.shortcutOverrides.set(cmd.data.action_id, cmd.data.shortcut);
        this.emit({ type: "shortcutsChanged", data: { shortcuts: this.shortcuts() } });
        return;
      case "setActionOrder": {
        // Like the core: item menus have no order setting (menu.overrides instead).
        if (cmd.data.surface === "contextMenu") return;
        let ids = cmd.data.action_ids.map(canonicalActionId);
        if (cmd.data.surface === "mediaSession") ids = showNewStash(this.actionOrders.get("mediaSession") ?? DEFAULT_ORDERS.mediaSession ?? [], ids);
        this.actionOrders.set(cmd.data.surface, ids);
        this.setSettingValue(`actions.order.${cmd.data.surface}`, JSON.stringify(ids));
        this.emit({ type: "actionsChanged", data: { surface: cmd.data.surface } });
        return;
      }
      case "setMenuItem":
        this.setSettingValue("menu.overrides", withOverride(this.settings.get("menu.overrides")?.value, cmd.data.id, cmd.data.tier));
        return;
      case "setSelection":
        this.selection = cmd.data.target;
        return;
      case "touch":
        return;
      case "setBackendCapabilities":
        // The fake core serves plain URLs; it has no core stream reader to switch to.
        return;
      case "setRenderer":
      case "rendererFailed":
        // Only Android casts (its Cast SDK backend); the desktop never sends it.
        return;
      case "stashAdd":
        this.stashAdd(cmd.data.tracks.map((r) => r.id));
        return;
      case "stashRemove": {
        const ids = new Set(cmd.data.entry_ids);
        const removed = this.stash.filter((e) => !e.removed && ids.has(e.entryId));
        if (!removed.length) return;
        removed.forEach((e) => (e.removed = true));
        this.emitStash();
        this.stashToast(`Removed ${removed.length === 1 ? "1 song" : `${removed.length} songs`} from the stash`, removed.map((e) => e.entryId));
        return;
      }
      case "stashMove": {
        // Indices are into the list as shown (one entry per track, resolved), like the real core's.
        const shown = new Set(this.stashItems().map((x) => x.entryId));
        const live = this.stash.filter((e) => shown.has(e.entryId));
        const from = live.findIndex((e) => e.entryId === cmd.data.entry_id);
        if (from < 0) return;
        const [entry] = live.splice(from, 1);
        if (entry) live.splice(Math.min(cmd.data.to_index, live.length), 0, entry);
        this.stash = [...live, ...this.stash.filter((e) => !shown.has(e.entryId))];
        this.emitStash();
        return;
      }
      case "stashClear": {
        const removed = this.stash.filter((e) => !e.removed);
        if (!removed.length) return;
        removed.forEach((e) => (e.removed = true));
        this.emitStash();
        this.stashToast("Stash cleared", removed.map((e) => e.entryId));
        return;
      }
      case "stashRestore": {
        const ids = new Set(cmd.data.entry_ids);
        let changed = false;
        for (const e of this.stash) if (e.removed && ids.has(e.entryId)) { e.removed = false; changed = true; }
        if (changed) this.emitStash();
        return;
      }
      case "setTransitionSettings":
        this.transitions = cmd.data.settings;
        return;
      case "storeAnalysisRecord":
        return;
      case "ytmJsAnswer":
        return;
      case "setLanKey":
        return;
      default: {
        const never: never = cmd;
        void never;
      }
    }
  }

  // ---- Room diagnostics -----------------------------------------------
  /**
   * As the native core's `Query::RoomDiagnostics`, played out over about two seconds: the
   * coordinator (when connected to one) sends its version, every other device its bundle, with
   * `roomDiagnosticsChanged` along the way.
   */
  private roomDiagnosticsWaiting = new Set<(text: string) => void>();

  private roomDiagnostics(): Promise<string> {
    const requestId = `room-diag-${Date.now()}`;
    const base: RoomDiagnosticsStatus = { requestId, done: false, elapsedMs: 0, unavailable: undefined, roomAnswered: false, roomDeclined: undefined, coordinator: undefined, coordinatorLog: false, devices: [] };
    const unavailable: RoomDiagnosticsUnavailable | undefined = this.settings.get("developer.mode")?.value !== "true" ? "developerModeOff" : !this.connection.connected ? "notConnected" : undefined;
    if (unavailable) {
      this.emit({ type: "roomDiagnosticsChanged", data: { status: { ...base, done: true, unavailable } } });
      return Promise.resolve(`Other devices: not collected (${unavailable === "developerModeOff" ? "developer mode is off on this device" : "Connect is not running"}).\n`);
    }
    const others = this.devices.filter((d) => !d.isSelf);
    const viaCoordinator = this.connection.tier === "coordinator";
    const source = (id: string, name: string, state: DiagnosticsSourceState, partsReceived: number, parts: number): DiagnosticsSourceStatus => ({ id, name, state, partsReceived, parts, bytes: partsReceived * 131_072, reason: undefined });
    const started = Date.now();
    const status = (step: number): RoomDiagnosticsStatus => ({
      ...base,
      done: step >= 4,
      elapsedMs: Date.now() - started,
      roomAnswered: step >= 1,
      coordinator: viaCoordinator && step >= 1 ? source("coordinator", "Coordinator", "received", 1, 1) : undefined,
      devices: step >= 1 ? others.map((d) => source(d.id, d.name, step >= 3 ? "received" : step >= 2 ? "receiving" : "waiting", step >= 3 ? 3 : step >= 2 ? 1 : 0, step >= 2 ? 3 : 0)) : [],
      // The fake coordinator keeps reports for everyone.
      reportUpload: viaCoordinator && step >= 1,
    });
    return new Promise((resolve) => {
      // Settled at shutdown too (later() never fires then), so nobody waits on it forever.
      this.roomDiagnosticsWaiting.add(resolve);
      this.emit({ type: "roomDiagnosticsChanged", data: { status: status(0) } });
      for (const step of [1, 2, 3]) this.later(step * 500, () => this.emit({ type: "roomDiagnosticsChanged", data: { status: status(step) } }));
      this.later(2000, () => {
        this.emit({ type: "roomDiagnosticsChanged", data: { status: status(4) } });
        const sections = [viaCoordinator ? "Coordinator\n-----------\nhocket-coordinator (fake)\n" : "", ...others.map((d) => `Device: ${d.name} (${d.id})\n${"-".repeat(d.name.length + d.id.length + 11)}\n(the fake core's stand-in for ${d.name}'s bundle)\n`)];
        this.roomDiagnosticsWaiting.delete(resolve);
        resolve(`Other devices in the Connect room (${others.length} of ${others.length} sent a bundle, 2.0 s)\n\n${sections.filter(Boolean).join("\n")}`);
      });
    });
  }

  // ---- Report upload ---------------------------------------------------
  /**
   * As the native core's report upload, played out over about 1.5 s in steps. A note starting
   * with "fail:" fails once at about half way (network), so e2e can see Retry.
   */
  private startReportUpload(note: string, bundle: string, attachments: ReportAttachment[]): void {
    if (this.reportUpload?.status.state === "uploading") {
      this.emit({ type: "log", data: { level: "warn", target: "fake_core::report", message: "a report is already uploading: ignored" } });
      return;
    }
    // The previous one (done or failed) goes: a new upload replaces it.
    this.finishReportUpload(false);
    let total = new TextEncoder().encode(bundle).length;
    for (const a of attachments) {
      try {
        total += statSync(a.path).size;
      } catch {
        /* the native core fails with `unreadable`; the fake one doesn't mind */
      }
    }
    this.reportUpload = { status: { state: "uploading", sentBytes: 0, totalBytes: total, reportId: undefined, error: undefined, errorDetail: undefined, startedAt: Date.now() }, attachments, failOnce: note.startsWith("fail:"), run: 0 };
    this.runReportUpload();
  }

  private runReportUpload(): void {
    const job = this.reportUpload;
    if (!job) return;
    const run = ++job.run;
    const steps = 6;
    const from = job.status.sentBytes;
    job.status = { ...job.status, state: "uploading", error: undefined, errorDetail: undefined, reportId: job.status.reportId ?? "R-20261101-test" };
    this.emit({ type: "reportUploadChanged", data: { status: job.status } });
    for (let step = 1; step <= steps; step++) {
      // Real time, whatever the time scale: e2e watches it go.
      this.later(step * 250 * this.opts.timeScale, () => {
        if (this.reportUpload !== job || job.run !== run || job.status.state !== "uploading") return;
        const sentBytes = Math.round(from + ((job.status.totalBytes - from) * step) / steps);
        if (job.failOnce && step === steps / 2) {
          job.failOnce = false;
          job.status = { ...job.status, sentBytes, state: "failed", error: "network", errorDetail: "fake core: connection reset" };
        } else {
          job.status = { ...job.status, sentBytes, state: step === steps ? "done" : "uploading" };
          // As the native core: the platform's copies go once the coordinator has them.
          if (step === steps) for (const a of job.attachments) if (a.deleteAfter) rmSync(a.path, { force: true });
        }
        this.emit({ type: "reportUploadChanged", data: { status: job.status } });
      });
    }
  }

  /** Dismiss: forget it, deleting the copies the platform made for it. */
  private finishReportUpload(emit = true): void {
    const job = this.reportUpload;
    if (!job) return;
    this.reportUpload = undefined;
    for (const a of job.attachments) if (a.deleteAfter) rmSync(a.path, { force: true });
    if (emit) this.emit({ type: "reportUploadChanged", data: { status: undefined } });
  }

  // ---- Lifecycle -------------------------------------------------------
  private start(): void {
    if (this.started) {
      this.emitSnapshot();
      return;
    }
    this.started = true;
    this.devices = [
      { id: this.config.deviceId, name: this.config.deviceName, platform: this.config.platform, appVersion: this.config.appVersion, playing: false, ready: false, lastSeen: Date.now(), isSelf: true },
    ];
    this.emit({ type: "started", data: { snapshot: this.snapshot() } });
    this.ticker = setInterval(() => this.tick(), 250);
    if (this.lib) this.afterServerReady();
  }

  private afterServerReady(): void {
    if (!this.lib) return;
    // A remote device that was playing something: the dormant resume offer.
    this.later(1500, () => {
      if (!this.lib) return;
      const pixel: DeviceInfo = { id: "dev-pixel8", name: "Pixel 8", platform: "android", appVersion: this.config.appVersion, playing: false, ready: false, lastSeen: Date.now() - 60_000, isSelf: false };
      if (!this.devices.some((d) => d.id === pixel.id)) this.devices.push(pixel);
      this.connection = { ...this.connection, tier: "lan", connected: true, roundTripMs: 6, peerCount: 1 };
      this.emit({ type: "devicesChanged", data: { devices: this.devices } });
      this.emit({ type: "connectionChanged", data: { state: this.connection } });
      if (!this.cur() && !this.resumeOffer) {
        const track = this.lib.tracks[42];
        if (track) {
          this.resumeOffer = { deviceName: "Pixel 8", track: summary(track), positionMs: 83_000, lastSeen: Date.now() - 60_000 };
          this.emit({ type: "resumeOfferChanged", data: { offer: this.resumeOffer } });
        }
      }
    });
  }

  private emitSnapshot(): void {
    const s = this.snapshot();
    this.emit({ type: "started", data: { snapshot: s } });
  }

  private snapshot(): Snapshot {
    return {
      account: this.account,
      session: this.sessionDocument(),
      queue: this.queueView(),
      transport: this.transport,
      connection: this.connection,
      devices: this.devices,
      jobs: this.jobs,
      problems: this.problems,
      undo: this.undoState(),
      settings: [...this.settings.values()],
      audio: this.audio,
      mediaSession: this.mediaSessionState(),
      resumeOffer: this.resumeOffer,
      sleepTimer: this.sleepTimer,
      network: this.network,
      batterySaver: this.batterySaver,
      syncProgress: undefined,
    };
  }

  private sessionDocument(): SessionDocument | undefined {
    if (!this.account) return undefined;
    return {
      schemaVersion: 1,
      sessionId: "fake-session",
      scope: `${this.account.id}:${this.account.username}`,
      revision: this.session.revision,
      updatedAt: Date.now(),
      context: this.session.context,
      history: this.session.list.slice(0, this.session.ptr),
      current: this.cur(),
      upcoming: this.session.list.slice(this.session.ptr + 1),
      shuffle: this.session.shuffle,
      repeat: this.session.repeat,
      autoplay: this.session.autoplay,
      transport: this.transport,
      savedQueues: this.savedQueues,
    };
  }

  // ---- Servers and sync ------------------------------------------------
  private emitAccount(): void {
    this.emit({ type: "accountChanged", data: { account: this.account } });
  }

  /**
   * Like the core: while signed in, only the same account (re-authentication) may sign in, or
   * anonymous YouTube Music may move to a Google account. Anything else is refused.
   */
  private maySignIn(kind: AccountInfo["kind"], id: string): boolean {
    const current = this.account;
    if (!current || current.id === id) return true;
    if (kind === "youtubeMusic" && current.kind === "youtubeMusic" && current.id === "ytm:anon") return true;
    const message = `You're signed in to ${current.name}. Log out first to use another account.`;
    this.toast(message);
    this.emit({ type: "error", data: { kind: "auth", message, detail: undefined, account_id: id } });
    return false;
  }

  /** Log out: everything account-scoped goes (the library, pins and downloads, the queue, history); device settings stay. */
  private signOut(): void {
    this.account = undefined;
    this.lib = undefined;
    this.cache = new FakeStreamCache();
    this.pins = [];
    this.filters = [];
    this.playHistory = [];
    this.savedQueues = [];
    this.stash = [];
    this.undoStack = [];
    this.redoStack = [];
    this.unsentChanges = 0;
    this.session = { list: [], ptr: 0, shuffle: false, repeat: "off", autoplay: true, revision: this.session.revision + 1 };
    this.transport = { ...this.transport, position: { positionMs: 0, takenAt: Date.now(), rate: 1, isPlaying: false }, playedMs: 0 };
    this.resumeOffer = undefined;
    this.jobs = [];
    this.problems = [];
    this.persistState({});
    this.emit({ type: "snapshot", data: { snapshot: this.snapshot() } });
    this.emitAccount();
    this.emit({ type: "storageChanged", data: { storage: this.storage() } });
  }

  /**
   * Signs in to YouTube Music (anonymous to Google keeps nothing here: the fake has no YouTube Music data).
   * Like the core, `personalise` undefined (a replay at start) keeps the anonymous account's choice.
   */
  private addYoutubeMusic(signedIn: boolean, personalise?: boolean): void {
    this.later(300, () => {
      const was = this.account?.id === "ytm:anon" && this.account.features.reportPlay;
      const personalised = !signedIn && (personalise ?? was);
      this.account = ytmAccount(signedIn, personalised);
      this.persistState({ ytm: { signedIn, personalised } });
      this.emitAccount();
      // Like the core: the answer tied to this sign-in, after its AccountChanged.
      this.emit({ type: "ytmSignedIn", data: { account_id: this.account.id } });
    });
  }

  private addServer(url: string, username: string, name: string, silent: boolean): void {
    if (!silent && !/^https?:\/\//.test(url)) {
      this.emit({ type: "error", data: { kind: "network", message: "Server URL must start with http:// or https://", detail: undefined } });
      return;
    }
    if (!silent && username.toLowerCase() === "wrong") {
      // Like the core: a failed probe is Error + toast only; no ServersChanged, no job, no problem.
      this.later(600, () => {
        this.toast("Couldn't reach the server: authentication failed: Wrong username or password", "error");
        this.emit({ type: "error", data: { kind: "auth", message: "server probe failed", detail: "authentication failed: Wrong username or password" } });
      });
      return;
    }
    // The core's AccountId, as credentials are keyed.
    const id = accountIdFor(url, username);
    const server: AccountInfo = {
      id,
      kind: "navidrome",
      source: id,
      features: { librarySync: true, search: true, browse: true, stream: true, download: true, transcode: true, coverArt: true, star: true, rate: true, playlists: true, smartPlaylists: true, reportPlay: true, lyrics: true, radio: true, homeShelves: false, share: true },
      url,
      username,
      name,
      capabilities: { serverVersion: "0.63.1", openSubsonic: true, extensions: ["transcodeOffset", "formPost", "songLyrics", "sonicSimilarity"], transcodeOffset: true, formPost: true, songLyrics: true, sonicSimilarity: true, apiKeyAuthentication: false, transcodingExtension: true, nativeApi: true, meetsFloor: true },
      lastSync: undefined,
      reachable: true,
    };
    this.account = server;
    this.lib = generateLibrary(id, this.opts.seed, this.opts.trackCount);
    this.cache = new FakeStreamCache(this.lib.tracks);
    // The seeded cache respects the budget, like one the core has been keeping.
    this.cache.evict(this.lib.tracksById, this.cacheBudget().bytes);
    this.pins = this.lib.albums.filter((a) => a.offline === "downloaded").map((a) => ({ target: { type: "album", data: { id: a.id } }, label: `${a.artist} — ${a.name}`, coverArt: a.coverArt, trackCount: a.songCount, downloadedCount: a.songCount, bytes: a.durationMs * 120, createdAt: Date.now() - 86_400_000, transcoded: false, failedCount: 0, state: "done" as const }));
    const firstPl = this.lib.playlists[0];
    if (firstPl) this.pins.push({ target: { type: "playlist", data: { id: firstPl.playlist.id } }, label: firstPl.playlist.name, coverArt: firstPl.playlist.coverArt, trackCount: firstPl.trackIds.length, downloadedCount: firstPl.trackIds.length, bytes: firstPl.playlist.durationMs * 100, createdAt: Date.now() - 3 * 86_400_000, transcoded: true, failedCount: 0, state: "done" });
    this.filters = [
      ...builtinFilters(),
      { id: "flt-1", name: "Loved, last 90 days", root: { type: "all", data: [{ type: "rule", data: { field: "loved", op: "isTrue", value: { type: "bool", data: true } } }, { type: "rule", data: { field: "lastPlayed", op: "inTheLast", value: { type: "days", data: 90 } } }] }, sort: "lastPlayed" as unknown as SortOrder, descending: true, limit: undefined },
      { id: "flt-2", name: "Downloaded high energy", root: { type: "all", data: [{ type: "rule", data: { field: "downloaded", op: "isTrue", value: { type: "bool", data: true } } }, { type: "rule", data: { field: "energy", op: "gt", value: { type: "number", data: 0.7 } } }] }, sort: "energy", descending: true, limit: 100 },
    ];
    this.filters.find((f) => f.id === "flt-1")!.sort = "playCount";
    this.playHistory = this.seedHistory();
    if (!silent) {
      this.persistState({ server: { url, username, name } });
      this.later(400, () => {
        this.emitAccount();
        this.emit({ type: "filtersChanged", data: { filters: this.filters } });
        this.emit({ type: "storageChanged", data: { storage: this.storage() } });
        this.runSyncJob(true);
        if (this.started) this.afterServerReady();
      });
    } else {
      // Last synced an hour ago.
      server.lastSync = Date.now() - 3_600_000;
      server.lastSyncTracks = this.lib?.tracks.length;
    }
  }

  /** Remember the account across restarts, as the core's database does (never the password). */
  private persistState(state: { server?: { url: string; username: string; name: string }; ytm?: { signedIn: boolean; personalised?: boolean } }): void {
    try {
      writeFileSync(join(this.config.dataDir, "fake-core-state.json"), JSON.stringify(state));
    } catch {
      /* best effort */
    }
  }

  private runSyncJob(full: boolean): void {
    const server = this.account;
    if (!server || !this.lib) return;
    const total = this.lib.tracks.length;
    const job: Job = { id: newId("job"), kind: "librarySync", label: full ? `Full sync · ${server.name}` : `Quick sync · ${server.name}`, ...this.jobStart(this.serverWait()), done: 0, total, failed: 0, createdAt: Date.now(), updatedAt: Date.now(), cancellable: true };
    this.jobs.unshift(job);
    this.emitJobs();
    const phases = ["artists", "albums", "tracks", "playlists"];
    let phaseIdx = 0;
    const step = () => {
      if (job.state === "cancelled") return;
      if (job.state === "paused" || this.hold(job, this.serverWait())) {
        this.later(300, step);
        return;
      }
      job.done = Math.min(total, job.done + Math.ceil(total / 12));
      job.updatedAt = Date.now();
      phaseIdx = Math.min(phases.length - 1, Math.floor((job.done / total) * phases.length));
      this.emit({ type: "syncProgress", data: { progress: { serverId: server.id, phase: phases[phaseIdx] ?? "tracks", done: job.done, total, readyTables: phases.slice(0, phaseIdx), finished: false } } });
      this.emitJobs();
      if (job.done >= total) {
        job.state = "done";
        job.updatedAt = Date.now();
        server.lastSync = Date.now();
        server.lastSyncTracks = total;
        this.emit({ type: "syncProgress", data: { progress: { serverId: server.id, phase: "done", done: total, total, readyTables: phases, finished: true } } });
        this.emitAccount();
        this.emit({ type: "libraryChanged", data: { server_id: server.id, tables: [], ids: [] } });
        this.emitJobs();
        return;
      }
      this.later(250, step);
    };
    this.later(250, step);
  }

  // ---- Queue -----------------------------------------------------------
  /** Track references for this (single-account) library's ids. */
  private refs(ids: string[]): TrackRef[] {
    const source = this.account?.id ?? "";
    return ids.map((id) => ({ source, id }));
  }

  private contextTracks(ctx: QueueContext): string[] {
    if (!this.lib) return [];
    if (ctx.tracks && ctx.tracks.length) return ctx.tracks.map((t) => t.id);
    const k = ctx.kind;
    switch (k.type) {
      case "album":
        return this.lib.albumTracks.get(k.data.id) ?? [];
      case "artist":
        return (this.lib.artistAlbums.get(k.data.id) ?? []).flatMap((a) => this.lib?.albumTracks.get(a) ?? []);
      case "playlist":
        return this.lib.playlists.find((p) => p.playlist.id === k.data.id)?.trackIds ?? [];
      case "genre":
        return this.lib.tracks.filter((t) => t.genre === k.data.name).map((t) => t.id);
      case "filter":
        return this.evaluateFilter(k.data.filter).map((t) => t.id);
      case "adHoc":
      case "autoplay":
        return (ctx.tracks ?? []).map((t) => t.id);
    }
  }

  private cur(): QueueItem | undefined {
    return Q.currentItem(this.session);
  }

  /** The Queue section setting: with it off, Play next is not `queued` and Add to queue isn't offered. */
  private queueSection(): boolean {
    return this.setting<boolean>("queue.section", true);
  }

  private fresh(trackId: string, source: QueueSource, added: boolean): QueueItem {
    return { key: newKey(), track: { source: this.account?.id ?? "", id: trackId }, source, unavailable: false, added, queued: false, ordinal: 0 };
  }

  private playContext(ctx: QueueContext, startIndex: number | undefined, shuffle: boolean, saveOutgoing: boolean): void {
    if (!this.lib) return;
    const tracks = this.contextTracks(ctx);
    if (!tracks.length) return;
    const resolved: QueueContext = { ...ctx, tracks: this.refs(tracks) };
    const before = this.captureSession();
    const outgoingPos = this.positionNow();
    if (saveOutgoing) this.autoSaveQueue();
    // A new context replaces the whole list (group included).
    const list = tracks.map((t, i) => ({ ...this.fresh(t, { type: "context", data: { index: i } }, false), ordinal: i }));
    const start = startIndex === undefined ? undefined : Math.min(startIndex, tracks.length - 1);
    let ptr = start ?? 0;
    if (shuffle) {
      const seed = newSeed();
      if (start !== undefined) {
        // The chosen track plays first; the rest follow shuffled.
        const [chosen] = list.splice(start, 1);
        Q.shuffleInPlace(list, seed);
        list.unshift(chosen!);
      } else Q.shuffleInPlace(list, seed);
      ptr = 0;
    }
    this.session = { ...this.session, context: resolved, list, ptr, shuffle, revision: this.session.revision + 1 };
    this.loadCurrent(0, true);
    this.albumMoved();
    this.pushUndo(`Play ${ctx.label}`, () => {
      this.restoreSession(before);
      this.seek(outgoingPos);
      return undefined;
    }, () => this.playContext(resolved, startIndex, shuffle, false), undefined, true);
    this.emitAll();
  }

  /** Play next / Add to queue / Play later, of tracks or of queue entries (`keys`). */
  private insert(trackIds: string[], keys: string[], placement: Q.QueuePlacement): void {
    if (!this.lib) return;
    const ids = trackIds.filter((id) => this.lib?.tracksById.has(id));
    if (!ids.length && !keys.length) return;
    const s = this.session;
    if (!s.context && !s.list.length && !keys.length) {
      // Nothing to queue behind: this becomes the queue and starts playing.
      this.playContext(this.adhocContext(ids), 0, false, false);
      return;
    }
    const probe = clone(s);
    if (!Q.queueItems(probe, ids, keys, placement, true, (t) => this.fresh(t, { type: "inserted" }, true))) return;
    const label = placement === "next" ? "Play next" : placement === "group" ? "Add to queue" : "Play later";
    const hadCurrent = Q.hasCurrent(s);
    this.withUndo(`${label} (${ids.length + keys.length})`, () => {
      Q.queueItems(this.session, ids, keys, placement, this.queueSection(), (t) => this.fresh(t, { type: "inserted" }, true));
      if (!hadCurrent && Q.hasCurrent(this.session)) this.loadCurrent(0, true);
    });
  }

  private adhocContext(tracks: string[]): QueueContext {
    return { source: this.session.context?.source ?? this.account?.id ?? "", kind: { type: "adHoc", data: { label: "Queue" } }, label: "Queue", sort: "default", tracks: this.refs(tracks) };
  }

  /** Move the pointer onto an entry; the list is untouched. */
  private jumpTo(key: string): void {
    if (Q.indexOfKey(this.session, key) < 0) return;
    this.withUndo("Jump in queue", () => {
      Q.jump(this.session, key);
      this.loadCurrent(0, true);
    });
  }

  private removeItems(keys: string[]): void {
    if (!this.session.list.some((i) => keys.includes(i.key))) return;
    this.withUndo(`Remove ${keys.length} from queue`, () => {
      const r = Q.removeKeys(this.session, keys);
      if (r.currentRemoved) {
        this.loadCurrent(0, this.transport.position.isPlaying && Q.hasCurrent(this.session));
        if (r.stopped) this.stop();
      }
    });
  }

  /** Insert tracks (or queue entries by key) directly after `after`, in or out of the group: a library drop. */
  private insertAfter(trackIds: string[], keys: string[], after: string, inGroup: boolean): void {
    if (!this.lib) return;
    const ids = trackIds.filter((id) => this.lib?.tracksById.has(id));
    if (!ids.length && !keys.length) return;
    const fresh = (t: string) => this.fresh(t, { type: "inserted" }, true);
    if (!Q.insertItems(clone(this.session), ids, keys, after, inGroup, fresh)) return;
    this.withUndo(`Add to queue (${ids.length + keys.length})`, () => {
      Q.insertItems(this.session, ids, keys, after, inGroup, fresh);
    });
  }

  private moveItem(key: string, after: string, inGroup: boolean): void {
    if (!Q.moveItem(clone(this.session), key, after, inGroup)) return;
    this.withUndo("Reorder queue", () => {
      Q.moveItem(this.session, key, after, inGroup);
    });
  }

  /** Clear: the outgoing list is saved; only the current entry stays, as a one-song queue. */
  private clearQueue(): void {
    this.withUndo("Clear queue", () => {
      this.autoSaveQueue();
      const s = this.session;
      const cur = Q.currentItem(s);
      s.shuffle = false;
      if (cur) {
        s.context = this.adhocContext([cur.track.id]);
        s.list = [{ ...cur, source: { type: "context", data: { index: 0 } }, queued: false, ordinal: 0 }];
        s.ptr = 0;
      } else {
        s.context = undefined;
        s.list = [];
        s.ptr = 0;
      }
    }, true);
  }

  private setShuffle(enabled: boolean): void {
    this.withUndo(enabled ? "Shuffle on" : "Shuffle off", () => {
      Q.setShuffle(this.session, enabled, newSeed());
    });
  }

  /** Something autoplay would pick after the current track, or nothing. */
  private autoplayPick(): RelatedTrack | undefined {
    const s = this.session;
    const cur = Q.currentItem(s);
    if (!this.lib || !cur) return undefined;
    const seedTrack = this.lib.tracksById.get(cur.track.id);
    // Offline, autoplay picks from what plays offline (the core's offline autoplay).
    const offline = this.isOffline();
    const played = new Set(s.list.slice(0, s.ptr + 1).map((h) => h.track.id));
    const fresh = (id: string) => !played.has(id);
    let pick = this.related(seedTrack?.id ?? "", 5).find((r) => fresh(r.track.id) && (!offline || this.playsOffline(r.track)));
    if (!pick && offline) {
      const t = this.lib.tracks.find((x) => this.playsOffline(x) && fresh(x.id));
      if (t) pick = { track: summary(t), provider: "random", reason: "Available offline", score: undefined };
    }
    return pick;
  }

  /** Next: the pointer moves one playable entry on; nothing is consumed. At the end, autoplay appends or playback stops. */
  private next(userInitiated: boolean): void {
    const s = this.session;
    if (!Q.hasCurrent(s)) return;
    if (s.repeat === "one" && !userInitiated) {
      this.loadCurrent(0, true);
      return;
    }
    this.recordPlay();
    let step = Q.advance(s);
    if (!step.moved && s.autoplay) {
      const pick = this.autoplayPick();
      if (pick) {
        const at = s.list.length;
        s.list.push(this.fresh(pick.track.id, { type: "autoplay", data: { provider: pick.provider, reason: pick.reason, score: pick.score } }, false));
        Q.ordinalsAtEnd(s, at, 1);
        step = Q.advance(s);
      }
    }
    Q.settle(s);
    s.revision += 1;
    if (step.moved) this.loadCurrent(0, this.transport.position.isPlaying);
    else this.stop();
    this.albumMoved();
    this.emitAll();
  }

  /**
   * Where an album was left, read from its queue as the core's `album_resume::point` does: none when
   * it isn't an album, autoplay took over, or the album's last track to come is (nearly) over.
   */
  private resumePoint(ctx: QueueContext | undefined, history: QueueItem[], cur: QueueItem | undefined, upcoming: QueueItem[], trackCount: number, positionMs: number, updatedAt: number): AlbumResumePoint | undefined {
    if (ctx?.kind.type !== "album" || !cur || cur.source.type === "autoplay") return undefined;
    let index = 0;
    if (cur.source.type === "context") index = cur.source.data.index;
    else {
      for (let i = history.length - 1; i >= 0; i--) {
        const src = history[i]!.source;
        if (src.type === "context") {
          index = src.data.index;
          break;
        }
      }
    }
    const durationMs = this.lib?.tracksById.get(cur.track.id)?.durationMs ?? 0;
    const more = upcoming.some((i) => i.source.type === "context");
    const kept = history.length > 0 || upcoming.length > 0;
    const last = !more && (kept || index + 1 >= trackCount);
    if (cur.source.type === "context") {
      if (last && durationMs > 0 && positionMs + 5_000 >= durationMs) return undefined;
    } else if (last && history.some((i) => i.source.type === "context")) {
      // Songs added after the album's last track: the album itself is done.
      return undefined;
    }
    return { source: ctx.source, albumId: ctx.kind.data.id, trackId: cur.track.id, trackIndex: index, positionMs, durationMs, updatedAt };
  }

  private savedPoint(q: SavedQueue): AlbumResumePoint | undefined {
    return this.resumePoint(q.context, q.history, q.current, q.upcoming, q.trackCount, q.positionMs, q.lastInteractedAt);
  }

  private livePoint(): AlbumResumePoint | undefined {
    const s = this.session;
    return this.resumePoint(s.context, s.list.slice(0, s.ptr), Q.currentItem(s), s.list.slice(s.ptr + 1), s.context?.tracks?.length ?? 0, Math.round(this.positionNow()), Date.now());
  }

  private playingAlbum(): string | undefined {
    const ctx = this.session.context;
    return ctx?.kind.type === "album" ? ctx.kind.data.id : undefined;
  }

  /** The saved queue an album resumes from: its most recently left one with something to resume. */
  private resumeQueue(albumId: string): SavedQueue | undefined {
    return this.savedQueues
      .filter((q) => q.context.kind.type === "album" && q.context.kind.data.id === albumId && this.savedPoint(q))
      .sort((a, b) => b.lastInteractedAt - a.lastInteractedAt)[0];
  }

  private albumResumePoint(albumId: string): AlbumResumePoint | undefined {
    if (!this.resumesEnabled()) return undefined;
    if (this.playingAlbum() === albumId) return this.livePoint();
    const q = this.resumeQueue(albumId);
    return q && this.savedPoint(q);
  }

  /** Every album the saved queues (and the playing album) can resume, most recently left first. */
  private albumResumePoints(): AlbumResumePoint[] {
    if (!this.resumesEnabled()) return [];
    const out = new Map<string, AlbumResumePoint>();
    for (const q of this.savedQueues) {
      const p = this.savedPoint(q);
      const had = p && out.get(p.albumId);
      if (p && (!had || had.updatedAt < p.updatedAt)) out.set(p.albumId, p);
    }
    // The playing album is read from the playing queue, even when it has nothing left to resume.
    const playing = this.playingAlbum();
    if (playing) out.delete(playing);
    const live = this.livePoint();
    if (live) out.set(live.albumId, live);
    return [...out.values()].sort((a, b) => b.updatedAt - a.updatedAt);
  }

  /** The playing album moved on, paused or ended: where it would resume changed. */
  private albumMoved(): void {
    if (this.playingAlbum()) this.emitAlbumResumes();
  }

  private resumesEnabled(): boolean {
    const raw = this.settings.get("playback.resumeAlbums")?.value;
    return raw === undefined || raw === "true";
  }

  /** Previous; `restart` false is PreviousTrack, which never restarts a track it can go back from. */
  private previous(restart = true): void {
    const s = this.session;
    if ((restart && this.positionNow() >= 3000) || !Q.stepBack(s)) {
      this.seek(0);
      return;
    }
    s.revision += 1;
    this.loadCurrent(0, this.transport.position.isPlaying);
    this.emitAll();
  }

  private markUnavailable(key: string): void {
    const s = this.session;
    const i = Q.indexOfKey(s, key);
    if (i < 0) return;
    s.list[i]!.unavailable = true;
    if (i === s.ptr) {
      this.playerNotice = undefined;
      this.setNotice("couldNotPlaySkipped", this.trackTitle(s.list[i]!.track.id));
      this.next(true);
    } else this.emitQueue();
  }

  private loadCurrent(positionMs: number, play: boolean): void {
    // Anything but the handover itself (a skip, playing something else) cuts the transition.
    if (!this.handingOver) this.mix = undefined;
    const cur = this.cur();
    if (this.skipIfUnavailableOffline(cur, play)) return;
    this.transport = {
      ...this.transport,
      lease: { owner: this.config.deviceId, epoch: this.transport.lease.epoch + 1, expiresAt: Date.now() + 20_000 },
      position: { positionMs, takenAt: Date.now(), rate: 1, isPlaying: play && !!cur },
      buffering: false,
      playedMs: 0,
    };
    this.consecutiveFailures = 0;
    this.cacheFilledKey = undefined;
    const curTrack = cur ? this.lib?.tracksById.get(cur.track.id) : undefined;
    if (curTrack && play) this.cache.playStarted(curTrack);
    // The offline notices stay until something has played a moment (tick), like the core's clear on Playing.
    if (cur && this.playerNotice && !cur.unavailable && this.playerNotice !== "offlineSkipping") {
      this.setNotice(undefined);
    }
    this.emitNowPlaying();
    this.emitTransport();
    if (cur) this.emitLyrics(cur.track.id);
  }

  /**
   * Offline, an item that is neither downloaded nor complete in the cache is
   * skipped as unavailable (the core's skip_if_unavailable_offline); a run of
   * skips that empties the queue says nothing is available offline.
   */
  private skipIfUnavailableOffline(cur: QueueItem | undefined, play: boolean): boolean {
    if (!cur) {
      if (this.offlineSkips > 0) {
        this.offlineSkips = 0;
        this.setNotice("nothingAvailableOffline");
      }
      return false;
    }
    const t = this.lib?.tracksById.get(cur.track.id);
    if (!this.isOffline() || !t || this.playsOffline(t)) {
      this.offlineSkips = 0;
      return false;
    }
    this.offlineSkips += 1;
    if (this.offlineSkips > MAX_OFFLINE_SKIPS) {
      this.offlineSkips = 0;
      this.transport.position = { positionMs: 0, takenAt: Date.now(), rate: 1, isPlaying: false };
      this.setNotice("nothingAvailableOffline");
      this.emitTransport();
      return true;
    }
    if (this.playerNotice !== "offlineSkipping") this.setNotice("offlineSkipping");
    cur.unavailable = true;
    this.transport = { ...this.transport, position: { positionMs: 0, takenAt: Date.now(), rate: 1, isPlaying: play }, playedMs: 0 };
    // Skipped on the next turn, never from inside the load.
    this.later(0, () => {
      if (this.cur()?.key !== cur.key) return;
      this.next(false);
      // Next doesn't move past the end of the list (the pointer stays on the last entry):
      // skipping ran out of queue, so nothing in it is available offline.
      if (this.cur()?.key === cur.key && this.offlineSkips > 0) {
        this.offlineSkips = 0;
        this.setNotice("nothingAvailableOffline");
      }
    });
    return true;
  }

  private setPlaying(playing: boolean): void {
    if (!this.cur()) {
      if (playing && this.resumeOffer) this.resumeHere();
      return;
    }
    const pos = this.positionNow();
    // The transition's clock holds while paused, like the position's.
    if (this.mix) this.mix = { ...this.mix, elapsedMs: this.mixElapsed(this.mix), at: Date.now() };
    this.transport.position = { positionMs: pos, takenAt: Date.now(), rate: 1, isPlaying: playing };
    if (!this.transport.lease.owner) this.transport.lease = { owner: this.config.deviceId, epoch: this.transport.lease.epoch + 1, expiresAt: Date.now() + 20_000 };
    if (!playing) this.albumMoved();
    this.emitTransport();
  }

  private stop(): void {
    this.mix = undefined;
    this.transport.position = { positionMs: 0, takenAt: Date.now(), rate: 1, isPlaying: false };
    this.emitTransport();
    this.emitNowPlaying();
  }

  private seek(ms: number): void {
    const cur = this.currentTrack();
    const max = cur?.durationMs ?? 0;
    const pos = Math.max(0, Math.min(max, Math.round(ms)));
    // A seek cuts the transition, as the core's does.
    this.mix = undefined;
    this.transport.position = { ...this.transport.position, positionMs: pos, takenAt: Date.now() };
    if (!this.transport.position.isPlaying) this.albumMoved();
    this.emitTransport();
  }

  private positionNow(): number {
    const p = this.transport.position;
    if (!p.isPlaying) return p.positionMs;
    return p.positionMs + (Date.now() - p.takenAt) * p.rate;
  }

  private tick(): void {
    const cur = this.currentTrack();
    if (!cur || !this.transport.position.isPlaying) return;
    const pos = this.positionNow();
    this.transport.playedMs += 250;
    if (this.transport.playedMs >= 3000 && this.playerNotice === "offlineSkipping" && !this.cur()?.unavailable) this.setNotice(undefined);
    this.fillCache();
    if (this.mixTick(cur, pos)) return;
    if (this.sleepTimer?.endsAt !== undefined && Date.now() >= this.sleepTimer.endsAt) {
      this.sleepTimer = undefined;
      this.emit({ type: "sleepTimerChanged", data: { timer: undefined } });
      this.setPlaying(false);
      return;
    }
    if (pos >= cur.durationMs) {
      if (this.sleepTimer?.stopAtEndOfTrack) {
        this.sleepTimer = undefined;
        this.emit({ type: "sleepTimerChanged", data: { timer: undefined } });
        this.setPlaying(false);
        return;
      }
      this.next(false);
      return;
    }
    // Like the core's BackendReport::Position: a fresh stamp about once a second while playing.
    const now = Date.now();
    if (now - this.lastPositionEmit >= 1000) {
      this.lastPositionEmit = now;
      this.transport = { ...this.transport, position: { ...this.transport.position, positionMs: pos, takenAt: now }, transition: this.mixTransition() };
      this.emit({ type: "transportChanged", data: { transport: this.transport } });
    }
  }

  /** The fade length the transition settings ask for, or 0 for none. */
  private mixFadeMs(): number {
    if (this.transitions.mode === "autoMix") return AUTOMIX_FADE_MS;
    if (this.transitions.mode === "crossfade") return Math.min(12, Math.max(1, this.transitions.crossfadeSeconds)) * 1000;
    return 0;
  }

  private mixElapsed(m: NonNullable<FakeCore["mix"]>): number {
    const e = this.transport.position.isPlaying ? m.elapsedMs + Math.max(0, Date.now() - m.at) : m.elapsedMs;
    return Math.min(m.fadeMs, e);
  }

  /** As the core's `active_transition_api`: what `transport.transition` reports. */
  private mixTransition(): TransportState["transition"] {
    const m = this.mix;
    if (!m) return undefined;
    const elapsedMs = this.mixElapsed(m);
    if (m.handedOver && elapsedMs >= m.fadeMs) return undefined;
    return { fromKey: m.fromKey, toKey: m.toKey, fromCoverArt: m.fromCoverArt, toCoverArt: m.toCoverArt, startMs: 0, endMs: m.fadeMs, elapsedMs: Math.round(elapsedMs), takenAt: Date.now(), isPlaying: this.transport.position.isPlaying };
  }

  /**
   * With a transition mode on, a fade's length before the end of the track: report a transition
   * into the next item, hand over halfway through it, and drop it once it has run out. True when
   * this tick handed over (the tick is done).
   */
  private mixTick(cur: Track, pos: number): boolean {
    const m = this.mix;
    if (m) {
      const elapsed = this.mixElapsed(m);
      // Before the handover, the queue or the settings changed under the mix (something else
      // plays next, repeat one, stop at the end): the core cancels it, and the track ends as usual.
      const next = this.session.list[this.session.ptr + 1];
      if (!m.handedOver && (next?.key !== m.toKey || this.session.repeat === "one" || this.sleepTimer?.stopAtEndOfTrack)) {
        this.mix = undefined;
        this.emitTransport();
        return false;
      }
      if (!m.handedOver && elapsed >= m.fadeMs / 2) {
        this.mix = { ...m, elapsedMs: elapsed, at: Date.now(), handedOver: true };
        this.handingOver = true;
        try {
          this.next(false);
        } finally {
          this.handingOver = false;
        }
        return true;
      }
      if (m.handedOver && elapsed >= m.fadeMs) {
        this.mix = undefined;
        this.emitTransport();
      }
      return false;
    }
    const fadeMs = this.mixFadeMs();
    if (!fadeMs || this.session.repeat === "one" || this.sleepTimer?.stopAtEndOfTrack) return false;
    if (pos < cur.durationMs - fadeMs || pos >= cur.durationMs - fadeMs / 2) return false;
    const from = this.cur();
    const to = this.session.list[this.session.ptr + 1];
    if (!from || !to || to.unavailable) return false;
    const cover = (item: QueueItem) => this.lib?.tracksById.get(item.track.id)?.coverArt;
    // Started where the fade would have begun, so a late tick doesn't shorten it.
    const elapsedMs = Math.max(0, pos - (cur.durationMs - fadeMs));
    this.mix = { fromKey: from.key, toKey: to.key, fromCoverArt: cover(from), toCoverArt: cover(to), fadeMs, elapsedMs, at: Date.now(), handedOver: false };
    this.emitTransport();
    return false;
  }

  private currentTrack(): Track | undefined {
    const id = this.cur()?.track.id;
    return id ? this.lib?.tracksById.get(id) : undefined;
  }

  private trackTitle(id: string): string {
    return this.lib?.tracksById.get(id)?.title ?? id;
  }

  private recordPlay(): void {
    const t = this.currentTrack();
    if (!t) return;
    const played = this.transport.playedMs;
    if (played < 30_000 && played < t.durationMs / 2) return;
    t.playCount += 1;
    t.lastPlayed = Date.now();
    this.playHistory.unshift({ track: summary(t), playedAt: Date.now(), playedMs: played, scrobbled: true, deviceId: this.config.deviceId });
  }

  /** The windowed view (`start`/`count` for Query.QueueRange; default 100 rows either side of the pointer). */
  private queueView(range?: { start: number; count: number }): QueueView {
    const s = this.session;
    const d = range ? Q.deriveRange(s, range.start, range.count) : Q.deriveWindow(s, VIEW_BEFORE, VIEW_AFTER);
    const entry = (item: QueueItem, inGroup = false): QueueEntry => {
      const t = this.lib?.tracksById.get(item.track.id);
      const track: TrackSummary = t ? summary(t) : { id: item.track.id, serverId: s.context?.source ?? "", title: item.track.id, durationMs: 0, rating: 0, loved: false, offline: "none" };
      return { item, track, inGroup, autoplay: item.source.type === "autoplay" };
    };
    return {
      contextLabel: s.context?.label,
      savedQueueId: this.currentSavedQueue()?.id,
      entries: d.entries.map((e) => entry(e.item, e.inGroup)),
      windowStart: d.windowStart,
      total: d.total,
      historyCount: d.historyCount,
      currentIndex: d.currentIndex,
      groupCount: d.groupCount,
      totalUpcoming: d.totalUpcoming,
      current: d.current ? entry(d.current) : undefined,
      shuffle: s.shuffle,
      repeat: s.repeat,
      autoplay: s.autoplay,
      wrapNext: d.wrapNext ? entry(d.wrapNext) : undefined,
      previous: d.previous ? entry(d.previous) : undefined,
    };
  }

  // ---- Saved queues ----------------------------------------------------
  private contextIdentity(ctx: QueueContext): string {
    const k = ctx.kind;
    switch (k.type) {
      case "album":
      case "artist":
      case "playlist":
        return `${k.type}:${k.data.id}`;
      case "genre":
        return `genre:${k.data.name}`;
      case "filter":
        return `filter:${k.data.filter.id}`;
      case "adHoc":
        return `adhoc:${hash32((ctx.tracks ?? []).map((t) => t.id).join(","))}`;
      case "autoplay":
        return "autoplay";
    }
  }

  /** The saved queue holding the playing queue's context (the core's `QueueView::saved_queue_id`). */
  private currentSavedQueue(): SavedQueue | undefined {
    const ctx = this.session.context;
    if (!ctx) return undefined;
    const identity = this.contextIdentity(ctx);
    return this.savedQueues.find((q) => this.contextIdentity(q.context) === identity);
  }

  /** Pin the playing queue (saving it first when it has no entry) or unpin its entry. */
  private pinCurrentQueue(pinned: boolean): void {
    if (pinned) this.autoSaveQueue(true);
    const q = this.currentSavedQueue();
    if (q && q.pinned !== pinned) {
      q.pinned = pinned;
      q.updatedAt = Date.now();
    }
    this.evictSavedQueues();
    this.emitSavedQueues();
    this.emitQueue();
  }

  /** Snapshot the outgoing list (the core's `snapshot_parts`): skips trivial queues and ones with nothing current. */
  private autoSaveQueue(pin = false): void {
    const s = this.session;
    const cur = Q.currentItem(s);
    if (!s.context || !cur || s.list.length <= 1) return;
    const existing = this.currentSavedQueue();
    // As the core's upsert: at cap 0 only an existing entry (a pinned one) is refreshed.
    if (this.savedQueueCap === 0 && !pin && !existing) return;
    const cover = this.currentTrack()?.coverArt;
    const historyStart = Math.max(0, s.ptr - SNAPSHOT_HISTORY);
    const tooLong = s.list.length - historyStart > SNAPSHOT_MAX_ENTRIES;
    const snap: SavedQueue = {
      id: existing?.id ?? newId("sq"),
      context: { ...s.context, tracks: s.context.kind.type === "adHoc" ? s.context.tracks : [] },
      label: s.context.label,
      history: tooLong ? [] : clone(s.list.slice(historyStart, s.ptr)),
      current: clone(cur),
      upcoming: tooLong ? [] : clone(s.list.slice(s.ptr + 1)),
      shuffle: s.shuffle,
      repeat: s.repeat,
      positionMs: Math.round(this.positionNow()),
      pinned: pin || (existing?.pinned ?? false),
      createdAt: existing?.createdAt ?? Date.now(),
      lastInteractedAt: Date.now(),
      updatedAt: Date.now(),
      trackCount: s.list.length,
      coverArt: cover,
    };
    this.savedQueues = [snap, ...this.savedQueues.filter((q) => q.id !== snap.id)];
    this.evictSavedQueues();
    this.emitSavedQueues();
  }

  private evictSavedQueues(): void {
    const unpinned = this.savedQueues.filter((q) => !q.pinned).sort((a, b) => b.lastInteractedAt - a.lastInteractedAt);
    const keep = new Set(unpinned.slice(0, this.savedQueueCap).map((q) => q.id));
    const month = Date.now() - 30 * 86_400_000;
    this.savedQueues = this.savedQueues.filter((q) => q.pinned || (keep.has(q.id) && q.lastInteractedAt > month));
  }

  private restoreSavedQueue(id: string): void {
    const q = this.savedQueues.find((s) => s.id === id);
    if (!q || !this.lib) return;
    const before = this.captureSession();
    this.autoSaveQueue();
    const tracks = this.contextTracks(q.context);
    let list = [...clone(q.history), ...(q.current ? [clone(q.current)] : []), ...clone(q.upcoming)];
    let ptr = q.history.length;
    if (list.length <= 1 && tracks.length) {
      // Stored without its entries (too long to keep): rebuild them around the current one.
      const cur = list[0];
      list = tracks.map((t, i) => ({ ...this.fresh(t, { type: "context", data: { index: i } }, false), ordinal: i }));
      const at = cur ? (cur.source.type === "context" && tracks[cur.source.data.index] === cur.track.id ? cur.source.data.index : tracks.indexOf(cur.track.id)) : 0;
      if (cur && at >= 0) list[at] = { ...cur, ordinal: at };
      else if (cur) list.unshift(cur);
      ptr = Math.max(0, at);
    }
    const rebuilt = list.length > 1 && q.history.length + q.upcoming.length === 0;
    this.session = {
      ...this.session,
      context: { ...q.context, tracks: this.refs(tracks) },
      list,
      ptr,
      shuffle: q.shuffle,
      repeat: q.repeat,
      revision: this.session.revision + 1,
    };
    // A rebuilt list comes back in context order: shuffle what follows the current entry, as the core does.
    if (rebuilt && q.shuffle) {
      Q.renumber(this.session);
      Q.shuffleTail(this.session, newSeed());
    }
    q.lastInteractedAt = Date.now();
    this.loadCurrent(q.positionMs, false);
    this.pushUndo(`Restore ${q.label}`, () => {
      this.restoreSession(before);
      return undefined;
    }, () => this.restoreSavedQueue(id), undefined, true);
    this.emitAll();
  }

  private saveQueueAsPlaylist(savedQueueId: string | undefined, name: string): void {
    let ids: string[];
    if (savedQueueId) {
      const q = this.savedQueues.find((s) => s.id === savedQueueId);
      if (!q) return;
      const entries = [...q.history, ...(q.current ? [q.current] : []), ...q.upcoming];
      ids = entries.length > 1 ? entries.map((i) => i.track.id) : this.contextTracks(q.context);
    } else {
      ids = this.session.list.map((i) => i.track.id);
    }
    this.createPlaylist(name, [...new Set(ids)]);
  }

  // ---- Undo ------------------------------------------------------------
  private captureSession(): { session: SessionState; transport: TransportState } {
    return { session: clone(this.session), transport: clone(this.transport) };
  }

  private restoreSession(snap: { session: SessionState; transport: TransportState }): void {
    this.session = clone(snap.session);
    this.transport = { ...clone(snap.transport), position: { ...snap.transport.position, takenAt: Date.now() } };
    this.emitAll();
  }

  private withUndo(label: string, mutate: () => void, replacesQueue = false): void {
    const before = this.captureSession();
    const selection = clone(this.selection);
    mutate();
    Q.settle(this.session);
    this.session.revision += 1;
    const after = this.captureSession();
    this.pushUndo(label, () => {
      this.restoreSession(before);
      return undefined;
    }, () => this.restoreSession(after), selection, replacesQueue);
    this.emitAll();
  }

  private pushUndo(label: string, undo: () => string | undefined, redo: () => void, selection?: ActionTarget, replacesQueue = false): void {
    const now = Date.now();
    const top = this.undoStack[this.undoStack.length - 1];
    // Coalesce rapid repeats of the same label (dragging a rating, holding a key).
    if (top && label.startsWith("Rate ") && top.label === label && top.replacesQueue === replacesQueue && now - top.at < 800) {
      top.redo = redo;
      top.at = now;
    } else {
      this.undoStack.push({ id: newId("undo"), label, at: now, replacesQueue, undo, redo, selection });
      if (this.undoStack.length > 200) this.undoStack.shift();
    }
    this.redoStack = [];
    this.emitUndo();
  }

  private undo(): void {
    const rec = this.undoStack.pop();
    if (!rec) return;
    const note = rec.undo();
    if (rec.selection) this.selection = rec.selection;
    this.redoStack.push(rec);
    this.emitUndo();
    this.emit({ type: "toast", data: { toast: { id: newId("toast"), message: note ? `Undone: ${rec.label} (${note})` : `Undone: ${rec.label}`, actionLabel: "Redo", actionCommand: JSON.stringify({ type: "redo" } satisfies Command), durationMs: 5000, undoEntryId: rec.id } } });
  }

  private redo(): void {
    const rec = this.redoStack.pop();
    if (!rec) return;
    rec.redo();
    this.undoStack.push(rec);
    this.emitUndo();
    this.emit({ type: "toast", data: { toast: { id: newId("toast"), message: `Redone: ${rec.label}`, actionLabel: "Undo", actionCommand: JSON.stringify({ type: "undo" } satisfies Command), durationMs: 5000, undoEntryId: rec.id } } });
  }

  private undoState(): UndoState {
    const top = this.undoStack[this.undoStack.length - 1];
    const rtop = this.redoStack[this.redoStack.length - 1];
    const history: UndoEntry[] = [...this.undoStack].reverse().slice(0, 20).map((u) => ({ id: u.id, label: u.label, deviceId: this.config.deviceId, at: u.at, note: undefined, replacesQueue: u.replacesQueue }));
    return { canUndo: !!top, undoLabel: top?.label, canRedo: !!rtop, redoLabel: rtop?.label, history };
  }

  private stashItems(): StashItem[] {
    const seen = new Set<string>();
    const out: StashItem[] = [];
    for (const e of this.stash) {
      if (e.removed || seen.has(e.trackId)) continue;
      seen.add(e.trackId);
      const track = this.lib?.tracksById.get(e.trackId);
      if (track) out.push({ entryId: e.entryId, addedAt: e.addedAt, track });
    }
    return out;
  }

  private emitStash(): void {
    this.emit({ type: "stashChanged", data: { items: this.stashItems() } });
  }

  private emitAlbumResumes(): void {
    this.emit({ type: "albumResumesChanged", data: { points: this.albumResumePoints() } });
  }

  private stashAdd(trackIds: string[]): void {
    const listed = new Set(this.stash.filter((e) => !e.removed).map((e) => e.trackId));
    let added = 0;
    for (const id of trackIds) {
      if (listed.has(id) || !this.lib?.tracksById.has(id)) continue;
      listed.add(id);
      this.stash.push({ entryId: newId("stash"), trackId: id, addedAt: Date.now(), removed: false });
      added++;
    }
    if (added) this.emitStash();
    this.toast(added ? `Stashed ${added === 1 ? "1 song" : `${added} songs`}` : "Already in the stash");
  }

  private stashToast(message: string, entryIds: string[]): void {
    const toast: Toast = { id: newId("toast"), message, actionLabel: "Undo", actionCommand: JSON.stringify({ type: "stashRestore", data: { entry_ids: entryIds } } satisfies Command), durationMs: 5000 };
    this.emit({ type: "toast", data: { toast } });
  }

  private toast(message: string, kind: Toast["kind"] = "info"): void {
    const toast: Toast = { id: newId("toast"), message, actionLabel: undefined, actionCommand: undefined, durationMs: 4000, kind };
    this.emit({ type: "toast", data: { toast } });
  }

  // ---- Library mutations ----------------------------------------------
  private ratingTargets(targets: RatingTarget[]): { tracks: Track[]; albums: NonNullable<FakeLibrary["albums"]> } {
    const tracks: Track[] = [];
    const albums: FakeLibrary["albums"] = [];
    for (const t of targets) {
      if (t.type === "track") {
        const tr = this.lib?.tracksById.get(t.data.id);
        if (tr) tracks.push(tr);
      } else {
        const al = this.lib?.albums.find((a) => a.id === t.data.id);
        if (al) albums.push(al);
      }
    }
    return { tracks, albums };
  }

  private setRating(targets: RatingTarget[], rating: number): void {
    const { tracks, albums } = this.ratingTargets(targets);
    const prev = new Map<string, number>([...tracks.map((t) => [t.id, t.rating] as const), ...albums.map((a) => [a.id, a.rating] as const)]);
    const apply = (r: (id: string) => number) => {
      for (const t of tracks) t.rating = r(t.id);
      for (const a of albums) a.rating = r(a.id);
      this.libraryChanged(["tracks", "albums"], [...tracks.map((t) => t.id), ...albums.map((a) => a.id)]);
      this.emitNowPlaying();
    };
    apply(() => rating);
    const bridgeOn = this.settings.get("ratings.loveBridge.enabled")?.value === "true";
    const threshold = this.settingNumber("ratings.loveBridge.threshold");
    if (bridgeOn && threshold > 0 && rating >= threshold) for (const t of tracks) t.loved = true;
    const n = tracks.length + albums.length;
    if (n > 20) this.runBulkJob("bulkRating", `Rate ${n} items`, n);
    this.pushUndo(n === 1 ? `Rate ${rating ? `${rating} star${rating === 1 ? "" : "s"}` : "cleared"}` : `Rate ${n} items`, () => {
      let changed = 0;
      for (const t of tracks) if (t.rating !== rating) changed += 1;
      apply((id) => prev.get(id) ?? 0);
      return changed ? `undid ${n - changed} of ${n}, ${changed} changed elsewhere` : undefined;
    }, () => apply(() => rating), clone(this.selection));
  }

  private setLoved(targets: RatingTarget[], loved: boolean): void {
    const { tracks, albums } = this.ratingTargets(targets);
    const prev = new Map<string, boolean>([...tracks.map((t) => [t.id, t.loved] as const), ...albums.map((a) => [a.id, a.loved] as const)]);
    const apply = (f: (id: string) => boolean) => {
      for (const t of tracks) t.loved = f(t.id);
      for (const a of albums) a.loved = f(a.id);
      this.libraryChanged(["tracks", "albums"], [...tracks.map((t) => t.id), ...albums.map((a) => a.id)]);
      this.emitNowPlaying();
    };
    apply(() => loved);
    const n = tracks.length + albums.length;
    if (n > 20) this.runBulkJob("bulkLove", `${loved ? "Love" : "Unlove"} ${n} items`, n);
    this.pushUndo(n === 1 ? (loved ? "Love" : "Unlove") : `${loved ? "Love" : "Unlove"} ${n} items`, () => {
      apply((id) => prev.get(id) ?? false);
      return undefined;
    }, () => apply(() => loved), clone(this.selection));
  }

  private runBulkJob(kind: Job["kind"], label: string, total: number): void {
    const job: Job = { id: newId("job"), kind, label, ...this.jobStart(this.serverWait()), done: 0, total, failed: 0, createdAt: Date.now(), updatedAt: Date.now(), cancellable: true };
    this.jobs.unshift(job);
    this.emitJobs();
    const step = () => {
      if (job.state === "cancelled") return;
      if (job.state === "paused" || this.hold(job, this.serverWait())) {
        this.later(300, step);
        return;
      }
      job.done = Math.min(total, job.done + Math.max(1, Math.ceil(total / 10)));
      job.updatedAt = Date.now();
      if (job.done >= total) {
        // One in ~3 bulk jobs finishes with a couple of problems, so the
        // "finished with problems" state is exercised.
        if (total > 40 && hash32(job.id) % 3 === 0) {
          job.failed = 2;
          job.state = "failed";
          job.updatedAt = Date.now();
          this.problems.push({ id: newId("prb"), jobId: job.id, summary: `${label}: 2 items couldn't be saved`, detail: "Server returned 503 for setRating; the outbox will retry", createdAt: Date.now(), retryable: true });
          this.emitProblems();
        } else {
          job.state = "done";
          job.updatedAt = Date.now();
        }
      }
      this.emitJobs();
      if (job.state === "running") this.later(200, step);
    };
    this.later(200, step);
  }

  private createPlaylist(name: string, trackIds: string[], smart = false, filter?: Filter): void {
    if (!this.lib) return;
    const id = newId("pl");
    const durationMs = trackIds.reduce((s, tid) => s + (this.lib?.tracksById.get(tid)?.durationMs ?? 0), 0);
    this.lib.playlists.push({
      playlist: { id, serverId: this.lib.serverId, name, comment: smart && filter ? `Smart: ${filter.name}` : undefined, owner: "you", public: false, songCount: trackIds.length, durationMs, coverArt: this.lib.tracksById.get(trackIds[0] ?? "")?.coverArt, created: Date.now(), changed: Date.now(), isSmart: smart, isMine: true, offline: "none" },
      trackIds: [...trackIds],
    });
    this.libraryChanged("playlists", [id]);
    this.toast(`Created playlist ${name}`);
  }

  private playlistAdd(playlistId: string, trackIds: string[], atIndex: number | undefined): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || p.playlist.isSmart) return;
    const before = [...p.trackIds];
    const apply = () => {
      if (atIndex === undefined) p.trackIds.push(...trackIds);
      else p.trackIds.splice(atIndex, 0, ...trackIds);
      this.refreshPlaylist(p);
    };
    apply();
    this.pushUndo(`Add ${trackIds.length} to ${p.playlist.name}`, () => {
      p.trackIds = [...before];
      this.refreshPlaylist(p);
      return undefined;
    }, apply, clone(this.selection));
  }

  private playlistRemove(playlistId: string, indices: number[]): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || p.playlist.isSmart) return;
    const before = [...p.trackIds];
    const set = new Set(indices);
    const apply = () => {
      p.trackIds = before.filter((_, i) => !set.has(i));
      this.refreshPlaylist(p);
    };
    apply();
    this.pushUndo(`Remove ${indices.length} from ${p.playlist.name}`, () => {
      p.trackIds = [...before];
      this.refreshPlaylist(p);
      return undefined;
    }, apply, clone(this.selection));
  }

  private playlistMove(playlistId: string, from: number, to: number): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || p.playlist.isSmart) return;
    const before = [...p.trackIds];
    const apply = () => {
      const arr = [...before];
      const [m] = arr.splice(from, 1);
      if (m !== undefined) arr.splice(to, 0, m);
      p.trackIds = arr;
      this.refreshPlaylist(p);
    };
    apply();
    this.pushUndo(`Reorder ${p.playlist.name}`, () => {
      p.trackIds = [...before];
      this.refreshPlaylist(p);
      return undefined;
    }, apply);
  }

  /** Put the playlist's songs in `ids`' order (one undo). */
  private reorderPlaylist(playlistId: string, ids: string[], label: string): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || p.playlist.isSmart || !p.playlist.isMine) return;
    const before = [...p.trackIds];
    // Like the core: songs not named keep their place after the ones that are.
    const rest = [...p.trackIds];
    for (const id of ids) {
      const i = rest.indexOf(id);
      if (i >= 0) rest.splice(i, 1);
    }
    const after = [...ids.filter((id) => before.includes(id)), ...rest];
    const apply = () => {
      p.trackIds = [...after];
      this.refreshPlaylist(p);
    };
    apply();
    this.pushUndo(label, () => {
      p.trackIds = [...before];
      this.refreshPlaylist(p);
      return undefined;
    }, apply);
  }

  private sortPlaylist(playlistId: string, by: PlaylistSort, descending: boolean): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || !this.lib) return;
    const lib = this.lib;
    const rows = p.trackIds.map((id, i) => ({ id, i, t: lib.tracksById.get(id) }));
    if (by === "shuffle") {
      const rng = new Rng(hash32(`${playlistId}:${Date.now()}`));
      for (let i = rows.length - 1; i > 0; i--) {
        const j = Math.floor(rng.next() * (i + 1));
        [rows[i], rows[j]] = [rows[j]!, rows[i]!];
      }
    } else {
      const key = (t: Track | undefined): string | number => {
        switch (by) {
          case "title": return (t?.title ?? "").toLowerCase();
          case "artist": return (t?.artist ?? "").toLowerCase();
          case "album": return (t?.album ?? "").toLowerCase();
          case "year": return t?.year ?? 0;
          case "duration": return t?.durationMs ?? 0;
          case "dateAdded": return t?.created ?? 0;
        }
      };
      const sign = descending ? -1 : 1;
      rows.sort((a, b) => {
        const ka = key(a.t);
        const kb = key(b.t);
        return (ka < kb ? -sign : ka > kb ? sign : 0) || a.i - b.i;
      });
    }
    this.reorderPlaylist(playlistId, rows.map((r) => r.id), "Sort playlist");
  }

  private removePlaylistDuplicates(playlistId: string): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p || p.playlist.isSmart || !p.playlist.isMine) return;
    const seen = new Set<string>();
    const indices = p.trackIds.flatMap((id, i) => (seen.has(id) ? [i] : (seen.add(id), [])));
    if (!indices.length) {
      this.toast("No songs are in this playlist twice");
      return;
    }
    this.playlistRemove(playlistId, indices);
    this.toast(indices.length === 1 ? "Removed 1 duplicate" : `Removed ${indices.length} duplicates`);
  }

  private duplicatePlaylist(playlistId: string): void {
    const p = this.lib?.playlists.find((x) => x.playlist.id === playlistId);
    if (!p) return;
    this.createPlaylist(`${p.playlist.name.trimEnd()} copy`, p.trackIds);
  }

  /** Your playlists in `folder` or below it, each with its path (folders, then its own name). */
  private playlistsInFolder(folder: string[]): [FakeLibrary["playlists"][number], string[]][] {
    return (this.lib?.playlists ?? []).filter((p) => p.playlist.isMine).map((p) => [p, segments(p.playlist.name)] as [FakeLibrary["playlists"][number], string[]]).filter(([, path]) => path.length > folder.length && samePath(path.slice(0, folder.length), folder));
  }

  /** Rename playlists together (one undo), as the core's folder edits do. */
  private renamePlaylists(label: string, renames: [FakeLibrary["playlists"][number], string][]): void {
    const changes = renames.filter(([p, name]) => p.playlist.isMine && p.playlist.name !== name).map(([p, name]) => ({ p, from: p.playlist.name, to: name }));
    if (!changes.length) return;
    const set = (pick: (c: (typeof changes)[number]) => string) => {
      for (const c of changes) {
        c.p.playlist.name = pick(c);
        c.p.playlist.changed = Date.now();
      }
      this.libraryChanged("playlists", changes.map((c) => c.p.playlist.id));
    };
    set((c) => c.to);
    this.pushUndo(label, () => {
      set((c) => c.from);
      return undefined;
    }, () => set((c) => c.to));
  }

  private refreshPlaylist(p: FakeLibrary["playlists"][number]): void {
    p.playlist.songCount = p.trackIds.length;
    p.playlist.durationMs = p.trackIds.reduce((s, tid) => s + (this.lib?.tracksById.get(tid)?.durationMs ?? 0), 0);
    p.playlist.changed = Date.now();
    this.libraryChanged("playlists", [p.playlist.id]);
  }

  private libraryChanged(table: string | string[], ids: string[]): void {
    if (!this.lib) return;
    // Rating and love name both tables, as the core does (`after_library_mutation`).
    this.emit({ type: "libraryChanged", data: { server_id: this.lib.serverId, tables: typeof table === "string" ? [table] : table, ids } });
  }

  // ---- Downloads -------------------------------------------------------
  private pin(target: Pin["target"], transcode: boolean): void {
    if (!this.lib) return;
    const ids = this.pinTrackIds(target);
    const label = this.pinLabel(target);
    if (this.pins.some((p) => JSON.stringify(p.target) === JSON.stringify(target))) return;
    const pin: Pin = { target, label, coverArt: this.lib.tracksById.get(ids[0] ?? "")?.coverArt, trackCount: ids.length, downloadedCount: 0, bytes: 0, createdAt: Date.now(), transcoded: transcode, failedCount: 0, state: "downloading" };
    this.pins.push(pin);
    this.emit({ type: "pinsChanged", data: { pins: this.shownPins() } });
    // Like the core: a pinned track reports downloading at once (over cached, which still plays).
    for (const id of ids) {
      const t = this.lib.tracksById.get(id);
      if (t && t.offline !== "downloaded") t.offline = "downloading";
    }
    this.libraryChanged("tracks", ids);
    const job: Job = { id: newId("job"), kind: "download", label: `Download ${label}`, ...this.jobStart(this.downloadWait()), done: 0, total: ids.length, failed: 0, createdAt: Date.now(), updatedAt: Date.now(), cancellable: true };
    this.jobs.unshift(job);
    this.emitJobs();
    const step = () => {
      if (job.state === "cancelled") return;
      if (job.state === "paused" || this.hold(job, this.downloadWait())) {
        this.later(300, step);
        return;
      }
      const id = ids[job.done];
      if (id) {
        const t = this.lib?.tracksById.get(id);
        if (t) {
          t.offline = "downloaded";
          pin.bytes += t.sizeBytes ?? 0;
        }
        job.done += 1;
        pin.downloadedCount = job.done;
      }
      if (job.done >= ids.length) {
        job.state = "done";
        job.updatedAt = Date.now();
        this.libraryChanged("tracks", ids);
      }
      this.emitJobs();
      this.emit({ type: "pinsChanged", data: { pins: this.shownPins() } });
      this.emit({ type: "storageChanged", data: { storage: this.storage() } });
      if (job.state === "running") this.later(120, step);
    };
    this.later(120, step);
  }

  /**
   * Like the core (`Pin::settle_state`): where each pin stands, with what holds downloads back. The
   * fake's jobs fetch every track not done, failed or paused.
   */
  private shownPins(): Pin[] {
    const wait = this.downloadWait();
    return this.pins.map((p): Pin => {
      const paused = p.pausedCount ?? 0;
      const coming = p.comingCount ?? p.trackCount - p.downloadedCount - p.failedCount - paused;
      if (p.trackCount === 0) return { ...p, state: "done", waiting: undefined };
      if (coming > 0) return wait ? { ...p, state: "waiting", waiting: wait } : { ...p, state: "downloading", waiting: undefined };
      if (paused > 0) return { ...p, state: "paused", waiting: undefined };
      return { ...p, state: p.failedCount > 0 ? "failed" : "done", waiting: undefined };
    });
  }

  private unpin(target: Pin["target"]): void {
    const key = JSON.stringify(target);
    const ids = this.pinTrackIds(target);
    this.pins = this.pins.filter((p) => JSON.stringify(p.target) !== key);
    for (const id of ids) {
      const t = this.lib?.tracksById.get(id);
      if (t && (t.offline === "downloaded" || t.offline === "downloading")) t.offline = this.cache.isComplete(t.id) ? "cached" : "none";
    }
    this.emit({ type: "pinsChanged", data: { pins: this.shownPins() } });
    this.emit({ type: "storageChanged", data: { storage: this.storage() } });
    this.libraryChanged("tracks", ids);
  }

  private pinTrackIds(target: Pin["target"]): string[] {
    if (!this.lib) return [];
    switch (target.type) {
      case "track":
        return [target.data.id];
      case "album":
        return this.lib.albumTracks.get(target.data.id) ?? [];
      case "playlist":
        return this.lib.playlists.find((p) => p.playlist.id === target.data.id)?.trackIds ?? [];
    }
  }

  private pinLabel(target: Pin["target"]): string {
    if (!this.lib) return "";
    switch (target.type) {
      case "track":
        return this.lib.tracksById.get(target.data.id)?.title ?? target.data.id;
      case "album": {
        const a = this.lib.albums.find((x) => x.id === target.data.id);
        return a ? `${a.artist} — ${a.name}` : target.data.id;
      }
      case "playlist":
        return this.lib.playlists.find((p) => p.playlist.id === target.data.id)?.playlist.name ?? target.data.id;
    }
  }

  private storage(): StorageSummary {
    const dl = this.lib?.tracks.filter((t) => t.offline === "downloaded").reduce((s, t) => s + trackBytes(t), 0) ?? 0;
    const cache = this.lib ? this.cache.usedBytes(this.lib.tracksById) : 0;
    const warn = this.settingNumber("storage.warnThresholdBytes");
    const budget = this.cacheBudget();
    return {
      downloadsBytes: dl,
      cacheBytes: cache,
      imagesBytes: 48 * 1024 * 1024,
      lyricsBytes: 3 * 1024 * 1024,
      warnThresholdBytes: warn > 0 ? warn : undefined,
      freeBytes: FREE_BYTES,
      partialCacheBytes: this.cache.partialBytes(),
      cacheBudgetBytes: budget.bytes,
      cacheBudgetAuto: budget.auto,
      servedFromDiskBytes: this.cache.servedFromDiskBytes,
      fetchedBytes: this.cache.fetchedBytes,
      dataSavedBytes: this.cache.dataSavedBytes,
    };
  }

  // ---- Stream cache (see stream-cache.ts) -------------------------------
  private isOffline(): boolean {
    return this.network?.kind === "offline";
  }

  /**
   * Like the core: offline mode makes the network offline whatever was reported, and only a
   * change of the effective network is announced (and replayed on attach).
   */
  private applyNetwork(): void {
    const wasOffline = this.isOffline();
    const next: Snapshot["network"] = this.setting<boolean>("network.offlineMode", false) ? { kind: "offline", metered: false, networkId: undefined } : this.reportedNetwork;
    const changed = JSON.stringify(this.network) !== JSON.stringify(next);
    this.network = next;
    if (changed) this.emit({ type: "networkChanged", data: { network: this.network } });
    // Unfinished pins say whether they wait, and why.
    if (changed && this.pins.some((p) => p.downloadedCount < p.trackCount)) this.emit({ type: "pinsChanged", data: { pins: this.shownPins() } });
    if (wasOffline && !this.isOffline()) {
      this.offlineSkips = 0;
      if (this.playerNotice && OFFLINE_NOTICE_CODES.includes(this.playerNotice)) this.setNotice(undefined);
    }
  }

  /** Why a server job (sync, bulk rating, …) can't run now, as the core's JobWait: it holds them all offline. */
  private serverWait(): Job["waiting"] {
    return this.isOffline() ? "offline" : undefined;
  }

  /** A new job's state: held as Queued with what it waits for, or running. */
  private jobStart(wait: Job["waiting"]): Pick<Job, "state" | "waiting"> {
    return wait ? { state: "queued", waiting: wait } : { state: "running", waiting: undefined };
  }

  /**
   * Like the core: a job that can't run now is held as Queued with what it waits for, and goes on
   * by itself once it can. True while it's held.
   */
  private hold(job: Job, wait: Job["waiting"]): boolean {
    if (wait) {
      if (job.state !== "queued" || job.waiting !== wait) {
        job.state = "queued";
        job.waiting = wait;
        job.updatedAt = Date.now();
        this.emitJobs();
      }
      return true;
    }
    if (job.waiting || job.state === "queued") {
      job.state = "running";
      job.waiting = undefined;
      job.updatedAt = Date.now();
      this.emitJobs();
    }
    return false;
  }

  /** Plays with no network: downloaded or cached, or complete in the cache while its download is pending. */
  private playsOffline(t: { id: string; offline: OfflineState }): boolean {
    return FakeStreamCache.availableOffline(t) || (t.offline === "downloading" && this.cache.isComplete(t.id));
  }

  /** Why a download can't run now (offline, or metered with downloads.wifiOnly), as the core's JobWait. */
  private downloadWait(): Job["waiting"] {
    if (this.isOffline()) return "offline";
    if (this.network?.metered && this.setting<boolean>("downloads.wifiOnly", true)) return "metered";
    return undefined;
  }

  private cacheBudget(): { bytes: number; auto: boolean } {
    const v = this.settingNumber("storage.cacheMaxBytes");
    return FakeStreamCache.budget(v > 0 ? v : undefined, FREE_BYTES);
  }

  /** The budget changed: evict what no longer fits, and say so. */
  private applyCacheBudget(): void {
    const evicted = this.lib ? this.cache.evict(this.lib.tracksById, this.cacheBudget().bytes) : [];
    this.emit({ type: "storageChanged", data: { storage: this.storage() } });
    if (evicted.length) {
      this.libraryChanged("tracks", evicted);
      this.emitQueue();
    }
  }

  /** The album primer, on the transport owner (this device in the fake), gated on its network and battery. */
  private prime(kind: "album" | "track", id: string, trackId: string | undefined): void {
    const t = trackId ? this.lib?.tracksById.get(trackId) : undefined;
    const rec = this.cache.prime(kind, id, t, { offline: this.isOffline(), metered: !!this.network?.metered }, Date.now());
    this.emit({ type: "log", data: { level: "debug", target: "fake_core::prime", message: `prime ${kind} ${id} -> ${rec.trackId ?? "?"}: ${rec.outcome}${rec.reason ? ` (${rec.reason})` : ""}` } });
    if (rec.outcome === "primed") this.emit({ type: "storageChanged", data: { storage: this.storage() } });
  }

  /** Played a while: the current track is complete in the cache, and the next two are prefetched (network permitting; battery saver doesn't hold it back: one burst lets the radio sleep). */
  private fillCache(): void {
    const s = this.session;
    const cur = this.cur();
    if (!cur || !this.lib || this.cacheFilledKey === cur.key || this.transport.playedMs < CACHE_FILL_AFTER_MS) return;
    this.cacheFilledKey = cur.key;
    const changed: string[] = [];
    const t = this.lib.tracksById.get(cur.track.id);
    if (t && !this.isOffline() && this.cache.fill(t, false)) changed.push(t.id);
    const prefetchOk = !this.isOffline() && (!this.network?.metered || this.setting<boolean>("storage.prefetchOnMobileData", false));
    if (prefetchOk) {
      const upcoming = s.list.slice(s.ptr + 1).filter((i) => !i.unavailable).map((i) => i.track.id).slice(0, 2);
      for (const id of upcoming) {
        const u = this.lib.tracksById.get(id);
        if (u && this.cache.fill(u, true)) changed.push(u.id);
      }
    }
    if (!changed.length) return;
    const evicted = this.cache.evict(this.lib.tracksById, this.cacheBudget().bytes);
    this.libraryChanged("tracks", [...changed, ...evicted]);
    this.emit({ type: "storageChanged", data: { storage: this.storage() } });
    this.emitQueue();
    this.emitNowPlaying();
  }

  private setting<T>(key: string, fallback: T): T {
    try {
      const v = JSON.parse(this.settings.get(key)?.value ?? "null") as unknown;
      return v === null || v === undefined ? fallback : (v as T);
    } catch {
      return fallback;
    }
  }

  /** A PlayerNotice as the core sends it: stable code, variable detail, English message. */
  private setNotice(code: PlayerNoticeCode | undefined, detail?: string): void {
    if (this.playerNotice === code && code !== "couldNotPlaySkipped") return;
    this.playerNotice = code;
    this.emit({ type: "playerNotice", data: { message: code ? noticeMessage(code, detail) : undefined, code, detail } });
  }

  // ---- Settings --------------------------------------------------------
  private seedSettings(onlyKey?: string): void {
    // Mirrors crates/hocket-core/src/settings/registry.rs (keys, scopes, defaults).
    const defaults: [string, unknown, Setting["scope"]][] = [
      ["queue.section", true, "accountSynced"],
      ["queue.savedCap", 10, "accountSynced"],
      ["lyrics.external.enabled", false, "accountSynced"],
      ["lyrics.external.provider", "lrclib", "accountSynced"],
      ["lyrics.defaultOffsetMs", 0, "accountSynced"],
      ["ratings.loveBridge.enabled", false, "accountSynced"],
      ["ratings.loveBridge.threshold", 4, "accountSynced"],
      ["battery.autoEngage", true, "deviceLocal"],
      ["media.externalControl", false, "deviceLocal"],
      ["battery.lyricsFps", 30, "deviceLocal"],
      ["battery.level", "off", "deviceLocal"],
      ["battery.autoLevel", "medium", "deviceLocal"],
      ["battery.custom", DEFAULT_CUSTOM, "deviceLocal"],
      ["display.animatedBackground", true, "deviceLocal"],
      ["display.lyricsFps", 30, "deviceLocal"],
      ["display.theme", "system", "deviceLocal"],
      ["display.accent", null, "deviceLocal"],
      ["display.dynamicColour", true, "deviceLocal"],
      ["display.queuePanelSplit", 0.5, "deviceLocal"],
      ["display.immersiveArtwork", "automatic", "deviceLocal"],
      ["display.playerRating", false, "accountSynced"],
      ["display.albumTrackArtists", false, "accountSynced"],
      ["share.separator", "newline", "accountSynced"],
      ["share.labels", false, "accountSynced"],
      ["playback.resumeAlbums", true, "accountSynced"],
      ["menu.overrides", {}, "accountSynced"],
      ["actions.order.sidebar", [], "accountSynced"],
      ["actions.order.mediaSession", [], "accountSynced"],
      ["nav.mobileBar", [], "accountSynced"],
      ["home.sections", [], "accountSynced"],
      ["library.pins", [], "accountSynced"],
      ["swipe.queue.startToEnd", "removeFromQueue", "accountSynced"],
      ["swipe.queue.endToStart", "removeFromQueue", "accountSynced"],
      ["swipe.list.startToEnd", "playNext", "accountSynced"],
      ["swipe.list.endToStart", "playLater", "accountSynced"],
      ["swipe.stash.startToEnd", "removeFromStash", "accountSynced"],
      ["swipe.stash.endToStart", "removeFromStash", "accountSynced"],
      ["shortcuts", {}, "deviceLocal"],
      ["developer.mode", false, "deviceLocal"],
      ["connect.headphone_handoff", true, "deviceLocal"],
      ["sync.enabled", true, "deviceLocal"],
      ["connect.coordinatorUrl", null, "deviceLocal"],
      ["connect.allowInsecureCoordinator", false, "deviceLocal"],
      ["connect.lanDiscovery", true, "deviceLocal"],
      ["storage.warnThresholdBytes", 4 * 1024 ** 3, "deviceLocal"],
      // null: an automatic budget; any number (2 GiB included) is the user's.
      ["storage.cacheMaxBytes", null, "deviceLocal"],
      ["storage.prefetchOnMobileData", false, "deviceLocal"],
      ["downloads.transcode", false, "deviceLocal"],
      ["downloads.wifiOnly", true, "deviceLocal"],
      ["scrobble.enabled", true, "accountSynced"],
      ["scrobble.nowPlaying", true, "accountSynced"],
      ["library.syncIntervalMinutes", 60, "deviceLocal"],
      ["library.fullReconcileDays", 7, "deviceLocal"],
      ["search.includeServer", true, "accountSynced"],
      ["library.playlistFolders", false, "accountSynced"],
      ["network.offlineMode", false, "deviceLocal"],
      ["network.dataSaver", true, "deviceLocal"],
    ];
    for (const [key, value, scope] of defaults) {
      if (onlyKey && key !== onlyKey) continue;
      const setting: Setting = { key, value: JSON.stringify(value), scope, updatedAt: Date.now() };
      this.settings.set(key, setting);
      this.settingDefaults.set(key, setting.value);
      if (onlyKey) this.emit({ type: "settingChanged", data: { setting } });
    }
    if (onlyKey?.startsWith("battery.")) this.refreshSaver();
  }

  /** Battery saver as the settings and the power-save state put it; announced when it changes. */
  private refreshSaver(): void {
    const next = resolveSaver(
      parseLevel(this.setting<unknown>("battery.level", "off"), "off"),
      parseLevel(this.setting<unknown>("battery.autoLevel", "medium"), "medium"),
      this.setting<boolean>("battery.autoEngage", true) !== false,
      this.powerSave,
      parseCustom(this.setting<unknown>("battery.custom", DEFAULT_CUSTOM)),
    );
    if (JSON.stringify(next) === JSON.stringify(this.batterySaver)) return;
    this.batterySaver = next;
    this.emit({ type: "batterySaverChanged", data: { saver: next } });
  }

  /** `library.pins` as stored (entries that don't parse are dropped). */
  private libraryPins(): { kind: string; id: string; tap: string }[] {
    try {
      const v = JSON.parse(this.settings.get("library.pins")?.value ?? "[]");
      return Array.isArray(v) ? v.filter((p) => p && typeof p.kind === "string" && typeof p.id === "string").map((p) => ({ kind: p.kind, id: p.id, tap: typeof p.tap === "string" ? p.tap : "open" })) : [];
    } catch {
      return [];
    }
  }

  private libraryPinOf(target: ActionTarget): { kind: string; id: string } | undefined {
    if (target.type !== "albums" && target.type !== "artists" && target.type !== "playlists" && target.type !== "tracks") return undefined;
    const kind = target.type === "albums" ? "album" : target.type === "artists" ? "artist" : target.type === "playlists" ? "playlist" : "track";
    const ids = target.type === "tracks" ? target.data.tracks.map((r) => r.id) : target.data.ids;
    const id = ids.length === 1 ? ids[0] : undefined;
    return id ? { kind, id } : undefined;
  }

  private libraryPinned(target: ActionTarget): boolean | undefined {
    const pin = this.libraryPinOf(target);
    return pin ? this.libraryPins().some((p) => p.kind === pin.kind && p.id === pin.id) : undefined;
  }

  private setSettingValue(key: string, value: string): void {
    const prev = this.settings.get(key);
    const setting: Setting = { key, value, scope: prev?.scope ?? "deviceLocal", updatedAt: Date.now() };
    this.settings.set(key, setting);
    if (key === "queue.savedCap") {
      this.savedQueueCap = Number(JSON.parse(value)) || 0;
      this.evictSavedQueues();
      this.emitSavedQueues();
    }
    this.emit({ type: "settingChanged", data: { setting } });
    if (key === "playback.resumeAlbums") this.emitAlbumResumes();
    if (key === "menu.overrides") this.emit({ type: "actionsChanged", data: { surface: "contextMenu" } });
    if (key.startsWith("battery.")) this.refreshSaver();
  }

  private settingNumber(key: string): number {
    try {
      const v = JSON.parse(this.settings.get(key)?.value ?? "0");
      return typeof v === "number" ? v : 0;
    } catch {
      return 0;
    }
  }

  private shortcuts(): Shortcut[] {
    const defaults = new Map(shortcutDefaults().map((s) => [s.actionId, s.shortcut]));
    for (const k of DEFAULT_KEYMAP) if (!defaults.has(k.actionId)) defaults.set(k.actionId, k.shortcut);
    return [...defaults.entries()].map(([actionId, def]) => ({ actionId, shortcut: this.shortcutOverrides.has(actionId) ? this.shortcutOverrides.get(actionId) : def, defaultShortcut: def }));
  }

  private configDocument(includeSecrets: boolean): ConfigDocument {
    return {
      version: 1,
      exportedAt: Date.now(),
      settings: [...this.settings.values()],
      filters: this.filters,
      shortcuts: this.shortcuts().filter((s) => s.shortcut !== s.defaultShortcut),
      servers: this.account ? [this.account] : [],
      // Like the core (settings/config.rs): opaque keystore references that main resolves.
      secrets: includeSecrets && this.account ? { [`server:${this.account.id}:password`]: `keystore://hocket/server/${this.account.id}/password` } : undefined,
      audio: this.audio,
      autoplay: this.autoplaySettings,
    };
  }

  /** Like the core: the account-synced settings changed from their defaults, key → value. */
  private setupSettings(): string {
    const out: Record<string, unknown> = {};
    for (const s of this.settings.values()) {
      if (s.scope === "accountSynced" && this.settingDefaults.get(s.key) !== s.value) out[s.key] = JSON.parse(s.value);
    }
    return JSON.stringify(out);
  }

  /** Like the core: known account-synced keys only. */
  private applySetupSettings(json: string): void {
    let obj: unknown;
    try {
      obj = JSON.parse(json);
    } catch {
      return;
    }
    if (!obj || typeof obj !== "object" || Array.isArray(obj)) return;
    for (const [key, value] of Object.entries(obj)) {
      if (this.settings.get(key)?.scope === "accountSynced") this.setSettingValue(key, JSON.stringify(value));
    }
  }

  private importConfig(document: string): void {
    try {
      const doc = JSON.parse(document) as ConfigDocument;
      // Like the core: each setting the document changes is announced.
      for (const s of doc.settings ?? []) {
        const prev = this.settings.get(s.key);
        this.settings.set(s.key, s);
        if (prev?.value !== s.value || prev?.scope !== s.scope) this.emit({ type: "settingChanged", data: { setting: s } });
      }
      if (doc.filters) this.filters = doc.filters;
      for (const s of doc.shortcuts ?? []) this.shortcutOverrides.set(s.actionId, s.shortcut);
      if (doc.audio) this.audio = doc.audio;
      if (doc.autoplay) this.autoplaySettings = doc.autoplay;
      this.refreshSaver();
      this.applyNetwork();
      this.emitSnapshot();
      this.emit({ type: "filtersChanged", data: { filters: this.filters } });
      this.emit({ type: "shortcutsChanged", data: { shortcuts: this.shortcuts() } });
      this.emit({ type: "audioSettingsChanged", data: { settings: this.audio } });
      this.toast("Configuration imported");
    } catch (err) {
      this.emit({ type: "error", data: { kind: "storage", message: "Couldn't import the configuration document", detail: String(err) } });
    }
  }

  // ---- Connect ---------------------------------------------------------
  private preview: PreviewState | undefined;
  /** Set when this device's own playback was paused for the preview. */
  private previewHold: { wasPlaying: boolean } | undefined;

  /** Stops a clipped preview at its end, like the core does by itself. */
  private previewClipTimer: ReturnType<typeof setTimeout> | undefined;

  private previewStart(trackId: string, clip: boolean): void {
    if (this.preview?.trackId === trackId) {
      this.previewToggle();
      return;
    }
    const t = this.lib?.tracksById.get(trackId);
    const duration = t?.durationMs ?? 0;
    const remote = !!this.transport.lease.owner && this.transport.lease.owner !== this.config.deviceId;
    if (!this.preview) {
      this.previewHold = remote ? undefined : { wasPlaying: this.transport.position.isPlaying };
      if (!remote && this.transport.position.isPlaying) this.setPlaying(false);
    }
    const start = Math.floor(duration * 0.3);
    this.preview = { trackId, title: t?.title ?? trackId, durationMs: duration, positionMs: start, playing: true, takenAt: Date.now(), ...(clip ? { clip: previewClip(start, duration) } : {}) };
    this.emitPreview();
  }

  /** Announces the preview and (re)arms the clip's stop. */
  private emitPreview(): void {
    clearTimeout(this.previewClipTimer);
    this.previewClipTimer = undefined;
    const p = this.preview;
    if (p?.clip && p.playing) {
      this.previewClipTimer = setTimeout(() => this.previewStop(true), Math.max(0, p.clip.endMs - p.positionMs));
      this.previewClipTimer.unref?.();
    }
    this.emit({ type: "previewChanged", data: { preview: p } });
  }

  private previewToggle(): void {
    const current = this.preview;
    if (!current) return;
    const position = this.previewPosition(current);
    this.preview = { ...current, playing: !current.playing, positionMs: position, takenAt: Date.now() };
    this.emitPreview();
  }

  private previewSeek(positionMs: number): void {
    const current = this.preview;
    if (!current) return;
    const cap = current.durationMs > 0 ? current.durationMs : positionMs;
    const at = Math.max(0, Math.min(cap, positionMs));
    // Like the core, a seek starts the clip over from where it lands.
    this.preview = { ...current, positionMs: at, takenAt: Date.now(), ...(current.clip ? { clip: previewClip(at, current.durationMs) } : {}) };
    this.emitPreview();
  }

  private previewStop(restore: boolean): void {
    if (!this.preview) return;
    const hold = this.previewHold;
    this.preview = undefined;
    this.previewHold = undefined;
    this.emitPreview();
    if (restore && hold?.wasPlaying && this.transport.lease.owner === this.config.deviceId) this.setPlaying(true);
  }

  private previewPosition(current: PreviewState): number {
    const extra = current.playing ? Math.max(0, Date.now() - current.takenAt) : 0;
    const at = current.positionMs + extra;
    return current.durationMs > 0 ? Math.min(current.durationMs, at) : at;
  }

  private handoffTo(deviceId: string): void {
    const target = this.devices.find((d) => d.id === deviceId);
    if (!target) return;
    for (const d of this.devices) d.playing = d.id === deviceId;
    this.handoffOpen = false;
    this.transport.lease = { owner: deviceId, epoch: this.transport.lease.epoch + 1, expiresAt: Date.now() + 20_000 };
    this.emit({ type: "handoffPickerChanged", data: { open: false, targets: [] } });
    this.emit({ type: "devicesChanged", data: { devices: this.devices } });
    this.emitTransport();
    this.emitMediaSession();
    this.toast(`Playing on ${target.name}`);
  }

  private resumeHere(): void {
    const offer = this.resumeOffer;
    if (!offer || !this.lib) return;
    const t = this.lib.tracksById.get(offer.track.id);
    if (!t || !t.albumId) return;
    const album = this.lib.albums.find((a) => a.id === t.albumId);
    const tracks = this.lib.albumTracks.get(t.albumId) ?? [];
    const idx = tracks.indexOf(t.id);
    this.resumeOffer = undefined;
    this.emit({ type: "resumeOfferChanged", data: { offer: undefined } });
    this.playContext({ source: this.lib.serverId, kind: { type: "album", data: { id: t.albumId } }, label: album?.name ?? "Album", sort: "default", tracks: [] }, idx, false, true);
    this.seek(offer.positionMs);
  }

  private mediaSessionCommand(action: MediaSessionAction, value: number | undefined): void {
    switch (action) {
      case "play":
        this.setPlaying(true);
        break;
      case "pause":
        this.setPlaying(false);
        break;
      case "next":
        this.next(true);
        break;
      case "previous":
        this.previous();
        break;
      case "seek":
        if (value !== undefined) this.seek(value);
        break;
      case "stop":
        this.stop();
        break;
      case "shuffle":
        this.setShuffle(value === undefined ? !this.session.shuffle : value > 0.5);
        break;
      case "repeat": {
        const modes: RepeatMode[] = ["off", "all", "one"];
        const cur = modes.indexOf(this.session.repeat);
        this.session.repeat = value === undefined ? modes[(cur + 1) % 3]! : (modes[Math.round(value)] ?? "off");
        this.emitQueue();
        break;
      }
      case "love": {
        const t = this.currentTrack();
        if (t) this.setLoved([{ type: "track", data: { id: t.id, source: t.serverId } }], !t.loved);
        break;
      }
      case "rate": {
        const t = this.currentTrack();
        if (t && value !== undefined) this.setRating([{ type: "track", data: { id: t.id, source: t.serverId } }], Math.round(value));
        break;
      }
      case "stash": {
        const t = this.currentTrack();
        if (!t) break;
        const listed = this.stash.filter((e) => !e.removed && e.trackId === t.id).map((e) => e.entryId);
        if (listed.length) this.handle({ type: "stashRemove", data: { entry_ids: listed } });
        else this.stashAdd([t.id]);
        break;
      }
    }
    this.emitMediaSession();
  }

  private mediaSessionState(): MediaSessionState {
    const t = this.currentTrack();
    const order = this.actionOrders.get("mediaSession") ?? DEFAULT_ORDERS.mediaSession ?? [];
    const map: Record<string, MediaSessionAction[]> = { togglePlay: ["play", "pause"], pause: ["pause"], stop: ["stop"], next: ["next"], previous: ["previous"], shuffle: ["shuffle"], repeat: ["repeat"], love: ["love"], rate: ["rate"], stash: ["stash"] };
    const actions = [...new Set(order.flatMap((id) => map[canonicalActionId(id)] ?? []))];
    actions.push("seek");
    return {
      metadata: t ? { title: t.title, artist: t.artist, album: t.album, durationMs: t.durationMs, artworkPath: t.coverArt ? this.artworkPath(t.coverArt, 300) : undefined, trackId: t.id, loved: t.loved, rating: t.rating, stashed: this.stash.some((e) => !e.removed && e.trackId === t.id) } : undefined,
      isPlaying: this.transport.position.isPlaying,
      position: this.transport.position,
      shuffle: !!this.session.shuffle,
      repeat: this.session.repeat,
      volume: this.transport.volume,
      muted: this.transport.muted,
      actions,
      ownsTransport: this.transport.lease.owner === this.config.deviceId,
    };
  }

  private runAction(rawId: string, target: ActionTarget): void {
    const actionId = canonicalActionId(rawId);
    const trackIds = this.targetTrackIds(target);
    const sid = this.lib?.serverId ?? "";
    const ratingTargets: RatingTarget[] = target.type === "albums" ? target.data.ids.map((id) => ({ type: "album" as const, data: { id } })) : trackIds.map((id) => ({ type: "track" as const, data: { id, source: sid } }));
    switch (actionId) {
      case "play":
        if (target.type === "albums" && target.data.ids.length === 1) {
          const a = this.lib?.albums.find((x) => x.id === target.data.ids[0]);
          if (a) this.playContext({ source: sid, kind: { type: "album", data: { id: a.id } }, label: a.name, sort: "default", tracks: [] }, 0, false, true);
        } else if (target.type === "playlists" && target.data.ids.length === 1) {
          const p = this.lib?.playlists.find((x) => x.playlist.id === target.data.ids[0]);
          if (p) this.playContext({ source: sid, kind: { type: "playlist", data: { id: p.playlist.id } }, label: p.playlist.name, sort: "default", tracks: [] }, undefined, false, true);
        } else if (target.type === "artists" && target.data.ids.length === 1) {
          const a = this.lib?.artists.find((x) => x.id === target.data.ids[0]);
          if (a) this.playContext({ source: sid, kind: { type: "artist", data: { id: a.id } }, label: a.name, sort: "default", tracks: [] }, undefined, false, true);
        } else if (trackIds.length) {
          this.playContext({ source: sid, kind: { type: "adHoc", data: { label: "Selection" } }, label: "Selection", sort: "default", tracks: this.refs(trackIds) }, 0, false, true);
        }
        return;
      case "playShuffled":
        if (trackIds.length) this.playContext({ source: sid, kind: { type: "adHoc", data: { label: "Selection" } }, label: this.targetLabel(target), sort: "default", tracks: this.refs(trackIds) }, undefined, true, true);
        return;
      case "playNext":
      case "addToQueue":
      case "playLater": {
        if (actionId === "addToQueue" && !this.queueSection()) return;
        const placement: Q.QueuePlacement = actionId === "playNext" ? "next" : actionId === "addToQueue" ? "group" : "later";
        if (target.type === "queueItems") this.insert([], target.data.keys, placement);
        else this.insert(trackIds, [], placement);
        return;
      }
      case "clearQueueGroup":
        this.handle({ type: "clearQueueGroup" });
        return;
      case "stashQueueGroup":
        this.handle({ type: "stashQueueGroup" });
        return;
      case "preview":
        if (trackIds.length === 1) this.previewStart(trackIds[0]!, true);
        return;
      case "stash":
        this.stashAdd(trackIds);
        return;
      case "clearStash":
        this.handle({ type: "stashClear" });
        return;
      case "love":
      case "unlove": {
        const loved = actionId === "love";
        if (target.type === "none") {
          const t = this.currentTrack();
          if (t) this.setLoved([{ type: "track", data: { id: t.id, source: t.serverId } }], loved);
        } else if (target.type === "artists") for (const id of target.data.ids) this.handle({ type: "setArtistLoved", data: { artist_id: id, loved } });
        else this.setLoved(ratingTargets, loved);
        return;
      }
      case "unpin":
        // As the core (the renderer confirms first): every item of the target.
        if (target.type === "albums") for (const id of target.data.ids) this.unpin({ type: "album", data: { id } });
        else if (target.type === "playlists") for (const id of target.data.ids) this.unpin({ type: "playlist", data: { id } });
        else for (const id of trackIds) this.unpin({ type: "track", data: { id } });
        return;
      case "download":
        if (target.type === "albums") for (const id of target.data.ids) this.pin({ type: "album", data: { id } }, false);
        else if (target.type === "playlists") for (const id of target.data.ids) this.pin({ type: "playlist", data: { id } }, false);
        else for (const id of trackIds) this.pin({ type: "track", data: { id } }, false);
        return;
      case "removeFromQueue":
        if (target.type === "queueItems") this.removeItems(target.data.keys);
        return;
      case "removeFromStash": {
        // The listed entries of the target's songs, as the core's action finds them.
        const ids = new Set(trackIds);
        const entryIds = this.stashItems().filter((x) => ids.has(x.track.id)).map((x) => x.entryId);
        if (entryIds.length) this.handle({ type: "stashRemove", data: { entry_ids: entryIds } });
        return;
      }
      case "restoreSavedQueue":
        if (target.type === "savedQueue") this.restoreSavedQueue(target.data.id);
        return;
      case "pinSavedQueue":
      case "unpinSavedQueue":
        if (target.type === "savedQueue") this.handle({ type: "pinSavedQueue", data: { id: target.data.id, pinned: actionId === "pinSavedQueue" } });
        return;
      case "deleteSavedQueue":
        if (target.type === "savedQueue") this.handle({ type: "deleteSavedQueue", data: { id: target.data.id } });
        return;
      case "pinToLibrary":
      case "unpinFromLibrary": {
        const pin = this.libraryPinOf(target);
        if (!pin) return;
        const pins = this.libraryPins();
        const others = pins.filter((p) => !(p.kind === pin.kind && p.id === pin.id));
        if (actionId === "pinToLibrary" && (others.length < pins.length || pins.length >= 200)) return;
        const next = actionId === "pinToLibrary" ? [...others, { ...pin, tap: pin.kind === "track" ? "play" : "open" }] : others;
        this.setSettingValue("library.pins", JSON.stringify(next));
        return;
      }
      case "togglePlay":
        this.handle({ type: "togglePlay" });
        return;
      case "pause":
        this.setPlaying(false);
        return;
      case "stop":
        this.stop();
        return;
      case "next":
        this.next(true);
        return;
      case "previous":
        this.previous();
        return;
      case "seekBackward":
        this.seek(this.positionNow() - SEEK_STEP_MS);
        return;
      case "seekForward":
        this.seek(this.positionNow() + SEEK_STEP_MS);
        return;
      case "shuffle":
        this.setShuffle(!this.session.shuffle);
        return;
      case "repeat":
        this.mediaSessionCommand("repeat", undefined);
        return;
      case "autoplay":
        this.session.autoplay = !this.session.autoplay;
        this.emitQueue();
        return;
      case "volumeUp":
        this.handle({ type: "setVolume", data: { volume: this.transport.volume + 0.05 } });
        return;
      case "volumeDown":
        this.handle({ type: "setVolume", data: { volume: this.transport.volume - 0.05 } });
        return;
      case "resumeHere":
        this.resumeHere();
        return;
      case "clearQueue":
        this.handle({ type: "clearQueue" });
        return;
      case "undo":
        this.undo();
        return;
      case "redo":
        this.redo();
        return;
      case "removePlaylistDuplicates":
      case "duplicatePlaylist": {
        const id = target.type === "playlists" && target.data.ids.length === 1 ? target.data.ids[0] : undefined;
        if (id) this.handle({ type: actionId, data: { playlist_id: id } });
        return;
      }
      default:
        if (/^rate[0-5]$/.test(actionId)) {
          const r = Number(actionId.slice(4));
          const targets = ratingTargets.length ? ratingTargets : this.currentTrack() ? [{ type: "track" as const, data: { id: this.currentTrack()!.id, source: this.currentTrack()!.serverId } }] : [];
          if (targets.length) this.setRating(targets, r);
          return;
        }
        if (actionId.startsWith("ui.") || actionId.startsWith("navigate") || ["selectAll", "remove", "findInList", "openCommandPalette", "toggleQueuePanel", "toggleLyrics", "toggleFullscreen", "toggleMiniPlayer", "handoff", "sleepTimer", "copyDiagnostics", "goToAlbum", "goToArtist", "addToPlaylist", "removeFromPlaylist", "deletePlaylist", "saveQueueAsPlaylist"].includes(actionId)) return;
        this.emit({ type: "error", data: { kind: "internal", message: `Unknown action ${actionId}`, detail: undefined } });
    }
  }

  /** As the core's `resolve_target`: list rows named by query, as the concrete target (in list order). */
  private resolveRows(target: ActionTarget): ActionTarget {
    if (target.type !== "rows") return target;
    const rows: RowSelection = target.data.rows;
    const exclude = new Set(rows.exclude ?? []);
    const include = new Set(rows.include ?? []);
    const keep = (i: number, id: string) => !exclude.has(id) && (!!rows.all || (rows.ranges ?? []).some((r) => r.start <= i && i < r.end) || include.has(id));
    const pick = <T>(items: T[], id: (x: T) => string) => items.filter((x, i) => keep(i, id(x)));
    const lib = this.lib;
    const list: ListSource = target.data.list;
    switch (list.type) {
      case "tracks": {
        const all = this.sortTracks(list.data.filter ? this.evaluateNode(list.data.filter) : (lib?.tracks ?? []), list.data.sort, list.data.descending);
        return { type: "tracks", data: { tracks: pick(all, (x) => x.id).map((x) => ({ source: x.serverId, id: x.id })) } };
      }
      case "playlistTracks": {
        const ids = lib?.playlists.find((p) => p.playlist.id === list.data.id)?.trackIds ?? [];
        return { type: "tracks", data: { tracks: pick(ids, (x) => x).map((id) => ({ source: lib?.serverId ?? "", id })) } };
      }
      case "albums": {
        let items = lib?.albums ?? [];
        if (list.data.artist_id) items = items.filter((a) => a.artistId === list.data.artist_id);
        if (list.data.genre) items = items.filter((a) => a.genre === list.data.genre);
        return { type: "albums", data: { ids: pick(pinsThen(list.data.pinned, this.sortAlbums(items, list.data.sort, list.data.descending).map((a) => a.id)), (id) => id) } };
      }
      case "artists":
        return { type: "artists", data: { ids: pick(pinsThen(list.data.pinned, this.sortArtists(lib?.artists ?? [], list.data.sort, list.data.descending).map((a) => a.id)), (id) => id) } };
    }
  }

  private targetTrackIds(target: ActionTarget): string[] {
    if (!this.lib) return [];
    switch (target.type) {
      case "tracks":
        return target.data.tracks.map((r) => r.id);
      case "albums":
        return target.data.ids.flatMap((id) => this.lib?.albumTracks.get(id) ?? []);
      case "artists":
        return target.data.ids.flatMap((id) => (this.lib?.artistAlbums.get(id) ?? []).flatMap((a) => this.lib?.albumTracks.get(a) ?? []));
      case "playlists":
        return target.data.ids.flatMap((id) => this.lib?.playlists.find((p) => p.playlist.id === id)?.trackIds ?? []);
      case "queueItems": {
        const all = this.session.list;
        return target.data.keys.map((k) => all.find((i) => i.key === k)?.track.id).filter((x): x is string => !!x);
      }
      case "savedQueue":
      case "none":
      case "rows":
        return [];
    }
  }

  /** The account's public links (`Query.Shares`), seeded from the library on first ask. */
  private publicShares: PublicShare[] | undefined;

  private shares(): PublicShare[] {
    if (!this.publicShares) {
      const lib = this.lib;
      const day = 86_400_000;
      const now = Date.now();
      const albums = lib?.albums ?? [];
      const tracks = lib ? [...lib.tracksById.values()] : [];
      const album = (i: number, over: Partial<PublicShare>): PublicShare | undefined => {
        const a = albums[i];
        return a ? { id: `share-al-${i}`, url: `https://navidrome.example/share/al${i}`, description: "", contents: "album", title: a.name, artist: a.artist ?? undefined, others: 0, songCount: a.songCount, coverArt: a.coverArt ?? undefined, created: now - 3 * day, expires: now + 362 * day, visitCount: 0, ...over } : undefined;
      };
      const song = (i: number, over: Partial<PublicShare>): PublicShare | undefined => {
        const t = tracks[i];
        return t ? { id: `share-t-${i}`, url: `https://navidrome.example/share/t${i}`, description: "", contents: "song", title: t.title, artist: t.artist ?? undefined, others: 0, songCount: 1, coverArt: t.coverArt ?? undefined, created: now - 9 * day, expires: now + 5 * day, visitCount: 0, ...over } : undefined;
      };
      this.publicShares = [
        album(0, { description: "For Sam's road trip", visitCount: 12, lastVisited: now - 2 * 3_600_000, created: now - day }),
        song(3, { visitCount: 1, lastVisited: now - 4 * day }),
        album(2, { created: now - 20 * day, expires: now + 345 * day }),
        song(7, { created: now - 400 * day, expires: now - 35 * day }),
        album(5, { created: now - 500 * day, expires: now - 135 * day, visitCount: 27, lastVisited: now - 200 * day }),
      ].filter((s): s is PublicShare => !!s);
    }
    return this.publicShares;
  }

  private updateShare(id: string, description: string, expires: number | undefined): PublicShare[] {
    const s = this.shares().find((x) => x.id === id);
    if (!s) throw new Error(`no share ${id}`);
    s.description = description.trim();
    if (expires !== undefined && expires !== null) s.expires = expires;
    return this.shares();
  }

  private deleteShare(id: string): PublicShare[] {
    if (!this.shares().some((x) => x.id === id)) throw new Error(`no share ${id}`);
    this.publicShares = this.shares().filter((x) => x.id !== id);
    return this.publicShares;
  }

  /** As the core's `shareLinks`: one link per item, songs making up a whole album (two or more) as the album. */
  private shareLinks(target: ActionTarget, wholeAlbums: boolean, service: ShareService): ShareLink[] {
    const lib = this.lib;
    // Squigly pages are for songs and albums only.
    const link = (kind: ShareLink["kind"], id: string) =>
      service === "navidrome"
        ? `https://navidrome.example/share/${id}`
        : kind === "song" || kind === "album"
          ? `https://squigly.link/?link=${encodeURIComponent(`https://www.deezer.com/${kind === "song" ? "track" : "album"}/${id}`)}`
          : undefined;
    const titled = (title: string, artist?: string) => (artist ? `${title} – ${artist}` : title);
    const album = (id: string): ShareLink => {
      const a = lib?.albums.find((x) => x.id === id);
      return { kind: "album", id, label: a ? titled(a.name, a.artist ?? undefined) : "", url: link("album", id) };
    };
    const out: ShareLink[] = [];
    const seen = new Set<string>();
    const push = (l: ShareLink) => {
      if (!l.id || seen.has(`${l.kind}:${l.id}`)) return;
      seen.add(`${l.kind}:${l.id}`);
      out.push(l);
    };
    switch (target.type) {
      case "albums":
        target.data.ids.forEach((id) => push(album(id)));
        return out;
      case "artists":
        target.data.ids.forEach((id) => push({ kind: "artist", id, label: lib?.artists.find((a) => a.id === id)?.name ?? "", url: link("artist", id) }));
        return out;
      case "playlists":
        target.data.ids.forEach((id) => push({ kind: "playlist", id, label: lib?.playlists.find((p) => p.playlist.id === id)?.playlist.name ?? "", url: link("playlist", id) }));
        return out;
      default:
        break;
    }
    const ids = this.targetTrackIds(target);
    const here = new Set(ids);
    const whole = (albumId: string | undefined | null) => {
      const songs = albumId ? lib?.albumTracks.get(albumId) ?? [] : [];
      return wholeAlbums && songs.length >= 2 && songs.every((id) => here.has(id));
    };
    for (const id of ids) {
      const track = lib?.tracksById.get(id);
      if (track && whole(track.albumId)) push(album(track.albumId!));
      else push({ kind: "song", id, label: track ? titled(track.title, track.artist ?? undefined) : "", url: link("song", id) });
    }
    return out;
  }

  private targetLabel(target: ActionTarget): string {
    if (target.type === "albums" && target.data.ids.length === 1) return this.lib?.albums.find((a) => a.id === target.data.ids[0])?.name ?? "Album";
    if (target.type === "playlists" && target.data.ids.length === 1) return this.lib?.playlists.find((p) => p.playlist.id === target.data.ids[0])?.playlist.name ?? "Playlist";
    if (target.type === "artists" && target.data.ids.length === 1) return this.lib?.artists.find((a) => a.id === target.data.ids[0])?.name ?? "Artist";
    return "Selection";
  }

  // ---- Emit helpers ----------------------------------------------------
  private emitAll(): void {
    this.emit({ type: "sessionChanged", data: { document: this.sessionDocument()! } });
    this.emitQueue();
    this.emitNowPlaying();
    this.emitTransport();
  }

  private emitQueue(): void {
    this.emit({ type: "queueChanged", data: { queue: this.queueView() } });
    this.emitMediaSession();
    // A queue change can move, start or end the playing album's place.
    this.emitAlbumResumes();
  }

  private emitNowPlaying(): void {
    const cur = this.cur();
    const t = cur ? this.lib?.tracksById.get(cur.track.id) : undefined;
    this.emit({ type: "nowPlayingChanged", data: { entry: cur && t ? { item: cur, track: summary(t) } : undefined } });
    this.emitMediaSession();
  }

  /** The device the volume control drives: the one playing, else this one. */
  private volumeTarget(): string {
    return this.transport.lease.owner ?? this.config.deviceId;
  }

  private volumeOf(id: string): { volume: number; muted: boolean } {
    return this.volumes.get(id) ?? { volume: id === this.config.deviceId ? 0.8 : 0.6, muted: false };
  }

  private emitTransport(): void {
    const target = this.volumeTarget();
    const v = this.volumeOf(target);
    this.transport = { ...this.transport, volume: v.volume, muted: v.muted, volumeDevice: target, transition: this.mixTransition() };
    this.emit({ type: "transportChanged", data: { transport: this.transport } });
    this.emitMediaSession();
  }

  private emitMediaSession(): void {
    this.emit({ type: "mediaSession", data: { state: this.mediaSessionState() } });
  }

  private emitSavedQueues(): void {
    this.emit({ type: "savedQueuesChanged", data: { queues: this.savedQueues } });
    this.emitAlbumResumes();
  }

  private emitUndo(): void {
    this.emit({ type: "undoChanged", data: { state: this.undoState() } });
  }

  private emitJobs(): void {
    this.emit({ type: "jobsChanged", data: { jobs: this.jobs } });
  }

  private emitProblems(): void {
    this.emit({ type: "problemsChanged", data: { problems: this.problems } });
  }

  private updateJob(id: string, f: (j: Job) => void): void {
    const j = this.jobs.find((x) => x.id === id);
    if (j) {
      f(j);
      j.updatedAt = Date.now();
      this.emitJobs();
    }
  }

  private emitLyrics(trackId: string): void {
    const t = this.lib?.tracksById.get(trackId);
    const lyrics = t ? this.lyrics(t) : undefined;
    this.emit({ type: "lyricsChanged", data: { track_id: trackId, lyrics } });
  }

  private lyrics(t: Track): Lyrics | undefined {
    const l = lyricsFor(t, this.lyricsOffsets.get(t.id) ?? 0);
    if (l?.source === "external" && !this.externalLyrics) return undefined;
    return l;
  }

  // ---- Queries ---------------------------------------------------------
  async query(q: Query): Promise<QueryResult> {
    // The one query that waits on the (simulated) network.
    if (q.type === "roomDiagnostics") return { type: "text", data: await this.roomDiagnostics() };
    // Share links come from the server or Squigly; e2e can make them slow to see the busy toast.
    const shareDelay = Number(process.env.HOCKET_FAKE_SHARE_DELAY_MS) || 0;
    if (shareDelay > 0 && q.type === "shareLinks") await new Promise((r) => setTimeout(r, shareDelay));
    try {
      return this.answer(q);
    } catch (err) {
      this.emit({ type: "error", data: { kind: "internal", message: `fake core failed on query ${q.type}`, detail: String(err) } });
      throw err;
    }
  }

  private answer(q: Query): QueryResult {
    // A list query naming a source other than the library's lists nothing: the fake core keeps
    // one library, on its account.
    const elsewhere = (sid: string | undefined) => !!sid && sid !== this.lib?.serverId;
    const lib = "data" in q && q.data && typeof q.data === "object" && "server_id" in q.data && elsewhere((q.data as { server_id?: string }).server_id) && q.type !== "playlistMembership" ? undefined : this.lib;
    switch (q.type) {
      case "snapshot":
        return { type: "snapshotResult", data: this.snapshot() };
      case "account":
        return { type: "account", data: this.account };
      case "signOutPreview": {
        const done = this.pins.filter((p) => p.state === "done");
        return { type: "signOutPreview", data: { unsentChanges: this.unsentChanges, downloadedTracks: done.reduce((n, p) => n + p.downloadedCount, 0), downloadedBytes: done.reduce((n, p) => n + p.bytes, 0) } };
      }
      case "tracks": {
        const all = this.sortTracks(q.data.filter ? this.evaluateNode(q.data.filter) : (lib?.tracks ?? []), q.data.sort, q.data.descending);
        return { type: "tracks", data: { items: all.slice(q.data.page.offset, q.data.page.offset + q.data.page.limit), offset: q.data.page.offset, total: all.length } };
      }
      case "trackCount":
        return { type: "count", data: q.data.filter ? this.evaluateNode(q.data.filter).length : (lib?.tracks.length ?? 0) };
      case "track":
        return { type: "trackDetail", data: lib?.tracksById.get(q.data.track.id) };
      case "tracksByIds":
        return { type: "trackList", data: q.data.tracks.map((r) => lib?.tracksById.get(r.id)).filter((t): t is Track => !!t) };
      case "homeShelves":
        return { type: "homeShelves", data: this.homeShelves() };
      case "albums": {
        let items = lib?.albums ?? [];
        if (q.data.artist_id) items = items.filter((a) => a.artistId === q.data.artist_id);
        if (q.data.genre) items = items.filter((a) => a.genre === q.data.genre);
        const exclude = new Set(q.data.exclude ?? []);
        items = this.sortAlbums(items.filter((a) => !exclude.has(a.id)), q.data.sort, q.data.descending);
        return { type: "albums", data: { items: items.slice(q.data.page.offset, q.data.page.offset + q.data.page.limit), offset: q.data.page.offset, total: items.length } };
      }
      case "albumCount": {
        let items = lib?.albums ?? [];
        if (q.data.artist_id) items = items.filter((a) => a.artistId === q.data.artist_id);
        if (q.data.genre) items = items.filter((a) => a.genre === q.data.genre);
        return { type: "count", data: items.length };
      }
      case "album":
        return { type: "albumDetail", data: lib?.albums.find((a) => a.id === q.data.id) };
      case "albumsOfTracks": {
        const tracks = this.sortTracks(q.data.filter ? this.evaluateNode(q.data.filter) : (lib?.tracks ?? []), q.data.sort, q.data.descending);
        const albums = [...new Set(tracks.map((t) => t.albumId).filter((x): x is string => !!x))].map((id) => lib?.albums.find((a) => a.id === id)).filter((a): a is Album => !!a);
        return { type: "albums", data: { items: albums.slice(0, q.data.limit), offset: 0, total: albums.length } };
      }
      case "albumTracks":
        return { type: "trackList", data: (lib?.albumTracks.get(q.data.id) ?? []).map((id) => lib?.tracksById.get(id)).filter((t): t is Track => !!t) };
      case "artists": {
        const exclude = new Set(q.data.exclude ?? []);
        const items = this.sortArtists((lib?.artists ?? []).filter((a) => !exclude.has(a.id)), q.data.sort ?? "default", q.data.descending ?? false);
        return { type: "artists", data: { items: items.slice(q.data.page.offset, q.data.page.offset + q.data.page.limit), offset: q.data.page.offset, total: items.length } };
      }
      case "artist": {
        const found = lib?.artists.find((a) => a.id === q.data.id);
        if (found || !lib) return { type: "artistDetail", data: found };
        // As the core: a guest with no artist row is made from the tracks that credit them.
        const credited = lib.tracks.filter((tr) => creditsArtist(tr, q.data.id));
        const first = credited[0];
        if (!first) return { type: "artistDetail", data: undefined };
        const name = first.artists?.find((x) => x.id === q.data.id)?.name ?? first.artist ?? "";
        return { type: "artistDetail", data: { id: q.data.id, serverId: first.serverId, name, albumCount: 0, songCount: credited.length, coverArt: undefined, artistImageUrl: undefined, loved: false, musicBrainzId: undefined, biography: undefined } };
      }
      case "artistAppearsOn": {
        const on = new Set((lib?.tracks ?? []).filter((tr) => creditsArtist(tr, q.data.id)).map((tr) => tr.albumId));
        const items = this.sortAlbums((lib?.albums ?? []).filter((a) => a.artistId !== q.data.id && on.has(a.id)), "year", true);
        return { type: "albums", data: { items, offset: 0, total: items.length } };
      }
      case "artistInfo": {
        const artist = lib?.artists.find((a) => a.id === q.data.id);
        if (!artist) return { type: "externalInfo", data: undefined };
        return {
          type: "externalInfo",
          data: {
            text: `${artist.name} make quiet, close-miked songs about leaving and coming home. They record in kitchens and church halls and tour mostly by train.`,
            lastFmUrl: `https://www.last.fm/music/${encodeURIComponent(artist.name)}`,
            similarArtists: (lib?.artists ?? []).filter((a) => a.id !== artist.id).slice(0, 5),
          },
        };
      }
      case "albumInfo": {
        const album = lib?.albums.find((a) => a.id === q.data.id);
        if (!album) return { type: "externalInfo", data: undefined };
        return {
          type: "externalInfo",
          data: {
            text: `${album.name} was recorded over two winters with the windows open, so you can hear the street in the quiet parts.`,
            lastFmUrl: `https://www.last.fm/music/${encodeURIComponent(album.artist ?? "")}/${encodeURIComponent(album.name)}`,
            similarArtists: [],
          },
        };
      }
      case "artistTopSongs": {
        const ids = (lib?.artistAlbums.get(q.data.id) ?? []).flatMap((a) => lib?.albumTracks.get(a) ?? []);
        const tracks = ids.map((id) => lib?.tracksById.get(id)).filter((t): t is Track => !!t).sort((a, b) => b.playCount - a.playCount);
        return { type: "trackList", data: tracks.slice(0, q.data.count) };
      }
      case "genres":
        return { type: "genres", data: lib?.genres ?? [] };
      case "playlists":
        return { type: "playlists", data: lib?.playlists.map((p) => p.playlist) ?? [] };
      case "playlist":
        return { type: "playlistDetail", data: lib?.playlists.find((p) => p.playlist.id === q.data.id)?.playlist };
      case "playlistTracks": {
        const ids = lib?.playlists.find((p) => p.playlist.id === q.data.id)?.trackIds ?? [];
        const items = ids.slice(q.data.page.offset, q.data.page.offset + q.data.page.limit).map((id) => lib?.tracksById.get(id)).filter((t): t is Track => !!t);
        return { type: "tracks", data: { items, offset: q.data.page.offset, total: ids.length } };
      }
      case "playlistMembership": {
        // Like the core: every playlist (name order) with the indices where it holds any of the tracks.
        const wanted = new Set(q.data.tracks.map((r) => r.id));
        const data = [...(lib?.playlists ?? [])].sort((a, b) => a.playlist.name.localeCompare(b.playlist.name)).map((p) => ({
          playlistId: p.playlist.id,
          entries: p.trackIds.flatMap((trackId, index) => (wanted.has(trackId) ? [{ trackId, index }] : [])),
          synced: true,
        }));
        return { type: "membership", data };
      }
      case "search":
        return { type: "search", data: this.search(lib, q.data.query, q.data.limit, q.data.request_id, q.data.include_server) };
      case "queue":
        return { type: "queue", data: this.queueView() };
      case "queueRange":
        return { type: "queue", data: this.queueView({ start: q.data.start, count: q.data.count }) };
      case "savedQueues":
        return { type: "savedQueues", data: this.savedQueues };
      case "lyrics": {
        const t = lib?.tracksById.get(q.data.track_id);
        return { type: "lyricsResult", data: t ? this.lyrics(t) : undefined };
      }
      case "related":
        return { type: "related", data: this.related(q.data.track_id, q.data.count) };
      case "stats":
        return { type: "stats", data: this.stats(q.data.period_days) };
      case "recentlyPlayed":
        return { type: "history", data: this.playHistory.slice(0, q.data.limit) };
      case "jobs":
        return { type: "jobs", data: this.jobs };
      case "problems":
        return { type: "problems", data: this.problems };
      case "pins":
        return { type: "pins", data: this.shownPins() };
      case "storage":
        return { type: "storage", data: this.storage() };
      case "filters":
        return { type: "filters", data: this.filters };
      case "filterPreview": {
        const matches = this.evaluateFilter(q.data.filter);
        const localOnly = this.localOnlyFields(q.data.filter.root);
        return { type: "preview", data: { count: matches.length, capability: { serverExpressible: localOnly.length === 0, localOnlyFields: localOnly }, sample: matches.slice(0, 8).map(summary) } };
      }
      case "settings":
        return { type: "settings", data: [...this.settings.values()] };
      case "setting":
        return { type: "settingDetail", data: this.settings.get(q.data.key) };
      case "audioSettings":
        return { type: "audio", data: this.audio };
      case "transitions":
        return { type: "transitions", data: this.transitions };
      case "trackAnalysis":
        return { type: "analysis", data: undefined };
      case "outputDevices":
        return { type: "outputDevices", data: this.outputDevices };
      case "connection":
        return { type: "connection", data: this.connection };
      case "devices":
        return { type: "devices", data: this.devices };
      case "undoState":
        return { type: "undo", data: this.undoState() };
      case "actions":
        return { type: "actions", data: this.actions(q.data.surface, this.resolveRows(q.data.target)) };
      case "resolveTarget":
        return { type: "target", data: this.resolveRows(q.data.target) };
      case "targetCount": {
        const t = this.resolveRows(q.data.target);
        const n = t.type === "tracks" ? t.data.tracks.length : t.type === "queueItems" ? t.data.keys.length : t.type === "albums" || t.type === "artists" || t.type === "playlists" ? t.data.ids.length : t.type === "savedQueue" ? 1 : 0;
        return { type: "count", data: n };
      }
      case "rowIndices": {
        // The list's rows in order, then the picked ones' positions (as `resolveRows` picks them).
        const every = this.resolveRows({ type: "rows", data: { list: q.data.list, rows: { all: true } } });
        const ids = every.type === "tracks" ? every.data.tracks.map((x) => x.id) : every.type === "albums" || every.type === "artists" ? every.data.ids : [];
        const rows = q.data.rows;
        const exclude = new Set(rows.exclude ?? []);
        const include = new Set(rows.include ?? []);
        const keep = (i: number, id: string) => !exclude.has(id) && (!!rows.all || (rows.ranges ?? []).some((r) => r.start <= i && i < r.end) || include.has(id));
        return { type: "indices", data: ids.flatMap((id, i) => (keep(i, id) ? [i] : [])) };
      }
      case "menu": {
        const target = this.resolveRows(q.data.target);
        return {
          type: "menu",
          data: menuLayout({
            target,
            screen: q.data.screen ?? "list",
            appItems: q.data.app_items ?? [],
            extras: q.data.extras ?? 0,
            overrides: parseOverrides(this.settings.get("menu.overrides")?.value),
            descriptors: this.actions("contextMenu", target),
          }),
        };
      }
      case "menuItems":
        return { type: "menuItems", data: menuItemsInfo(parseOverrides(this.settings.get("menu.overrides")?.value)) };
      case "shortcuts":
        return { type: "shortcuts", data: this.shortcuts() };
      case "artwork":
        return { type: "path", data: this.artworkPath(q.data.id, q.data.size) };
      case "mediaSource": {
        const t = lib?.tracksById.get(q.data.track_id);
        return { type: "source", data: t ? { key: this.cur()?.key ?? "", track: summary(t), url: `${this.account?.url ?? "https://fake"}/rest/stream?id=${t.id}`, headers: {}, mimeType: t.contentType, gainDb: 0, transcoded: false } : undefined };
      }
      case "diagnostics":
        return { type: "text", data: this.diagnostics() };
      case "roomDiagnostics":
        throw new Error("roomDiagnostics is answered by query()");
      case "setupSettings":
        return { type: "text", data: this.setupSettings() };
      case "configDocument":
        return { type: "text", data: JSON.stringify(this.configDocument(q.data.include_secrets), null, 2) };
      case "shareLinks":
        return { type: "shareLinks", data: this.shareLinks(this.resolveRows(q.data.target), q.data.whole_albums, q.data.service) };
      case "shares":
        return { type: "shares", data: [...this.shares()] };
      case "updateShare":
        return { type: "shares", data: [...this.updateShare(q.data.id, q.data.description, q.data.expires)] };
      case "revokeUnopenedShares": {
        const ids = new Set(q.data.ids);
        this.publicShares = this.shares().filter((s) => s.visitCount !== 0 || !ids.has(s.id));
        return { type: "shares", data: [...this.publicShares] };
      }
      case "deleteShare":
        return { type: "shares", data: [...this.deleteShare(q.data.id)] };
      case "exportAudio":
        return { type: "audioFile", data: undefined };
      case "reportUpload":
        return { type: "reportUpload", data: this.reportUpload?.status };
      case "stash":
        return { type: "stashItems", data: this.stashItems() };
      case "albumResume":
        return { type: "albumResumeState", data: this.albumResumePoint(q.data.id) };
      case "ytmJsHostScript":
        // The fake never sends ytmJsRequest.
        return { type: "text", data: "" };
      default: {
        const never: never = q;
        void never;
        throw new Error("unhandled query");
      }
    }
  }

  private actions(surface: string, target: ActionTarget) {
    const ids = this.targetTrackIds(target);
    const tracks = ids.map((id) => this.lib?.tracksById.get(id)).filter((t): t is Track => !!t);
    const allLoved = target.type === "artists" ? undefined : tracks.length ? tracks.every((t) => t.loved) : undefined;
    const anyDownloaded = tracks.some((t) => t.offline === "downloaded") || (target.type === "playlists" && this.pins.some((p) => p.target.type === "playlist" && target.data.ids.includes(p.target.data.id)));
    const sq = target.type === "savedQueue" ? this.savedQueues.find((s) => s.id === target.data.id) : undefined;
    return describeActions(surface, target, this.actionOrders.get(surface), {
      hasCurrent: !!this.cur(),
      queueSection: this.queueSection(),
      queueGroupCount: Q.groupEnd(this.session) - Q.afterCurrent(this.session),
      currentLoved: this.currentTrack()?.loved,
      canUndo: this.undoStack.length > 0,
      canRedo: this.redoStack.length > 0,
      hasResumeOffer: !!this.resumeOffer,
      allLoved,
      anyDownloaded,
      savedQueuePinned: sq?.pinned,
      inPlaylist: true,
      inStash: target.type === "tracks" && this.stashItems().some((x) => target.data.tracks.some((r) => r.id === x.track.id)),
      libraryPinned: this.libraryPinned(target),
      libraryFull: this.libraryPins().length >= 200,
      ...(target.type === "playlists" ? this.playlistFacts(target.data.ids) : {}),
    });
  }

  private playlistFacts(ids: string[]) {
    const ps = ids.map((id) => this.lib?.playlists.find((x) => x.playlist.id === id)?.playlist);
    return {
      playlistCount: ids.length,
      playlistsMine: ps.length > 0 && ps.every((p) => p?.isMine),
      playlistsSmart: ps.some((p) => p?.isSmart),
      playlistFolders: this.setting<boolean>("library.playlistFolders", false) === true,
    };
  }

  private artworkGeneration = 0;
  private artworkPath(id: string, size: number): string | undefined {
    const real = this.realCover(id);
    if (real) return real;
    const s = ARTWORK_SIZES.reduce((best, c) => (Math.abs(c - size) < Math.abs(best - size) ? c : best), 300);
    const version = this.artworkGeneration ? `-${this.artworkGeneration}` : "";
    const file = join(this.config.cacheDir, "images", `${safeArtworkId(id)}${version}-${s}.png`);
    if (!existsSync(file)) {
      try {
        writeFileSync(file, coverPng(coverSeed(id), Math.min(s, 300)));
      } catch {
        return undefined;
      }
    }
    return file;
  }

  /**
   * Screenshots only: with HOCKET_FAKE_COVERS naming a folder of cover images, album `i` (and its
   * tracks) wears cover `i + HOCKET_FAKE_COVERS_OFFSET` from it, copied into the image cache (the
   * artwork protocol serves nothing from outside it).
   */
  private realCover(id: string): string | undefined {
    const dir = process.env.HOCKET_FAKE_COVERS;
    if (!dir || !this.lib) return undefined;
    this.coverFiles ??= readdirSync(dir).filter((f) => !f.startsWith(".")).sort();
    const index = this.lib.albums.findIndex((a) => a.coverArt === id);
    const cover = index < 0 ? undefined : this.coverFiles[index + (Number(process.env.HOCKET_FAKE_COVERS_OFFSET) || 0)];
    if (!cover) return undefined;
    const file = join(this.config.cacheDir, "images", `cover-${cover.replace(/\.[^.]*$/, "")}.jpg`);
    try {
      if (!existsSync(file)) copyFileSync(join(dir, cover), file);
      return file;
    } catch {
      return undefined;
    }
  }
  private coverFiles: string[] | undefined;

  /** Like the core's: Continue listening, then the library's account's shelves. */
  private homeShelves(): HomeShelf[] {
    const lib = this.lib;
    if (!lib) return [];
    const title = (base: string) => base;
    const recent: Album[] = [];
    for (const h of this.playHistory) {
      const a = lib.albums.find((x) => x.id === lib.tracksById.get(h.track.id)?.albumId);
      if (a && !recent.includes(a)) recent.push(a);
      if (recent.length >= 20) break;
    }
    const by = (key: (a: Album) => number) => [...lib.albums].sort((x, y) => key(y) - key(x)).slice(0, 20);
    const shelf = (id: string, name: string, albums: Album[], defaultOn: boolean, accountId?: string): HomeShelf => ({ id, accountId, title: name, kind: "albums", albums, tracks: [], playlists: [], defaultOn });
    return [
      shelf("hocket/continueListening", "Continue listening", recent, true),
      shelf(`${lib.serverId}/recentlyAdded`, title("Recently added"), by((a) => a.created ?? 0), true, lib.serverId),
      shelf(`${lib.serverId}/mostPlayed`, title("Most played"), by((a) => a.playCount ?? 0), false, lib.serverId),
      shelf(`${lib.serverId}/recentlyPlayed`, title("Recently played"), recent, false, lib.serverId),
    ];
  }

  /** `lib` is undefined when the search names another source. */
  private search(lib: FakeLibrary | undefined, query: string, limit: number, requestId: string, includeServer: boolean): SearchResults {
    const q = query.trim().toLowerCase();
    const empty: SearchResults = { requestId, query, tracks: [], albums: [], artists: [], playlists: [], fromServer: false, lyrics: [] };
    if (!q || !lib) {
      // Like the core: a search that asked the server always gets one server batch, empty when skipped.
      if (includeServer) this.later(0, () => this.emit({ type: "searchResults", data: { results: { ...empty, fromServer: true } } }));
      return empty;
    }
    const tracks = lib.tracks.filter((t) => t.title.toLowerCase().includes(q) || t.artist?.toLowerCase().includes(q) || t.album?.toLowerCase().includes(q));
    const albums = lib.albums.filter((a) => a.name.toLowerCase().includes(q) || a.artist?.toLowerCase().includes(q));
    const artists = lib.artists.filter((a) => a.name.toLowerCase().includes(q));
    const playlists = lib.playlists.filter((p) => p.playlist.name.toLowerCase().includes(q)).map((p) => p.playlist);
    const lyrics = this.lyricHits(q, limit);
    const local: SearchResults = { requestId, query, tracks: tracks.slice(0, limit).map(summary), albums: albums.slice(0, limit), artists: artists.slice(0, limit), playlists: playlists.slice(0, limit), fromServer: false, lyrics };
    if (includeServer) {
      // "search3 fires in parallel only when local results are thin": server batch after a delay.
      this.later(450, () => {
        const extraTracks = tracks.slice(limit, limit + Math.max(3, Math.floor(limit / 2)));
        const extraAlbums = albums.slice(limit, limit + 3);
        this.emit({ type: "searchResults", data: { results: { requestId, query, tracks: extraTracks.map(summary), albums: extraAlbums, artists: artists.slice(limit, limit + 3), playlists: [], fromServer: true, lyrics: [], serverAnswered: true } } });
      });
    }
    return local;
  }

  /** Lyrics the fake has "cached" because those songs were played. */
  private lyricHits(q: string, limit: number): LyricHit[] {
    const lib = this.lib;
    if (!lib || !q) return [];
    const verses = [
      "We drove out past the harbour lights",
      "And the radio was only static",
      "You said the city never sleeps",
      "But tonight it's holding its breath",
    ];
    const out: LyricHit[] = [];
    for (let i = 0; i < lib.tracks.length && out.length < limit; i++) {
      if (i % 4 === 3) continue;
      const track = summary(lib.tracks[i]!);
      const lines = verses.map((text, n) => ({ text, startMs: i % 4 === 2 ? undefined : 8_000 + n * 6_000 }));
      for (let n = 0; n < lines.length; n++) {
        const here = lines[n]!;
        const next = lines[n + 1];
        const joined = next ? `${here.text}\n${next.text}` : here.text;
        const at = joined.toLowerCase().indexOf(q);
        if (at < 0) continue;
        out.push({ track, line: at + q.length <= here.text.length ? here.text : joined, matchStart: at, matchEnd: at + q.length, startMs: here.startMs });
        break;
      }
    }
    return out;
  }

  private related(trackId: string, count: number): RelatedTrack[] {
    const lib = this.lib;
    const seed = lib?.tracksById.get(trackId);
    if (!lib || !seed) return [];
    const rng = new Rng(hash32(trackId));
    const candidates = lib.tracks.filter((t) => t.id !== trackId && (t.genre === seed.genre || t.artistId === seed.artistId));
    const out: RelatedTrack[] = [];
    const seen = new Set<string>();
    while (out.length < count && candidates.length && seen.size < candidates.length) {
      const c = rng.pick(candidates);
      if (seen.has(c.id)) continue;
      seen.add(c.id);
      const sonic = rng.chance(0.6);
      const score = sonic ? 0.55 + rng.next() * 0.4 : undefined;
      out.push({
        track: summary(c),
        provider: sonic ? "sonicSimilarity" : c.artistId === seed.artistId ? "topSongs" : "similarSongs",
        score,
        reason: sonic ? `Similar energy and key (${c.sonic?.key ?? "?"})` : c.artistId === seed.artistId ? `Top song by ${c.artist ?? ""}` : `Listeners of ${seed.artist ?? "this artist"} also play this`,
      });
    }
    return out.sort((a, b) => (b.score ?? 0) - (a.score ?? 0));
  }

  private seedHistory(): PlayHistoryEntry[] {
    const lib = this.lib;
    if (!lib) return [];
    const rng = new Rng(99);
    const out: PlayHistoryEntry[] = [];
    for (let i = 0; i < 400; i++) {
      const t = rng.pick(lib.tracks);
      out.push({ track: summary(t), playedAt: Date.now() - rng.int(0, 60 * 24) * 3_600_000 - rng.int(0, 3_600_000), playedMs: t.durationMs, scrobbled: true, deviceId: rng.chance(0.7) ? this.config.deviceId : "dev-pixel8" });
    }
    return out.sort((a, b) => b.playedAt - a.playedAt);
  }

  private stats(periodDays: number) {
    const since = Date.now() - periodDays * 86_400_000;
    const entries = this.playHistory.filter((e) => e.playedAt >= since);
    const byTrack = new Map<string, { n: number; t: TrackSummary }>();
    const byAlbum = new Map<string, number>();
    const byArtist = new Map<string, number>();
    const hours = new Array<number>(24).fill(0);
    const days = new Array<number>(7).fill(0);
    let totalMs = 0;
    for (const e of entries) {
      totalMs += e.playedMs;
      const b = byTrack.get(e.track.id) ?? { n: 0, t: e.track };
      b.n += 1;
      byTrack.set(e.track.id, b);
      if (e.track.albumId) byAlbum.set(e.track.albumId, (byAlbum.get(e.track.albumId) ?? 0) + 1);
      if (e.track.artistId) byArtist.set(e.track.artistId, (byArtist.get(e.track.artistId) ?? 0) + 1);
      const d = new Date(e.playedAt);
      hours[d.getHours()] = (hours[d.getHours()] ?? 0) + 1;
      const wd = (d.getDay() + 6) % 7;
      days[wd] = (days[wd] ?? 0) + 1;
    }
    const top = <T>(m: Map<string, number>, lookup: (id: string) => T | undefined): T[] => [...m.entries()].sort((a, b) => b[1] - a[1]).slice(0, 10).map(([id]) => lookup(id)).filter((x): x is T => !!x);
    return {
      periodDays,
      totalPlays: entries.length,
      totalMs,
      topTracks: [...byTrack.values()].sort((a, b) => b.n - a.n).slice(0, 10).map((b) => b.t),
      topAlbums: top(byAlbum, (id) => this.lib?.albums.find((a) => a.id === id)),
      topArtists: top(byArtist, (id) => this.lib?.artists.find((a) => a.id === id)),
      playsByHour: hours,
      playsByWeekday: days,
    };
  }

  private diagnostics(): string {
    return [
      `Hocket ${this.config.appVersion} (fake core)`,
      `platform: ${this.config.platform}`,
      `device: ${this.config.deviceName} (${this.config.deviceId})`,
      `dataDir: ${this.config.dataDir}`,
      `cacheDir: ${this.config.cacheDir}`,
      `account: ${this.account ? `${this.account.name} ${this.account.url} v${this.account.capabilities.serverVersion}` : "none"}`,
      `tracks: ${this.lib?.tracks.length ?? 0}`,
      `jobs: ${this.jobs.length}, problems: ${this.problems.length}`,
      `undo depth: ${this.undoStack.length}`,
      `battery saver: ${this.batterySaver.level}${this.batterySaver.automatic ? " (automatic)" : ""}, power save: ${this.powerSave}`,
      `network: ${JSON.stringify(this.network)}`,
      `stream cache: ${this.lib ? this.cache.usedBytes(this.lib.tracksById) : 0} bytes (${this.cache.partialBytes()} partial), budget ${this.cacheBudget().bytes}${this.cacheBudget().auto ? " (automatic)" : ""}`,
      `primes: ${this.cache.primes.length}`,
      ...this.cache.primes.slice(-20).map((p) => `  prime ${p.kind} ${p.id} -> ${p.trackId ?? "?"} ${p.outcome}${p.reason ? ` (${p.reason})` : ""} at ${p.at}`),
      "recent log:",
      "  (no crashes recorded)",
    ].join("\n");
  }

  // ---- Sorting and filtering -------------------------------------------
  private sortTracks(tracks: Track[], sort: SortOrder, desc: boolean): Track[] {
    const arr = [...tracks];
    const cmp = (a: Track, b: Track): number => {
      switch (sort) {
        case "title":
          return a.title.localeCompare(b.title);
        case "artist":
          return (a.artist ?? "").localeCompare(b.artist ?? "") || (a.album ?? "").localeCompare(b.album ?? "") || (a.trackNumber ?? 0) - (b.trackNumber ?? 0);
        case "album":
          return (a.album ?? "").localeCompare(b.album ?? "") || (a.discNumber ?? 0) - (b.discNumber ?? 0) || (a.trackNumber ?? 0) - (b.trackNumber ?? 0);
        case "year":
          return (a.year ?? 0) - (b.year ?? 0);
        case "dateAdded":
          return (a.created ?? 0) - (b.created ?? 0);
        case "rating":
          return a.rating - b.rating;
        case "playCount":
          return a.playCount - b.playCount;
        case "duration":
          return a.durationMs - b.durationMs;
        case "bpm":
          return (a.sonic?.bpm ?? 0) - (b.sonic?.bpm ?? 0);
        case "energy":
          return (a.sonic?.energy ?? 0) - (b.sonic?.energy ?? 0);
        case "random":
          return hash32(a.id + "r") - hash32(b.id + "r");
        case "default":
        default:
          return 0;
      }
    };
    if (sort !== "default") arr.sort((a, b) => (desc ? -cmp(a, b) : cmp(a, b)));
    return arr;
  }

  private sortAlbums(albums: FakeLibrary["albums"], sort: SortOrder, desc: boolean): FakeLibrary["albums"] {
    const arr = [...albums];
    const cmp = (a: FakeLibrary["albums"][number], b: FakeLibrary["albums"][number]): number => {
      switch (sort) {
        case "title":
        case "album":
          return a.name.localeCompare(b.name);
        case "artist":
          return (a.artist ?? "").localeCompare(b.artist ?? "") || (a.year ?? 0) - (b.year ?? 0);
        case "year":
          return (a.year ?? 0) - (b.year ?? 0);
        case "dateAdded":
          return (a.created ?? 0) - (b.created ?? 0);
        case "rating":
          return a.rating - b.rating;
        case "playCount":
          return a.playCount - b.playCount;
        case "duration":
          return a.durationMs - b.durationMs;
        case "random":
          return hash32(a.id + "r") - hash32(b.id + "r");
        default:
          return a.name.localeCompare(b.name);
      }
    };
    arr.sort((a, b) => (desc ? -cmp(a, b) : cmp(a, b)));
    return arr;
  }

  /**
   * Like the core's artist_order: name unless asked for counts, plays or when their newest album was
   * added (both over the albums they are the album artist of), or a stable shuffle. An artist with
   * nothing to go by (no albums) sorts last either way; ties by name.
   */
  private sortArtists(artists: Artist[], sort: SortOrder, desc: boolean): Artist[] {
    const albumsOf = new Map<string, Album[]>();
    for (const al of this.lib?.albums ?? []) if (al.artistId) albumsOf.set(al.artistId, [...(albumsOf.get(al.artistId) ?? []), al]);
    const plays = (a: Artist) => { const als = albumsOf.get(a.id); return als?.length ? als.reduce((n, al) => n + al.playCount, 0) : null; };
    const added = (a: Artist) => { const at = (albumsOf.get(a.id) ?? []).flatMap((al) => (al.created === undefined ? [] : [al.created])); return at.length ? Math.max(...at) : null; };
    // A number to order by, null for "nothing to go by" (last), undefined for name order.
    const key = (a: Artist): number | null | undefined => {
      switch (sort) {
        case "albumCount": return a.albumCount;
        case "songCount": return a.songCount;
        case "playCount": return plays(a);
        case "dateAdded": return added(a);
        case "random": return hash32(a.id + "r");
        default: return undefined;
      }
    };
    const dir = desc ? -1 : 1;
    const keyed = artists.map((a) => ({ a, k: key(a) }));
    keyed.sort((x, y) => {
      if (x.k === undefined || y.k === undefined) return dir * x.a.name.localeCompare(y.a.name);
      if (x.k === null || y.k === null) return (x.k === null ? 1 : 0) - (y.k === null ? 1 : 0) || x.a.name.localeCompare(y.a.name);
      return dir * (x.k - y.k) || x.a.name.localeCompare(y.a.name);
    });
    return keyed.map((x) => x.a);
  }

  private evaluateFilter(f: Filter): Track[] {
    let out = this.sortTracks(this.evaluateNode(f.root), f.sort, f.descending);
    if (f.limit) out = out.slice(0, f.limit);
    return out;
  }

  private evaluateNode(node: FilterNode): Track[] {
    return (this.lib?.tracks ?? []).filter((t) => this.matches(node, t));
  }

  private matches(node: FilterNode, t: Track): boolean {
    switch (node.type) {
      case "all":
        return node.data.every((n) => this.matches(n, t));
      case "any":
        return node.data.some((n) => this.matches(n, t));
      case "rule":
        return this.matchRule(node.data, t);
    }
  }

  private matchRule(r: FilterRule, t: Track): boolean {
    const v = this.fieldValue(r.field, t);
    const val = r.value;
    const num = (x: unknown) => (typeof x === "number" ? x : typeof x === "string" ? Number(x) : x === true ? 1 : 0);
    const str = (x: unknown) => (x === undefined || x === null ? "" : String(x)).toLowerCase();
    const target = val.type === "text" ? val.data.toLowerCase() : val.type === "number" ? val.data : val.type === "bool" ? val.data : val.type === "days" ? val.data : val.type === "date" ? Date.parse(val.data) : val.type === "list" ? val.data.map((s) => s.toLowerCase()) : val.data;
    switch (r.op) {
      case "is":
        return Array.isArray(target) ? target.includes(str(v)) : typeof target === "number" ? num(v) === target : str(v) === String(target).toLowerCase();
      case "isNot":
        return !this.matchRule({ ...r, op: "is" }, t);
      case "contains":
        return str(v).includes(String(target));
      case "notContains":
        return !str(v).includes(String(target));
      case "startsWith":
        return str(v).startsWith(String(target));
      case "endsWith":
        return str(v).endsWith(String(target));
      case "gt":
        return num(v) > num(target);
      case "lt":
        return num(v) < num(target);
      case "inTheRange":
        return typeof target === "object" && target !== null && "low" in target ? num(v) >= target.low && num(v) <= target.high : false;
      case "before":
        return num(v) < num(target);
      case "after":
        return num(v) > num(target);
      case "inTheLast":
        return num(v) >= Date.now() - num(target) * 86_400_000;
      case "notInTheLast":
        return num(v) < Date.now() - num(target) * 86_400_000;
      case "isTrue":
        return !!v;
      case "isFalse":
        return !v;
    }
  }

  private fieldValue(field: FilterRule["field"], t: Track): unknown {
    switch (field) {
      case "title":
        return t.title;
      case "album":
        return t.album;
      case "artist":
        return t.artist;
      case "albumArtist":
        return t.albumArtist;
      case "genre":
        return t.genre;
      case "year":
        return t.year;
      case "dateAdded":
        return t.created;
      case "dateModified":
        return t.created;
      case "lastPlayed":
      case "localLastPlayed":
        return t.lastPlayed;
      case "playCount":
      case "localPlayCount":
        return t.playCount;
      case "rating":
        return t.rating;
      case "loved":
        return t.loved;
      case "duration":
        return t.durationMs / 1000;
      case "bitRate":
        return t.bitRate;
      case "filePath":
        return t.path;
      case "fileType":
        return t.suffix;
      case "comment":
        return t.comment;
      case "lyrics":
        return "";
      case "hasCoverArt":
        return !!t.coverArt;
      case "compilation":
        return false;
      case "discNumber":
        return t.discNumber;
      case "trackNumber":
        return t.trackNumber;
      case "bpm":
        return t.sonic?.bpm;
      case "key":
        return t.sonic?.key;
      case "energy":
        return t.sonic?.energy;
      case "mood":
        return t.sonic?.mood;
      case "downloaded":
        return t.offline === "downloaded";
      case "cached":
        return t.offline === "cached";
      case "availableOffline":
        return t.offline === "cached" || t.offline === "downloaded";
      case "inPlaylist":
        return this.lib?.playlists.some((p) => p.trackIds.includes(t.id)) ?? false;
    }
  }

  private localOnlyFields(node: FilterNode): FilterRule["field"][] {
    const localOnly: FilterRule["field"][] = ["downloaded", "cached", "availableOffline", "localPlayCount", "localLastPlayed", "inPlaylist", "bpm", "key", "energy", "mood"];
    const out = new Set<FilterRule["field"]>();
    const walk = (n: FilterNode) => {
      if (n.type === "rule") {
        if (localOnly.includes(n.data.field)) out.add(n.data.field);
      } else n.data.forEach(walk);
    };
    walk(node);
    return [...out];
  }

  private nspDocument(f: Filter): string {
    const rule = (n: FilterNode): unknown => {
      if (n.type === "all") return { all: n.data.map(rule) };
      if (n.type === "any") return { any: n.data.map(rule) };
      const r = n.data;
      const v = r.value.type === "range" ? [r.value.data.low, r.value.data.high] : r.value.data;
      return { [r.op]: { [r.field]: v } };
    };
    return JSON.stringify({ name: f.name, comment: "Exported from Hocket", ...(rule(f.root) as object), sort: f.sort === "default" ? undefined : f.sort, order: f.descending ? "desc" : "asc", limit: f.limit }, null, 2);
  }
}

/** The core's English text for a notice (crates/hocket-core: cache.rs, playback.rs, session.rs). */
function noticeMessage(code: PlayerNoticeCode, detail = ""): string {
  switch (code) {
    case "offlineSkipping": return "Offline: skipping tracks that aren't downloaded or cached";
    case "nothingAvailableOffline": return "Nothing in the queue is available offline";
    case "noServer": return "No server connection: add or reconnect your server";
    case "playbackProblem": return `Playback problem: ${detail}`;
    case "couldNotPlaySkipped": return `Couldn't play ${detail}, skipped`;
    case "couldNotPlayStopped": return `Couldn't play ${detail}; stopped after 3 unplayable tracks`;
    case "autoplayFoundNothing": return "Autoplay found nothing to add";
  }
}

/** The media-session transport rows; mirrors `MEDIA_SESSION_TRANSPORT` in the core. */
const MEDIA_SESSION_TRANSPORT = new Set(["previous", "togglePlay", "play", "pause", "next"]);

/** Mirrors the core's `show_new_stash`: a newly enabled Stash moves right after the transport rows. */
function showNewStash(previous: readonly string[], ids: string[]): string[] {
  if (!ids.includes("stash") || previous.includes("stash")) return ids;
  const rest = ids.filter((id) => id !== "stash");
  let at = 0;
  rest.forEach((id, i) => {
    if (MEDIA_SESSION_TRANSPORT.has(id)) at = i + 1;
  });
  rest.splice(at, 0, "stash");
  return rest;
}

/** A JSON value, or undefined when it doesn't parse. */
function parseOrUndefined(raw: string): unknown {
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    return undefined;
  }
}

/** A playlist name for a path (the core's playlist_folders::join): slashes inside a segment escaped. */
function joinPath(path: string[]): string {
  const kept = path.map((s) => s.trim()).filter(Boolean);
  return nameInFolder(kept.slice(0, -1), (kept.at(-1) ?? "").replaceAll("/", "\\/"));
}
