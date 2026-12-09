// Virtualised album/artist/playlist grid with keyboard navigation and selection.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import type { ActionTarget, ListSource } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { EMPTY_SELECTION, clearSelection, hasRanges, isSelected, rowSelection, relocateAnchor, selectAll, selectOnly, selectRangeAt, selectionCount, toggle, typeAhead, type Selection } from "../store/selection";
import { openContextMenu } from "./ContextMenu";
import { Artwork } from "./Artwork";
import { Icon } from "./Icon";
import { usePlayIntent } from "../lib/use-prime";
import { dragFromControl, endLibraryDrag, startLibraryDrag } from "../lib/queue-drag";
import { playlistDropZone } from "../lib/playlist-drop";
import { gridColumns, gridVars } from "../lib/grid-columns";
import { useScrollMemory } from "../lib/scroll-memory";

/** The space between columns, and between rows (as `.grid`'s gap in global.css). */
const COL_GAP = 14;
const ROW_GAP = 16;
/**
 * A tile's height less its width (padding, the text under the square art): as last measured, kept
 * across grids so a list reopened (Back) has its rows' real height from the start.
 */
let measuredChrome: number | undefined;
/** Until a tile has been measured. */
const TILE_CHROME = 47;

export interface GridItem {
  id: string;
  title: string;
  subtitle?: string;
  coverArt?: string;
  round?: boolean;
  /** Icon name shown in the tile corner (e.g. "download" for offline items). */
  badge?: string;
  /** A playlist folder: its icon for artwork; it opens, but isn't selected, played or dragged, and its menu is [AlbumGridProps.onFolderMenu]'s. */
  folder?: boolean;
}

export interface AlbumGridProps {
  items: (GridItem | undefined)[];
  total: number;
  scope: string;
  targetKind: "albums" | "artists" | "playlists";
  /**
   * The grid's own query, for a grid that pages (albums, artists): select all and shift-click
   * ranges then name its items by query, so they cover items not loaded. Its rows are the
   * grid's items in order, pins included (album and artist lists name their pins first). Without it they are the
   * loaded items (a grid that is all loaded: playlists).
   */
  list?: ListSource;
  onOpen: (item: GridItem) => void;
  onPlay?: (item: GridItem) => void;
  /** A folder tile's context menu (playlist folders); none without it. */
  onFolderMenu?: (e: React.MouseEvent<HTMLElement>, item: GridItem) => void;
  onNeedRange?: (start: number, end: number) => void;
  tileWidth?: number;
  emptyMessage: string;
  /** Still loading: an empty list isn't said to be empty yet. */
  loading?: boolean;
  testId?: string;
  /** Accessible name of the grid. */
  label: string;
  /** Drawn above the grid in the same scroller (a list page's Pinned and Recent groups and its header). */
  header?: ReactNode;
}

