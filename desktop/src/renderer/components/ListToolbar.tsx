// A list's toolbar (Songs): the filled Play (the page's one accent element), Shuffle, Filter with a
// removable chip per active filter (and Clear all), a find-in-list box, and the sort button at the
// end. Play and Shuffle act on the whole list as filtered and sorted; with rows selected they read
// "Play 12" / "Shuffle 12" and act on those. The Filter popover applies each choice at once.
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { t } from "@shared/strings";
import { Icon } from "./Icon";
import { activeFilters, withoutFilter, type SongFilter } from "../lib/song-filter";

export interface ListToolbarProps {
  /** The list's name, for the toolbar's accessible name ("Songs toolbar"). */
  name: string;
  /** Selected rows: Play and Shuffle act on them when there are any. */
  selected: number;
  onPlay: () => void;
  onShuffle: () => void;
  filter: SongFilter;
  onFilter: (f: SongFilter) => void;
  /** The genres the Genre filter offers. */
  genres: readonly string[];
  find: string;
  onFind: (text: string) => void;
  /** The sort control (SortMenu), at the toolbar's end. */
  sort: ReactNode;
  testId: string;
}

export function ListToolbar({ name, selected, onPlay, onShuffle, filter, onFilter, genres, find, onFind, sort, testId }: ListToolbarProps) {
  const chips = activeFilters(filter);
  const [open, setOpen] = useState(false);
  const filterButton = useRef<HTMLButtonElement>(null);
  return (
    <div className="list-toolbar" role="toolbar" aria-label={t("listbar.label", { list: name })} data-testid={testId}>
      <PlayButtons selected={selected} onPlay={onPlay} onShuffle={onShuffle} testId={testId} />
      <button ref={filterButton} type="button" className={`btn tonal list-filter${chips.length ? " on" : ""}${open ? " open" : ""}`} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen((o) => !o)} data-testid={`${testId}-filter`}>
        <Icon name="filter" size={18} />{t("listbar.filter")}
      </button>
      {chips.length ? (
        <ul className="plain-list list-chips" aria-label={t("listbar.filters")} data-testid={`${testId}-chips`}>
          {chips.map((c) => (
            <li key={c.key}>
              <button type="button" className="filter-chip on" aria-label={t("listbar.remove", { filter: c.label })} onClick={() => onFilter(withoutFilter(filter, c.key))} data-testid="filter-chip" data-filter={c.key}>
                {c.label}<Icon name="close" size={14} />
              </button>
            </li>
          ))}
          <li><button type="button" className="filter-chip clear" aria-label={t("listbar.clearLabel")} onClick={() => onFilter({})} data-testid="filter-clear">{t("listbar.clear")}</button></li>
        </ul>
      ) : null}
      <span className="spacer" />
      <FindBox value={find} onChange={onFind} testId={`${testId}-find`} />
      {sort}
      {open ? <FilterPopover anchor={filterButton} filter={filter} onFilter={onFilter} genres={genres} onClose={(refocus) => { setOpen(false); if (refocus) filterButton.current?.focus({ preventScroll: true }); }} testId={`${testId}-filter-pop`} /> : null}
    </div>
  );
}

/** Play (filled, the accent) and Shuffle; "Play 12" / "Shuffle 12" while rows are selected. */
export function PlayButtons({ selected, onPlay, onShuffle, compact = false, testId }: { selected: number; onPlay: () => void; onShuffle: () => void; compact?: boolean; testId: string }) {
  const n = selected;
  return (
    <>
      <button type="button" className={`btn primary list-play${compact ? " compact" : ""}`} aria-label={n ? t("listbar.playSelected", { count: n }) : t("listbar.play")} onClick={onPlay} data-testid={`${testId}-play`}>
        <Icon name="play" size={compact ? 20 : 20} filled />{compact ? null : <span>{n ? t("listbar.playCount", { count: n }) : t("listbar.play")}</span>}
      </button>
      <button type="button" className={`btn tonal list-shuffle${compact ? " compact" : ""}`} aria-label={n ? t("listbar.shuffleSelected", { count: n }) : t("listbar.shuffle")} onClick={onShuffle} data-testid={`${testId}-shuffle`}>
        <Icon name="shuffle" size={18} />{compact ? null : <span>{n ? t("listbar.shuffleCount", { count: n }) : t("listbar.shuffle")}</span>}
      </button>
    </>
  );
}

