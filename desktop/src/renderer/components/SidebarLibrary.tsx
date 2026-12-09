// The sidebar's "Your library": the pins, then every playlist and the albums and artists played
// lately, under a header with a filter field, the sort and Create, and Playlists / Albums / Artists
// chips. The header sticks while the sidebar scrolls. Pins come first (a small pin marks them);
// with playlist folders on, the playlists sit in folders that open in place (an ARIA tree: Right
// opens a folder or steps into it, Left closes it or steps out to it, Enter opens its page). As a
// rail (collapsed, or a narrow window) it is just the covers, a folder its icon. The rows are
// virtualised against the sidebar's scroller, so a library of thousands of playlists draws (and
// fetches the artwork of) only what is on screen. lib/sidebar-library.ts has the rules for what is
// listed and in what order.
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import type { ActionTarget } from "@core/api";
import { t } from "@shared/strings";
import { encodeFolder, folderLabel } from "@shared/playlist-folders";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { executeAction } from "../store/actions";
import { bridge } from "../core/bridge";
import { loadLocal, saveLocal } from "../lib/local-settings";
import { libraryDragProps } from "../lib/queue-drag";
import { playlistDropZone } from "../lib/playlist-drop";
import { dropZone, isAppDrag } from "../lib/drag";
import { usePlaylistNamer } from "../lib/playlist-names";
import { NARROW, useMediaQuery } from "../lib/media";
import { performPin, type ResolvedPin } from "../lib/use-pins";
import { pinMenuItems } from "../lib/pin-menus";
import { pinTap } from "../lib/library-pins";
import { LIBRARY_KINDS, LIBRARY_SORTS, collectLibrary, entryKey, parseLibraryView, type CurrentContext, type LibraryEntry, type LibraryKind, type LibrarySort, type LibraryView, type SidebarRow } from "../lib/sidebar-library";
import { openContextMenu, openItemsMenu, openItemsMenuFromButton } from "./ContextMenu";
import { folderMenuItems, openNewFolder } from "./PlaylistDialogs";
import { Artwork } from "./Artwork";
import { Icon } from "./Icon";
import { PinThumb } from "./Sidebar";

const VIEW_KEY = "sidebarLibrary";
const FOLDERS_KEY = "sidebarFolders";
const KIND_CHIP: Record<LibraryKind, "nav.playlists" | "nav.albums" | "nav.artists"> = { playlist: "nav.playlists", album: "nav.albums", artist: "nav.artists" };
const SORT_LABEL: Record<LibrarySort, "library.sort.recents" | "library.sort.added" | "library.sort.alpha"> = { recents: "library.sort.recents", added: "library.sort.added", alpha: "library.sort.alpha" };
/** Row heights (panes.css: .lib-item, and the rail's, and the narrow rail's). */
const ROW_H = 56;
const RAIL_ROW_H = 52;
const NARROW_RAIL_ROW_H = 46;
/** The fade from the list into the foot (Settings): `.sidebar-foot::before` in panes.css. */
const FOOT_FADE = 28;
/** How long a drag rests on a closed folder before it opens. */
const SPRING_OPEN_MS = 600;

const targetOf = (e: LibraryEntry): ActionTarget =>
  e.kind === "album" ? { type: "albums", data: { ids: [e.id] } } : e.kind === "artist" ? { type: "artists", data: { ids: [e.id] } } : { type: "playlists", data: { ids: [e.id] } };

/**
 * Artists' pictures, for the ones the history names (it carries only album covers), keyed by server
 * and artist. An answer is kept until the library changes (then fetched again, the old picture shown
 * meanwhile); a failure isn't kept, so the next look tries again. One fetch per artist at a time,
 * and each one that lands tells every mounted list (StrictMode's second mount and a list whose ids
 * moved on included).
 */
const artistCovers = new Map<string, { cover: string | null; version: number }>();
const artistFetches = new Set<string>();
const artistListeners = new Set<() => void>();

function fetchArtistCover(key: string, id: string, version: number): void {
  if (artistFetches.has(key)) return;
  artistFetches.add(key);
  void bridge().query({ type: "artist", data: { id } })
    .then((r) => { if (r.type === "artistDetail") artistCovers.set(key, { cover: r.data?.coverArt ?? null, version }); })
    .catch(() => undefined)
    .finally(() => {
      artistFetches.delete(key);
      for (const l of artistListeners) l();
    });
}

