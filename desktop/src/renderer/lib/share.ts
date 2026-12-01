// What Share offers, and doing it: Navidrome public links (createShare, one per item), a Squigly page the
// core finds on Deezer, or the audio file itself. Open in Genius is a row of the menu, not of Share. The file never
// comes back to the page as a path.
import type { ActionTarget, ShareLink } from "@core/api";
import { t } from "@shared/strings";
import { bridge } from "../core/bridge";
import { showToast, withBusyToast } from "./ui-toast";
import type { MenuFacts } from "./menu-model";
import { useApp } from "../store/app";

export interface ShareChoices {
  navidrome: boolean;
  songLink: boolean;
  file: boolean;
}

const NONE: ShareChoices = { navidrome: false, songLink: false, file: false };

/** Which of these a target can offer. One song has all three. Squigly gets no artist pages from us. */
export function shareChoices(facts: { kind?: MenuFacts["kind"]; count: number } | undefined): ShareChoices {
  if (!facts || facts.count < 1) return NONE;
  const one = facts.count === 1;
  switch (facts.kind) {
    case "song":
      return { navidrome: true, songLink: one, file: one };
    case "album":
      return { navidrome: true, songLink: one, file: false };
    case "artist":
    case "playlist":
      return { navidrome: true, songLink: false, file: false };
    default:
      return NONE;
  }
}

/** How shared links are put together: the synced `share.separator` and `share.labels`. */
export interface ShareFormat {
  separator: "newline" | "space";
  labels: boolean;
}

/** The links that were made, joined as `format` says: `Label: link` with labels on (a link the
 * library can't name stays bare), one per line or all on one line. */
export function formatShareLinks(links: readonly ShareLink[], format: ShareFormat): string {
  return links
    .filter((l): l is ShareLink & { url: string } => !!l.url)
    .map((l) => (format.labels && l.label.trim() ? `${l.label.trim()}: ${l.url}` : l.url))
    .join(format.separator === "space" ? " " : "\n");
}

/** The synced share format, read from settings values (JSON already parsed). */
export function shareFormatOf(separator: unknown, labels: unknown): ShareFormat {
  return { separator: separator === "space" ? "space" : "newline", labels: labels === true };
}

/** Genius search for `"title" "artist"`. Undefined when there is no title. */
export function geniusSearch(title: string, artist?: string): string | undefined {
  const song = title.trim();
  if (!song) return undefined;
  const who = artist?.trim();
  const q = who ? `"${song}" "${who}"` : `"${song}"`;
  return `https://genius.com/search?q=${encodeURIComponent(q)}`;
}

/** How many items a target names. */
function targetCount(target: ActionTarget): number {
  switch (target.type) {
    case "tracks": return target.data.tracks.length;
    case "queueItems": return target.data.keys.length;
    case "albums":
    case "artists":
    case "playlists": return target.data.ids.length;
    default: return 0;
  }
}

/** What `shareLinks` makes links for: the target, or the menu's songs when the target names none (the player's menu). */
export function shareTarget(target: ActionTarget, facts: MenuFacts): ActionTarget {
  if (target.type === "none" && facts.kind === "song" && facts.trackRefs?.length) return { type: "tracks", data: { tracks: facts.trackRefs } };
  return target;
}

/** What the core's `songLink` query looks up: one song, or one album. */
export function songLinkIds(target: ActionTarget, facts: MenuFacts): { track_id?: string; album_id?: string } | undefined {
  if (facts.kind === "song") {
    const id = facts.trackIds?.[0] ?? (target.type === "tracks" ? target.data.tracks[0]?.id : undefined);
    return id ? { track_id: id } : undefined;
  }
  if (facts.kind === "album" && target.type === "albums" && target.data.ids[0]) return { album_id: target.data.ids[0] };
  return undefined;
}

function copied(url: string | undefined): void {
  if (!url) {
    showToast(t("toast.shareFailed"));
    return;
  }
  bridge().clipboard.writeText(url);
  showToast(t("toast.linkCopied"));
}

/**
 * One Navidrome link per item of `target` (`shareLinks`). One link is copied as it is; several open
 * the share dialog, where they are put together and copied. With `wholeAlbums` (the stash), songs that
 * make up a whole album share as the album.
 */
export async function copyNavidromeShare(target: ActionTarget, opts: { wholeAlbums?: boolean } = {}): Promise<void> {
  const r = await withBusyToast(t(targetCount(target) > 1 ? "toast.gettingLinks" : "toast.gettingLink"), () =>
    bridge().query({ type: "shareLinks", data: { target, whole_albums: opts.wholeAlbums ?? false } }),
  );
  const links = r.type === "shareLinks" ? r.data : [];
  const made = links.filter((l) => l.url);
  // Several asked for: the dialog, which also says which failed. One goes as it is.
  if (links.length <= 1 || made.length === 0) {
    copied(made[0]?.url ?? undefined);
    return;
  }
  useApp.getState().openDialog({ kind: "shareLinks", links });
}

/** Squigly takes another service's link, not a search: the core finds the song on Deezer first. */
export async function copySongLink(target: ActionTarget, facts: MenuFacts): Promise<void> {
  const ids = songLinkIds(target, facts);
  if (!ids) {
    copied(undefined);
    return;
  }
  const r = await withBusyToast(t("toast.gettingLink"), () => bridge().query({ type: "songLink", data: ids }));
  copied(r.type === "songLink" ? r.data : undefined);
}

/** Open Genius's search for this one song: `"title" "artist"`. */
export async function openGenius(facts: MenuFacts): Promise<void> {
  const id = facts.trackIds?.[0];
  let title = facts.header?.title?.trim() ?? "";
  let artist: string | undefined;
  if (id) {
    const r = await bridge().query({ type: "track", data: { track: facts.trackRefs?.[0] ?? { source: "", id } } });
    const track = r.type === "trackDetail" ? r.data : undefined;
    title = track?.title?.trim() || title;
    artist = track?.artist?.trim() || undefined;
  }
  const url = geniusSearch(title, artist);
  if (!url) {
    showToast(t("toast.shareFailed"));
    return;
  }
  bridge().shell.openExternal(url);
}

/** Hand the track's original file to the system share sheet (or a save dialog, off macOS). */
export async function shareAudioFile(trackId: string | undefined): Promise<void> {
  if (!trackId) {
    showToast(t("toast.shareFailed"));
    return;
  }
  const result = await bridge().shareAudio(trackId);
  if (result === "saved") showToast(t("toast.shareSaved"));
  else if (result === "failed") showToast(t("toast.shareFailed"));
}
