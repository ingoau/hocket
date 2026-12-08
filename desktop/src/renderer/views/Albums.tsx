import { useCallback, useMemo, useState } from "react";
import type { Album, SortOrder } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { ALBUM_DEPS } from "../store/library-changes";
import { bridge } from "../core/bridge";
import { AlbumGrid, type GridItem } from "../components/AlbumGrid";
import { usePinsOf } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { usePagedGrid } from "./paged";
import { loadListSort, saveListSort, type ListSort } from "../lib/list-sort";

/**
 * Albums: the library's (the pinned ones first, then all of them in the chosen order), or one
 * genre's or artist's when given.
 */
export function Albums({ artistId, genre, title }: { artistId?: string; genre?: string; title?: string } = {}) {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const [order, setOrder] = useState<ListSort>(() => loadListSort("albums"));
  const sort = order.sort as SortOrder;
  const desc = order.descending;
  // A genre's or an artist's albums are a plain list; the library's has its pins first (left out of the query) and the wordmark title.
  const library = !artistId && !genre;
  const pins = usePinsOf("album");
  const pinned: GridItem[] = useMemo(() => (library ? pins.map((p) => ({ id: p.pin.id, title: p.title, subtitle: p.subtitle, coverArt: p.coverArt, badge: "pin" })) : []), [library, pins]);
  const pinnedIds = useMemo(() => pinned.map((p) => p.id), [pinned]);
  const fetchPage = useCallback(async (offset: number, limit: number) => {
    const r = await bridge().query({ type: "albums", data: { server_id: "", artist_id: artistId, genre, sort, descending: desc, page: { offset, limit }, exclude: pinnedIds } });
    if (r.type !== "albums") throw new Error("bad result");
    return { items: r.data.items, total: r.data.total };
  }, [artistId, genre, sort, desc, pinnedIds]);
  const { rows, total, loaded, onNeedRange } = usePagedGrid<Album>(fetchPage, [artistId, genre, sort, desc, pinnedIds], ALBUM_DEPS, 120);
  const lead = pinned.length;
  const items: (GridItem | undefined)[] = [...pinned, ...rows.map((a) => (a ? { id: a.id, title: a.name, subtitle: [a.artist, a.year].filter(Boolean).join(" · "), coverArt: a.coverArt, badge: a.offline === "downloaded" ? "download" : undefined } : undefined))];
  const needRange = useCallback((start: number, end: number) => onNeedRange(Math.max(0, start - lead), Math.max(0, end - lead)), [onNeedRange, lead]);
  const playAlbum = (id: string, label: string) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "album", data: { id } }, label, sort: "default", tracks: [] }, shuffle: false, saveOutgoing: true } } });
  const sorter = <SortMenu list="albums" value={order} onChange={(v) => { setOrder(v); saveListSort("albums", v); }} testId="albums-sort" />;
  return (
    <div className="view" data-testid="view-albums">
      <div className="view-header">
        <h1 className={library ? "brand-type" : undefined}>{title ?? t("albums.title")}</h1>
        <span className="muted count-chip">{total + lead}</span>
        <div className="actions">{sorter}</div>
      </div>
      <AlbumGrid items={items} total={loaded ? total + lead : total} scope={`albums:${artistId ?? ""}:${genre ?? ""}`} targetKind="albums" list={{ type: "albums", data: { server_id: "", artist_id: artistId, genre, sort, descending: desc, pinned: pinnedIds } }} onOpen={(it) => navigate({ view: "album", id: it.id })} onPlay={(it) => playAlbum(it.id, it.title)} onNeedRange={needRange} emptyMessage={t("albums.empty")} loading={!loaded} testId="albums-grid" label={title ?? t("albums.title")} />
    </div>
  );
}
