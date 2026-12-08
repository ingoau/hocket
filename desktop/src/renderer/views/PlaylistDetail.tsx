import { useCallback, useRef } from "react";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { queryLibraryDeps } from "../store/library-changes";
import { bridge } from "../core/bridge";
import { TrackTable, usePagedTracks } from "../components/TrackTable";
import { DetailHead } from "../components/DetailHead";
import { Icon } from "../components/Icon";
import { openContextMenu, openMenuFromButton } from "../components/ContextMenu";
import { fmtDuration } from "../lib/format";
import { usePlayIntent } from "../lib/use-prime";
import { executeAction } from "../store/actions";
import { primeKey } from "../lib/track-ref";
import { useScrollMemory } from "../lib/scroll-memory";
import { dropOnPlaylist, playlistAccepts, playlistDropZone } from "../lib/playlist-drop";
import { usePlaylistNamer } from "../lib/playlist-names";

export function PlaylistDetail({ id }: { id: string }) {
  const serverId = useApp((s) => s.account?.id ?? "");
  const playing = useApp((s) => s.nowPlaying?.track.id);
  const pl = useQuery(() => ({ type: "playlist", data: { id } }), "playlistDetail", [id]);
  const fetchPage = useCallback(async (offset: number, limit: number) => {
    const r = await bridge().query({ type: "playlistTracks", data: { id, page: { offset, limit } } });
    if (r.type !== "tracks") throw new Error("bad result");
    return { items: r.data.items, total: r.data.total };
  }, [id]);
  const { rows, total, loaded, onNeedRange } = usePagedTracks(fetchPage, [id], queryLibraryDeps({ type: "playlistTracks", data: { id, page: { offset: 0, limit: 0 } } }));
  const p = pl.data;
  const name = usePlaylistNamer().name(p?.name ?? "");
  // Resting on a play button primes that track's start (the album primer, per track).
  const primer = usePlayIntent(`playlist:${id}`);
  const editable = !!p && !p.isSmart && p.isMine;
  // Your own playlist's name, description and public flag (smart ones too: only their songs are the rules').
  const edit = p?.isMine ? () => void executeAction("editPlaylist", { type: "playlists", data: { ids: [p.id] } }) : undefined;
  const play = (start?: number, shuffle = false) => bridge().dispatch({ type: "playContext", data: { args: { context: { source: serverId, kind: { type: "playlist", data: { id } }, label: name, sort: "default", tracks: [] }, startIndex: start, shuffle, saveOutgoing: true } } });
  const by = p?.owner ? t("playlist.by", { owner: p.owner }) : "";
  // Downloaded or on its way; fully in the stream cache is not kept, so the button offers to download it.
  const kept = p?.offline === "downloaded" || p?.offline === "downloading";
  // Back returns to where the page was left, once its songs (which set its height) are in.
  const page = useRef<HTMLDivElement>(null);
  useScrollMemory(page, "playlist", !!p && loaded);
  return (
    // Your own playlist takes songs, albums and queue rows dropped anywhere on it (at the end), or between its rows.
    <div ref={page} className="view detail-page" data-testid="view-playlist" {...(editable && p ? playlistDropZone(id, name) : {})}>
      <DetailHead coverArt={p?.coverArt} loading={!p && !pl.error} title={name} barAction={<button type="button" className="btn primary detail-bar-play" aria-label={t("album.play")} title={t("album.play")} onClick={() => play()} data-testid="playlist-bar-play"><Icon name="play" size={22} filled /></button>} icon="playlist" onContextMenu={(e) => p && void openContextMenu(e, { type: "playlists", data: { ids: [p.id] } })} testId="playlist-head" actions={
        <>
          <button type="button" className="btn primary fab" onClick={() => play()} {...primer.bind(primeKey(rows[0]))} data-testid="playlist-play"><Icon name="play" size={24} filled /> {t("album.play")}</button>
          <button type="button" className="btn icon" aria-label={t("album.shuffle")} title={t("album.shuffle")} onClick={() => play(undefined, true)} data-testid="playlist-shuffle"><Icon name="shuffle" size={24} /></button>
          <button type="button" className={`btn icon ${kept ? "on" : ""}`} aria-pressed={kept} aria-label={kept ? t("album.downloaded") : t("album.download")} title={kept ? t("album.downloaded") : t("album.download")} onClick={() => p && void executeAction(kept ? "unpin" : "download", { type: "playlists", data: { ids: [p.id] } })} data-testid="playlist-download"><Icon name="download" size={24} filled={kept} /></button>
          {edit ? <button type="button" className="btn icon" aria-label={t("playlist.edit")} title={t("playlist.edit")} onClick={edit} data-testid="playlist-edit"><Icon name="edit" size={24} /></button> : null}
          <button type="button" className="btn icon" aria-label={t("misc.more")} aria-haspopup="menu" title={t("misc.more")} onClick={(e) => p && openMenuFromButton(e, { type: "playlists", data: { ids: [p.id] } })} data-testid="playlist-more"><Icon name="more" /></button>
        </>
      }>
          {p ? <span className="eyebrow">{p.isSmart ? t("playlists.smart") : p.public ? t("playlist.public") : t("playlist.private")}</span> : null}
          <h1>{edit ? <button type="button" className="detail-title-edit" title={t("playlist.edit")} onClick={edit} data-testid="playlist-title-edit">{name}</button> : name}</h1>
          <div className="detail-sub"><span>{[by, t("playlist.tracks", { count: p?.songCount ?? 0, duration: fmtDuration(p?.durationMs ?? 0) })].filter(Boolean).join(" · ")}</span></div>
          {p?.comment ? <div className="detail-note selectable">{p.comment}</div> : null}
          {p?.isSmart ? <div className="detail-sub"><span><Icon name="info" size={12} /> {t("playlists.readOnly")}</span></div> : null}
      </DetailHead>
      <div className="view-body">
        <section className="detail-section" aria-labelledby="playlist-tracks-title">
          <div className="detail-section-head"><h2 id="playlist-tracks-title">{t("album.tracksTitle")}</h2></div>
          <TrackTable pageScroll loading={!loaded} tracks={rows} total={loaded ? total : (p?.songCount ?? 0)} columns={["position", "art", "title", "artist", "album", "love", "duration", "offline"]} scope={`playlist:${id}`} list={{ type: "playlistTracks", data: { id } }} label={p ? name : undefined} onNeedRange={onNeedRange} onPlay={(i) => play(i)} playingTrackId={playing} context={{ playlistId: id, screen: editable ? "playlist" : "list" }}
              onReorder={editable ? (indices, before) => bridge().dispatch({ type: "playlistMoveRows", data: { playlist_id: id, indices, before } }) : undefined}
              onDropItems={editable && p ? (d, at) => void dropOnPlaylist(d, id, name, at) : undefined} acceptsDrop={(d) => playlistAccepts(d, id)}
              onDelete={editable ? (indices) => bridge().dispatch({ type: "playlistRemove", data: { playlist_id: id, indices } }) : undefined}
              emptyMessage={t("songs.empty")} testId="playlist-tracks" primer={primer} />
        </section>
      </div>
    </div>
  );
}
