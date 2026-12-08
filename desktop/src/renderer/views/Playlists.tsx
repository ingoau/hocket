import { useMemo, useState } from "react";
import type { Playlist } from "@core/api";
import { t } from "@shared/strings";
import { encodeFolder, findFolder, folderTree, type PlaylistFolder } from "@shared/playlist-folders";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { AlbumGrid, type GridItem } from "../components/AlbumGrid";
import { openItemsMenu } from "../components/ContextMenu";
import { folderHasOwn, folderMenuItems, openNewFolder } from "../components/PlaylistDialogs";
import { usePinnedIds } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { executeAction } from "../store/actions";
import { Icon } from "../components/Icon";
import { loadListSort, saveListSort, sortPlaylists, type ListSort } from "../lib/list-sort";
import { usePlaylistNamer } from "../lib/playlist-names";

/** A folder tile's id: never a playlist's. */
const FOLDER_ID = "folder:";

/**
 * Playlists, sorted here (the core hands them over whole), the pinned ones first. With playlist
 * folders on, [folder] (its path, shared/playlist-folders.ts) is the folder shown: its subfolders
 * first, then its playlists, under a trail back up (`Playlists › Rock › 90s`).
 */
export function Playlists({ folder = [] }: { folder?: string[] }) {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const names = usePlaylistNamer();
  const pinned = usePinnedIds("playlist");
  const [order, setOrder] = useState<ListSort>(() => loadListSort("playlists"));
  const { data, error } = useQuery(() => ({ type: "playlists", data: { server_id: "" } }), "playlists", []);
  const sorted = useMemo(() => {
    const list = sortPlaylists(data ?? [], order.sort, order.descending, names.name);
    // Pinned first, each part in the chosen order.
    return [...list.filter((p) => pinned.has(p.id)), ...list.filter((p) => !pinned.has(p.id))];
  }, [data, order, names, pinned]);
  const tree = useMemo(() => folderTree(sorted, names.folders), [sorted, names]);
  // A folder that is gone (its playlists renamed or deleted, folders turned off) shows the top level.
  const here = findFolder(tree, folder) ?? tree;
  const top = here === tree;
  const items: GridItem[] = [
    ...here.folders.map((f): GridItem => ({ id: FOLDER_ID + encodeFolder(f.path), title: f.name, subtitle: folderCount(f), folder: true })),
    ...here.playlists.map((p): GridItem => ({ id: p.id, title: names.name(p.name), subtitle: playlistLine(p), coverArt: p.coverArt, badge: p.offline === "downloaded" ? "download" : pinned.has(p.id) ? "pin" : undefined })),
  ];
  const byId = new Map(here.folders.map((f) => [FOLDER_ID + encodeFolder(f.path), f]));
  const open = (it: GridItem) => {
    const f = byId.get(it.id);
    navigate(f ? { view: "playlists", param: encodeFolder(f.path) } : { view: "playlist", id: it.id });
  };
  const folderMenu = (e: React.MouseEvent<HTMLElement>, it: GridItem) => {
    const f = byId.get(it.id);
    if (f) openItemsMenu(e, folderMenuItems(f.path, folderHasOwn(f)));
    else e.preventDefault();
  };
  const play = (id: string, label: string) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "playlist", data: { id } }, label, sort: "default", tracks: [] }, shuffle: false, saveOutgoing: true } } });
  const title = top ? t("playlists.title") : here.name;
  return (
    <div className="view" data-testid="view-playlists">
      {top ? null : (
        <nav className="breadcrumb" aria-label={t("playlists.breadcrumb")} data-testid="playlists-breadcrumb">
          <ol className="plain-list">
            <li><a href="#" onClick={(e) => { e.preventDefault(); navigate({ view: "playlists" }); }}>{t("playlists.title")}</a></li>
            {here.path.slice(0, -1).map((seg, i) => (
              <li key={i}><Icon name="chevronRight" size={14} /><a href="#" onClick={(e) => { e.preventDefault(); navigate({ view: "playlists", param: encodeFolder(here.path.slice(0, i + 1)) }); }}>{seg}</a></li>
            ))}
            <li aria-current="page"><Icon name="chevronRight" size={14} /><span>{here.name}</span></li>
          </ol>
        </nav>
      )}
      <div className="view-header">
        <h1 className="brand-type" data-testid="playlists-title">{title}</h1>
        <span className="muted count-chip">{here.count}</span>
        <div className="actions">
          <SortMenu list="playlists" value={order} onChange={(v) => { setOrder(v); saveListSort("playlists", v); }} testId="playlists-sort" />
          {names.folders ? <button type="button" className="btn tonal" onClick={() => openNewFolder(here.path)} data-testid="new-folder"><Icon name="folder" size={18} /> {t("playlists.newFolder")}</button> : null}
          <button type="button" className="btn tonal new-playlist" onClick={() => void executeAction("newPlaylist", undefined, { folder: here.path })}><Icon name="plus" size={18} /> {t("playlists.new")}</button>
        </div>
      </div>
      <AlbumGrid items={items} total={items.length} scope="playlists" targetKind="playlists" onOpen={open} onPlay={(it) => play(it.id, it.title)} onFolderMenu={folderMenu} emptyMessage={t("playlists.empty")} loading={data === undefined && !error} testId="playlists-grid" label={title} />
    </div>
  );
}

function playlistLine(p: Playlist): string {
  return `${t("misc.tracks", { count: p.songCount })}${p.isSmart ? ` · ${t("playlists.smart")}` : ""}${!p.isMine && p.owner ? ` · ${t("playlists.owner", { owner: p.owner })}` : ""}`;
}

function folderCount(f: PlaylistFolder<unknown>): string {
  return f.count === 1 ? t("playlists.folderCount.one") : t("playlists.folderCount.other", { count: f.count });
}
