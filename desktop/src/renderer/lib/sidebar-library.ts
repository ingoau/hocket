// The sidebar's "Your library" list: the pins first, then every playlist, plus the albums and
// artists played lately (as a queue's context or through their songs), newest first by default.
// With playlist folders on, the playlists sit in a tree of folders (sidebarRows). The chips narrow it
// to one kind and the inline field filters it by name (flat, each playlist naming its folders). Pure,
// so the rules are tested apart from the component (components/SidebarLibrary.tsx).
import type { PlayHistoryEntry, Playlist, QueueContext, SavedQueue } from "@core/api";
import { encodeFolder } from "@shared/playlist-folders";
import type { PlaylistNamer } from "./playlist-names";

export type LibraryKind = "playlist" | "album" | "artist";
export const LIBRARY_KINDS: readonly LibraryKind[] = ["playlist", "album", "artist"];

export type LibrarySort = "recents" | "added" | "alpha";
export const LIBRARY_SORTS: readonly LibrarySort[] = ["recents", "added", "alpha"];

export interface LibraryEntry {
  kind: LibraryKind;
  id: string;
  title: string;
  /** The playlist's owner or the album's artist (artists have none). */
  owner?: string;
  /** The folders a playlist is in, as text (`Rock › 90s`), with playlist folders on. */
  folder?: string;
  /** The same folders as a path, outermost first (playlists, with folders on). */
  path?: string[];
  coverArt?: string;
  /** When it was last played (a queue from it, or one of its songs). */
  playedAt?: number;
  /** When it came into the library, where known (playlists). */
  addedAt?: number;
}

/** How many albums and artists the history adds at most: the list is about what's current. */
export const RECENT_ALBUMS = 24;
export const RECENT_ARTISTS = 12;

export const entryKey = (e: { kind: string; id: string }): string => `${e.kind}:${e.id}`;

/** What is playing now, as the list counts it: the queue's context and when it started. */
export interface CurrentContext {
  kind: QueueContext["kind"];
  label: string;
  coverArt?: string;
  at: number;
}

/**
 * The list before filtering: playlists, then what the play history, the saved queues and the queue
 * playing now add, one entry per item with the latest play it has. Names come from the library
 * (playlists, the songs' album and artist) before a queue's label, which can be anything. A playlist
 * is called what [names] calls it (lib/playlist-names.ts), with the folders it is in alongside.
 */
export function collectLibrary(playlists: readonly Playlist[], queues: readonly SavedQueue[], history: readonly PlayHistoryEntry[], current?: CurrentContext, names?: Pick<PlaylistNamer, "name" | "folder"> & Partial<Pick<PlaylistNamer, "path">>): LibraryEntry[] {
  const out = new Map<string, LibraryEntry>();
  const seen = (e: LibraryEntry) => {
    const key = entryKey(e);
    const had = out.get(key);
    if (!had) {
      out.set(key, e);
      return;
    }
    // Keep the richer fields, and the latest play.
    out.set(key, {
      ...had,
      title: had.title || e.title,
      owner: had.owner ?? e.owner,
      coverArt: had.coverArt ?? e.coverArt,
      playedAt: Math.max(had.playedAt ?? 0, e.playedAt ?? 0) || undefined,
    });
  };
  for (const p of playlists) seen({ kind: "playlist", id: p.id, title: names ? names.name(p.name) : p.name, folder: names?.folder(p.name) || undefined, path: names?.path?.(p.name).length ? names.path(p.name) : undefined, owner: p.owner, coverArt: p.coverArt, addedAt: p.created ?? p.changed });
  let albums = 0;
  let artists = 0;
  for (const h of history) {
    const tr = h.track;
    if (tr.albumId && (out.has(`album:${tr.albumId}`) || albums < RECENT_ALBUMS)) {
      if (!out.has(`album:${tr.albumId}`)) albums++;
      seen({ kind: "album", id: tr.albumId, title: tr.album ?? "", owner: tr.artist, coverArt: tr.coverArt, playedAt: h.playedAt });
    }
    const artistId = tr.artistId ?? tr.artists?.[0]?.id;
    const artistName = tr.artists?.[0]?.name ?? tr.artist;
    if (artistId && artistName && (out.has(`artist:${artistId}`) || artists < RECENT_ARTISTS)) {
      if (!out.has(`artist:${artistId}`)) artists++;
      seen({ kind: "artist", id: artistId, title: artistName, playedAt: h.playedAt });
    }
  }
  const fromQueue = (k: QueueContext["kind"], label: string, coverArt: string | undefined, at: number) => {
    if (k.type !== "album" && k.type !== "artist" && k.type !== "playlist") return;
    // A queue from a playlist the library no longer has (deleted, another server) isn't listed.
    if (k.type === "playlist" && !out.has(`playlist:${k.data.id}`)) return;
    seen({ kind: k.type, id: k.data.id, title: label, coverArt: k.type === "artist" ? undefined : coverArt, playedAt: at });
  };
  for (const q of queues) fromQueue(q.context.kind, q.context.label || q.label, q.coverArt, q.lastInteractedAt);
  if (current) fromQueue(current.kind, current.label, current.coverArt, current.at);
  // Nothing without a name: an unnamed album from a song with no album tag.
  return [...out.values()].filter((e) => e.title.trim() !== "");
}

export interface LibraryView {
  kind?: LibraryKind;
  sort: LibrarySort;
  /** The inline filter's text. */
  query?: string;
}