/** The pictures of [ids] on [serverId] (a lookup), and a tick that moves whenever one arrives. */
function useArtistCovers(serverId: string, ids: readonly string[]): [(id: string) => string | undefined, number] {
  const [tick, setTick] = useState(0);
  // The cache is shared, so its entries carry the store-wide change count (a local mirror read).
  const libraryVersion = useApp((s) => s.libraryChanges.seq);
  useEffect(() => {
    const listener = () => setTick((n) => n + 1);
    artistListeners.add(listener);
    return () => { artistListeners.delete(listener); };
  }, []);
  const key = ids.join(",");
  useEffect(() => {
    if (!serverId) return;
    for (const id of ids) {
      const k = `${serverId}:${id}`;
      if (artistCovers.get(k)?.version !== libraryVersion) fetchArtistCover(k, id, libraryVersion);
    }
  }, [serverId, key, libraryVersion]); // eslint-disable-line react-hooks/exhaustive-deps
  const lookup = useCallback((id: string) => artistCovers.get(`${serverId}:${id}`)?.cover ?? undefined, [serverId]);
  return [lookup, tick];
}

/** The library's items, as the sidebar lists them before its view (kind, sort, filter) applies. */
export function useLibraryEntries(): LibraryEntry[] {
  const serverId = useApp((s) => s.account?.id ?? "");
  const queues = useApp((s) => s.savedQueues);
  const nowId = useApp((s) => s.session?.current?.track.id);
  const playlists = useQuery(() => (serverId ? { type: "playlists", data: { server_id: "" } } : null), "playlists", [serverId]).data;
  // The history moves on as songs change, so what was just played comes to the top.
  const history = useQuery(() => ({ type: "recentlyPlayed", data: { limit: 300 } }), "history", [nowId]).data;
  // What plays now counts as just played, before its songs reach the history.
  const context = useApp((s) => s.session?.context);
  const cover = useApp((s) => s.nowPlaying?.track.coverArt);
  const contextKey = context ? JSON.stringify(context.kind) : "";
  // When this context started playing: the first render that saw it.
  const started = useRef({ key: "", at: 0 });
  if (started.current.key !== contextKey) started.current = { key: contextKey, at: Date.now() };
  const startedAt = started.current.at;
  const current = useMemo<CurrentContext | undefined>(() => (context ? { kind: context.kind, label: context.label, coverArt: cover, at: startedAt } : undefined), [contextKey, context?.label, cover, startedAt]); // eslint-disable-line react-hooks/exhaustive-deps
  const names = usePlaylistNamer();
  const entries = useMemo(() => collectLibrary(playlists ?? [], queues, history ?? [], current, names), [playlists, queues, history, current, names]);
  const artistIds = useMemo(() => entries.filter((e) => e.kind === "artist" && !e.coverArt).map((e) => e.id), [entries]);
  const [coverOf, tick] = useArtistCovers(serverId, artistIds);
  return useMemo(
    () => entries.map((e) => {
      const c = e.kind === "artist" && !e.coverArt ? coverOf(e.id) : undefined;
      return c ? { ...e, coverArt: c } : e;
    }),
    [entries, coverOf, tick], // eslint-disable-line react-hooks/exhaustive-deps
  );
}

export interface LibraryViewState {
  view: LibraryView;
  update(patch: Partial<LibraryView>): void;
  searching: boolean;
  setSearching(on: boolean): void;
  query: string;
  setQuery(q: string): void;
}

/**
 * Your library's view: the kind and sort (remembered on the device) and the filter field. The
 * Sidebar holds it, so its highlight follows what the list shows. As a rail the filter closes.
 */
export function useLibraryView(rail: boolean): LibraryViewState {
  const [view, setView] = useState<LibraryView>(() => parseLibraryView(loadLocal(VIEW_KEY, {})));
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (!rail) return;
    setSearching(false);
    setQuery("");
  }, [rail]);
  const update = useCallback((patch: Partial<LibraryView>) => {
    setView((cur) => {
      const next = { ...cur, ...patch };
      saveLocal(VIEW_KEY, { kind: next.kind, sort: next.sort });
      return next;
    });
  }, []);
  return useMemo(() => ({ view, update, searching, setSearching, query, setQuery }), [view, update, searching, query]);
}

