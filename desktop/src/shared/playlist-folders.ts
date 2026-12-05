// Playlist folders: a playlist named `Rock/90s/Grunge` is the playlist `Grunge` in the folder `90s`
// inside the folder `Rock`, when the `library.playlistFolders` setting is on. `\/` is a literal slash
// in a name rather than a separator. Segments are trimmed and empty ones dropped, so `Rock / 90s`
// and `Rock//90s` both mean `Rock` › `90s`; a name with no non-empty segment (`/`) stays whole.
//
// The core's (crates/hocket-core/src/playlist_folders.rs) and Android's (PlaylistFolders.kt) copies
// follow these rules exactly; keep the three in step.

/**
 * Rust's `char::is_whitespace` (Unicode White_Space), which the core trims segments with. Not JS's
 * `trim`: that also strips U+FEFF and keeps U+0085.
 */
const SPACE = "\\t-\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
const EDGE_SPACE = new RegExp(`^[${SPACE}]+|[${SPACE}]+$`, "g");
const trim = (s: string) => s.replace(EDGE_SPACE, "");

/** The path of `name`: its folders, outermost first, then the playlist's own name. Never empty. */
export function segments(name: string): string[] {
  const out: string[] = [];
  let cur = "";
  for (let i = 0; i < name.length; i++) {
    const c = name[i];
    if (c === "\\" && name[i + 1] === "/") {
      cur += "/";
      i++;
    } else if (c === "/") {
      out.push(cur);
      cur = "";
    } else {
      cur += c;
    }
  }
  out.push(cur);
  const kept = out.map(trim).filter((s) => s !== "");
  return kept.length ? kept : [name];
}

/** What to call the playlist `name`: its last segment with folders on, the whole name off. */
export function displayName(name: string, folders: boolean): string {
  return folders ? (segments(name).at(-1) ?? "") : name;
}

/** The folders `name` sits in, outermost first: none at the top level, or with folders off. */
export function folderOf(name: string, folders: boolean): string[] {
  return folders ? segments(name).slice(0, -1) : [];
}

/** Between a folder path's names where it is shown as text (a row's secondary line). */
export const FOLDER_SEPARATOR = " › ";

/** A folder path as text (`Rock › 90s`); "" for none. */
export function folderLabel(path: readonly string[]): string {
  return path.join(FOLDER_SEPARATOR);
}

/** The name that puts a playlist called [name] in the folder [path] (each folder's own slashes escaped). */
export function nameInFolder(path: readonly string[], name: string): string {
  return [...path.map((s) => s.replaceAll("/", "\\/")), name].join("/");
}

/** A folder path as a route param, round-tripping names with slashes in them; "" for the top level. */
export function encodeFolder(path: readonly string[]): string {
  return path.length ? JSON.stringify(path) : "";
}

/** [encodeFolder]'s inverse: the top level for anything that isn't a list of names. */
export function decodeFolder(param: string | undefined): string[] {
  if (!param) return [];
  try {
    const v = JSON.parse(param) as unknown;
    return Array.isArray(v) && v.every((s) => typeof s === "string") ? (v as string[]) : [];
  } catch {
    return [];
  }
}

export function samePath(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((s, i) => s === b[i]);
}

/** A folder and what is in it. The top level is a folder too, with no name and an empty path. */
export interface PlaylistFolder<P> {
  name: string;
  path: string[];
  /** Its subfolders, by name (case-insensitive). */
  folders: PlaylistFolder<P>[];
  /** The playlists directly in it, in the order they were given. */
  playlists: P[];
  /** The playlists in it and in its subfolders, all the way down. */
  count: number;
}

const byFolderName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

/**
 * The folder tree of [playlists] (in the order to list them within each folder): folders with the
 * same path are one. With folders off, everything is at the top level.
 */
export function folderTree<P extends { name: string }>(playlists: readonly P[], folders: boolean): PlaylistFolder<P> {
  const root: PlaylistFolder<P> = { name: "", path: [], folders: [], playlists: [], count: 0 };
  const kids = new Map<PlaylistFolder<P>, Map<string, PlaylistFolder<P>>>();
  for (const p of playlists) {
    let at = root;
    at.count++;
    for (const seg of folderOf(p.name, folders)) {
      let byName = kids.get(at);
      if (!byName) kids.set(at, (byName = new Map()));
      let next = byName.get(seg);
      if (!next) {
        next = { name: seg, path: [...at.path, seg], folders: [], playlists: [], count: 0 };
        byName.set(seg, next);
        at.folders.push(next);
      }
      at = next;
      at.count++;
    }
    at.playlists.push(p);
  }
  for (const f of kids.keys()) f.folders.sort(byFolderName);
  return root;
}

/** The folder at [path] in [tree], or undefined when there's none (renamed away, folders off). */
export function findFolder<P>(tree: PlaylistFolder<P>, path: readonly string[]): PlaylistFolder<P> | undefined {
  let at: PlaylistFolder<P> | undefined = tree;
  for (const seg of path) at = at?.folders.find((f) => f.name === seg);
  return at;
}
