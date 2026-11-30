import { useMemo, useRef, useState } from "react";
import type { Genre } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { openItemsMenu } from "../components/ContextMenu";
import { genreMenuItems } from "../lib/pin-menus";
import { useQuery } from "../store/queries";
import { EmptyState } from "../components/EmptyState";
import { TileList } from "../components/Tile";
import { ListGroups, ListSection, usePinnedIds, usePinsOf, useRecentHistory } from "../components/ListGroups";
import { SortMenu } from "../components/SortMenu";
import { loadListSort, saveListSort, sortGenres, type ListSort } from "../lib/list-sort";
import { recentGenres } from "../lib/list-groups";
import { refOf, refKey } from "../lib/track-ref";
import { useGridVars } from "../lib/grid-columns";
import { useScrollMemory } from "../lib/scroll-memory";

/** Genres: Pinned, the genres of the songs played lately, then all of them (sorted here; the core hands them over whole). */
export function Genres() {
  // Where the account's track ids are valid (`ytm` for YouTube Music): what a context's `source` names.
  const source = useApp((s) => s.account?.source ?? "");
  const navigate = useApp((s) => s.navigate);
  const [order, setOrder] = useState<ListSort>(() => loadListSort("genres"));
  const { data, loading } = useQuery(() => ({ type: "genres", data: { server_id: "" } }), "genres", [source]);
  const sorted = useMemo(() => sortGenres(data ?? [], order.sort, order.descending), [data, order]);
  const body = useRef<HTMLDivElement>(null);
  // Recent's cards take the grid's column size; Back returns to where the page was left.
  const vars = useGridVars(body, ".genre-grid");
  useScrollMemory(body, "genres", !!data);
  const tile = (g: Genre, testId: string) => (
    <li key={g.name} onContextMenu={(e) => openItemsMenu(e, genreMenuItems(g.name, source))}>
      <button type="button" className="genre-tile" data-roving onClick={() => navigate({ view: "genre", id: g.name })} data-testid={testId} style={{ "--genre-hue": genreHue(g.name) } as React.CSSProperties}>
        <span className="genre-name">{g.name}</span>
        <span className="genre-count small muted">{t("genres.count", { albums: g.albumCount, songs: g.songCount })}</span>
      </button>
    </li>
  );
  return (
    <div className="view" data-testid="view-genres">
      <div className="view-header"><h1 className="brand-type">{t("genres.title")}</h1>{data?.length ? <span className="muted count-chip">{data.length}</span> : null}</div>
      <div ref={body} className={`view-body ${vars ? "sized-cols" : ""}`} style={vars}>
        <GenreGroups genres={data ?? []} tile={tile} />
        <ListSection id="genres-all" title={t("genres.all")} actions={<SortMenu list="genres" value={order} onChange={(v) => { setOrder(v); saveListSort("genres", v); }} testId="genres-sort" />}>
          {!loading && !data?.length ? <EmptyState message={t("genres.empty")} icon="genre" /> : null}
          <TileList label={t("genres.all")} className="grid genre-grid">
            {sorted.map((g) => tile(g, "genre-tile"))}
          </TileList>
        </ListSection>
      </div>
    </div>
  );
}

function GenreGroups({ genres, tile }: { genres: Genre[]; tile: (g: Genre, testId: string) => React.ReactNode }) {
  const pins = usePinsOf("genre");
  const pinnedIds = usePinnedIds("genre");
  const history = useRecentHistory();
  const byName = useMemo(() => new Map(genres.map((g) => [g.name, g])), [genres]);
  const pinned = useMemo(() => pins.map((p) => byName.get(p.pin.id)).filter((g): g is Genre => !!g), [pins, byName]);
  // The history's songs don't carry their genre: read the songs (one query) for it.
  const refs = useMemo(() => [...new Map((history ?? []).map((h) => [refKey(refOf(h.track)), refOf(h.track)])).values()], [history]);
  const ids = useMemo(() => [...new Set(refs.map((r) => r.id))], [refs]);
  const tracks = useQuery(() => (refs.length ? { type: "tracksByIds", data: { tracks: refs } } : null), "trackList", [refs.map(refKey).join(",")]);
  const recent = useMemo(() => {
    const genreOf = new Map((tracks.data ?? []).map((tr) => [tr.id, tr.genre]));
    return recentGenres(ids, genreOf, new Set(byName.keys()), pinnedIds).map((n) => byName.get(n)!);
  }, [tracks.data, ids, byName, pinnedIds]);
  const asItems = (list: Genre[]) => list.map((g) => ({ key: g.name, title: g.name, open: () => undefined }));
  return (
    <ListGroups list="genres" pinned={asItems(pinned)} recent={asItems(recent)}
      render={(list, label, testId) => <TileList label={label} className="genre-row">{list.map((it) => tile(byName.get(it.key)!, testId))}</TileList>} />
  );
}

/** A stable hue per genre name, for the decorative shape on its card (never behind text). */
function genreHue(name: string): number {
  let h = 0;
  for (const ch of name) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return (h % 24) * 15;
}