/** The folders open in Your library (by folderKey), remembered on the device, and a toggle. */
export function useOpenFolders(): [ReadonlySet<string>, (key: string, open?: boolean) => void] {
  const [open, setOpen] = useState<ReadonlySet<string>>(() => {
    const v = loadLocal<unknown>(FOLDERS_KEY, []);
    return new Set(Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
  });
  const toggle = useCallback((key: string, to?: boolean) => {
    setOpen((cur) => {
      const want = to ?? !cur.has(key);
      if (want === cur.has(key)) return cur;
      const next = new Set(cur);
      if (want) next.add(key);
      else next.delete(key);
      saveLocal(FOLDERS_KEY, [...next]);
      return next;
    });
  }, []);
  return [open, toggle];
}

/** Each row's place among its siblings (aria-posinset / aria-setsize): the virtualised tree can't be counted by the browser. */
function siblingPlaces(rows: readonly SidebarRow[]): { pos: number[]; size: number[] } {
  const parentOf = (r: SidebarRow) => (r.type === "pin" ? "" : (r.parent ?? ""));
  const counts = new Map<string, number>();
  const pos = rows.map((r) => {
    const p = parentOf(r);
    const n = (counts.get(p) ?? 0) + 1;
    counts.set(p, n);
    return n;
  });
  return { pos, size: rows.map((r) => counts.get(parentOf(r)) ?? 1) };
}

/**
 * [rows]: what the list shows (lib/sidebar-library.ts sidebarRows); [pins]: the resolved pins the pin
 * rows index into; [scroller]: the sidebar's scrolling column, which the rows are virtualised against.
 */
export function SidebarLibrary({ rail, rows, pins, folders, lib, scroller, toggleFolder, isPinActive }: {
  rail: boolean;
  rows: SidebarRow[];
  pins: ResolvedPin[];
  /** The folders each playlist is in, as text (by entryKey), for the pinned ones' second line. */
  folders: ReadonlyMap<string, string>;
  lib: LibraryViewState;
  scroller: HTMLDivElement | null;
  toggleFolder: (key: string, open?: boolean) => void;
  isPinActive: (rp: ResolvedPin | undefined) => boolean;
}) {
  const routeKey = useApp((s) => (s.route.view === "playlists" && s.route.param ? `folder:${s.route.param}` : s.route.id ? `${s.route.view}:${s.route.id}` : ""));
  const playingKey = useApp((s) => {
    const k = s.session?.context?.kind;
    return k && (k.type === "album" || k.type === "artist" || k.type === "playlist") ? `${k.type}:${k.data.id}` : undefined;
  });
  const isPlaying = useApp((s) => s.transport.position.isPlaying);
  const narrow = useMediaQuery(NARROW);
  const names = usePlaylistNamer();
  const { view, update, searching, setSearching, query, setQuery } = lib;
  const field = useRef<HTMLInputElement>(null);
  const searchBtn = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const head = useRef<HTMLDivElement>(null);
  const rowH = rail ? (narrow ? NARROW_RAIL_ROW_H : RAIL_ROW_H) : ROW_H;
  const places = useMemo(() => siblingPlaces(rows), [rows]);

  // Where the list starts in the scroller's content: the places and this header sit above it.
  const [margin, setMargin] = useState(0);
  const [headPad, setHeadPad] = useState(0);
  const measure = useCallback(() => {
    const el = scroller;
    const ul = list.current;
    if (!el || !ul) return;
    const m = Math.max(0, Math.round(ul.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop));
    setMargin((cur) => (cur === m ? cur : m));
    // What the stuck header covers at the scroller's top (its height and bottom margin).
    const h = head.current;
    const p = h ? h.offsetHeight + 4 : 0;
    setHeadPad((cur) => (cur === p ? cur : p));
  }, [scroller]);
  useLayoutEffect(measure);
  // The places and this section resizing (the filter opening, the chips wrapping) move the list.
  useEffect(() => {
    const el = scroller;
    if (!el) return;
    const ro = new ResizeObserver(measure);
    for (const child of Array.from(el.children)) ro.observe(child);
    return () => ro.disconnect();
  }, [scroller, measure]);
  // The header is stuck once the scroller has passed its place (the list's start less its height):
  // then the rows pass under a fade below it.
  const [stuck, setStuck] = useState(false);
  useEffect(() => {
    const el = scroller;
    if (!el || rail) return;
    const check = () => {
      const h = head.current;
      setStuck(!!h && el.scrollTop > margin - h.offsetHeight - 4);
    };
    check();
    el.addEventListener("scroll", check, { passive: true });
    return () => el.removeEventListener("scroll", check);
  }, [scroller, margin, rail]);

  // Keyboard: one tab stop, the active row (by key, so it survives a re-sort and scrolling), which is
  // always drawn; arrows, Home and End move it, scrolling it into view before it takes focus.
  const [activeKey, setActiveKey] = useState<string | undefined>(undefined);
  const found = activeKey ? rows.findIndex((r) => r.key === activeKey) : -1;
  const activeIndex = found >= 0 ? found : 0;
  const activeRef = useRef(activeIndex);
  activeRef.current = activeIndex;
  const rangeExtractor = useCallback((range: Range) => {
    const base = defaultRangeExtractor(range);
    const f = activeRef.current;
    return f < range.count && !base.includes(f) ? [...base, f].sort((a, b) => a - b) : base;
  }, []);
  // A row scrolled to (the arrows, Home and End; Tab onto it) lands clear of the stuck header at
  // the top and of the fade into the foot (Settings) at the bottom.
  const virt = useVirtualizer({ count: rows.length, getScrollElement: () => scroller, estimateSize: () => rowH, overscan: 8, scrollMargin: margin, scrollPaddingStart: headPad, scrollPaddingEnd: FOOT_FADE, rangeExtractor });
  useEffect(() => {
    if (!scroller) return;
    scroller.style.scrollPaddingTop = `${headPad}px`;
    scroller.style.scrollPaddingBottom = `${FOOT_FADE}px`;
  }, [scroller, headPad]);
  useEffect(() => virt.measure(), [rowH, virt]);
  const pendingFocus = useRef<number | undefined>(undefined);
  useEffect(() => {
    const i = pendingFocus.current;
    if (i === undefined) return;
    const el = list.current?.querySelector<HTMLElement>(`li[data-index="${i}"] > a`);
    if (!el) return;
    pendingFocus.current = undefined;
    el.focus({ preventScroll: true });
  });
  const moveTo = (to: number) => {
    setActiveKey(rows[to]!.key);
    pendingFocus.current = to;
    virt.scrollToIndex(to);
  };
  const onListKey = (e: React.KeyboardEvent) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || !rows.length) return;
    const last = rows.length - 1;
    const row = rows[activeIndex]!;
    let to: number | undefined;
    if (e.key === "ArrowDown") to = Math.min(last, activeIndex + 1);
    else if (e.key === "ArrowUp") to = Math.max(0, activeIndex - 1);
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = last;
    else if (e.key === "ArrowRight" && row.type === "folder" && !rail) {
      // Closed, it opens; open, focus steps onto its first row.
      e.preventDefault();
      e.stopPropagation();
      if (!row.open) toggleFolder(row.key, true);
      else if (rows[activeIndex + 1]?.type !== "pin" && rows[activeIndex + 1] && (rows[activeIndex + 1] as { parent?: string }).parent === row.key) moveTo(activeIndex + 1);
      return;
    } else if (e.key === "ArrowLeft" && !rail) {
      // An open folder closes; anything in a folder steps out to it.
      if (row.type === "folder" && row.open) {
        e.preventDefault();
        e.stopPropagation();
        toggleFolder(row.key, false);
        return;
      }
      const parent = row.type === "pin" ? undefined : row.parent;
      const at = parent ? rows.findIndex((r) => r.key === parent) : -1;
      if (at < 0) return;
      to = at;
    }
    if (to === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    moveTo(to);
  };
  const onRowFocus = useCallback((key: string) => setActiveKey(key), []);

  useEffect(() => { if (searching) field.current?.focus(); }, [searching]);
  // Closing the filter hands focus back to its toggle (it would otherwise fall to the page).
  const closeSearch = () => {
    setSearching(false);
    setQuery("");
    searchBtn.current?.focus();
  };

  const sortMenu = (e: React.MouseEvent<HTMLElement>) => openItemsMenuFromButton(e, [
    { id: "sortBy", label: t("library.sortBy"), icon: "sort", enabled: false, heading: true, run: () => {} },
    ...LIBRARY_SORTS.map((s) => ({ id: `sort.${s}`, label: t(SORT_LABEL[s]), icon: "check", enabled: true, checked: view.sort === s, run: () => update({ sort: s }) })),
  ]);
  // With folders on, Create offers a folder as well as a playlist.
  const create = (e: React.MouseEvent<HTMLElement>) => {
    if (!names.folders) return void executeAction("newPlaylist");
    openItemsMenuFromButton(e, [
      { id: "newPlaylist", label: t("playlists.new"), icon: "playlist", enabled: true, run: () => void executeAction("newPlaylist") },
      { id: "newFolder", label: t("playlists.newFolder"), icon: "folder", enabled: true, run: () => openNewFolder([]) },
    ]);
  };

  return (
    <section className={`side-lib ${rail ? "rail" : ""}`} aria-labelledby="side-lib-title" data-testid="sidebar-library">
      {rail ? <h2 className="sr-only" id="side-lib-title">{t("library.yours")}</h2> : (
        <div ref={head} className={`side-lib-head ${stuck ? "stuck" : ""}`}>
          <div className="side-lib-titlebar">
            <h2 className="side-lib-title" id="side-lib-title">{t("library.yours")}</h2>
            <button ref={searchBtn} type="button" className={`btn icon sm ${searching ? "on" : ""}`} aria-label={t("library.searchYours")} aria-pressed={searching} title={t("library.searchYours")} onClick={() => (searching ? closeSearch() : setSearching(true))} data-testid="side-lib-search"><Icon name="search" size={18} /></button>
            <button type="button" className="btn sm side-lib-sort" aria-haspopup="menu" title={t("library.sortBy")} onClick={sortMenu} data-testid="side-lib-sort">
              <span>{t(SORT_LABEL[view.sort])}</span><Icon name="sort" size={18} />
            </button>
            <button type="button" className="btn icon sm" aria-label={t("library.createPlaylist")} title={t("library.createPlaylist")} aria-haspopup={names.folders ? "menu" : undefined} onClick={create} data-testid="side-lib-new"><Icon name="plus" size={20} /></button>
          </div>
          {searching ? (
            <div className="side-lib-filter">
              <Icon name="search" size={16} />
              <input ref={field} className="input" type="search" value={query} placeholder={t("library.filterYours")} aria-label={t("library.filterYours")}
                onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); closeSearch(); } }} data-testid="side-lib-filter" />
            </div>
          ) : null}
          <div className="side-lib-chips" role="group" aria-label={t("library.show")}>
            {LIBRARY_KINDS.map((k) => (
              <button key={k} type="button" className={`side-lib-chip ${view.kind === k ? "on" : ""}`} aria-pressed={view.kind === k} onClick={() => update({ kind: view.kind === k ? undefined : k })} data-testid={`side-lib-chip-${k}`}>{t(KIND_CHIP[k])}</button>
            ))}
          </div>
        </div>
      )}
      {rows.length ? (
        <ul ref={list} role="tree" className="plain-list side-lib-list" aria-labelledby="side-lib-title" style={{ height: virt.getTotalSize(), position: "relative" }} onKeyDown={onListKey} data-testid="side-lib-tree">
          {virt.getVirtualItems().map((v) => {
            const r = rows[v.index]!;
            const common = { index: v.index, pos: places.pos[v.index]!, size: places.size[v.index]!, tabStop: v.index === activeIndex, onFocusRow: onRowFocus, rail, top: v.start - margin, height: rowH };
            if (r.type === "pin") {
              const rp = pins[r.pin];
              if (!rp) return null;
              const key = `${rp.kind}:${rp.pin.id}`;
              return <PinRow key={r.key} rowKey={r.key} rp={rp} folder={folders.get(key)} shown={pins} active={isPinActive(rp)} playing={key === playingKey} isPlaying={key === playingKey && isPlaying} {...common} />;
            }
            if (r.type === "folder") return <FolderRow key={r.key} row={r} active={r.key === routeKey} toggle={toggleFolder} {...common} />;
            const key = entryKey(r.entry);
            return <LibraryRow key={r.key} entry={r.entry} level={r.level} inFolder={!!r.parent} active={key === routeKey} playing={key === playingKey} isPlaying={key === playingKey && isPlaying} {...common} />;
          })}
        </ul>
      ) : rail ? null : (
        <p className="side-lib-empty small muted" data-testid="side-lib-empty">{query.trim() ? t("library.yoursNoMatch", { query: query.trim() }) : t("library.yoursEmpty")}</p>
      )}
    </section>
  );
}

