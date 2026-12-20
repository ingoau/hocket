// Modal dialogs: prompt, confirm, the playlist editing ones (PlaylistDialogs.tsx), shared links, add-to-playlist, sleep timer, Connect picker, track info, Save to Coordinator, sign in again.
import { useEffect, useRef, useState } from "react";
import type { Album, RefreshOptions, DeviceInfo, ShareLink, TrackRef } from "@core/api";
import { t } from "@shared/strings";
import { folderLabel, nameInFolder } from "@shared/playlist-folders";
import { useApp, useSetting } from "../store/app";
import { SK } from "@shared/settings-keys";
import { formatShareLinks, shareFormatOf } from "../lib/share";
import { showToast } from "../lib/ui-toast";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { fmtBytes, fmtDate, fmtDuration, fmtRelative, fmtTime } from "../lib/format";
import { Artwork } from "./Artwork";
import { Icon } from "./Icon";
import { deviceIcon } from "./ConnectPill";
import { Slider, Switch } from "./controls";
import { useVolumeControl } from "../lib/volume";
import { SongInfo } from "./SongInfo";
import { ReportDialog } from "./ReportDialog";
import { SignInAgainDialog } from "./SignInAgain";
import { trapTab, useReturnFocus } from "../lib/focus";
import { usePresence } from "../lib/presence";
import { LyricsCardDialog } from "./LyricsCardDialog";
import { EditPlaylistDialog, MoveToFolderDialog, PlaylistCoverDialog, SortPlaylistDialog } from "./PlaylistDialogs";

export function Dialogs() {
  const live = useApp((s) => s.dialog);
  const close = useApp((s) => s.closeDialog);
  const ref = useRef<HTMLDivElement>(null);
  // The closed dialog stays mounted, inert, while its exit plays; focus goes
  // back and the Connect picker closes on the live state, not the animation.
  const { value: dialog, closing, motion, exitProps } = usePresence(live, ref);
  useReturnFocus(!!live);
  useEffect(() => {
    if (!live) return;
    // Initial focus: what the dialog marks (a safe button, the device playing), else the field, else the first control.
    const root = ref.current;
    const first = root?.querySelector<HTMLElement>("[data-autofocus]") ?? root?.querySelector<HTMLElement>("input, textarea, select") ?? root?.querySelector<HTMLElement>("button, [tabindex='0']");
    first?.focus();
    if (live.kind === "connect") return () => bridge().dispatch({ type: "closeHandoffPicker" });
    return undefined;
  }, [live]);
  if (!dialog) return null;
  const onKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    trapTab(e);
  };
  // The Play on popover rises from the player bar, whose height varies (taller in the narrow layout).
  const playerTop = dialog.kind === "connect" ? document.querySelector('[data-testid="player-bar"]')?.getBoundingClientRect().top : undefined;
  const popoverStyle = playerTop !== undefined ? ({ "--popover-bottom": `${Math.max(0, window.innerHeight - playerTop)}px` } as React.CSSProperties) : undefined;
  return (
    <div className={`overlay ${dialog.kind === "connect" ? "overlay-popover" : ""} ${closing ? "closing" : ""}`} style={popoverStyle} inert={closing} onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div {...exitProps} className={`dialog ${dialog.kind === "trackInfo" ? "dialog-wide" : ""} ${dialog.kind === "shareLinks" ? "dialog-share" : ""} ${dialog.kind === "report" ? "dialog-report" : ""} ${dialog.kind === "lyricsCard" ? "dialog-lyrics-card" : ""} ${dialog.kind === "connect" ? "dialog-popover connect-popover" : ""} ${motion}`} role={dialog.kind === "confirm" ? "alertdialog" : "dialog"} aria-modal="true" aria-labelledby="dialog-title" aria-describedby={dialog.kind === "confirm" ? "dialog-message" : undefined} onKeyDown={onKey} data-testid={`dialog-${dialog.kind}`}>
        {dialog.kind === "prompt" ? <Prompt {...dialog} /> : null}
        {dialog.kind === "newPlaylist" ? <NewPlaylist tracks={dialog.tracks} initial={dialog.initial} folder={dialog.folder} newFolder={dialog.newFolder} /> : null}
        {dialog.kind === "editPlaylist" ? <EditPlaylistDialog playlistId={dialog.playlistId} /> : null}
        {dialog.kind === "playlistCover" ? <PlaylistCoverDialog playlistId={dialog.playlistId} /> : null}
        {dialog.kind === "moveToFolder" ? <MoveToFolderDialog playlistIds={dialog.playlistIds} /> : null}
        {dialog.kind === "sortPlaylist" ? <SortPlaylistDialog playlistId={dialog.playlistId} /> : null}
        {dialog.kind === "confirm" ? <Confirm {...dialog} /> : null}
        {dialog.kind === "refreshServer" ? <RefreshServerDialog /> : null}
        {dialog.kind === "sleepTimer" ? <SleepTimerDialog /> : null}
        {dialog.kind === "connect" ? <ConnectDialog /> : null}
        {dialog.kind === "trackInfo" ? <SongInfo track={dialog.track} /> : null}
        {dialog.kind === "albumInfo" ? <AlbumInfo albumId={dialog.albumId} /> : null}
        {dialog.kind === "report" ? <ReportDialog allDevices={dialog.allDevices} /> : null}
        {dialog.kind === "signInAgain" ? <SignInAgainDialog /> : null}
        {dialog.kind === "shareLinks" ? <ShareLinksDialog links={dialog.links} /> : null}
        {dialog.kind === "lyricsCard" ? <LyricsCardDialog track={dialog.track} lines={dialog.lines} selected={dialog.selected} /> : null}
      </div>
    </div>
  );
}