export function AlbumGrid({ items, total, scope, targetKind, list, onOpen, onPlay, onFolderMenu, onNeedRange, tileWidth = 160, emptyMessage, loading = false, testId, label, header }: AlbumGridProps) {
  const parentRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const headRef = useRef<HTMLDivElement>(null);
  // Where the grid starts in the scroller (below the header): the virtualiser's scroll margin.
  const [margin, setMargin] = useState(0);
  const hasHeader = !!header;
  const [{ cols, colW }, setColumns] = useState(() => gridColumns(4 * tileWidth + 3 * COL_GAP, tileWidth, COL_GAP));
  // A tile's height beyond its square art, measured once one is drawn (it follows the font size).
  const [chrome, setChrome] = useState(() => measuredChrome ?? TILE_CHROME);
  const [chromeKnown, setChromeKnown] = useState(() => measuredChrome !== undefined);
  const selection = useApp((s) => (s.selectionScope === scope ? s.selection : EMPTY_SELECTION));
  const setSelection = useApp((s) => s.setSelection);
  const [focusIdx, setFocusIdx] = useState(0);
  const typeBuf = useRef({ text: "", at: 0 });
  // An album tile's play button primes the album when the pointer rests on it
  // (never when the grid scrolls under a resting pointer: see lib/prime.ts).
  const primer = usePlayIntent(scope, "album");
  const intent = (id: string) => (targetKind === "albums" ? primer.bind(id) : undefined);
  // Back to this list returns to where it was left, once its length and its rows' height are known.
  const initialOffset = useScrollMemory(parentRef, `grid:${scope}`, total > 0 && chromeKnown);

  useLayoutEffect(() => {
    const el = parentRef.current;
    if (!el) return;
    const layout = () => {
      const cs = getComputedStyle(el);
      const inner = el.clientWidth - (Number.parseFloat(cs.paddingLeft) || 0) - (Number.parseFloat(cs.paddingRight) || 0);
      // Tiles stretch to fill the row, so the row height follows the real column width.
      const next = gridColumns(inner, tileWidth, COL_GAP);
      setColumns((cur) => (cur.cols === next.cols && Math.abs(cur.colW - next.colW) < 0.5 ? cur : next));
    };
    layout();
    const ro = new ResizeObserver(layout);
    ro.observe(el);
    return () => ro.disconnect();
  }, [tileWidth]);

  const rowCount = Math.ceil(total / cols);
  // Rows sit ROW_GAP apart, as a plain .grid's do: the tile, then the gap (4px of it the row's top padding).
  const rowH = Math.round(colW + chrome + ROW_GAP);
  // The focused tile's row is always rendered so the grid keeps its one Tab stop.
  const focusRow = useRef(0);
  focusRow.current = Math.floor(focusIdx / cols);
  const rangeExtractor = useCallback((range: Range) => {
    const base = defaultRangeExtractor(range);
    const f = focusRow.current;
    return f < range.count && !base.includes(f) ? [...base, f].sort((a, b) => a - b) : base;
  }, []);
  useLayoutEffect(() => {
    const el = parentRef.current;
    const grid = gridRef.current;
    if (!el || !grid) return;
    const measure = () => setMargin(Math.max(0, Math.round(grid.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop - (Number.parseFloat(getComputedStyle(el).paddingTop) || 0))));
    measure();
    const head = headRef.current;
    if (!head) return;
    const ro = new ResizeObserver(measure);
    ro.observe(head);
    return () => ro.disconnect();
  }, [hasHeader]);
  const virt = useVirtualizer({ count: rowCount, getScrollElement: () => parentRef.current, estimateSize: () => rowH, overscan: 3, rangeExtractor, scrollMargin: margin, initialOffset });
  const pendingFocus = useRef<number | undefined>(undefined);
  useEffect(() => {
    const i = pendingFocus.current;
    if (i === undefined) return;
    const el = gridRef.current?.querySelector<HTMLElement>(`[data-index="${i}"]`);
    if (!el) return;
    pendingFocus.current = undefined;
    el.focus({ preventScroll: true });
  });
  useEffect(() => virt.measure(), [rowH, virt]);
  const vrows = virt.getVirtualItems();
  // Measure a drawn tile (not a placeholder) for the rows' height.
  const drawn = items.some(Boolean);
  useLayoutEffect(() => {
    const tile = gridRef.current?.querySelector<HTMLElement>('[data-testid="grid-tile"]');
    if (!tile) return;
    const next = Math.round(tile.offsetHeight - tile.offsetWidth);
    if (next <= 0) return;
    measuredChrome = next;
    setChrome((cur) => (cur === next ? cur : next));
    setChromeKnown(true);
  }, [drawn, colW]);
  useEffect(() => {
    if (!onNeedRange || !vrows.length) return;
    onNeedRange((vrows[0]?.index ?? 0) * cols, ((vrows[vrows.length - 1]?.index ?? 0) + 1) * cols - 1);
  }, [vrows, cols, onNeedRange]);
  const folderIds = useMemo(() => new Set(items.filter((x) => x?.folder).map((x) => x?.id ?? "")), [items]);

  // Folders are never part of the selection (they aren't playlists to act on).
  /** The whole selection: by query where the grid has one, else the loaded items it holds (never a folder). */
  const selectionTarget = useCallback((sel: Selection): ActionTarget => {
    if ((sel.all || hasRanges(sel)) && list) return { type: "rows", data: { list, rows: rowSelection(sel) } };
    const ids = sel.all || hasRanges(sel) ? items.flatMap((x, i) => (x && !x.folder && isSelected(sel, x.id, i) ? [x.id] : [])) : [...sel.ids];
    return { type: targetKind, data: { ids } } as ActionTarget;
  }, [list, items, targetKind]);
  // The selection goes up with its target, so shortcuts (stash, rate) act on all of it.
  const publish = useCallback((sel: typeof selection) => {
    const next = folderIds.size && !sel.all ? { ...sel, ids: new Set([...sel.ids].filter((id) => !folderIds.has(id))) } : sel;
    setSelection(next, scope, targetKind, selectionCount(next) ? selectionTarget(next) : undefined);
  }, [setSelection, scope, targetKind, folderIds, selectionTarget]);
  // When the grid's list changes under a selection (its query, pins or length): a range names items by
  // index, so it is dropped; a select-all follows a new length but not a new query; picks are by id and
  // stay, with their stale positions forgotten.
  const queryKey = JSON.stringify(list ?? null);
  const listKey = `${queryKey}|${total}`;
  const shownKey = useRef(listKey);
  const shownQuery = useRef(queryKey);
  useEffect(() => {
    if (shownKey.current === listKey) return;
    const sameQuery = shownQuery.current === queryKey;
    shownKey.current = listKey;
    shownQuery.current = queryKey;
    if (hasRanges(selection) || (selection.all && !sameQuery)) publish(clearSelection());
    else if (selection.all) publish({ ...selection, total });
    else if (selection.anchorIndex !== undefined || selection.at) publish({ ...selection, anchorIndex: undefined, at: undefined });
  }, [listKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const click = (e: React.MouseEvent, i: number, it: GridItem) => {
    setFocusIdx(i);
    if (it.folder) { publish(clearSelection()); return; }
    // By index: the anchor may be an item the grid has let go of (or never loaded).
    if (e.shiftKey) publish(selectRangeAt(relocateAnchor(selection, (a) => items.findIndex((x) => x?.id === a)), it.id, i, e.ctrlKey || e.metaKey));
    else if (e.ctrlKey || e.metaKey) publish(toggle(selection, it.id, i));
    else publish(selectOnly(it.id, i));
  };
  const targetFor = (it: GridItem, i: number): ActionTarget => {
    if (isSelected(selection, it.id, i) && selectionCount(selection) > 1) return selectionTarget(selection);
    return { type: targetKind, data: { ids: [it.id] } } as ActionTarget;
  };
  const onKey = (e: React.KeyboardEvent) => {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === "a") { e.preventDefault(); e.stopPropagation(); publish(selectAll(total)); return; }
    if (e.key === "Escape" && selectionCount(selection)) { e.stopPropagation(); publish(clearSelection()); return; }
    let next: number | undefined;
    if (e.key === "ArrowRight") next = Math.min(total - 1, focusIdx + 1);
    else if (e.key === "ArrowLeft") next = Math.max(0, focusIdx - 1);
    else if (e.key === "ArrowDown") next = Math.min(total - 1, focusIdx + cols);
    else if (e.key === "ArrowUp") next = Math.max(0, focusIdx - cols);
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = total - 1;
    else if (e.key === "PageDown") next = Math.min(total - 1, focusIdx + cols * 3);
    else if (e.key === "PageUp") next = Math.max(0, focusIdx - cols * 3);
    if (next !== undefined) {
      e.preventDefault();
      e.stopPropagation();
      setFocusIdx(next);
      pendingFocus.current = next;
      virt.scrollToIndex(Math.floor(next / cols), { align: "auto" });
      const it = items[next];
      if (it) publish(e.shiftKey ? selectRangeAt(relocateAnchor(selection, (a) => items.findIndex((x) => x?.id === a)), it.id, next, false) : selectOnly(it.id, next));
      return;
    }
    if (e.key === "Enter") { const it = items[focusIdx]; if (it) { e.stopPropagation(); onOpen(it); } return; }
    if (e.key.length === 1 && !mod && !e.altKey && e.key !== " ") {
      const now = Date.now();
      const buf = now - typeBuf.current.at < 800 ? typeBuf.current.text + e.key : e.key;
      typeBuf.current = { text: buf, at: now };
      const idx = typeAhead(buf, items.map((x) => x?.title ?? ""), buf.length === 1 ? focusIdx : focusIdx - 1);
      if (idx !== undefined) { e.stopPropagation(); setFocusIdx(idx); pendingFocus.current = idx; virt.scrollToIndex(Math.floor(idx / cols)); const it = items[idx]; if (it) publish(selectOnly(it.id, idx)); }
    }
  };

  return (
    <div ref={parentRef} className="view-body sized-cols" data-testid={`${testId ?? "grid"}-scroller`} style={{ "--tile-w": `${tileWidth}px`, ...gridVars(cols, colW, COL_GAP) } as React.CSSProperties}>
      {hasHeader ? <div ref={headRef} className="grid-header">{header}</div> : null}
      <div ref={gridRef} role="grid" aria-label={label} aria-multiselectable="true" aria-rowcount={rowCount} aria-colcount={cols} onKeyDown={onKey} data-testid={testId ?? "grid"} className="album-grid">
        {total === 0 && !loading ? <div className="empty" role="row"><div role="gridcell" className="empty-cell"><span className="empty-icon" aria-hidden="true"><Icon name={targetKind === "albums" ? "album" : targetKind === "artists" ? "artist" : "playlist"} size={32} /></span>{emptyMessage}</div></div> : null}
        <div style={{ height: virt.getTotalSize(), position: "relative" }}>
          {vrows.map((vr) => (
            <div key={vr.key} role="row" aria-rowindex={vr.index + 1} style={{ position: "absolute", top: 0, left: 0, right: 0, transform: `translateY(${vr.start - margin}px)`, height: vr.size, display: "grid", gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`, columnGap: COL_GAP, alignItems: "start", padding: "4px 0" }}>
              {Array.from({ length: cols }, (_, c) => {
                const i = vr.index * cols + c;
                if (i >= total) return <div key={c} role="presentation" />;
                const it = items[i];
                if (!it) return <div key={c} className="tile" role="gridcell" aria-busy="true" tabIndex={focusIdx === i ? 0 : -1} data-index={i}><div className="art" /><div className="t1 faint">…</div></div>;
                const selected = isSelected(selection, it.id, i);
                if (it.folder) {
                  return (
                    <div key={c} className={`tile folder-tile ${focusIdx === i ? "focused" : ""}`} role="gridcell" aria-label={`${t("playlists.folder")}: ${it.title}${it.subtitle ? `, ${it.subtitle}` : ""}`} aria-colindex={c + 1} tabIndex={focusIdx === i ? 0 : -1} data-index={i}
                      onFocus={(e) => { if (e.target === e.currentTarget && focusIdx !== i) setFocusIdx(i); }}
                      onClick={(e) => click(e, i, it)} onDoubleClick={() => onOpen(it)} onContextMenu={(e) => { if (onFolderMenu) onFolderMenu(e, it); else e.preventDefault(); }}
                      data-testid="grid-folder" data-id={it.id}>
                      <div className="art placeholder folder-art" aria-hidden="true"><Icon name="folder" size={48} /></div>
                      <div className="t1" title={it.title}>{it.title}</div>
                      {it.subtitle ? <div className="t2" title={it.subtitle}>{it.subtitle}</div> : null}
                    </div>
                  );
                }
                return (
                  <div
                    // Keyed by column, like the placeholder it replaces, so a tile that loads while focused keeps focus.
                    key={c}
                    className={`tile ${selected ? "selected" : ""} ${focusIdx === i ? "focused" : ""}`}
                    role="gridcell"
                    aria-selected={selected}
                    aria-label={it.subtitle ? `${it.title}, ${it.subtitle}` : it.title}
                    aria-colindex={c + 1}
                    tabIndex={focusIdx === i ? 0 : -1}
                    data-index={i}
                    onFocus={(e) => { if (e.target === e.currentTarget && focusIdx !== i) setFocusIdx(i); }}
                    onClick={(e) => click(e, i, it)}
                    onDoubleClick={() => onOpen(it)}
                    onContextMenu={(e) => { if (!isSelected(selection, it.id, i)) { publish(selectOnly(it.id, i)); void openContextMenu(e, { type: targetKind, data: { ids: [it.id] } } as ActionTarget); return; } void openContextMenu(e, targetFor(it, i)); }}
                    draggable
                    onDragStart={(e) => { if (dragFromControl(e)) { e.preventDefault(); return; } startLibraryDrag(e, targetFor(it, i), it.title, undefined, isSelected(selection, it.id, i) ? selectionCount(selection) : 1); }}
                    onDragEnd={endLibraryDrag}
                    // A playlist tile takes songs and albums dropped on it.
                    {...(targetKind === "playlists" ? playlistDropZone(it.id, it.title) : {})}
                    data-testid="grid-tile"
                    data-id={it.id}
                  >
                    <Artwork id={it.coverArt} size={300} round={it.round} alt="" dwell />
                    <div className="t1" title={it.title}>{it.title}</div>
                    {/* A space between the lines, so the text reads as words, as the label does ("title, subtitle"). */}
                    {it.subtitle ? <>{" "}<div className="t2" title={it.subtitle}>{it.subtitle}</div></> : null}
                    {it.badge ? <span className="badge tile-badge" style={{ position: "absolute", top: 10, left: 10 }}><Icon name={it.badge} size={11} title={it.badge === "pin" ? t("lists.pinned") : t("a11y.downloaded")} /></span> : null}
                    {/* Not a Tab stop: Enter opens, Shift+F10 has Play; the pointer gets the shortcut button. */}
                    {onPlay ? <button type="button" className="play" tabIndex={-1} aria-label={t("a11y.playItem", { title: it.title })} onClick={(e) => { e.stopPropagation(); onPlay(it); }} {...intent(it.id)}><Icon name="play" size={22} filled /></button> : null}
                  </div>
                );
              })}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