/** Find in the list: filters it as you type (a moment after the last key). Escape clears it. */
function FindBox({ value, onChange, testId }: { value: string; onChange: (v: string) => void; testId: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  useEffect(() => {
    if (text === value) return;
    const id = setTimeout(() => onChange(text), 250);
    return () => clearTimeout(id);
  }, [text]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <label className="list-find">
      <Icon name="search" size={18} />
      <input type="search" value={text} placeholder={t("listbar.find")} aria-label={t("listbar.find")} spellCheck={false}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Escape" && text) { e.stopPropagation(); setText(""); onChange(""); } }}
        data-testid={testId} />
    </label>
  );
}

const POP_W = 300;

/** The Filter popover: each choice applies at once; Escape, Done or a click outside closes it. */
function FilterPopover({ anchor, filter, onFilter, genres, onClose, testId }: { anchor: React.RefObject<HTMLButtonElement | null>; filter: SongFilter; onFilter: (f: SongFilter) => void; genres: readonly string[]; onClose: (refocus: boolean) => void; testId: string }) {
  const pop = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState<{ left: number; top: number } | undefined>(undefined);
  const id = useId();
  useLayoutEffect(() => {
    const place = () => {
      const r = anchor.current?.getBoundingClientRect();
      if (!r) return;
      setAt({ left: Math.max(8, Math.min(r.left, window.innerWidth - POP_W - 8)), top: r.bottom + 6 });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => { window.removeEventListener("resize", place); window.removeEventListener("scroll", place, true); };
  }, [anchor]);
  useEffect(() => { pop.current?.querySelector<HTMLElement>("input, select, button")?.focus({ preventScroll: true }); }, [!!at]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const down = (e: PointerEvent) => {
      const target = e.target as Node;
      if (pop.current?.contains(target) || anchor.current?.contains(target)) return;
      onClose(false);
    };
    window.addEventListener("pointerdown", down, true);
    return () => window.removeEventListener("pointerdown", down, true);
  }, [anchor, onClose]);
  const set = (patch: Partial<SongFilter>) => {
    const next: SongFilter = { ...filter, ...patch };
    for (const k of Object.keys(next) as (keyof SongFilter)[]) if (next[k] === undefined || next[k] === false || next[k] === "") delete next[k];
    onFilter(next);
  };
  const yearOf = (v: string): number | undefined => {
    const n = Number.parseInt(v, 10);
    return Number.isFinite(n) && n >= 0 && n <= 9999 ? n : undefined;
  };
  if (!at) return null;
  return createPortal(
    <div ref={pop} className="menu filter-pop" role="dialog" aria-labelledby={`${id}-h`} style={{ left: at.left, top: at.top, width: POP_W }} data-testid={testId}
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(true); }
        // Keys typed here are the form's, not the app's shortcuts.
        e.stopPropagation();
      }}>
      <div className="menu-heading" id={`${id}-h`}>{t("listbar.filter")}</div>
      <label className="filter-row check"><input type="checkbox" checked={!!filter.loved} onChange={(e) => set({ loved: e.target.checked })} data-testid="filter-loved" /><Icon name="heart" size={18} />{t("songfilter.loved")}</label>
      <label className="filter-row check"><input type="checkbox" checked={!!filter.downloaded} onChange={(e) => set({ downloaded: e.target.checked })} data-testid="filter-downloaded" /><Icon name="download" size={18} />{t("songfilter.downloaded")}</label>
      <label className="filter-row"><span>{t("songfilter.genre")}</span>
        <select value={filter.genre ?? ""} onChange={(e) => set({ genre: e.target.value || undefined })} data-testid="filter-genre">
          <option value="">{t("songfilter.anyGenre")}</option>
          {filter.genre && !genres.includes(filter.genre) ? <option value={filter.genre}>{filter.genre}</option> : null}
          {genres.map((g) => <option key={g} value={g}>{g}</option>)}
        </select>
      </label>
      <fieldset className="filter-row years">
        <legend>{t("songfilter.year")}</legend>
        <label><span className="sr-only">{t("songfilter.year")} </span>{t("songfilter.yearFrom")}<YearInput value={filter.yearFrom} onApply={(v) => set({ yearFrom: v })} parse={yearOf} testId="filter-year-from" /></label>
        <label><span className="sr-only">{t("songfilter.year")} </span>{t("songfilter.yearTo")}<YearInput value={filter.yearTo} onApply={(v) => set({ yearTo: v })} parse={yearOf} testId="filter-year-to" /></label>
      </fieldset>
      <label className="filter-row"><span>{t("songfilter.rating")}</span>
        <select value={filter.rating ?? 0} onChange={(e) => set({ rating: Number(e.target.value) || undefined })} data-testid="filter-rating">
          <option value={0}>{t("songfilter.anyRating")}</option>
          {[1, 2, 3, 4, 5].map((n) => <option key={n} value={n}>{t("songfilter.ratingAtLeast", { n })}</option>)}
        </select>
      </label>
      <div className="filter-actions"><button type="button" className="btn tonal" onClick={() => onClose(true)} data-testid="filter-done">{t("songfilter.done")}</button></div>
    </div>,
    document.body,
  );
}

/**
 * A year bound: typed freely, applied on Enter or when the field is left, not on every keystroke
 * (each partial year, "1", "19", "199", would otherwise filter the list on its way to "1990").
 */
function YearInput({ value, onApply, parse, testId }: { value: number | undefined; onApply: (v: number | undefined) => void; parse: (v: string) => number | undefined; testId: string }) {
  const [draft, setDraft] = useState(value === undefined ? "" : String(value));
  // The filter changed elsewhere (a chip removed): show it.
  useEffect(() => setDraft(value === undefined ? "" : String(value)), [value]);
  const apply = () => {
    const next = parse(draft);
    if (next !== value) onApply(next);
    else setDraft(value === undefined ? "" : String(value));
  };
  // Closing the popover by clicking outside unmounts the field before it blurs: apply what was typed then.
  const latest = useRef({ draft, value, onApply, parse });
  latest.current = { draft, value, onApply, parse };
  useEffect(() => () => {
    const { draft: d, value: v, onApply: a, parse: p } = latest.current;
    const next = p(d);
    if (next !== v) a(next);
  }, []);
  return (
    <input type="number" inputMode="numeric" min={0} max={9999} value={draft} onChange={(e) => setDraft(e.target.value)}
      onBlur={apply} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); apply(); } }} data-testid={testId} />
  );
}