function Prompt({ title, label, initial, confirmLabel, allowEmpty, onConfirm }: { title: string; label: string; initial?: string; confirmLabel?: string; allowEmpty?: boolean; onConfirm: (v: string) => void }) {
  const close = useApp((s) => s.closeDialog);
  const [value, setValue] = useState(initial ?? "");
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!allowEmpty && !value.trim()) return;
    onConfirm(value.trim());
    close();
  };
  return (
    <form onSubmit={submit}>
      <h2 className="dialog-title" id="dialog-title">{title}</h2>
      <label>
        {label}
        <input className="input" value={value} onChange={(e) => setValue(e.target.value)} data-testid="prompt-input" />
      </label>
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" disabled={!allowEmpty && !value.trim()}>{confirmLabel ?? t("dialog.ok")}</button>
      </div>
    </form>
  );
}

/**
 * New playlist; from inside a playlist folder ([folder]), it goes in that folder. As New folder
 * ([newFolder]) it asks for the folder's name too, and makes the playlist in it: a folder is only
 * there while a playlist is in it.
 */
function NewPlaylist({ tracks, initial, folder, newFolder }: { tracks: TrackRef[]; initial?: string; folder?: string[]; newFolder?: boolean }) {
  const close = useApp((s) => s.closeDialog);
  const signedIn = useApp((s) => !!s.account);
  const [value, setValue] = useState(initial ?? "");
  const [folderName, setFolderName] = useState("");
  const ready = !!value.trim() && (!newFolder || !!folderName.trim());
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready || !signedIn) return;
    // One folder level: a slash typed in its name is part of the name.
    const path = newFolder ? [...(folder ?? []), folderName.trim()] : folder;
    bridge().dispatch({ type: "createPlaylist", data: { name: path ? nameInFolder(path, value.trim()) : value.trim(), tracks } });
    close();
  };
  return (
    <form onSubmit={submit}>
      <h2 className="dialog-title" id="dialog-title">{newFolder ? t("playlists.newFolderTitle") : t("dialog.newPlaylist")}</h2>
      {folder ? <p className="dialog-body" data-testid="new-playlist-folder">{t("dialog.newPlaylistIn", { folder: folderLabel(folder) })}</p> : null}
      {newFolder ? (
        <>
          <p className="dialog-body">{t("playlists.newFolderBody")}</p>
          <label>
            {t("dialog.folderName")}
            <input className="input" value={folderName} onChange={(e) => setFolderName(e.target.value)} data-testid="new-folder-name" />
          </label>
        </>
      ) : null}
      <label>
        {newFolder ? t("playlists.firstPlaylistName") : t("dialog.playlistName")}
        <input className="input" value={value} onChange={(e) => setValue(e.target.value)} data-testid="prompt-input" />
      </label>
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" disabled={!ready} data-testid="new-playlist-ok">{t("dialog.ok")}</button>
      </div>
    </form>
  );
}

function Confirm({ title, message, confirmLabel, destructive, onConfirm }: { title: string; message: string; confirmLabel?: string; destructive?: boolean; onConfirm: () => void }) {
  const close = useApp((s) => s.closeDialog);
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{title}</h2>
      <p className="dialog-body" id="dialog-message">{message}</p>
      <div className="buttons">
        <button type="button" className="btn" onClick={close} data-autofocus>{t("dialog.cancel")}</button>
        <button type="button" className={`btn ${destructive ? "danger" : "primary"}`} onClick={() => { onConfirm(); close(); }} data-testid="confirm-ok">{confirmLabel ?? t("dialog.confirm")}</button>
      </div>
    </>
  );
}

