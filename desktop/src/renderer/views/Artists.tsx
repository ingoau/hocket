import { useCallback, useMemo, useState } from "react";
import type { Artist, SortOrder } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { ARTIST_DEPS } from "../store/library-changes";
import { bridge } from "../core/bridge";
import { AlbumGrid, type GridItem } from "../components/AlbumGrid";
import { usePinsOf } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { usePagedGrid } from "./paged";
import { loadListSort, saveListSort, type ListSort } from "../lib/list-sort";

/** Artists: a grid of round portraits, the pinned ones first, then all of them in the chosen order. */
export function Artists() {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const [order, setOrder] = useState<ListSort>(() => loadListSort("artists"));
  const sort = order.sort as SortOrder;
  const desc = order.descending;
  // The pins come first, left out of the query.
  const pins = usePinsOf("artist");
  const pinned: GridItem[] = useMemo(() => pins.map((p) => ({ id: p.pin.id, title: p.title, subtitle: p.subtitle, coverArt: p.coverArt, round: true, badge: "pin" })), [pins]);
  const pinnedIds = useMemo(() => pinned.map((p) => p.id), [pinned]);
  const fetchPage = useCallback(async (offset: number, limit: number) => {
    const r = await bridge().query({ type: "artists", data: { server_id: "", page: { offset, limit }, sort, descending: desc, exclude: pinnedIds } });
    if (r.type !== "artists") throw new Error("bad result");
    return { items: r.data.items, total: r.data.total };
  }, [sort, desc, pinnedIds]);
  const { rows, total, loaded, onNeedRange } = usePagedGrid<Artist>(fetchPage, [sort, desc, pinnedIds], ARTIST_DEPS, 120);
  const lead = pinned.length;
  const items: (GridItem | undefined)[] = [...pinned, ...rows.map((a) => (a ? { id: a.id, title: a.name, subtitle: albumCount(a), coverArt: a.coverArt, round: true } : undefined))];
  const needRange = useCallback((start: number, end: number) => onNeedRange(Math.max(0, start - lead), Math.max(0, end - lead)), [onNeedRange, lead]);
  const playArtist = (id: string, label: string) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "artist", data: { id } }, label, sort: "default", tracks: [] }, shuffle: true, saveOutgoing: true } } });
  const sorter = <SortMenu list="artists" value={order} onChange={(v) => { setOrder(v); saveListSort("artists", v); }} testId="artists-sort" />;
  return (
    <div className="view" data-testid="view-artists">
      <div className="view-header"><h1 className="brand-type">{t("artists.title")}</h1><span className="muted count-chip">{total + lead}</span><div className="actions">{sorter}</div></div>
      <AlbumGrid items={items} total={loaded ? total + lead : total} scope="artists" targetKind="artists" list={{ type: "artists", data: { server_id: "", sort, descending: desc, pinned: pinnedIds } }} onOpen={(it) => navigate({ view: "artist", id: it.id })} onPlay={(it) => playArtist(it.id, it.title)} onNeedRange={needRange} tileWidth={150} emptyMessage={t("artists.empty")} loading={!loaded} testId="artists-grid" label={t("artists.title")} />
    </div>
  );
}

/** Under an artist's name: how many albums (Home's favourite artists say the same). */
function albumCount(a: Artist): string {
  return a.albumCount === 1 ? t("artists.albumCount.one") : t("artists.albumCount.other", { n: a.albumCount });
}
