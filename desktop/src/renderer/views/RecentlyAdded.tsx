import { useMemo, useRef, useState } from "react";
import type { ActionTarget } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { openContextMenu } from "../components/ContextMenu";
import { Tile, TileList } from "../components/Tile";
import { EmptyState } from "../components/EmptyState";
import { usePlaylistNamer } from "../lib/playlist-names";
import { loadLocal, saveLocal } from "../lib/local-settings";
import { useScrollMemory } from "../lib/scroll-memory";

/** How many of the newest albums the page lists (the Albums list, sorted by date added, has the rest). */
const ALBUMS = 100;
/** How many recently changed playlists it lists. */
const PLAYLISTS = 50;

type Show = "all" | "album" | "playlist";
const SHOWS: readonly Show[] = ["all", "album", "playlist"];
const SHOW_LABEL: Record<Show, "recentlyAdded.all" | "nav.albums" | "nav.playlists"> = { all: "recentlyAdded.all", album: "nav.albums", playlist: "nav.playlists" };
const SHOW_KEY = "recentlyAdded.show";

interface Item {
  kind: "album" | "playlist";
  id: string;
  title: string;
  subtitle?: string;
  coverArt?: string;
  at: number;
}

/**
 * Recently added: the albums newest to the server and the playlists changed most recently, newest
 * first in one grid, with All / Albums / Playlists chips (remembered on the device).
 */
export function RecentlyAdded() {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const names = usePlaylistNamer();
  const [show, setShow] = useState<Show>(() => {
    const v = loadLocal<string>(SHOW_KEY, "all");
    return SHOWS.includes(v as Show) ? (v as Show) : "all";
  });
  const albums = useQuery(() => ({ type: "albums", data: { server_id: "", artist_id: undefined, genre: undefined, sort: "dateAdded", descending: true, page: { offset: 0, limit: ALBUMS } } }), "albums", [serverId]);
  const playlists = useQuery(() => ({ type: "playlists", data: { server_id: "" } }), "playlists", [serverId]);
  const items = useMemo(() => {
    const out: Item[] = [];
    if (show !== "playlist") {
      // The server's own order (date added); an album without a date keeps its place after the dated ones.
      (albums.data?.items ?? []).forEach((a, i) => out.push({ kind: "album", id: a.id, title: a.name, subtitle: a.artist, coverArt: a.coverArt, at: a.created ?? -i }));
    }
    if (show !== "album") {
      const recent = [...(playlists.data ?? [])].filter((p) => p.changed ?? p.created).sort((a, b) => (b.changed ?? b.created ?? 0) - (a.changed ?? a.created ?? 0)).slice(0, PLAYLISTS);
      for (const p of recent) out.push({ kind: "playlist", id: p.id, title: names.name(p.name), subtitle: names.sub(p.name, t("library.kind.playlist")), coverArt: p.coverArt, at: p.changed ?? p.created ?? 0 });
    }
    // Stable: albums keep the server's order among themselves.
    return out.sort((a, b) => b.at - a.at);
  }, [albums.data, playlists.data, show, names]);
  const loading = (show !== "playlist" && albums.data === undefined && !albums.error) || (show !== "album" && playlists.data === undefined && !playlists.error);
  // Back returns to where the page was left, once the grid is in.
  const body = useRef<HTMLDivElement>(null);
  useScrollMemory(body, "recentlyAdded", !loading);
  const choose = (s: Show) => {
    setShow(s);
    saveLocal(SHOW_KEY, s);
  };
  const play = (it: Item) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: it.kind, data: { id: it.id } } as never, label: it.title, sort: "default", tracks: [] }, shuffle: false, saveOutgoing: true } } });
  const targetOf = (it: Item): ActionTarget => (it.kind === "album" ? { type: "albums", data: { ids: [it.id] } } : { type: "playlists", data: { ids: [it.id] } });
  return (
    <div className="view page-recent" data-testid="view-recentlyAdded">
      <div className="view-header">
        <h1 className="brand-type">{t("recentlyAdded.title")}</h1>
      </div>
      <div ref={body} className="view-body">
        <div className="filter-chips" role="group" aria-label={t("recentlyAdded.show")}>
          {SHOWS.map((s) => (
            <button key={s} type="button" className={`filter-chip ${show === s ? "on" : ""}`} aria-pressed={show === s} onClick={() => choose(s)} data-testid={`recent-chip-${s}`}>{t(SHOW_LABEL[s])}</button>
          ))}
        </div>
        {!loading && !items.length ? <EmptyState icon="schedule" message={t("recentlyAdded.empty")} testId="recent-empty" /> : (
          <TileList label={t("recentlyAdded.title")} className="grid" testId="recent-grid">
            {items.map((it) => (
              <Tile key={`${it.kind}:${it.id}`} title={it.title} subtitle={it.subtitle} coverArt={it.coverArt}
                onOpen={() => navigate({ view: it.kind, id: it.id })} onPlay={() => play(it)}
                onContextMenu={(e) => void openContextMenu(e, targetOf(it))} dragTarget={targetOf(it)} testId={`recent-${it.kind}`} />
            ))}
          </TileList>
        )}
      </div>
    </div>
  );
}