function RefreshServerDialog() {
  const close = useApp((s) => s.closeDialog);
  const account = useApp((s) => s.account);
  const { data: storage } = useQuery(() => ({ type: "storage" }), "storage", [], { static: true });
  const [selection, setSelection] = useState<RefreshOptions>(() => ({
    library: !!account?.features.librarySync, artwork: !!account?.features.coverArt,
    lyrics: !!account?.features.lyrics, artistInfo: account?.kind === "navidrome", audio: false,
  }));
  const option = (key: keyof RefreshOptions, label: string, bytes?: number) => (
    <label className="li">
      <input type="checkbox" checked={selection[key]} onChange={(e) => setSelection({ ...selection, [key]: e.target.checked })} data-testid={`refresh-${key}`} />
      <span className="grow">{label}</span>
      {bytes != null && bytes > 0 ? <span className="muted small">{fmtBytes(bytes)}</span> : null}
    </label>
  );
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{t("settings.refreshServer")}</h2>
      <p className="muted small">{t("settings.refreshHint")}</p>
      <div className="list plain-list">
        {account?.features.librarySync && option("library", t("settings.refreshLibrary"))}
        {account?.features.coverArt && option("artwork", t("settings.refreshArtwork"), storage?.imagesBytes)}
        {account?.features.lyrics && option("lyrics", t("settings.refreshLyrics"), storage?.lyricsBytes)}
        {account?.kind === "navidrome" && option("artistInfo", t("settings.refreshArtist"), storage?.metadataBytes)}
        {option("audio", t("settings.refreshAudio"), storage?.downloadsBytes)}
      </div>
      {selection.audio && <p className="small">{t("settings.refreshAudioHint")}</p>}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="button" className="btn primary" disabled={!account || !Object.values(selection).some(Boolean)} data-testid="refresh-submit" onClick={() => {
          bridge().dispatch({ type: "refreshFromServer", data: selection });
          close();
        }}>{t("settings.refreshAction")}</button>
      </div>
    </>
  );
}

function SleepTimerDialog() {
  const close = useApp((s) => s.closeDialog);
  const timer = useApp((s) => s.sleepTimer);
  const set = (minutes: number | undefined, endOfTrack = false) => {
    bridge().dispatch({ type: "setSleepTimer", data: { timer: minutes === undefined && !endOfTrack ? undefined : { endsAt: minutes !== undefined ? Date.now() + minutes * 60_000 : undefined, stopAtEndOfTrack: endOfTrack } } });
    close();
  };
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{t("player.sleepTimer")}</h2>
      {timer ? <div className="muted small">{timer.endsAt ? t("player.sleepTimerActive", { remaining: fmtTime(Math.max(0, timer.endsAt - Date.now())) }) : t("player.sleepTimerEndOfTrack")}</div> : null}
      <ul className="list plain-list">
        <li><button type="button" className="li" onClick={() => set(undefined)}>{t("player.sleepTimerOff")}</button></li>
        {[15, 30, 45, 60, 90].map((m) => (
          <li key={m}><button type="button" className="li" onClick={() => set(m)}>{t("player.sleepTimerMinutes", { minutes: m })}</button></li>
        ))}
        <li><button type="button" className="li" onClick={() => set(undefined, true)}>{t("player.sleepTimerEndOfTrack")}</button></li>
      </ul>
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
      </div>
    </>
  );
}

