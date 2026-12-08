// The playlist editing dialogs: edit details, cover, move to folder and sort (the registry's
// ui-handled editPlaylist, changePlaylistCover, moveToFolder and sortPlaylist), and the folder
// tiles' menu (rename, ungroup, new playlist here).
import { useMemo, useState } from "react";
import { PlaylistSortValues, type Playlist, type PlaylistSort } from "@core/api";
import { t, type StringId } from "@shared/strings";
import { decodeFolder, encodeFolder, folderLabel, folderOf, folderTree, samePath, segments, type PlaylistFolder } from "@shared/playlist-folders";
import { useApp, type MenuItem } from "../store/app";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { renamedPlaylist, usePlaylistNamer } from "../lib/playlist-names";
import { executeAction } from "../store/actions";
import { Artwork } from "./Artwork";
import { Select, Switch } from "./controls";

/** Edit details: the name (its folder kept), the description and whether it's public. */
export function EditPlaylistDialog({ playlistId }: { playlistId: string }) {
  const { data: p } = useQuery(() => ({ type: "playlist", data: { id: playlistId } }), "playlistDetail", [playlistId], { static: true });
  return p ? <EditPlaylistForm p={p} /> : <h2 className="dialog-title" id="dialog-title">{t("dialog.editPlaylist")}</h2>;
}

function EditPlaylistForm({ p }: { p: Playlist }) {
  const close = useApp((s) => s.closeDialog);
  const names = usePlaylistNamer();
  const [name, setName] = useState(() => names.name(p.name));
  const [comment, setComment] = useState(p.comment ?? "");
  const [isPublic, setPublic] = useState(p.public);
  const folder = names.folder(p.name);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const leaf = name.trim();
    if (!leaf) return;
    // Unchanged, the raw name goes back as it was (escapes and spacing kept).
    const full = leaf === names.name(p.name) ? p.name : renamedPlaylist(p.name, leaf, names.folders);
    bridge().dispatch({ type: "renamePlaylist", data: { playlist_id: p.id, name: full, comment: comment.trim(), public: isPublic } });
    close();
  };
  return (
    <form onSubmit={submit}>
      <h2 className="dialog-title" id="dialog-title">{t("dialog.editPlaylist")}</h2>
      {folder ? <p className="dialog-body" data-testid="edit-playlist-folder">{t("dialog.playlistFolder")}: {folder}</p> : null}
      <label>
        {t("dialog.playlistName")}
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} data-testid="edit-playlist-name" />
      </label>
      <label>
        {t("dialog.playlistDescription")}
        <textarea className="textarea dialog-textarea" rows={3} value={comment} onChange={(e) => setComment(e.target.value)} data-testid="edit-playlist-comment" />
      </label>
      <div className="share-option">
        <span className="grow">
          <span id="edit-playlist-public">{t("dialog.playlistPublic")}</span>
          <span className="muted small share-hint">{t("dialog.playlistPublicDesc")}</span>
        </span>
        <Switch checked={isPublic} onChange={setPublic} aria-labelledby="edit-playlist-public" data-testid="edit-playlist-public" />
      </div>
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" disabled={!name.trim()} data-testid="edit-playlist-save">{t("dialog.save")}</button>
      </div>
    </form>
  );
}

