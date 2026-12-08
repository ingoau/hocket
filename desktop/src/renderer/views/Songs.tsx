import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ActionTarget, ListSource, SortOrder } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { TRACKS_DEPS } from "../store/library-changes";
import { EMPTY_SELECTION, rowSelection, selectionCount } from "../store/selection";
import { bridge } from "../core/bridge";
import { SortMenu } from "../components/SortMenu";
import { ListToolbar, PlayButtons } from "../components/ListToolbar";
import { TrackTable, usePagedTracks, type ColumnId } from "../components/TrackTable";
import { loadListSort, saveListSort, type ListSort } from "../lib/list-sort";
import { filterNode, loadSongFilter, saveSongFilter, type SongFilter } from "../lib/song-filter";
import { useScrollMemory } from "../lib/scroll-memory";
import { scrollParent } from "../lib/scroll-parent";

const SCOPE = "songs";
const COLUMNS: ColumnId[] = ["art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "bpm", "duration", "offline"];
const AVAILABLE: ColumnId[] = ["art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "added", "bpm", "duration", "offline"];

/**
 * Every song: a compact header (the title, the count, the list toolbar) over the table, which
 * collapses to a bar (the title, Play and Shuffle) stuck at the top once the toolbar has scrolled
 * away. The toolbar's filter and find, and the sort (its button and the column headers share it),
 * are the list's query: the core pages through it, and play, select all and ranges act on all of it.
 */
export function Songs() {
  const playing = useApp((s) => s.nowPlaying?.track.id);
  const [order, setOrder] = useState<ListSort>(() => loadListSort("songs"));
  const sort = order.sort as SortOrder;
  const desc = order.descending;
  const choose = (v: ListSort) => { setOrder(v); saveListSort("songs", v); };
  const [filter, setFilter] = useState<SongFilter>(() => loadSongFilter(SCOPE));
  const chooseFilter = (f: SongFilter) => { setFilter(f); saveSongFilter(SCOPE, f); };
  const [find, setFind] = useState("");
  const node = useMemo(() => filterNode(filter, find), [filter, find]);
  const nodeKey = JSON.stringify(node ?? null);
  const fetchPage = useCallback(async (offset: number, limit: number) => {
    const r = await bridge().query({ type: "tracks", data: { server_id: "", filter: node, sort, descending: desc, page: { offset, limit } } });
    if (r.type !== "tracks") throw new Error("bad result");
    return { items: r.data.items, total: r.data.total };
  }, [nodeKey, sort, desc]); // eslint-disable-line react-hooks/exhaustive-deps
  const { rows, total, loaded, onNeedRange } = usePagedTracks(fetchPage, [nodeKey, sort, desc], TRACKS_DEPS);
  // The list as shown (filter and sort): select all, ranges and play act on every row of it, loaded or not.
  const list = useMemo<ListSource>(() => ({ type: "tracks", data: { server_id: "", filter: node, sort, descending: desc } }), [nodeKey, sort, desc]); // eslint-disable-line react-hooks/exhaustive-deps
  // A new query is a new list: what was selected in the old one doesn't carry over.
  const setSelection = useApp((s) => s.setSelection);
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    if (useApp.getState().selectionScope === SCOPE) setSelection(EMPTY_SELECTION, SCOPE, "tracks");
  }, [nodeKey, sort, desc, setSelection]);
  // The whole sorted list from the row (the core resolves it; rows not loaded included).
  const onPlay = (index: number) => bridge().dispatch({ type: "playList", data: { list, start_index: index } });
  // Play and Shuffle: the selection when there is one, else the whole list as filtered and sorted.
  const selection = useApp((s) => (s.selectionScope === SCOPE ? s.selection : EMPTY_SELECTION));
  const selected = selectionCount(selection);
  const runAction = useApp((s) => s.runAction);
  const play = (shuffle: boolean) => {
    if (selected) {
      const target: ActionTarget = { type: "rows", data: { list, rows: rowSelection(selection) } };
      runAction(shuffle ? "playShuffled" : "play", target);
    } else bridge().dispatch({ type: "playList", data: { list, shuffle } });
  };
  const genres = useQuery(() => ({ type: "genres", data: { server_id: "" } }), "genres", []).data;
  const genreNames = useMemo(() => (genres ?? []).map((g) => g.name).sort((a, b) => a.localeCompare(b)), [genres]);
  // The page scrolls as a whole (one scrollbar, the header scrolling away above the table); Back
  // returns to where it was left.
  const page = useRef<HTMLDivElement>(null);
  useScrollMemory(page, "songs", loaded);
  const stuck = useStuck(page);
  return (
    <div ref={page} className="view page-songs" data-testid="view-songs">
      <div ref={stuck.bar} className={`list-bar${stuck.on ? " stuck" : ""}`} inert={!stuck.on} aria-hidden={!stuck.on} data-testid="songs-bar">
        <PlayButtons compact selected={selected} onPlay={() => play(false)} onShuffle={() => play(true)} testId="songs-bar" />
        <span className="list-bar-title">{t("songs.title")}</span>
      </div>
      <div className="view-header list-head"><h1 className="brand-type">{t("songs.title")}</h1><span className="muted count-chip" data-testid="songs-count">{total}</span></div>
      <div ref={stuck.target} className="list-top">
        <ListToolbar name={t("songs.title")} selected={selected} onPlay={() => play(false)} onShuffle={() => play(true)} filter={filter} onFilter={chooseFilter} genres={genreNames} find={find} onFind={setFind}
          sort={<SortMenu list="songs" value={order} onChange={choose} testId="songs-sort" />} testId="songs-toolbar" />
      </div>
      <div className="view-body no-pad">
        <TrackTable pageScroll loading={!loaded} tracks={rows} total={total} columns={COLUMNS} available={AVAILABLE} columnsKey="songs" scope={SCOPE} list={list} sort={sort} descending={desc} onSort={(s, d) => choose({ sort: s, descending: d })} onNeedRange={onNeedRange} onPlay={onPlay} playingTrackId={playing} emptyMessage={t("songs.empty")} testId="songs-table" />
      </div>
    </div>
  );
}

/** Whether `target` (the toolbar) has scrolled up under `bar` (stuck at the top of the page's scroller). */
function useStuck(page: React.RefObject<HTMLDivElement | null>) {
  const bar = useRef<HTMLDivElement>(null);
  const target = useRef<HTMLDivElement>(null);
  const [on, setOn] = useState(false);
  useEffect(() => {
    const el = bar.current;
    const tgt = target.current;
    const root = page.current ?? (el ? scrollParent(el) : null);
    if (!el || !tgt || !root) return;
    const io = new IntersectionObserver(([e]) => {
      if (!e) return;
      setOn(!e.isIntersecting && e.boundingClientRect.top < (e.rootBounds?.top ?? 0) + el.offsetHeight);
    }, { root, rootMargin: `-${el.offsetHeight}px 0px 0px 0px` });
    io.observe(tgt);
    return () => io.disconnect();
  }, [page]);
  return { bar, target, on };
}
