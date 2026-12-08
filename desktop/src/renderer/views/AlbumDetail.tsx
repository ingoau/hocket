import { useMemo, useRef, useState } from "react";
import { t } from "@shared/strings";
import { useApp, useSetting } from "../store/app";
import { SK } from "@shared/settings-keys";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { sameArtist, TrackTable, type ColumnId } from "../components/TrackTable";
import { DetailHead } from "../components/DetailHead";
import { Icon } from "../components/Icon";
import { Heart, Stars } from "../components/Stars";
import { openContextMenu, openItemsMenu, openMenuFromButton } from "../components/ContextMenu";
import { fmtDate, fmtDuration, fmtTime } from "../lib/format";
import { Tile } from "../components/Tile";
import { Shelf } from "../components/Shelf";
import { executeAction, type ActionContext } from "../store/actions";
import { releaseKind } from "../lib/release-kind";
import { offlineLabel } from "../components/OfflineBadge";
import { useAlbumDwellPrime, usePlayIntent } from "../lib/use-prime";
import type { AlbumResumePoint, SortOrder, Track } from "@core/api";
import { primeKey, refOf } from "../lib/track-ref";
import { isDefaultSort, loadViewSort, saveViewSort, sortedPositions } from "../lib/track-sort";
import { useScrollMemory } from "../lib/scroll-memory";

function resumeFraction(list: Track[], resume: AlbumResumePoint): number {
  const duration = list.find((t) => t.id === resume.trackId)?.durationMs || resume.durationMs;
  return duration > 0 ? Math.min(1, resume.positionMs / duration) : 0;
}

/** The album page's song menus: no Go to album (it is this page). */
const ALBUM_PAGE: ActionContext = { screen: "albumPage" };

/** The columns an album's table offers (the column menu), in their natural order. */
const ALBUM_COLUMNS: ColumnId[] = ["index", "art", "title", "artist", "album", "year", "genre", "rating", "love", "plays", "added", "bpm", "duration", "offline"];

