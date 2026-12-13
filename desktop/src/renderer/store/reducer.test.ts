import { describe, expect, it } from "vitest";
import type { Event, Lyrics, Snapshot } from "@core/api";
import { SAVER_OFF, applySnapshot, dismissToast, initialCoreState, reduce, saverEngaged, saverHas, settingValue } from "./reducer";

const snapshot: Snapshot = {
  account: undefined,
  session: undefined,
  queue: { contextLabel: "Album", entries: [], windowStart: 0, total: 0, historyCount: 0, currentIndex: undefined, groupCount: 0, totalUpcoming: 0, current: undefined, shuffle: true, repeat: "all", autoplay: true },
  transport: { lease: { owner: "me", epoch: 3, expiresAt: 1 }, position: { positionMs: 5000, takenAt: 0, rate: 1, isPlaying: true }, buffering: false, playedMs: 0, volume: 0.5 },
  connection: { tier: "lan", connected: true, coordinatorUrl: undefined, clockOffsetMs: 0, roundTripMs: 4, peerCount: 1, error: undefined },
  devices: [],
  jobs: [],
  problems: [],
  undo: { canUndo: true, undoLabel: "Play Album", canRedo: false, redoLabel: undefined, history: [] },
  settings: [{ key: "appearance.theme", value: JSON.stringify("dark"), scope: "deviceLocal", updatedAt: 0 }],
  audio: { replayGain: "auto", replayGainPreampDb: 0, normalisation: false, eq: { enabled: false, preampDb: 0, bands: [], preset: undefined }, gapless: true, outputDevice: undefined, exclusive: false },
  mediaSession: { metadata: undefined, isPlaying: false, position: { positionMs: 0, takenAt: 0, rate: 1, isPlaying: false }, shuffle: false, repeat: "off", volume: 1, actions: [], ownsTransport: true },
  resumeOffer: undefined,
  sleepTimer: undefined,
  network: undefined,
  batterySaver: { level: "light", automatic: false, features: ["stillBackground", "stillSeekWave", "lighterLyrics"] },
  syncProgress: undefined,
};

