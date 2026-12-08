// Search results: chips to narrow to one kind (each with its count), then the
// library's matches — the first songs (all of them under Songs), albums,
// artists and playlists — and below them what only the server found.
import { useEffect, useMemo, useState } from "react";
import type { ActionTarget, LyricHit, SearchResults, SortOrder } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { bridge } from "../core/bridge";
import { TrackTable } from "../components/TrackTable";
import { LyricSnippet } from "../components/LyricSnippet";
import { useQuery } from "../store/queries";
import { Tile, TileList } from "../components/Tile";
import { Shelf } from "../components/Shelf";
import { openContextMenu } from "../components/ContextMenu";
import { playContext } from "./Home";
import { refOf, refKey } from "../lib/track-ref";
import { usePlaylistNamer } from "../lib/playlist-names";
import { boxBatchComplete, boxSearchFor } from "../lib/search-handoff";
import { isDefaultSort, loadViewSort, saveViewSort, sortedPositions } from "../lib/track-sort";

type Kind = "all" | "songs" | "lyrics" | "albums" | "artists" | "playlists";
const KINDS: Kind[] = ["all", "songs", "lyrics", "albums", "artists", "playlists"];
/** Songs shown under All before "See all songs". */
const PREVIEW = 5;

export function SearchView({ query }: { query: string }) {
  const navigate = useApp((s) => s.navigate);
  const names = usePlaylistNamer();
  const serverBatch = useApp((s) => s.lastServerSearch);
  const [kind, setKind] = useState<Kind>("all");
  // Opened from the search box on its query: take its request over. Its server
  // batch shows at once, and when it was the whole answer the server isn't asked again;
  // otherwise this page's larger search replaces the box's under the same id.
  const box = useMemo(() => boxSearchFor(query), [query]);
  const reuse = box;
  const boxBatch = useMemo(() => {
    const b = useApp.getState().lastServerSearch;
    return reuse && b?.fromServer && b.requestId === reuse.id ? b : undefined;
  }, [reuse]);
  const askServer = !(boxBatch && boxBatchComplete(boxBatch));
  // One request id per query, so a late server batch for the previous query is ignored.
  const reqId = useMemo(() => reuse?.id ?? `sv-${Date.now()}-${query}`, [query, reuse]);
  const local = useQuery(() => ({ type: "search", data: { server_id: "", query, limit: 100, include_server: askServer, request_id: reqId } }), "search", [query, askServer], { static: true });
  const [server, setServer] = useState<SearchResults | undefined>(boxBatch);
  useEffect(() => { setKind("all"); setServer(boxBatch); }, [query, boxBatch]);
  useEffect(() => { if (serverBatch?.requestId === reqId && serverBatch.fromServer) setServer(serverBatch); }, [serverBatch, reqId]);
  const found = local.data;
  const refs = [...(found?.tracks ?? []), ...(server?.tracks ?? [])].map(refOf);
  const tracks = useQuery(() => (refs.length ? { type: "tracksByIds", data: { tracks: refs } } : null), "trackList", [refs.map(refKey).join(",")], { static: true });
  const foundSongs = tracks.data;
  // A header click sorts the songs here (they are all loaded); "default" is the order they were found in.
  const [viewSort, setViewSort] = useState(() => loadViewSort("search"));
  const chooseSort = (sort: SortOrder, descending: boolean) => { const v = { sort, descending }; setViewSort(v); saveViewSort("search", v); };
  const order = useMemo(() => (isDefaultSort(viewSort) ? undefined : sortedPositions(foundSongs ?? [], viewSort.sort, viewSort.descending)), [foundSongs, viewSort]);
  /** The songs in the order shown; the "#" column (`positions`) keeps each one's place in the found order. */
  const songs = useMemo(() => {
    const all = foundSongs ?? [];
    return order ? order.map((i) => all[i]!) : all;
  }, [foundSongs, order]);
  const albums = [...(found?.albums ?? []), ...(server?.albums ?? [])];
  const artists = [...(found?.artists ?? []), ...(server?.artists ?? [])];
  const playlists = [...(found?.playlists ?? []), ...(server?.playlists ?? [])];
  const lyricHits = found?.lyrics ?? [];
  const counts: Record<Kind, number> = { all: songs.length + albums.length + artists.length + playlists.length + lyricHits.length, songs: songs.length, lyrics: lyricHits.length, albums: albums.length, artists: artists.length, playlists: playlists.length };
  const show = (k: Kind) => (kind === "all" || kind === k) && counts[k] > 0;
  const shownSongs = kind === "songs" ? songs : songs.slice(0, PREVIEW);
  const shownOrder = kind === "songs" ? order : order?.slice(0, PREVIEW);
  const shownLyrics = kind === "lyrics" ? lyricHits : lyricHits.slice(0, PREVIEW);
  const play = (i: number) => bridge().dispatch({ type: "playTracks", data: { tracks: songs.map(refOf), start_index: i, label: query, shuffle: false } });
  const playLyric = (hit: LyricHit) => {
    const i = Math.max(0, lyricHits.findIndex((h) => h.track.id === hit.track.id));
    bridge().dispatch({ type: "playTracks", data: { tracks: lyricHits.map((h) => refOf(h.track)), start_index: i, label: query, shuffle: false, start_position_ms: hit.startMs ?? 0 } });
  };
  const nothing = !!found && counts.all === 0 && !!server;
  return (
    <div className="view page-search" data-testid="view-search">
      <div className="view-header search-header"><h1>{query}</h1>{found ? <span className="muted" data-testid="search-count">{t(counts.all === 1 ? "search.resultsOne" : "search.results", { count: counts.all })}</span> : null}</div>
      <div className="search-kinds" role="group" aria-label={t("search.kinds")} data-testid="search-kinds">
        {/* A kind with nothing found isn't offered (lyrics always is: it says where it looked). */}
        {KINDS.filter((k) => k === "all" || k === "lyrics" || k === kind || counts[k] > 0).map((k) => (
          <button key={k} type="button" className={`search-kind ${kind === k ? "on" : ""}`} aria-pressed={kind === k} onClick={() => setKind(k)} data-testid={`search-kind-${k}`}>
            {t(`search.kind.${k}`)}{k !== "all" ? <span className="search-kind-count">{counts[k]}</span> : null}
          </button>
        ))}
      </div>
      <div className="view-body" style={{ display: "flex", flexDirection: "column", gap: 20 }}>
        {nothing && kind !== "lyrics" ? <p className="muted search-nothing" data-testid="search-nothing">{t("search.noResults", { query })}</p> : null}
        {kind === "lyrics" && lyricHits.length === 0 ? <p className="muted search-nothing" data-testid="search-lyrics-none">{t("search.lyricsNone")}</p> : null}
        {show("songs") ? (
          <section className="search-songs" aria-labelledby="search-tracks" style={kind === "songs" ? { flex: 1, minHeight: 300, display: "flex", flexDirection: "column" } : { display: "flex", flexDirection: "column", flex: "none" }}>
            <div className="search-section-head">
              <h2 className="section-heading" id="search-tracks">{t("search.tracks")}</h2>
              {kind === "all" && songs.length > PREVIEW ? <button type="button" className="btn text sm" onClick={() => setKind("songs")} data-testid="search-see-all-songs">{t("search.seeAllSongs", { count: songs.length })}</button> : null}
            </div>
            <TrackTable tracks={shownSongs} total={shownSongs.length} columns={["art", "title", "artist", "album", "love", "offline", "duration"]} available={["position", "art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "added", "bpm", "offline", "duration"]} columnsKey="search" scope={`search:${query}`} positions={shownOrder} sort={viewSort.sort as SortOrder} descending={viewSort.descending} onSort={chooseSort} label={t("search.tracks")} onPlay={(i) => play(i)} emptyMessage={t("search.noResults", { query })} />
          </section>
        ) : null}
        {show("lyrics") ? (
          <section className="search-lyrics" aria-label={t("search.lyricsScope")} data-testid="search-lyrics">
            <div className="search-section-head">
              <h2 className="section-heading" id="search-lyrics">{t("search.lyrics")}</h2>
              {kind === "all" && lyricHits.length > PREVIEW ? <button type="button" className="btn text sm" onClick={() => setKind("lyrics")} data-testid="search-see-all-lyrics">{t("search.seeAllLyrics", { count: lyricHits.length })}</button> : null}
            </div>
            <p className="small muted search-lyrics-note" data-testid="search-lyrics-scope">{t("search.lyricsScope")}</p>
            <div className="lyric-hits">
              {shownLyrics.map((hit) => (
                <button key={hit.track.id} type="button" className="lyric-hit" onClick={() => playLyric(hit)} data-testid="lyric-hit">
                  <span className="lyric-hit-title">{hit.track.title}</span>
                  <span className="muted lyric-hit-by">{[hit.track.artist, hit.track.album].filter(Boolean).join(" · ")}</span>
                  <LyricSnippet line={hit.line} start={hit.matchStart} end={hit.matchEnd} />
                </button>
              ))}
            </div>
          </section>
        ) : null}
        {show("albums") ? (
          <section className="home-section" aria-labelledby="search-albums">
            <h2 className="section-heading" id="search-albums">{t("search.albums")}</h2>
            <Tiles label={t("search.albums")} grid={kind === "albums"}>{albums.map((a) => {
              const target: ActionTarget = { type: "albums", data: { ids: [a.id] } };
              return <Tile key={a.id} title={a.name} subtitle={a.artist} coverArt={a.coverArt} onOpen={() => navigate({ view: "album", id: a.id })} onPlay={() => playContext(a.serverId, { type: "album", data: { id: a.id } }, a.name)} onContextMenu={(e) => void openContextMenu(e, target)} dragTarget={target} />;
            })}</Tiles>
          </section>
        ) : null}
        {show("artists") ? (
          <section className="home-section" aria-labelledby="search-artists">
            <h2 className="section-heading" id="search-artists">{t("search.artists")}</h2>
            <Tiles label={t("search.artists")} grid={kind === "artists"}>{artists.map((a) => {
              const target: ActionTarget = { type: "artists", data: { ids: [a.id] } };
              return <Tile key={a.id} title={a.name} subtitle={t("search.albumCount", { count: a.albumCount })} coverArt={a.coverArt} round onOpen={() => navigate({ view: "artist", id: a.id })} onPlay={() => playContext(a.serverId, { type: "artist", data: { id: a.id } }, a.name)} onContextMenu={(e) => void openContextMenu(e, target)} dragTarget={target} />;
            })}</Tiles>
          </section>
        ) : null}
        {show("playlists") ? (
          <section className="home-section" aria-labelledby="search-playlists">
            <h2 className="section-heading" id="search-playlists">{t("search.playlists")}</h2>
            <Tiles label={t("search.playlists")} grid={kind === "playlists"}>{playlists.map((p) => {
              const target: ActionTarget = { type: "playlists", data: { ids: [p.id] } };
              const name = names.name(p.name);
              return <Tile key={p.id} title={name} subtitle={names.sub(p.name, t("search.songCount", { count: p.songCount }))} coverArt={p.coverArt} onOpen={() => navigate({ view: "playlist", id: p.id })} onPlay={() => playContext(p.serverId, { type: "playlist", data: { id: p.id } }, name)} onContextMenu={(e) => void openContextMenu(e, target)} dragTarget={target} />;
            })}</Tiles>
          </section>
        ) : null}
        {found && !server && kind !== "lyrics" ? <p className="small muted search-asking" data-testid="search-asking">{t("search.searching")}</p> : null}
      </div>
    </div>
  );
}

/** A kind's results: a shelf under All, every one of them in a grid when narrowed to that kind. */
function Tiles({ label, grid, children }: { label: string; grid: boolean; children: React.ReactNode }) {
  return grid ? <TileList label={label} className="grid">{children}</TileList> : <Shelf label={label}>{children}</Shelf>;
}
