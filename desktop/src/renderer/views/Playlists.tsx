import { useMemo, useState } from "react";
import type { Playlist } from "@core/api";
import { t } from "@shared/strings";
import { encodeFolder, findFolder, folderTree, type PlaylistFolder } from "@shared/playlist-folders";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { AlbumGrid, type GridItem } from "../components/AlbumGrid";
import { openContextMenu, openItemsMenu } from "../components/ContextMenu";
import { folderHasOwn, folderMenuItems } from "../components/PlaylistDialogs";
import { ListGroups, ListHeader, TileRow, usePinnedIds, usePinsOf, type GroupItem } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { executeAction } from "../store/actions";
import { Icon } from "../components/Icon";
import { loadListSort, saveListSort, sortPlaylists, type ListSort } from "../lib/list-sort";
import { recentPlaylists } from "../lib/list-groups";
import { usePlaylistNamer, type PlaylistNamer } from "../lib/playlist-names";

/** A folder tile's id: never a playlist's. */
const FOLDER_ID = "folder:";

/**
 * Playlists: Pinned, the most recently changed, then all of them (the core hands them over whole, so
 * they're sorted here). With playlist folders on, [folder] (its path, shared/playlist-folders.ts) is
 * the folder shown: its subfolders, then its playlists; Pinned and Recent only at the top.
 */
export function Playlists({ folder = [] }: { folder?: string[] }) {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const names = usePlaylistNamer();
  const [order, setOrder] = useState<ListSort>(() => loadListSort("playlists"));
  const { data, error } = useQuery(() => ({ type: "playlists", data: { server_id: "" } }), "playlists", []);
  const sorted = useMemo(() => sortPlaylists(data ?? [], order.sort, order.descending, names.name), [data, order, names]);
  const tree = useMemo(() => folderTree(sorted, names.folders), [sorted, names]);
  // A folder that is gone (its playlists renamed or deleted, folders turned off) shows the top level.
  const here = findFolder(tree, folder) ?? tree;
  const top = here === tree;
  const items: GridItem[] = [
    ...here.folders.map((f): GridItem => ({ id: FOLDER_ID + encodeFolder(f.path), title: f.name, subtitle: folderCount(f), folder: true })),
    ...here.playlists.map((p): GridItem => ({ id: p.id, title: names.name(p.name), subtitle: playlistLine(p), coverArt: p.coverArt, badge: p.offline === "downloaded" ? "download" : undefined })),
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
  const sorter = <SortMenu list="playlists" value={order} onChange={(v) => { setOrder(v); saveListSort("playlists", v); }} testId="playlists-sort" />;
  return (
    <div className="view" data-testid="view-playlists">
      <div className="view-header">
        <h1 className="brand-type" data-testid="playlists-title">{top ? t("playlists.title") : here.name}</h1>
        <span className="muted count-chip">{here.count}</span>
        <div className="actions">
          {top ? null : sorter}
          <button type="button" className="btn tonal new-playlist" onClick={() => void executeAction("newPlaylist", undefined, { folder: here.path })}><Icon name="plus" size={18} /> {t("playlists.new")}</button>
        </div>
      </div>
      <AlbumGrid items={items} total={items.length} scope="playlists" targetKind="playlists" onOpen={open} onPlay={(it) => play(it.id, it.title)} onFolderMenu={folderMenu} emptyMessage={t("playlists.empty")} loading={data === undefined && !error} testId="playlists-grid" label={top ? t("playlists.title") : here.name}
        header={top ? <><PlaylistGroups playlists={data ?? []} play={play} names={names} /><ListHeader id="playlists-all" title={t("playlists.all")} actions={sorter} className="list-all" /></> : undefined} />
    </div>
  );
}

/** Fewer than the other lists' Recent: playlists are few, and the whole list is right below. */
const RECENT_PLAYLISTS = 4;

function playlistLine(p: Playlist): string {
  return `${t("misc.tracks", { count: p.songCount })}${p.isSmart ? ` · ${t("playlists.smart")}` : ""}${!p.isMine && p.owner ? ` · ${t("playlists.owner", { owner: p.owner })}` : ""}`;
}

function folderCount(f: PlaylistFolder<unknown>): string {
  return f.count === 1 ? t("playlists.folderCount.one") : t("playlists.folderCount.other", { count: f.count });
}

/** Pinned and Recent: playlists from any folder, so each names the folders it is in. */
function PlaylistGroups({ playlists, play, names }: { playlists: Playlist[]; play: (id: string, label: string) => void; names: PlaylistNamer }) {
  const navigate = useApp((s) => s.navigate);
  const pins = usePinsOf("playlist");
  const pinnedIds = usePinnedIds("playlist");
  const byId = useMemo(() => new Map(playlists.map((p) => [p.id, p])), [playlists]);
  const recent = useMemo(() => recentPlaylists(playlists, pinnedIds, RECENT_PLAYLISTS), [playlists, pinnedIds]);
  const item = (id: string, title: string, subtitle: string | undefined, coverArt: string | undefined): GroupItem => ({
    key: id, title, subtitle, coverArt,
    open: () => navigate({ view: "playlist", id }),
    play: () => play(id, title),
    menu: (e) => void openContextMenu(e, { type: "playlists", data: { ids: [id] } }),
    dragTarget: { type: "playlists", data: { ids: [id] } },
  });
  const of = (p: Playlist) => item(p.id, names.name(p.name), names.sub(p.name, playlistLine(p)), p.coverArt);
  const pinned = pins.map((rp) => {
    const p = byId.get(rp.pin.id);
    return p ? of(p) : item(rp.pin.id, rp.title, rp.subtitle, rp.coverArt);
  });
  return <ListGroups list="playlists" pinned={pinned} recent={recent.map(of)} render={(list, label, testId) => <TileRow items={list} label={label} testId={testId} />} />;
}