interface RowProps {
  index: number;
  pos: number;
  size: number;
  tabStop: boolean;
  onFocusRow: (key: string) => void;
  rail: boolean;
  top: number;
  height: number;
}

/** The row's slot in the virtualised list. */
function Slot({ index, top, height, children }: { index: number; top: number; height: number; children: React.ReactNode }) {
  return <li role="none" data-index={index} style={{ position: "absolute", top: 0, left: 0, right: 0, height, transform: `translateY(${top}px)` }}>{children}</li>;
}

/** One row: memoised, so a change of route or song redraws only the rows it touches. */
const LibraryRow = memo(function LibraryRow({ entry: e, level, inFolder, index, pos, size, tabStop, onFocusRow, rail, top, height, active, playing, isPlaying }: RowProps & { entry: LibraryEntry; level: number; inFolder: boolean; active: boolean; playing: boolean; isPlaying: boolean }) {
  const navigate = useApp((s) => s.navigate);
  const key = entryKey(e);
  const kind = t(`library.kind.${e.kind}` as never);
  // A playlist outside its folder (a flat list: folders off, or a filter typed) names it first.
  const sub = [inFolder ? undefined : e.folder, kind, e.owner].filter(Boolean).join(" · ");
  const target = useMemo(() => targetOf(e), [e]);
  return (
    <Slot index={index} top={top} height={height}>
      <a href="#" role="treeitem" aria-level={level} aria-posinset={pos} aria-setsize={size} tabIndex={tabStop ? 0 : -1} onFocus={() => onFocusRow(key)} className={`nav-item lib-item ${active ? "active" : ""} ${playing ? "playing" : ""}`} aria-current={active ? "page" : undefined}
        style={{ "--level": level - 1 } as React.CSSProperties}
        title={rail ? `${e.title} · ${sub}` : undefined}
        onClick={(ev) => { ev.preventDefault(); navigate({ view: e.kind, id: e.id }); }}
        onContextMenu={(ev) => void openContextMenu(ev, target)}
        // The entry is a link: dragging it is the drag (onto the queue, a playlist or a folder), and a playlist's entry takes songs dropped on it.
        {...libraryDragProps(target, e.title, { allowControls: true })}
        {...(e.kind === "playlist" ? playlistDropZone(e.id, e.title) : {})}
        data-testid="sidebar-library-item" data-entry={key}>
        <span className={`lib-thumb ${e.kind}`} aria-hidden="true"><Artwork id={e.coverArt} size={96} round={e.kind === "artist"} dwell /></span>
        <span className="lib-text">
          <span className="lib-title">{e.title}</span>
          <span className="lib-sub">{sub}</span>
        </span>
        {playing ? <Icon name={isPlaying ? "equalizer" : "volume"} size={16} className="lib-playing" title={t("library.playingNow")} /> : null}
      </a>
    </Slot>
  );
});