/** Choose an image file for the cover (main's open dialog), or go back to the server's own. */
export function PlaylistCoverDialog({ playlistId }: { playlistId: string }) {
  const close = useApp((s) => s.closeDialog);
  const { data: p } = useQuery(() => ({ type: "playlist", data: { id: playlistId } }), "playlistDetail", [playlistId]);
  const choose = async () => {
    const b = bridge();
    const path = await b.dialog.openImage({ title: t("dialog.playlistCover"), filters: [{ name: t("dialog.coverFilter"), extensions: ["jpg", "jpeg", "png", "gif", "webp"] }] });
    if (!path) return;
    b.dispatch({ type: "setPlaylistCover", data: { playlist_id: playlistId, path } });
    close();
  };
  const remove = () => {
    bridge().dispatch({ type: "setPlaylistCover", data: { playlist_id: playlistId } });
    close();
  };
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{t("dialog.playlistCover")}</h2>
      <div className="playlist-cover-preview"><Artwork id={p?.coverArt} size={160} /></div>
      <p className="dialog-body">{t("dialog.playlistCoverDesc")}</p>
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="button" className="btn" onClick={remove} data-testid="cover-remove">{t("dialog.removeCover")}</button>
        <button type="button" className="btn primary" onClick={() => void choose()} data-autofocus data-testid="cover-choose">{t("dialog.chooseCover")}</button>
      </div>
    </>
  );
}

/** The Select's values: the top level, a new folder, or an existing folder by its index. */
const TOP_LEVEL = "top";
const NEW_FOLDER = "new";

/** Every folder in [root], depth first, by name. */
function allFolders<P>(root: PlaylistFolder<P>): string[][] {
  const out: string[][] = [];
  const walk = (f: PlaylistFolder<P>) => f.folders.forEach((c) => { out.push(c.path); walk(c); });
  walk(root);
  return out;
}

/** Move playlists into a folder: an existing one, the top level, or a new path (`Rock/2000s`). */
export function MoveToFolderDialog({ playlistIds }: { playlistIds: string[] }) {
  const close = useApp((s) => s.closeDialog);
  const { data } = useQuery(() => ({ type: "playlists", data: { server_id: "" } }), "playlists", []);
  const folders = useMemo(() => allFolders(folderTree(data ?? [], true)), [data]);
  const moving = useMemo(() => (data ?? []).filter((p) => playlistIds.includes(p.id)), [data, playlistIds]);
  const [choice, setChoice] = useState<string | undefined>(undefined);
  const [newPath, setNewPath] = useState("");
  // Where they are now, when they're all in one folder; else the top level.
  const here = moving.length && moving.every((p) => samePath(folderOf(p.name, true), folderOf(moving[0]!.name, true))) ? folderOf(moving[0]!.name, true) : [];
  // Options are keyed by the folder's path, not its place in the list: a sync
  // can add or rename folders while the dialog is open.
  const value = choice ?? (here.length && folders.some((f) => samePath(f, here)) ? encodeFolder(here) : TOP_LEVEL);
  const target = value === NEW_FOLDER ? (newPath.trim() ? segments(newPath.trim()) : undefined) : value === TOP_LEVEL ? [] : decodeFolder(value);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!target) return;
    bridge().dispatch({ type: "movePlaylistsToFolder", data: { playlist_ids: playlistIds, folder: target } });
    close();
  };
  const title = moving.length === 1 ? `${t("dialog.moveToFolder")}: ${segments(moving[0]!.name).at(-1)}` : playlistIds.length > 1 ? `${t("dialog.moveToFolder")}: ${t("dialog.moveToFolderCount", { n: playlistIds.length })}` : t("dialog.moveToFolder");
  return (
    <form onSubmit={submit}>
      <h2 className="dialog-title" id="dialog-title">{title}</h2>
      <label>
        {t("dialog.playlistFolder")}
        <Select value={value} onChange={(e) => setChoice(e.target.value)} aria-label={t("dialog.playlistFolder")} data-testid="move-folder-select">
          <option value={TOP_LEVEL}>{t("dialog.topLevel")}</option>
          {folders.map((f) => <option key={encodeFolder(f)} value={encodeFolder(f)}>{folderLabel(f)}</option>)}
          <option value={NEW_FOLDER}>{t("dialog.newFolder")}</option>
        </Select>
      </label>
      {value === NEW_FOLDER ? (
        <label>
          {t("dialog.newFolderPath")}
          <input className="input" value={newPath} onChange={(e) => setNewPath(e.target.value)} autoFocus data-testid="move-folder-new" />
        </label>
      ) : null}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" disabled={!target} data-testid="move-folder-ok">{t("dialog.move")}</button>
      </div>
    </form>
  );
}