describe("reducer", () => {
  it("applies a snapshot on Started", () => {
    const s = reduce(initialCoreState, { type: "started", data: { snapshot } });
    expect(s.ready).toBe(true);
    expect(s.queue.shuffle).toBe(true);
    expect(s.transport.volume).toBe(0.5);
    expect(saverEngaged(s.batterySaver)).toBe(true);
    expect(saverHas(s.batterySaver, "stillBackground")).toBe(true);
    expect(saverHas(s.batterySaver, "simpleLyrics")).toBe(false);
    expect(settingValue(s, "appearance.theme", "system")).toBe("dark");
    expect(settingValue(s, "missing", 42)).toBe(42);
  });

  it("does not mirror mediaSession into view state (OS session is main-process only)", () => {
    const s0 = applySnapshot(initialCoreState, snapshot);
    const s1 = reduce(s0, { type: "mediaSession", data: { state: { ...snapshot.mediaSession, isPlaying: true } } });
    expect(s1).toBe(s0);
    expect(s1.mediaSession.isPlaying).toBe(false);
  });

  it("keeps the same transport object on position ticks, not seeks", () => {
    const s0 = applySnapshot(initialCoreState, snapshot);
    const tick = { ...snapshot.transport, position: { ...snapshot.transport.position, positionMs: 5750, takenAt: 750 } };
    const s1 = reduce(s0, { type: "transportChanged", data: { transport: tick } });
    expect(s1).toBe(s0);
    const seek = { ...snapshot.transport, position: { ...snapshot.transport.position, positionMs: 90_000, takenAt: 800 } };
    const s2 = reduce(s0, { type: "transportChanged", data: { transport: seek } });
    expect(s2).not.toBe(s0);
    expect(s2.transport.position.positionMs).toBe(90_000);
    const paused = reduce(s0, { type: "transportChanged", data: { transport: { ...snapshot.transport, position: { ...snapshot.transport.position, isPlaying: false, rate: 0 } } } });
    expect(paused.transport.position.isPlaying).toBe(false);
  });

  it("mirrors *Changed events", () => {
    let s = applySnapshot(initialCoreState, snapshot);
    s = reduce(s, { type: "transportChanged", data: { transport: { ...snapshot.transport, volume: 0.9 } } });
    expect(s.transport.volume).toBe(0.9);
    s = reduce(s, { type: "settingChanged", data: { setting: { key: "x", value: "1", scope: "accountSynced", updatedAt: 1 } } });
    expect(settingValue(s, "x", 0)).toBe(1);
    s = reduce(s, { type: "libraryChanged", data: { server_id: "s", tables: ["tracks"], ids: ["a"] } });
    expect(s.libraryChanges.seq).toBe(1);
    expect(s.libraryChanges.recent).toEqual([{ seq: 1, tables: ["tracks"], ids: ["a"] }]);
    s = reduce(s, { type: "playerNotice", data: { message: "Couldn't play X, skipped", code: "couldNotPlaySkipped", detail: "X" } });
    expect(s.playerNotice).toEqual({ message: "Couldn't play X, skipped", code: "couldNotPlaySkipped", detail: "X" });
    // An older core without a code still shows its message.
    s = reduce(s, { type: "playerNotice", data: { message: "Something" } });
    expect(s.playerNotice).toEqual({ message: "Something", code: undefined, detail: undefined });
    s = reduce(s, { type: "playerNotice", data: {} });
    expect(s.playerNotice).toBeUndefined();
    s = reduce(s, { type: "resumeOfferChanged", data: { offer: { deviceName: "Pixel", track: { id: "t", serverId: "s", title: "T", durationMs: 1, rating: 0, loved: false, offline: "none" }, positionMs: 10, lastSeen: 0 } } });
    expect(s.resumeOffer?.deviceName).toBe("Pixel");
  });

  it("holds the lyrics from lyricsChanged and drops them when the lyrics cache is cleared", () => {
    const lyrics: Lyrics = { trackId: "t", tier: "line", source: "server", agents: [], lines: [], offsetMs: 0 };
    let s = applySnapshot(initialCoreState, snapshot);
    s = reduce(s, { type: "lyricsChanged", data: { track_id: "t", lyrics } });
    expect(s.lyrics).toEqual({ trackId: "t", lyrics });
    s = reduce(s, { type: "lyricsCacheCleared" });
    expect(s.lyrics).toBeUndefined();
    s = reduce(s, { type: "lyricsChanged", data: { track_id: "t", lyrics } });
    expect(s.lyrics?.lyrics).toBe(lyrics);
  });

  it("returns the same state when libraryItemsChanged does not touch held copies", () => {
    const s0 = applySnapshot(initialCoreState, snapshot);
    const s1 = reduce(s0, { type: "libraryItemsChanged", data: { server_id: "s", items: [{ kind: "track", id: "nope", serverId: "s", rating: 5, loved: true }], from_device: "other" } });
    expect(s1).toBe(s0);
  });

  it("patches ratings and loves from libraryItemsChanged into now playing, the queue and server search results", () => {
    const track = (id: string) => ({ id, serverId: "s", title: id, durationMs: 1, rating: 0, loved: false, offline: "none" as const });
    const entry = (id: string) => ({ item: { key: `k-${id}`, track: { source: "s", id }, source: { type: "context" as const, data: { index: 0 } } }, track: track(id) });
    let s = applySnapshot(initialCoreState, { ...snapshot, queue: { ...snapshot.queue, current: entry("t1"), entries: [entry("t1"), entry("t2"), entry("t1")], total: 3, currentIndex: 0, totalUpcoming: 2 } });
    s = reduce(s, { type: "searchResults", data: { results: { requestId: "r", query: "q", tracks: [track("t1"), track("t3")], albums: [], artists: [], playlists: [], fromServer: true, lyrics: [] } } });
    const version = s.libraryChanges.seq;
    s = reduce(s, { type: "libraryItemsChanged", data: { server_id: "s", items: [{ kind: "track", id: "t1", serverId: "s", rating: 4, loved: true }], from_device: "other" } });
    expect(s.nowPlaying?.track).toMatchObject({ rating: 4, loved: true });
    expect(s.queue.entries.map((e) => e.track.rating)).toEqual([4, 0, 4]);
    expect(s.queue.current?.track.rating).toBe(4);
    expect(s.lastServerSearch?.tracks.map((t) => t.loved)).toEqual([true, false]);
    // Lists refetch on the libraryChanged that follows, not twice.
    expect(s.libraryChanges.seq).toBe(version);
    s = reduce(s, { type: "playlistChanged", data: { server_id: "s", playlist_id: "p1", playlist: undefined } });
    expect(s.libraryChanges.seq).toBe(version);
  });

  it("follows the core's network state (NetworkChanged), not the browser's", () => {
    let s = applySnapshot(initialCoreState, snapshot);
    expect(s.network).toBeUndefined();
    s = reduce(s, { type: "networkChanged", data: { network: { kind: "offline", metered: false, networkId: undefined } } });
    expect(s.network?.kind).toBe("offline");
    s = reduce(s, { type: "networkChanged", data: { network: { kind: "wifi", metered: false, networkId: "home" } } });
    expect(s.network).toEqual({ kind: "wifi", metered: false, networkId: "home" });
    s = reduce(s, { type: "networkChanged", data: {} });
    expect(s.network).toBeUndefined();
  });

  it("follows the report upload, and forgets it when the core does", () => {
    const status = { state: "uploading" as const, sentBytes: 5, totalBytes: 10, reportId: undefined, error: undefined, errorDetail: undefined, startedAt: 1 };
    const s = reduce(initialCoreState, { type: "reportUploadChanged", data: { status } } as Event);
    expect(s.reportUpload).toEqual(status);
    expect(reduce(s, { type: "reportUploadChanged", data: { status: undefined } } as Event).reportUpload).toBeUndefined();
  });

  it("tracks battery saver from its event, without waiting for a snapshot", () => {
    expect(saverEngaged(initialCoreState.batterySaver)).toBe(false);
    let s = reduce(initialCoreState, { type: "batterySaverChanged", data: { saver: { level: "max", automatic: true, features: ["simpleLyrics", "lighterLyrics"] } } });
    expect(s.batterySaver).toMatchObject({ level: "max", automatic: true });
    expect(saverHas(s.batterySaver, "simpleLyrics")).toBe(true);
    s = reduce(s, { type: "batterySaverChanged", data: { saver: SAVER_OFF } });
    expect(saverEngaged(s.batterySaver)).toBe(false);
  });

  it("announces a fresh queue-replacing undo entry with one Undo toast, never twice, and not on undo/redo", () => {
    const entry = (id: string, label: string, replacesQueue = true) => ({ id, label, deviceId: "me", at: 1, note: undefined, replacesQueue });
    let s = reduce(initialCoreState, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: "Play Album", canRedo: false, redoLabel: undefined, history: [entry("u1", "Play Album")] } } });
    expect(s.toasts.map((t) => [t.message, t.actionLabel])).toEqual([["Play Album", "Undo"]]);
    // Undo pops it: no new toast (the core sends its own "Undid …").
    s = reduce(s, { type: "undoChanged", data: { state: { canUndo: false, undoLabel: undefined, canRedo: true, redoLabel: "Play Album", history: [] } } });
    expect(s.toasts).toHaveLength(1);
    // Redo pushes the same id back: already announced, no toast.
    s = reduce(s, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: "Play Album", canRedo: false, redoLabel: undefined, history: [entry("u1", "Play Album")] } } });
    expect(s.toasts).toHaveLength(1);
    s = reduce(s, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: "Clear queue", canRedo: false, redoLabel: undefined, history: [entry("u2", "Clear queue"), entry("u1", "Play Album")] } } });
    // The newer Undo takes the older one's place, and it undoes its own entry.
    expect(s.toasts.map((t) => [t.message, t.actionCommand])).toEqual([["Clear queue", JSON.stringify({ type: "undoEntry", data: { id: "u2" } })]]);
  });

  it("stays quiet for undo entries that leave the queue alone, and for their Undid/Redid toasts", () => {
    const entry = (id: string, label: string, replacesQueue: boolean) => ({ id, label, deviceId: "me", at: 1, note: undefined, replacesQueue });
    const undid = (id: string, undoEntryId: string, message: string): Event => ({ type: "toast", data: { toast: { id, message, actionLabel: "Redo", actionCommand: JSON.stringify({ type: "redo" }), durationMs: 5000, undoEntryId } } });
    let s = reduce(initialCoreState, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: "Shuffle on", canRedo: false, redoLabel: undefined, history: [entry("u1", "Shuffle on", false)] } } });
    expect(s.toasts).toEqual([]);
    s = reduce(s, undid("t1", "u1", "Undid Shuffle on"));
    expect(s.toasts).toEqual([]);
    s = reduce(s, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: "Play Album", canRedo: false, redoLabel: undefined, history: [entry("u2", "Play Album", true)] } } });
    s = reduce(s, undid("t2", "u2", "Undid Play Album"));
    // "Undid …" replaces the Undo it answers.
    expect(s.toasts.map((t) => [t.id, t.message])).toEqual([["undo", "Undid Play Album"]]);
    // A toast that isn't about an undo entry (an error) still shows.
    s = reduce(s, { type: "toast", data: { toast: { id: "t3", message: "Nothing to play", actionLabel: undefined, actionCommand: undefined, durationMs: 5000, undoEntryId: undefined } } });
    expect(s.toasts.at(-1)?.message).toBe("Nothing to play");
  });

  it("keeps announcing fresh undo entries once the core caps the history it sends", () => {
    const entry = (id: string) => ({ id, label: `Mutation ${id}`, deviceId: "me", at: 1, note: undefined, replacesQueue: true });
    const cap = 50;
    let s = initialCoreState;
    let history: ReturnType<typeof entry>[] = [];
    for (let i = 1; i <= cap + 10; i++) {
      history = [entry(`u${i}`), ...history].slice(0, cap);
      s = reduce(s, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: history[0]!.label, canRedo: false, redoLabel: undefined, history } } });
      expect(s.toasts.at(-1)?.message, `mutation ${i}`).toBe(`Mutation u${i}`);
      // Re-sent unchanged (another window attaching): no second toast.
      const before = s.toasts.length;
      s = reduce(s, { type: "undoChanged", data: { state: { canUndo: true, undoLabel: history[0]!.label, canRedo: false, redoLabel: undefined, history } } });
      expect(s.toasts.length).toBe(before);
    }
  });

  it("applies a `snapshot` event (RequestSnapshot answer) like Started", () => {
    const e = { type: "snapshot", data: { snapshot: { ...snapshot, transport: { ...snapshot.transport, volume: 0.25 } } } } as unknown as Event;
    const s = reduce(initialCoreState, e);
    expect(s.ready).toBe(true);
    expect(s.transport.volume).toBe(0.25);
  });

  it("shows a toast saying the same thing as one already up once, as the newest", () => {
    const toast = (id: string, message: string, kind?: "error"): Event => ({ type: "toast", data: { toast: { id, message, actionLabel: undefined, actionCommand: undefined, durationMs: 5000, kind } } });
    let s = reduce(initialCoreState, toast("a", "Add a server first"));
    s = reduce(s, toast("b", "Copied"));
    s = reduce(s, toast("c", "Add a server first"));
    expect(s.toasts.map((t) => t.id)).toEqual(["b", "c"]);
    // The same words as an error are a different toast.
    s = reduce(s, toast("d", "Copied", "error"));
    expect(s.toasts.map((t) => t.id)).toEqual(["b", "c", "d"]);
  });

  it("keeps two toasts with the same words when they carry actions (each Undo is its own)", () => {
    const removed = (id: string, entry: string): Event => ({ type: "toast", data: { toast: { id, message: "Removed 1 song from the stash", actionLabel: "Undo", actionCommand: JSON.stringify({ type: "stashRestore", data: { entry_ids: [entry] } }), durationMs: 5000 } } });
    let s = reduce(initialCoreState, removed("a", "e1"));
    s = reduce(s, removed("b", "e2"));
    expect(s.toasts.map((t) => t.id)).toEqual(["a", "b"]);
  });

  it("keeps at most four toasts and can dismiss one", () => {
    let s = initialCoreState;
    for (let i = 0; i < 6; i++) {
      const e: Event = { type: "toast", data: { toast: { id: `t${i}`, message: `m${i}`, actionLabel: undefined, actionCommand: undefined, durationMs: 1000 } } };
      s = reduce(s, e);
    }
    expect(s.toasts.map((t) => t.id)).toEqual(["t2", "t3", "t4", "t5"]);
    s = dismissToast(s, "t3");
    expect(s.toasts.map((t) => t.id)).toEqual(["t2", "t4", "t5"]);
  });

  it("nowPlaying follows QueueChanged and NowPlayingChanged", () => {
    const entry = { item: { key: "k", track: { source: "s", id: "t" }, source: { type: "inserted" as const }, unavailable: false }, track: { id: "t", serverId: "s", title: "T", durationMs: 1, rating: 0, loved: false, offline: "none" as const } };
    let s = reduce(initialCoreState, { type: "queueChanged", data: { queue: { ...snapshot.queue, current: entry } } });
    expect(s.nowPlaying?.track.id).toBe("t");
    s = reduce(s, { type: "nowPlayingChanged", data: { entry: undefined } });
    expect(s.nowPlaying).toBeUndefined();
  });
});