/** A pin: what clicking it does is its own (open, play or shuffle); a small pin marks it. */
const PinRow = memo(function PinRow({ rowKey, rp, folder, shown, index, pos, size, tabStop, onFocusRow, top, height, active, playing, isPlaying }: RowProps & { rowKey: string; rp: ResolvedPin; folder?: string; shown: ResolvedPin[]; active: boolean; playing: boolean; isPlaying: boolean }) {
  // A song always plays; the rest do what their pin says.
  const tap = rp.kind === "track" ? "play" : pinTap(rp.pin);
  const hint = tap === "play" ? t("library.pinPlays") : tap === "shuffle" ? t("library.pinShuffles") : t("library.pinOpens");
  const kind = t(`library.kind.${rp.kind}` as never);
  const sub = [folder, kind].filter(Boolean).join(" · ");
  return (
    <Slot index={index} top={top} height={height}>
      <a href="#" role="treeitem" aria-level={1} aria-posinset={pos} aria-setsize={size} tabIndex={tabStop ? 0 : -1} onFocus={() => onFocusRow(rowKey)}
        className={`nav-item lib-item pin-item ${active ? "active" : ""} ${playing ? "playing" : ""}`}
        aria-current={active ? "page" : undefined}
        title={`${rp.title} · ${sub} · ${hint}`}
        onClick={(e) => { e.preventDefault(); performPin(rp); }}
        onContextMenu={(e) => {
          const items = pinMenuItems(rp.pin, rp.title, !rp.target, shown.map((x) => x.pin));
          if (rp.target) void openContextMenu(e, rp.target, undefined, items);
          else openItemsMenu(e, items);
        }}
        // A pin drags what it names (onto the queue or a playlist); a playlist's pin takes songs dropped on it.
        {...libraryDragProps(rp.target, rp.title, { allowControls: true })}
        {...(rp.kind === "playlist" ? playlistDropZone(rp.pin.id, rp.title) : {})}
        data-testid="sidebar-pin"
        data-pin={`${rp.pin.kind}:${rp.pin.id}`}>
        <PinThumb rp={rp} />
        <span className="lib-text">
          <span className="lib-title pin-title">{rp.title}</span>
          <span className="lib-sub"><Icon name="pin" size={12} filled className="pin-mark" title={t("library.pinnedItem")} />{sub}</span>
        </span>
        {playing ? <Icon name={isPlaying ? "equalizer" : "volume"} size={16} className="lib-playing" title={t("library.playingNow")} /> : tap !== "open" && rp.kind !== "track" ? <Icon name={tap} size={14} className="pin-tap" /> : null}
      </a>
    </Slot>
  );
});