/** Sort a playlist's songs once, by one of the core's PlaylistSort keys. */
export function SortPlaylistDialog({ playlistId }: { playlistId: string }) {
  const close = useApp((s) => s.closeDialog);
  const [by, setBy] = useState<PlaylistSort>("title");
  const [descending, setDescending] = useState(false);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    bridge().dispatch({ type: "sortPlaylist", data: { playlist_id: playlistId, by, descending: by === "shuffle" ? false : descending } });
    close();
  };
  return (
    <form onSubmit={submit}>
      <h2 className="dialog-title" id="dialog-title">{t("dialog.sortPlaylist")}</h2>
      <p className="dialog-body">{t("dialog.sortOnce")}</p>
      <label>
        {t("dialog.sortBy")}
        <Select value={by} onChange={(e) => setBy(e.target.value as PlaylistSort)} aria-label={t("dialog.sortBy")} data-testid="sort-playlist-by">
          {PlaylistSortValues.map((k) => <option key={k} value={k}>{t(`playlistSort.${k}` as StringId)}</option>)}
        </Select>
      </label>
      {by === "shuffle" ? null : (
        <label>
          {t("dialog.sortOrder")}
          <Select value={descending ? "desc" : "asc"} onChange={(e) => setDescending(e.target.value === "desc")} aria-label={t("dialog.sortOrder")} data-testid="sort-playlist-order">
            <option value="asc">{t("dialog.ascending")}</option>
            <option value="desc">{t("dialog.descending")}</option>
          </Select>
        </label>
      )}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" data-testid="sort-playlist-ok">{t("dialog.sort")}</button>
      </div>
    </form>
  );
}

/**
 * New folder, inside [path] (the top level when empty): it asks for the folder's name and the name of
 * a first playlist to put in it, since a folder is only there while it holds a playlist.
 */
export function openNewFolder(path: readonly string[]): void {
  const app = useApp.getState();
  if (!app.account) return;
  app.openDialog({ kind: "newPlaylist", tracks: [], folder: path.length ? [...path] : undefined, newFolder: true });
}

/** A folder tile's menu: rename it, ungroup it (its contents move up a level), or make a playlist in it. */
/** Whether any playlist in `folder`, all the way down, is the user's own (only those move). */
export function folderHasOwn(folder: PlaylistFolder<{ isMine: boolean }>): boolean {
  return folder.playlists.some((p) => p.isMine) || folder.folders.some(folderHasOwn);
}

export function folderMenuItems(path: string[], editable = true): MenuItem[] {
  const app = useApp.getState();
  const name = path.at(-1) ?? "";
  return [
    { id: "newPlaylistHere", label: t("playlists.newPlaylistHere"), icon: "plus", enabled: true, run: () => void executeAction("newPlaylist", undefined, { folder: path }) },
    { id: "newFolderHere", label: t("playlists.newFolder"), icon: "folder", enabled: true, run: () => openNewFolder(path) },
    {
      id: "renameFolder", label: t("playlists.renameFolder"), icon: "edit", enabled: editable,
      run: () => app.openDialog({ kind: "prompt", title: t("dialog.renameFolder"), label: t("dialog.folderName"), initial: name, confirmLabel: t("dialog.save"), onConfirm: (v) => {
        // One folder level: a slash is part of its name.
        if (v !== name) bridge().dispatch({ type: "renamePlaylistFolder", data: { folder: path, name: v } });
      } }),
    },
    { id: "ungroupFolder", label: t("playlists.ungroupFolder"), icon: "folderMove", enabled: editable, run: () => bridge().dispatch({ type: "ungroupPlaylistFolder", data: { folder: path } }) },
  ];
}