// Play on: this computer (one row, whatever it outputs to), then the other
// devices signed in to the server, each saying whether it is playing, ready to
// take over, still preparing, or when it was last seen.
function ConnectDialog() {
  const close = useApp((s) => s.closeDialog);
  const devices = useApp((s) => s.devices);
  const handoff = useApp((s) => s.handoff);
  const transport = useApp((s) => s.transport);
  const connection = useApp((s) => s.connection);
  const navigate = useApp((s) => s.navigate);
  const others = devices.filter((d) => !d.isSelf);
  const self = devices.find((d) => d.isSelf);
  const pick = (id: string) => {
    bridge().dispatch({ type: "handoffTo", data: { device_id: id } });
    close();
  };
  const tier = connection.tier === "coordinator" ? t("connect.tier.coordinator") : connection.tier === "lan" ? t("connect.tier.lan") : t("connect.tier.local");
  // Opens on the device playing (else this computer), not the volume slider, whose focus ring
  // would show as soon as the popover opens.
  const focusId = (devices.find((d) => d.playing) ?? self)?.id;
  const row = (d: DeviceInfo, name: string, sub: string, trailing: React.ReactNode, testId?: string) => (
    <li key={d.id}>
      <button type="button" className={`connect-row ${d.playing ? "on" : ""}`} aria-current={d.playing || undefined} onClick={() => pick(d.id)} data-testid={testId} data-autofocus={d.id === focusId || undefined}>
        <span className="connect-row-icon"><Icon name={d.isSelf ? "laptop" : deviceIcon(d.platform)} size={22} /></span>
        <span className="grow" style={{ minWidth: 0 }}>
          <span className="truncate connect-row-name">{name}</span>
          <span className="truncate connect-row-sub">{sub}</span>
        </span>
        {d.playing ? <Icon name="equalizer" size={22} /> : trailing}
      </button>
    </li>
  );
  return (
    <>
      <div className="connect-head">
        <h2 className="dialog-title" id="dialog-title">{t("connect.title")}</h2>
        <button type="button" className="btn icon" aria-label={t("misc.close")} title={t("misc.close")} onClick={close} data-testid="connect-close"><Icon name="close" size={22} /></button>
      </div>
      <ConnectVolume />
      <ul className="plain-list connect-group" data-testid="connect-self">
        {self ? row(self, t("connect.thisComputer"), self.playing ? t("connect.playing") : t("connect.playHere"), null) : null}
      </ul>
      <div className="connect-heading">
        <h3>{t("connect.others")}</h3>
        <span className="small muted">{tier}</span>
      </div>
      {others.length ? (
        <ul className="plain-list connect-group">
          {others.map((d) => {
            const target = handoff.targets.find((x) => x.id === d.id) ?? d;
            const preparing = !d.playing && !target.ready && handoff.open;
            // The device playing casts: name its receiver.
            const renderer = d.playing && transport.lease.owner === d.id ? transport.renderer : undefined;
            const sub = renderer ? t("connect.playingOn", { device: renderer }) : d.playing ? t("connect.playing") : target.ready ? t("connect.ready") : preparing ? t("connect.preparing") : t("connect.seen", { when: fmtRelative(d.lastSeen) });
            const trailing = preparing ? <Icon name="spinner" size={20} className="spin" /> : target.ready && d.lastSeen ? <span className="small muted connect-seen">{t("connect.seen", { when: fmtRelative(d.lastSeen) })}</span> : null;
            return row(d, d.name, sub, trailing, "device-choice");
          })}
        </ul>
      ) : <p className="small muted connect-empty">{t("connect.noDevices")}</p>}
      <div className="connect-foot">
        <button type="button" className="btn tonal connect-settings" onClick={() => { close(); navigate({ view: "settings", param: "connect" }); }} data-testid="connect-settings"><Icon name="devices" size={18} />{t("connect.settings")}</button>
      </div>
    </>
  );
}

/** The volume of whatever is playing, as in the player bar, with its level. */
function ConnectVolume() {
  const v = useVolumeControl();
  const silent = v.muted || v.shown === 0;
  return (
    <div className="connect-volume" role="group" aria-labelledby="connect-volume-label">
      <button type="button" className="btn icon connect-mute" aria-label={t("player.mute")} aria-pressed={v.muted} title={v.muted ? t("a11y.unmute") : t("player.mute")} disabled={v.unknown} onClick={v.toggleMute}><Icon name={silent ? "mute" : "volume"} size={22} /></button>
      <div className="connect-volume-body">
        <div className="connect-volume-top">
          <span id="connect-volume-label" className="connect-volume-label">{t("connect.volume")}</span>
          <span className="connect-volume-pct">{v.unknown ? "–" : `${Math.round(v.shown * 100)}%`}</span>
        </div>
        <Slider min={0} max={1} step={0.01} value={v.shown} disabled={v.unknown} aria-label={v.label} aria-valuetext={v.valueText} onKeyDown={v.onKeyDown} onChange={v.set} onWheel={v.onWheel} data-testid="connect-volume" />
      </div>
    </div>
  );
}