/**
 * A playlist folder: its chevron opens it in place, the rest of the row opens its page (Playlists
 * inside it). A playlist dropped on it moves into it (renamed on the server); a drag resting on a
 * closed folder opens it, so songs can reach a playlist inside. In the rail it is just its icon, and opens its page.
 */
const FolderRow = memo(function FolderRow({ row, index, pos, size, tabStop, onFocusRow, rail, top, height, active, toggle }: RowProps & { row: Extract<SidebarRow, { type: "folder" }>; active: boolean; toggle: (key: string, open?: boolean) => void }) {
  const navigate = useApp((s) => s.navigate);
  const spring = useRef<number | undefined>(undefined);
  const cancelSpring = () => {
    if (spring.current !== undefined) window.clearTimeout(spring.current);
    spring.current = undefined;
  };
  useEffect(() => cancelSpring, []);
  const label = folderLabel(row.path);
  const count = row.count === 1 ? t("playlists.folderCount.one") : t("playlists.folderCount.other", { count: row.count });
  const drop = dropZone({
    effect: "move",
    accepts: (p) => p.target.type === "playlists" && p.target.data.ids.length > 0,
    onDrop: (p) => {
      cancelSpring();
      if (p.target.type !== "playlists") return;
      bridge().dispatch({ type: "movePlaylistsToFolder", data: { playlist_ids: p.target.data.ids, folder: row.path } });
    },
  });
  return (
    <Slot index={index} top={top} height={height}>
      <a href="#" role="treeitem" aria-level={row.level} aria-posinset={pos} aria-setsize={size} aria-expanded={rail ? undefined : row.open} tabIndex={tabStop ? 0 : -1} onFocus={() => onFocusRow(row.key)}
        className={`nav-item lib-item folder-item ${active ? "active" : ""}`} aria-current={active ? "page" : undefined}
        style={{ "--level": row.level - 1 } as React.CSSProperties}
        title={rail ? `${row.name} · ${count}` : label}
        onClick={(e) => { e.preventDefault(); navigate({ view: "playlists", param: encodeFolder(row.path) }); }}
        onContextMenu={(e) => openItemsMenu(e, folderMenuItems(row.path))}
        onDragOver={(e) => {
          drop.onDragOver(e);
          // Any app drag (songs on their way to a playlist inside, too) opens a closed folder it rests on.
          if (!rail && !row.open && isAppDrag(e.dataTransfer) && spring.current === undefined) spring.current = window.setTimeout(() => { spring.current = undefined; toggle(row.key, true); }, SPRING_OPEN_MS);
        }}
        onDragLeave={(e) => { drop.onDragLeave(e); if (!e.currentTarget.contains(e.relatedTarget as Node | null)) cancelSpring(); }}
        onDrop={(e) => { cancelSpring(); drop.onDrop(e); }}
        data-testid="sidebar-folder" data-folder={label}>
        {rail ? null : (
          <span role="presentation" className="folder-chevron" title={row.open ? t("playlists.closeFolder") : t("playlists.openFolder")}
            onClick={(e) => { e.preventDefault(); e.stopPropagation(); toggle(row.key); }} data-testid="sidebar-folder-toggle">
            <Icon name={row.open ? "chevronDown" : "chevronRight"} size={18} />
          </span>
        )}
        <span className="lib-thumb folder" aria-hidden="true"><Icon name="folder" size={rail ? 20 : 22} /></span>
        <span className="lib-text">
          <span className="lib-title">{row.name}</span>
          <span className="lib-sub">{count}</span>
        </span>
      </a>
    </Slot>
  );
});