export function AlbumDetail({ id }: { id: string }) {
  const serverId = useApp((s) => s.account?.id ?? "");
  const navigate = useApp((s) => s.navigate);
  const playing = useApp((s) => s.nowPlaying?.track.id);
  const isPlaying = useApp((s) => s.transport.position.isPlaying);
  const inThisAlbum = useApp((s) => {
    const kind = s.session?.context?.kind;
    return kind?.type === "album" && kind.data.id === id;
  });
  const album = useQuery(() => ({ type: "album", data: { id } }), "albumDetail", [id]);
  const tracks = useQuery(() => ({ type: "albumTracks", data: { id } }), "trackList", [id]);
  const a = album.data;
  const list = useMemo(() => tracks.data ?? [], [tracks.data]);
  // The album primer: 2 s on the page primes the album's start; resting on a
  // play button primes that track. Once per visit (a remount is a new visit).
  useAlbumDwellPrime(a?.id);
  const primer = usePlayIntent(`album:${id}`);
  const play = (start?: number, shuffle = false) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "album", data: { id } }, label: a?.name ?? "", sort: "default", tracks: [] }, startIndex: start, shuffle, saveOutgoing: true } } });
  const more = useQuery(() => (a?.artistId ? { type: "albums", data: { server_id: "", artist_id: a.artistId, genre: undefined, sort: "year", descending: true, page: { offset: 0, limit: 13 } } } : null), "albums", [a?.artistId, serverId]);
  const others = (more.data?.items ?? []).filter((x) => x.id !== id).slice(0, 12);
  const footnote = [a?.year ? t("album.released", { year: a.year }) : "", a?.created ? t("album.added", { date: fmtDate(a.created) }) : "", a?.playCount ? t("album.plays", { count: a.playCount }) : ""].filter(Boolean).join(" · ");
  // Downloaded or on its way; fully in the stream cache is not kept, so the button offers to download it.
  // The artist column names only the tracks by someone other than the album's artist (gone when
  // none are), or every track by the setting. Decided once the album is in, so it doesn't flash.
  const allArtists = useSetting(SK.displayAlbumTrackArtists, false);
  const resumeOn = useSetting(SK.resumeAlbums, true);
  const resumes = useApp((s) => s.albumResumes);
  const resume = resumeOn && !(inThisAlbum && isPlaying) ? resumes.find((p) => p.albumId === id) : undefined;
  const startOver = () => {
    bridge().dispatch({ type: "clearAlbumResume", data: { album_id: id } });
    play();
  };
  const anyOther = !!a && list.some((x) => !sameArtist(x.artist, a.artist));
  const showArtist = allArtists || anyOther;
  const columns = useMemo<ColumnId[]>(() => ["index", "title", ...(showArtist ? ["artist" as const] : []), "rating", "love", "plays", "duration", "offline"], [showArtist]);
  // A header click sorts the table (a view sort, remembered for every album); "#" is the album's own
  // order again. Sorted, a row plays the album in the order shown.
  const [viewSort, setViewSort] = useState(() => loadViewSort("album"));
  const chooseSort = (sort: SortOrder, descending: boolean) => { const v = { sort, descending }; setViewSort(v); saveViewSort("album", v); };
  const ownOrder = isDefaultSort(viewSort);
  const order = useMemo(() => (ownOrder ? undefined : sortedPositions(list, viewSort.sort, viewSort.descending)), [ownOrder, list, viewSort]);
  const shown = useMemo(() => (order ? order.map((i) => list[i]!) : list), [order, list]);
  const playRow = (i: number) => {
    if (!order) { play(i); return; }
    bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "album", data: { id } }, label: a?.name ?? "", sort: "default", tracks: shown.map(refOf) }, startIndex: i, shuffle: false, saveOutgoing: true } } });
  };
  const kept = a?.offline === "downloaded" || a?.offline === "downloading";
  const playOrResume = () => (resume ? bridge().dispatch({ type: "resumeAlbum", data: { album_id: id } }) : play());
  // Until the songs are in, the album's own count holds their place (no "No songs", no jump).
  const loadingTracks = tracks.data === undefined && !tracks.error;
  // Back returns to where the page was left, once everything that sets its height is in.
  const page = useRef<HTMLDivElement>(null);
  const settled = (q: { data?: unknown; error?: string }) => q.data !== undefined || q.error !== undefined;
  useScrollMemory(page, "album", !!a && !loadingTracks && (!a.artistId || settled(more)));
  return (
    <div ref={page} className="view detail-page" data-testid="view-album">
      <DetailHead coverArt={a?.coverArt} loading={!a && !album.error} title={a?.name ?? ""} barAction={<button type="button" className="btn primary detail-bar-play" aria-label={resume ? t("album.resume") : t("album.play")} title={resume ? t("album.resume") : t("album.play")} onClick={playOrResume} data-testid="album-bar-play"><Icon name={resume ? "resume" : "play"} size={22} filled /></button>} icon="album" onContextMenu={(e) => a && void openContextMenu(e, { type: "albums", data: { ids: [a.id] } }, { screen: "albumPage" })} testId="album-head" actions={
        <>
          <button type="button" className="btn primary fab album-play" aria-label={resume ? t("album.resumeMenu") : t("album.play")} onClick={playOrResume} onContextMenu={resume ? (e) => { e.preventDefault(); e.stopPropagation(); openItemsMenu(e, [{ id: "startOver", label: t("album.startOver"), icon: "refresh", enabled: true, run: startOver }]); } : undefined} {...primer.bind(resume ? undefined : primeKey(list[0]))} data-testid="album-play"><Icon name={resume ? "resume" : "play"} size={24} filled /> {resume ? t("album.resume") : t("album.play")}</button>
          <button type="button" className="btn icon" aria-label={t("album.shuffle")} title={t("album.shuffle")} onClick={() => play(undefined, true)} data-testid="album-shuffle"><Icon name="shuffle" size={24} /></button>
          {/* Every action is there from the start (inert until the album is in), so the row never reflows as it loads. */}
          <Heart size={24} on={!!a?.loved} onToggle={() => a && bridge().dispatch({ type: "setLoved", data: { targets: [{ type: "album", data: { id: a.id } }], loved: !a.loved } })} />
          <button type="button" className={`btn icon ${kept ? "on" : ""}`} aria-pressed={kept} aria-label={kept ? t("album.downloaded") : t("album.download")} title={kept ? t("album.downloaded") : t("album.download")} onClick={() => a && void executeAction(kept ? "unpin" : "download", { type: "albums", data: { ids: [a.id] } })} data-testid="album-download"><Icon name="download" size={24} filled={kept} /></button>
          <button type="button" className="btn icon" aria-label={t("misc.more")} aria-haspopup="menu" title={t("misc.more")} onClick={(e) => a && openMenuFromButton(e, { type: "albums", data: { ids: [a.id] } }, { screen: "albumPage" }, resume ? [{ id: "startOver", label: t("album.startOver"), icon: "refresh", enabled: true, run: startOver }] : undefined)} data-testid="album-more"><Icon name="more" /></button>
          <span className="spacer" />
          <div className="detail-rating" style={a ? undefined : { visibility: "hidden" }}>
            <span className="detail-rating-label" aria-hidden="true">{t("album.yourRating")}</span>
            <Stars value={a?.rating ?? 0} label={t("a11y.ratingOf", { title: a?.name ?? "" })} onChange={(r) => a && bridge().dispatch({ type: "setRating", data: { targets: [{ type: "album", data: { id: a.id } }], rating: r } })} />
          </div>
        </>
      }>
          {offlineLabel(a?.offline) ? <span className="eyebrow" data-testid="album-offline">{offlineLabel(a?.offline)}</span> : null}
          <h1>{a?.name ?? ""}</h1>
          <div className="detail-sub">
            <a href="#" className="plain-link" data-testid="album-artist" onClick={(e) => { e.preventDefault(); if (a?.artistId) navigate({ view: "artist", id: a.artistId }); }}>{a?.artist}</a>
            <span>{[a?.year, a?.genre, t("album.tracks", { count: a?.songCount ?? 0, duration: fmtDuration(a?.durationMs ?? 0) })].filter(Boolean).join(" · ")}</span>
          </div>
      </DetailHead>
      <div className="view-body">
        <section className="detail-section" aria-labelledby="album-tracks-title">
          <div className="detail-section-head">
            <h2 id="album-tracks-title">{t("album.tracksTitle")}</h2>
            <span className="muted">{t("album.tracks", { count: list.length, duration: fmtTime(list.reduce((n, x) => n + (x.durationMs ?? 0), 0)) })}</span>
          </div>
          <TrackTable context={ALBUM_PAGE} pageScroll discs={ownOrder} loading={loadingTracks} tracks={shown} total={loadingTracks ? (a?.songCount ?? 0) : list.length} columns={columns} available={ALBUM_COLUMNS} columnsKey="album" positions={order} sort={viewSort.sort as SortOrder} descending={viewSort.descending} onSort={chooseSort} omitArtist={allArtists ? undefined : (a?.artist ?? "")} scope={`album:${id}`} label={a?.name} onPlay={playRow} playingTrackId={playing} resumeTrackId={resume && playing !== resume.trackId ? resume.trackId : undefined} resumeFraction={resume ? resumeFraction(list, resume) : undefined} emptyMessage={t("songs.empty")} testId="album-tracks" primer={primer} />
          {footnote ? <div className="detail-footnote">{footnote}</div> : null}
        </section>
        {others.length && a ? (
          <section className="detail-section home-section" aria-labelledby="album-more-title" data-testid="album-more-by">
            <div className="detail-section-head">
              <h2 id="album-more-title">{t("album.moreBy", { artist: a.artist ?? "" })}</h2>
              {a.artistId ? <button type="button" className="btn view-more" onClick={() => navigate({ view: "artist", id: a.artistId! })} aria-label={t("album.viewMoreBy", { artist: a.artist ?? "" })}>{t("release.viewMore")}<Icon name="chevronRight" size={18} /></button> : null}
            </div>
            <Shelf label={t("album.moreBy", { artist: a.artist ?? "" })}>{others.map((al) => (
              <Tile key={al.id} title={al.name} subtitle={[al.year, t(`release.one.${releaseKind(al)}`)].filter(Boolean).join(" · ")} coverArt={al.coverArt} onOpen={() => navigate({ view: "album", id: al.id })} onContextMenu={(e) => void openContextMenu(e, { type: "albums", data: { ids: [al.id] } })} dragTarget={{ type: "albums", data: { ids: [al.id] } }} />
            ))}</Shelf>
          </section>
        ) : null}
      </div>
    </div>
  );
}