/** "Album info" in an album's menu: the same details Android's album sheet shows. */
function AlbumInfo({ albumId }: { albumId: string }) {
  const close = useApp((s) => s.closeDialog);
  const { data } = useQuery(() => ({ type: "album", data: { id: albumId } }), "albumDetail", [albumId]);
  const al = data as Album | undefined;
  if (!al) return <><h2 className="dialog-title" id="dialog-title">{t("misc.loading")}</h2></>;
  const rows: [string, string | number | undefined][] = [
    ["Artist", al.artist], ["Year", al.year || undefined], ["Genre", al.genre], ["Songs", al.songCount], ["Duration", fmtDuration(al.durationMs)],
    ["Plays", al.playCount], ["Added", fmtDate(al.created)], ["Last played", fmtDate(al.lastPlayed)],
    ["ReplayGain", al.replayGain?.albumGainDb !== undefined ? `${al.replayGain.albumGainDb.toFixed(1)} dB` : undefined],
    ["Offline", al.offline !== "none" ? al.offline : undefined],
  ];
  const artistId = al.artistId;
  return (
    <>
      <div className="row">
        <Artwork id={al.coverArt} size={64} className="art" />
        <div className="grow">
          <h2 className="dialog-title truncate" id="dialog-title">{al.name}</h2>
          <div className="muted truncate">{al.artist}</div>
        </div>
      </div>
      <div className="list" style={{ padding: 6 }} tabIndex={0} role="group" aria-labelledby="dialog-title">
      <dl className="info-list">
        {rows.filter(([, v]) => v !== undefined && v !== "").map(([k, v]) => (
          <div key={k} className="row small" style={{ padding: "2px 4px" }}>
            <dt className="muted" style={{ width: 90, flex: "0 0 auto" }}>{k}</dt>
            <dd className="grow truncate" title={String(v)}>{String(v)}</dd>
          </div>
        ))}
      </dl>
      </div>
      <div className="buttons">
        {artistId ? <button type="button" className="btn" onClick={() => { close(); useApp.getState().navigate({ view: "artist", id: artistId }); }}><Icon name="artist" size={14} /> {t("action.goToArtist")}</button> : null}
        <button type="button" className="btn" onClick={close}>{t("misc.close")}</button>
      </div>
    </>
  );
}

/** Several shared links: one per line or on one line, named or bare (the synced share settings), as the preview shows, then Copy. */
function ShareLinksDialog({ links }: { links: ShareLink[] }) {
  const close = useApp((s) => s.closeDialog);
  const setSetting = useApp((s) => s.setSetting);
  const format = shareFormatOf(useSetting<unknown>(SK.shareSeparator, "newline"), useSetting<unknown>(SK.shareLabels, false));
  const text = formatShareLinks(links, format);
  const made = links.filter((l) => l.url).length;
  const failed = links.length - made;
  const copy = () => {
    bridge().clipboard.writeText(text);
    showToast(t("toast.linksCopied"));
    close();
  };
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{(made === 1 ? t("share.titleOne") : t("share.title", { count: made }))}</h2>
      <div className="share-options">
        <div className="share-option">
          <span>{t("share.separator")}</span>
          <div className="seg-group" role="group" aria-label={t("share.separator")}>
            <button type="button" className={`seg ${format.separator === "newline" ? "on" : ""}`} aria-pressed={format.separator === "newline"} onClick={() => setSetting(SK.shareSeparator, "newline")} data-testid="share-newline">{t("share.newLine")}</button>
            <button type="button" className={`seg ${format.separator === "space" ? "on" : ""}`} aria-pressed={format.separator === "space"} onClick={() => setSetting(SK.shareSeparator, "space")} data-testid="share-space">{t("share.space")}</button>
          </div>
        </div>
        <label className="share-option">
          <span className="grow">
            {t("share.labels")}
            <span className="small muted share-hint">{t("share.labelsHint")}</span>
          </span>
          <Switch checked={format.labels} onChange={(on) => setSetting(SK.shareLabels, on)} aria-label={t("share.labels")} data-testid="share-labels" />
        </label>
      </div>
      <textarea className="textarea share-preview" readOnly value={text} rows={Math.min(10, Math.max(4, format.separator === "space" ? 4 : made * (format.labels ? 2 : 1)))} aria-label={(made === 1 ? t("share.titleOne") : t("share.title", { count: made }))} data-testid="share-preview" />
      {failed ? <p className="small muted" data-testid="share-failed">{failed === 1 ? t("share.failedOne") : t("share.failed", { count: failed })}</p> : null}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="button" className="btn primary" onClick={copy} data-autofocus data-testid="share-copy">{t("share.copy")}</button>
      </div>
    </>
  );
}
