import { useCallback, useMemo, useRef, useState } from "react";
import type { ListSource, SortOrder, TrackRef } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { TRACKS_DEPS } from "../store/library-changes";
import { bridge } from "../core/bridge";
import { openContextMenu } from "../components/ContextMenu";
import { ListGroups, ListHeader, SongRows, usePinnedIds, usePinsOf, useRecentHistory, type GroupItem } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { TrackTable, usePagedTracks } from "../components/TrackTable";
import { loadListSort, saveListSort, type ListSort } from "../lib/list-sort";
import { GROUP_SIZE } from "../lib/list-groups";
import { refOf, refKey } from "../lib/track-ref";
import { useScrollMemory } from "../lib/scroll-memory";

export function Songs() {
  const playing = useApp((s) => s.nowPlaying?.track.id);
  const [order, setOrder] = useState<ListSort>(() => loadListSort("songs"));
  const sort = order.sort as SortOrder;
  const desc = order.descending;
  const choose = (v: ListSort) => { setOrder(v); saveListSort("songs", v); };
  const fetchPage = useCallback(async (offset: number, limit: number) => {
    const r = await bridge().query({ type: "tracks", data: { server_id: "", filter: undefined, sort, descending: desc, page: { offset, limit } } });
    if (r.type !== "tracks") throw new Error("bad result");
    return { items: r.data.items, total: r.data.total };
  }, [sort, desc]);
  const { rows, total, loaded, onNeedRange } = usePagedTracks(fetchPage, [sort, desc], TRACKS_DEPS);
  // The list as shown (filter and sort): select all, ranges and play act on every row of it, loaded or not.
  const list = useMemo<ListSource>(() => ({ type: "tracks", data: { server_id: "", filter: undefined, sort, descending: desc } }), [sort, desc]);
  // The whole sorted list from the row (the core resolves it; rows not loaded included).
  const onPlay = (index: number) => bridge().dispatch({ type: "playList", data: { list, start_index: index } });
  // The page scrolls as a whole (one scrollbar, the groups scrolling away above the table); Back
  // returns to where it was left.
  const page = useRef<HTMLDivElement>(null);
  useScrollMemory(page, "songs", loaded);
  return (
    <div ref={page} className="view page-songs" data-testid="view-songs">
      <div className="view-header"><h1 className="brand-type">{t("songs.title")}</h1><span className="muted count-chip">{total}</span></div>
      <div className="list-top">
        <div className="list-top-groups"><SongGroups /></div>
        <ListHeader id="songs-all" title={t("songs.all")} actions={<SortMenu list="songs" value={order} onChange={choose} testId="songs-sort" />} className="list-all" />
      </div>
      <div className="view-body no-pad">
        <TrackTable pageScroll loading={!loaded} tracks={rows} total={total} columns={["art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "bpm", "duration", "offline"]} scope="songs" list={list} sort={sort} descending={desc} onSort={(s, d) => choose({ sort: s, descending: d })} onNeedRange={onNeedRange} onPlay={onPlay} playingTrackId={playing} emptyMessage={t("songs.empty")} testId="songs-table" />
      </div>
    </div>
  );
}

/** Pinned songs, then the songs played lately; a click plays that one song. */
function SongGroups() {
  // A pin without its own source is the account's (`ytm` for YouTube Music, not its account id).
  const source = useApp((s) => s.account?.source ?? "");
  const pins = usePinsOf("track");
  const pinned = usePinnedIds("track");
  const history = useRecentHistory();
  const recent = useMemo(() => {
    const seen = new Set<string>();
    return (history ?? []).map((h) => h.track).filter((tr) => !pinned.has(tr.id) && !seen.has(tr.id) && !!seen.add(tr.id)).slice(0, GROUP_SIZE);
  }, [history, pinned]);
  const item = (ref: TrackRef, title: string, subtitle: string | undefined, coverArt: string | undefined): GroupItem => ({
    key: refKey(ref), title, subtitle, coverArt,
    open: () => bridge().dispatch({ type: "playTracks", data: { tracks: [ref], start_index: 0, label: title, shuffle: false } }),
    menu: (e) => void openContextMenu(e, { type: "tracks", data: { tracks: [ref] } }),
    dragTarget: { type: "tracks", data: { tracks: [ref] } },
  });
  return (
    <ListGroups list="songs" pinned={pins.map((p) => item({ source: typeof p.pin.source === "string" ? p.pin.source : source, id: p.pin.id }, p.title, p.subtitle, p.coverArt))} recent={recent.map((tr) => item(refOf(tr), tr.title, tr.artist ?? t("misc.unknownArtist"), tr.coverArt))}
      render={(list, label, testId) => <SongRows items={list} label={label} testId={testId} />} />
  );
}