/** What the list shows: without [pinned] keys (kind:id), of one kind, matching the filter, sorted. */
export function viewLibrary(entries: readonly LibraryEntry[], pinned: ReadonlySet<string>, view: LibraryView): LibraryEntry[] {
  const q = view.query?.trim().toLocaleLowerCase() ?? "";
  const list = entries.filter((e) => !pinned.has(entryKey(e)) && (!view.kind || e.kind === view.kind) && (!q || e.title.toLocaleLowerCase().includes(q) || (e.owner ?? "").toLocaleLowerCase().includes(q) || (e.folder ?? "").toLocaleLowerCase().includes(q)));
  const byTitle = (a: LibraryEntry, b: LibraryEntry) => a.title.localeCompare(b.title, undefined, { sensitivity: "base" }) || entryKey(a).localeCompare(entryKey(b));
  // Recents: the last play, else when it was added (a playlist never played sits by its date).
  const recent = (e: LibraryEntry) => e.playedAt ?? e.addedAt ?? 0;
  switch (view.sort) {
    case "alpha": return list.sort(byTitle);
    // Recently added: what has a date (playlists) newest first, then what the library gives none
    // (albums and artists met through plays) by their last play.
    case "added": return list.sort((a, b) => Number(a.addedAt === undefined) - Number(b.addedAt === undefined) || (b.addedAt ?? 0) - (a.addedAt ?? 0) || recent(b) - recent(a) || byTitle(a, b));
    default: return list.sort((a, b) => recent(b) - recent(a) || byTitle(a, b));
  }
}

/** A pin as Your library lists it (lib/use-pins.ts ResolvedPin, or a test's stand-in). */
export interface PinLike {
  kind: string;
  id: string;
  title: string;
}

/** A row of Your library: a pin, a library item, or a playlist folder. [level] is its depth in the tree (1 at the top). */
export type SidebarRow =
  | { type: "pin"; key: string; pin: number; level: 1 }
  | { type: "entry"; key: string; entry: LibraryEntry; level: number; parent?: string }
  | { type: "folder"; key: string; name: string; path: string[]; count: number; level: number; open: boolean; parent?: string };

/** A folder row's key: never an item's (`kind:id`). */
export const folderKey = (path: readonly string[]): string => `folder:${encodeFolder(path)}`;

export interface TreeOptions {
  /** Whether playlist folders are on: off, every playlist is a row of its own. */
  folders: boolean;
  /** The folders that are open (folderKey). */
  open: ReadonlySet<string>;
  /** The rail: folders show but never open in place. */
  rail?: boolean;
}

interface FolderNode {
  name: string;
  path: string[];
  count: number;
  folders: Map<string, FolderNode>;
  items: (LibraryEntry | FolderNode)[];
}

const isFolder = (x: LibraryEntry | FolderNode): x is FolderNode => "items" in x;

/**
 * What Your library shows, row by row: the [pins] (in pin order, of the chosen kind and matching the
 * filter), then the rest (without the [pinned] keys) as viewLibrary sorts them. With folders on and
 * no filter typed, a playlist in a folder sits in it: a folder takes the place of its first item in
 * that order (by recent activity, its most recently active playlist), and by name folders come
 * first. An open folder's rows follow it, a level deeper. With a filter typed the list is flat (each
 * playlist names its folders).
 */
export function sidebarRows(entries: readonly LibraryEntry[], pins: readonly PinLike[], pinned: ReadonlySet<string>, view: LibraryView, opts: TreeOptions): SidebarRow[] {
  const q = view.query?.trim().toLocaleLowerCase() ?? "";
  const folderText = new Map(entries.map((e) => [entryKey(e), e.folder ?? ""]));
  const rows: SidebarRow[] = [];
  pins.forEach((p, i) => {
    if (view.kind && p.kind !== view.kind) return;
    if (q && !p.title.toLocaleLowerCase().includes(q) && !(folderText.get(entryKey(p)) ?? "").toLocaleLowerCase().includes(q)) return;
    rows.push({ type: "pin", key: `pin:${entryKey(p)}`, pin: i, level: 1 });
  });
  const list = viewLibrary(entries, pinned, view);
  if (q || !opts.folders) {
    for (const e of list) rows.push({ type: "entry", key: entryKey(e), entry: e, level: 1 });
    return rows;
  }
  const root: FolderNode = { name: "", path: [], count: 0, folders: new Map(), items: [] };
  for (const e of list) {
    let at = root;
    for (const seg of e.kind === "playlist" ? (e.path ?? []) : []) {
      let next = at.folders.get(seg);
      if (!next) {
        next = { name: seg, path: [...at.path, seg], count: 0, folders: new Map(), items: [] };
        at.folders.set(seg, next);
        at.items.push(next);
      }
      at = next;
      at.count++;
    }
    at.items.push(e);
  }
  const byName = (a: FolderNode, b: FolderNode) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  const walk = (node: FolderNode, level: number, parent: string | undefined) => {
    const items = view.sort === "alpha" ? [...[...node.folders.values()].sort(byName), ...node.items.filter((x) => !isFolder(x))] : node.items;
    for (const it of items) {
      if (!isFolder(it)) {
        rows.push({ type: "entry", key: entryKey(it), entry: it, level, parent });
        continue;
      }
      const key = folderKey(it.path);
      const open = !opts.rail && opts.open.has(key);
      rows.push({ type: "folder", key, name: it.name, path: it.path, count: it.count, level, open, parent });
      if (open) walk(it, level + 1, key);
    }
  };
  walk(root, 1, undefined);
  return rows;
}

/** A stored view (from local storage), with anything unknown dropped. */
export function parseLibraryView(raw: unknown): LibraryView {
  const v = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const kind = LIBRARY_KINDS.includes(v.kind as LibraryKind) ? (v.kind as LibraryKind) : undefined;
  const sort = LIBRARY_SORTS.includes(v.sort as LibrarySort) ? (v.sort as LibrarySort) : "recents";
  return { kind, sort };
}
