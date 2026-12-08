// What a playlist is called where it is shown, with the playlist folders setting
// (shared/playlist-folders.ts): its last segment when on, its whole name when off. Rename fields and
// what is sent to the server keep the raw name.
import { SK } from "@shared/settings-keys";
import { displayName, folderLabel, folderOf, nameInFolder } from "@shared/playlist-folders";
import { useApp } from "../store/app";
import { settingValue } from "../store/reducer";

export interface PlaylistNamer {
  /** Whether playlist folders are on. */
  folders: boolean;
  /** What to call the playlist named [raw]. */
  name(raw: string): string;
  /** The folders it is in, as text (`Rock › 90s`): "" at the top level, or with folders off. */
  folder(raw: string): string;
  /** The same folders as a path, outermost first: none at the top level, or with folders off. */
  path(raw: string): string[];
  /**
   * A row's secondary text where playlists from different folders are listed together: the folders,
   * then [rest] (`Rock › 90s · 12 songs`).
   */
  sub(raw: string, rest?: string): string;
}

function namer(folders: boolean): PlaylistNamer {
  const folder = (raw: string) => folderLabel(folderOf(raw, folders));
  return {
    folders,
    name: (raw) => displayName(raw, folders),
    folder,
    path: (raw) => folderOf(raw, folders),
    sub: (raw, rest) => [folder(raw), rest].filter(Boolean).join(" · "),
  };
}

const ON = namer(true);
const OFF = namer(false);

/** Whether playlist folders are on in [state]. */
export function playlistFoldersOn(state: Parameters<typeof settingValue>[0]): boolean {
  return settingValue<unknown>(state, SK.libraryPlaylistFolders, false) === true;
}

/** The namer for the current setting; the same object while it holds (safe as a dependency). */
export function usePlaylistNamer(): PlaylistNamer {
  return useApp((s) => playlistFoldersOn(s)) ? ON : OFF;
}

/** [usePlaylistNamer] outside a component (actions, toasts): the setting as it is now. */
export function playlistNamer(): PlaylistNamer {
  return playlistFoldersOn(useApp.getState()) ? ON : OFF;
}

/**
 * The name to send for a playlist renamed to [leaf] from [raw]: with folders on it stays in its
 * folder, and a slash typed in the name is part of the name rather than a new folder (Move to
 * folder moves it).
 */
export function renamedPlaylist(raw: string, leaf: string, folders: boolean): string {
  if (!folders) return leaf;
  return nameInFolder(folderOf(raw, true), leaf.replaceAll("/", "\\/"));
}
