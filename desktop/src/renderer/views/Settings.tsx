// Settings: every scoped setting with a synced/local badge, audio (ReplayGain,
// EQ canvas, output device, exclusive, gapless), transcoding, Connect,
// storage, battery saver, lyrics, appearance, customisation (choose-and-order
// for sidebar / context menu / media session), keyboard shortcuts editor,
// config backup, diagnostics, about.
import { useEffect, useMemo, useRef, useState } from "react";
import type { AccountKind, ActionDescriptor, SignOutPreview, ActionTarget, AudioSettings, MenuItemInfo, MenuSection, MenuTier, EqBand, ReplayGainMode, Setting, TransitionMode, TransitionSettings } from "@core/api";
import { MixStyleValues, TransitionModeValues } from "@core/api";
import { t, type StringId } from "@shared/strings";
import { useApp, useSetting } from "../store/app";
import { useQuery } from "../store/queries";
import { bridge } from "../core/bridge";
import { Icon } from "../components/Icon";
import { fmtBytes, fmtRelative } from "../lib/format";
import { chordFromEvent, chordToString, formatChord, parseChord } from "../store/shortcuts";
import { useKeymap } from "../store/keyboard";
import { CUSTOMISABLE, DEFAULT_ORDER, NOT_LISTED, mergeOrder } from "@shared/action-orders";
import { DEFAULT_KEYMAP } from "@shared/keymap";
import { executeAction } from "../store/actions";
import { CredentialWarning } from "../components/CredentialWarning";
import { isAnonymousYtm, openSignInAgain } from "../components/SignInAgain";
import { DEFAULT_ACCENT, SK } from "@shared/settings-keys";
import { LYRICS_SIZES, setLyricsAnimated, setLyricsSize, useLyricsAnimated, useLyricsSize, type LyricsSize } from "../lib/lyrics-size";
import { setIdleHide, useIdleHide } from "../lib/idle-hide";
import { setGesturePrefs, useGesturePrefs, type GesturePrefs } from "../lib/gesture-prefs";
import { clearTelemetry, setTelemetryEnabled, summarise, telemetryEvents, useTelemetryEnabled, useTelemetryVersion } from "../lib/palette-telemetry";
import { isRtl, sideKey, SWIPE_DEFAULTS, SWIPE_KEYS, SWIPE_LIST_ACTIONS, SWIPE_QUEUE_ACTIONS, SWIPE_STASH_ACTIONS, swipeChoiceLabel, visibleSwipeChoices } from "../lib/swipe-actions";
import { Select, Slider, Switch } from "../components/controls";
import { warnChoices } from "../lib/storage-warn";
import { isWaiting, jobStateLabel } from "../lib/jobs";
import { useUnreachableIds } from "../lib/unreachable";
import { logOutMessage } from "../lib/log-out";
import { reconcileChoices, reconcileLabel, syncIntervalChoices, syncIntervalLabel } from "../lib/sync-interval";
import { SettingsSearch, useSettingsJump } from "../components/SettingsSearch";
import { SETTINGS_SECTIONS, type SettingsSection } from "../lib/settings-index";
import { parseCoordinatorJoinLink } from "@shared/deep-link";
import { CROSSFADE_MAX, CROSSFADE_MIN, DEFAULT_TRANSITIONS, isTransitionMode, withCrossfade, withMode } from "../lib/transitions";

const SECTIONS = SETTINGS_SECTIONS;
type Section = SettingsSection;
/** The nav's groups, in the order they are listed (General also opens from the account card). */
const SECTION_GROUPS: { title: Parameters<typeof t>[0]; sections: Section[] }[] = [
  { title: "settings.group.lookAndSound", sections: ["appearance", "audio", "transcoding", "lyrics"] },
  { title: "settings.group.libraryAndStorage", sections: ["general", "storage"] },
  { title: "settings.group.devicesAndControls", sections: ["connect", "customisation", "gestures", "shortcuts"] },
  { title: "settings.group.app", sections: ["backup", "diagnostics", "advanced", "about"] },
];
const ACCOUNT_KIND_LABEL: Record<AccountKind, Parameters<typeof t>[0]> = { navidrome: "settings.accounts.kind.navidrome", youtubeMusic: "settings.accounts.kind.youtubeMusic" };
const SECTION_ICONS: Record<Section, string> = { general: "tune", audio: "equalizer", transcoding: "transcode", connect: "connectCast", storage: "cached", lyrics: "lyrics", appearance: "palette", customisation: "customise", gestures: "swipe", shortcuts: "keyboard", backup: "backup", diagnostics: "bug", advanced: "code", about: "info" };

export function Settings({ section }: { section?: string }) {
  const navigate = useApp((s) => s.navigate);
  const current: Section = (SECTIONS as readonly string[]).includes(section ?? "") ? (section as Section) : "general";
  const [query, setQuery] = useState("");
  const jump = useSettingsJump(current);
  const open = (s: Section, settingId?: string) => { navigate({ view: "settings", param: s }, true); jump(settingId); };
  return (
    <div className="view page-settings" data-testid="view-settings">
      <div className="settings">
        <nav className="settings-nav" aria-label={t("settings.title")}>
          <p className="settings-nav-title" aria-hidden="true">{t("settings.title")}</p>
          <SettingsSearch query={query} onQuery={setQuery} onOpen={(s, id) => open(s, id)} />
          {query.trim() ? null : <AccountCard />}
          {query.trim() ? null : SECTION_GROUPS.map((g) => (
            <div key={g.title} className="settings-nav-group" role="group" aria-labelledby={`settings-group-${g.title}`}>
              <h2 className="settings-nav-heading" id={`settings-group-${g.title}`}>{t(g.title)}</h2>
              {g.sections.map((s) => (
                <a key={s} href="#" className={`nav-item ${current === s ? "active" : ""}`} aria-current={current === s ? "page" : undefined} onClick={(e) => { e.preventDefault(); open(s); }} data-testid={`settings-nav-${s}`}><Icon name={SECTION_ICONS[s]} size={20} filled={current === s} /><span>{t(`settings.section.${s}` as never)}</span></a>
              ))}
            </div>
          ))}
        </nav>
        <div className="settings-body">
          <h1 className="settings-heading" id="settings-heading" tabIndex={-1}>{t(`settings.section.${current}` as never)}</h1>
          {current === "general" ? <General /> : null}
          {current === "audio" ? <Audio /> : null}
          {current === "transcoding" ? <Transcoding /> : null}
          {current === "connect" ? <Connect /> : null}
          {current === "storage" ? <Storage /> : null}
          {current === "lyrics" ? <LyricsSettings /> : null}
          {current === "appearance" ? <Appearance /> : null}
          {current === "customisation" ? <Customisation /> : null}
          {current === "gestures" ? <Gestures /> : null}
          {current === "shortcuts" ? <Shortcuts /> : null}
          {current === "backup" ? <Backup /> : null}
          {current === "diagnostics" ? <Diagnostics /> : null}
          {current === "advanced" ? <Advanced /> : null}
          {current === "about" ? <About /> : null}
        </div>
      </div>
    </div>
  );
}

/** The signed-in account and its server at the top of the nav: who and where, a sync button saying when the library last synced, and the two pages people look for here. */
function AccountCard() {
  const server = useApp((s) => s.account);
  const navigate = useApp((s) => s.navigate);
  const syncJob = useApp((s) => s.jobs.find((j) => j.kind === "librarySync" && (j.state === "running" || j.state === "queued")));
  // A sync held for the network says what it waits for instead of spinning.
  const held = syncJob && isWaiting(syncJob) ? syncJob : undefined;
  const syncing = !!syncJob && !held;
  if (!server) return null;
  const host = server.url.replace(/^https?:\/\//, "").replace(/\/$/, "");
  const last = server.lastSync ? t("settings.account.synced", { when: fmtRelative(server.lastSync) }) : t("settings.account.notSynced");
  return (
    <div className="settings-account" role="group" aria-labelledby="settings-account-name" data-testid="settings-account">
      <div className="settings-account-who">
        <span className="settings-account-avatar" aria-hidden="true">{(server.username[0] ?? "?").toUpperCase()}</span>
        <span className="grow" style={{ minWidth: 0 }}>
          <span className="truncate settings-account-name" id="settings-account-name">{server.username}</span>
          <span className="truncate settings-account-sub">{server.name && server.name !== host ? t("settings.account.on", { server: server.name, host }) : host}</span>
        </span>
      </div>
      <button type="button" className="btn primary settings-account-sync" disabled={!!syncJob} onClick={() => bridge().dispatch({ type: "syncLibrary", data: { full: false } })} data-testid="settings-account-sync">
        <Icon name="sync" size={18} className={syncing ? "spin" : undefined} />
        <span className="truncate">{held ? t(jobStateLabel(held)) : syncing ? t("settings.account.syncing") : t("settings.account.syncNow", { last })}</span>
      </button>
      <div className="settings-account-links">
        <button type="button" className="btn settings-account-link" onClick={() => navigate({ view: "stats" })} data-testid="settings-account-stats"><Icon name="stats" size={18} />{t("settings.account.stats")}</button>
        <button type="button" className="btn settings-account-link" onClick={() => navigate({ view: "settings", param: "connect" }, true)} data-testid="settings-account-devices"><Icon name="devices" size={18} />{t("settings.account.devices")}</button>
      </div>
    </div>
  );
}

function ScopeBadge({ settingKey }: { settingKey: string }) {
  const s = useApp((st) => st.settings[settingKey]);
  const scope = s?.scope ?? "deviceLocal";
  return <span className={`badge ${scope === "accountSynced" ? "synced" : ""}`}>{scope === "accountSynced" ? t("settings.scope.synced") : t("settings.scope.local")}</span>;
}

/** A setting: its title (and scope badge), an optional description, and its control. [anchor] is its id in the settings search index (`lib/settings-index`). */
function Row({ title, desc, settingKey, local = false, anchor, children, stacked = false }: { title: string; desc?: string; settingKey?: string; local?: boolean; anchor?: string; children: React.ReactNode; stacked?: boolean }) {
  return (
    <div className={`setting-row ${stacked ? "stacked" : ""}`} id={anchor ? `setting-${anchor}` : undefined}>
      <div className="label">
        <div className="title">{title}{settingKey ? <ScopeBadge settingKey={settingKey} /> : local ? <span className="badge">{t("settings.scope.local")}</span> : null}</div>
        {desc ? <div className="desc">{desc}</div> : null}
      </div>
      <div className="control">{children}</div>
    </div>
  );
}

/** A switch for a boolean setting; `fallback` is what it shows before the setting has a value (the setting's own default). */
function Toggle({ settingKey, title, desc, anchor, fallback = false }: { settingKey: string; title: string; desc?: string; anchor?: string; fallback?: boolean }) {
  const value = useSetting(settingKey, fallback);
  const set = useApp((s) => s.setSetting);
  return (
    <Row title={title} desc={desc} settingKey={settingKey} anchor={anchor}>
      <Switch checked={!!value} onChange={(checked) => set(settingKey, checked)} aria-label={title} data-testid={`setting-${settingKey}`} />
    </Row>
  );
}

/**
 * Log out: first ask the core what that loses (downloads, unsent changes), then confirm. Setup takes
 * over once the core reports no account.
 */
async function confirmLogOut(name: string): Promise<void> {
  let preview: SignOutPreview | undefined;
  try {
    const r = await bridge().query({ type: "signOutPreview" });
    if (r.type === "signOutPreview") preview = r.data;
  } catch (err) {
    console.error("sign-out preview failed", err);
  }
  const app = useApp.getState();
  app.openDialog({
    kind: "confirm",
    title: t("settings.logOutTitle", { name }),
    message: logOutMessage(preview),
    destructive: true,
    confirmLabel: t("settings.logOut"),
    onConfirm: () => {
      useApp.getState().navigate({ view: "home" });
      bridge().dispatch({ type: "signOut" });
    },
  });
}

function General() {
  const server = useApp((s) => s.account);
  const navigate = useApp((s) => s.navigate);
  const cap = useSetting(SK.queueSavedCap, 10);
  const set = useApp((s) => s.setSetting);
  const bridgeOn = useSetting(SK.ratingsLoveBridgeEnabled, false);
  const threshold = useSetting(SK.ratingsLoveBridgeThreshold, 4);
  const prefs = useApp((s) => s.prefs);
  const setPrefs = useApp((s) => s.setPrefs);
  const syncMinutes = useSetting(SK.librarySyncIntervalMinutes, 60);
  const reconcileDays = useSetting(SK.libraryFullReconcileDays, 7);
  // Out of reach with the network up for a while, not just still being checked (lib/unreachable).
  const unreachableIds = useUnreachableIds();
  return (
    <>
      <h2 className="section-title" id="setting-servers" tabIndex={-1}>{t("settings.servers")}</h2>
      <CredentialWarning />
      {server ? (
        <div className="setting-row" data-testid="server-row">
          <div className="label">
            <div className="title">{server.name} <span className="muted small" data-testid="server-row-kind">{[t(ACCOUNT_KIND_LABEL[server.kind]), server.url, server.username].filter(Boolean).join(" · ")}</span></div>
            <div className="desc">{server.capabilities.serverVersion ? t("settings.serverVersion", { version: server.capabilities.serverVersion }) : ""}{!server.capabilities.meetsFloor ? ` · ${t("settings.serverBelowFloor")}` : ""}{unreachableIds.includes(server.id) ? ` · ${t("settings.serverUnreachable")}` : ""}{server.lastSync ? ` · ${t("sync.done")} ${fmtRelative(server.lastSync)}` : ""}</div>
          </div>
          <div className="control">
            <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "syncLibrary", data: { full: false } })}>{t("settings.serverResync")}</button>
            <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "syncLibrary", data: { full: true } })}>{t("settings.serverFullResync")}</button>
            {/* The same account again (a changed password, expired cookies): its data stays. */}
            <button type="button" className="btn sm" onClick={openSignInAgain} data-testid="account-signin-again">{isAnonymousYtm(server) ? t("setup.ytm.signIn") : t("login.signInAgain")}</button>
            <button type="button" className="btn sm danger" onClick={() => void confirmLogOut(server.name)} data-testid="account-logout">{t("settings.logOut")}</button>
          </div>
        </div>
      ) : null}
      <Row anchor="shares" title={t("settings.shares")} desc={t("settings.sharesDesc")}>
        <button type="button" className="btn" onClick={() => navigate({ view: "shares" })} data-testid="open-shares"><Icon name="share" size={16} /> {t("settings.sharesOpen")}</button>
      </Row>
      <Toggle anchor="offlineMode" settingKey={SK.networkOfflineMode} title={t("settings.offlineMode")} desc={t("settings.offlineModeDesc")} />
      <Row anchor="syncInterval" title={t("settings.syncInterval")} desc={t("settings.syncIntervalDesc")} settingKey={SK.librarySyncIntervalMinutes}>
        <Select value={syncMinutes} aria-label={t("settings.syncInterval")} onChange={(e) => set(SK.librarySyncIntervalMinutes, Number(e.target.value))} data-testid="setting-syncInterval">
          {syncIntervalChoices(syncMinutes).map((m) => <option key={m} value={m}>{syncIntervalLabel(m)}</option>)}
        </Select>
      </Row>
      <Row anchor="fullReconcile" title={t("settings.fullReconcile")} desc={t("settings.fullReconcileDesc")} settingKey={SK.libraryFullReconcileDays}>
        <Select value={reconcileDays} aria-label={t("settings.fullReconcile")} onChange={(e) => set(SK.libraryFullReconcileDays, Number(e.target.value))} data-testid="setting-fullReconcile">
          {reconcileChoices(reconcileDays).map((d) => <option key={d} value={d}>{reconcileLabel(d)}</option>)}
        </Select>
      </Row>
      <Toggle anchor="searchServer" settingKey={SK.searchIncludeServer} title={t("settings.searchServer")} desc={t("settings.searchServerDesc")} fallback />
      <Toggle anchor="playlistFolders" settingKey={SK.libraryPlaylistFolders} title={t("settings.playlistFolders")} desc={t("settings.playlistFoldersDesc")} />
      <Row anchor="closeToTray" title={t("settings.closeToTray")} local>
        <Switch checked={prefs.closeToTray} onChange={(checked) => setPrefs({ closeToTray: checked })} aria-label={t("settings.closeToTray")} data-testid="pref-closeToTray" />
      </Row>
      <Toggle anchor="settingsSync" settingKey={SK.syncEnabled} title={t("settings.settingsSync")} />
      <Row anchor="savedQueueCap" title={t("settings.savedQueueCap", { n: cap })} settingKey={SK.queueSavedCap}>
        <Slider min={0} max={50} value={cap} bubble={cap} onChange={(v) => bridge().dispatch({ type: "setSavedQueueCap", data: { cap: v } })} aria-label={t("settings.savedQueueCap", { n: cap })} />
        <span className="mono small" style={{ width: 24 }}>{cap}</span>
      </Row>
      <Row anchor="ratingBridge" title={t("settings.ratingBridge")} settingKey={SK.ratingsLoveBridgeThreshold}>
        <Select value={bridgeOn ? threshold : 0} aria-label={t("settings.ratingBridge")} onChange={(e) => { const n = Number(e.target.value); set(SK.ratingsLoveBridgeEnabled, n > 0); if (n > 0) set(SK.ratingsLoveBridgeThreshold, n); }} data-testid="setting-loveBridge">
          <option value={0}>{t("settings.ratingBridgeOff")}</option>
          {[3, 4, 5].map((n) => <option key={n} value={n}>{t("settings.ratingBridgeStars", { n })}</option>)}
        </Select>
      </Row>
      <Toggle anchor="queueSection" settingKey={SK.queueSection} title={t("settings.queueSection")} desc={t("settings.queueSectionDesc")} fallback />
      <Toggle anchor="resumeAlbums" settingKey={SK.resumeAlbums} title={t("settings.resumeAlbums")} desc={t("settings.resumeAlbumsDesc")} fallback />
    </>
  );
}

/**
 * Off / Crossfade / AutoMix, and the crossfade length while Crossfade is picked. The core owns the
 * value (`playback.transitions`, synced): read with the transitions query, refetched when that
 * setting changes (here or from another device), written with setTransitionSettings. What was just
 * picked shows straight away and gives way to the core's value once it arrives.
 */
function Transitions() {
  const stored = useApp((s) => s.settings[SK.playbackTransitions]?.value);
  const { data } = useQuery(() => ({ type: "transitions" }), "transitions", [stored], { static: true, keep: true });
  const [picked, setPicked] = useState<TransitionSettings | undefined>(undefined);
  useEffect(() => setPicked(undefined), [data]);
  const value = picked ?? data ?? DEFAULT_TRANSITIONS;
  const set = (next: TransitionSettings) => {
    setPicked(next);
    bridge().dispatch({ type: "setTransitionSettings", data: { settings: next } });
  };
  const seconds = value.crossfadeSeconds;
  return (
    <>
      <Row anchor="transitions" title={t("settings.transitions")} desc={value.mode === "autoMix" ? t("settings.transitions.autoMixDesc") : undefined} settingKey={SK.playbackTransitions}>
        <Select value={value.mode} aria-label={t("settings.transitions")} onChange={(e) => { if (isTransitionMode(e.target.value)) set(withMode(value, e.target.value)); }} data-testid="setting-transitions">
          {TransitionModeValues.map((m: TransitionMode) => <option key={m} value={m}>{t(`settings.transitions.${m}`)}</option>)}
        </Select>
      </Row>
      {value.mode === "autoMix" ? (
        <Row anchor="mixStyle" title={t("settings.mixStyle")} desc={t(`settings.mixStyle.${value.style}Desc`)} settingKey={SK.playbackTransitions}>
          <Select value={value.style} aria-label={t("settings.mixStyle")} onChange={(e) => {
            const style = MixStyleValues.find((v) => v === e.target.value);
            if (style) set({ ...value, style });
          }} data-testid="setting-mixStyle">
            {MixStyleValues.map((style) => <option key={style} value={style} data-description={t(`settings.mixStyle.${style}Desc`)}>{t(`settings.mixStyle.${style}`)}</option>)}
          </Select>
        </Row>
      ) : null}
      {value.mode === "crossfade" ? (
        <Row anchor="crossfadeSeconds" title={t("settings.crossfadeSeconds")} settingKey={SK.playbackTransitions}>
          <Slider min={CROSSFADE_MIN} max={CROSSFADE_MAX} step={1} value={seconds} bubble={t("settings.crossfadeSecondsValue", { n: seconds })} onChange={(v) => set(withCrossfade(value, v))} aria-label={t("settings.crossfadeSeconds")} aria-valuetext={t("settings.crossfadeSecondsValue", { n: seconds })} data-testid="setting-crossfadeSeconds" />
          <span className="mono small" style={{ width: 36 }}>{t("settings.crossfadeSecondsValue", { n: seconds })}</span>
        </Row>
      ) : null}
    </>
  );
}

function Audio() {
  const audio = useApp((s) => s.audio);
  const devices = useApp((s) => s.outputDevices);
  const { data: fetchedDevices } = useQuery(() => ({ type: "outputDevices" }), "outputDevices", [], { static: true });
  const list = devices.length ? devices : (fetchedDevices ?? []);
  const update = (patch: Partial<AudioSettings>) => bridge().dispatch({ type: "setAudioSettings", data: { settings: { ...audio, ...patch } } });
  const bands = audio.eq.bands.length ? audio.eq.bands : [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000].map((f) => ({ frequencyHz: f, gainDb: 0, q: 1.1 }));
  const setBands = (b: EqBand[], preset?: string) => update({ eq: { ...audio.eq, bands: b, preset: preset ?? undefined } });
  const PRESETS: Record<string, number[]> = { flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0], bass: [6, 5, 4, 2, 0, 0, 0, 0, 0, 0], treble: [0, 0, 0, 0, 0, 1, 2, 4, 5, 6], vocal: [-2, -1, 0, 2, 4, 4, 3, 1, 0, -1], loudness: [5, 4, 2, 0, -1, -1, 0, 2, 4, 5] };
  return (
    <>
      <Row anchor="replayGain" title={t("settings.replayGain")} settingKey="audio.replayGain">
        <Select value={audio.replayGain} aria-label={t("settings.replayGain")} onChange={(e) => update({ replayGain: e.target.value as ReplayGainMode })} data-testid="setting-replaygain">
          {(["off", "track", "album", "auto"] as ReplayGainMode[]).map((m) => <option key={m} value={m}>{t(`settings.replayGain.${m}` as never)}</option>)}
        </Select>
      </Row>
      <Row anchor="replayGainPreamp" title={t("settings.replayGainPreamp")} settingKey="audio.replayGain">
        <Slider min={-15} max={15} step={0.5} value={audio.replayGainPreampDb} bubble={`${audio.replayGainPreampDb.toFixed(1)} dB`} onChange={(v) => update({ replayGainPreampDb: v })} aria-label={t("settings.replayGainPreamp")} />
        <span className="mono small" style={{ width: 52 }}>{audio.replayGainPreampDb.toFixed(1)} dB</span>
      </Row>
      <Row anchor="normalisation" title={t("settings.normalisation")} settingKey="audio.replayGain"><Switch checked={audio.normalisation} onChange={(checked) => update({ normalisation: checked })} aria-label={t("settings.normalisation")} /></Row>
      <Row anchor="gapless" title={t("settings.gapless")} settingKey="audio.gapless"><Switch checked={audio.gapless} onChange={(checked) => update({ gapless: checked })} aria-label={t("settings.gapless")} /></Row>
      <Transitions />
      <Row anchor="outputDevice" title={t("settings.outputDevice")} settingKey="audio.outputDevice">
        <Select value={audio.outputDevice ?? ""} aria-label={t("settings.outputDevice")} onChange={(e) => bridge().dispatch({ type: "setOutputDevice", data: { id: e.target.value || undefined } })} data-testid="setting-output">
          <option value="">{t("settings.outputDefault")}</option>
          {list.map((d) => <option key={d.id} value={d.id}>{d.isDefault ? t("settings.outputDeviceDefault", { name: d.name }) : d.name}</option>)}
        </Select>
        <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "refreshOutputDevices" })}>{t("settings.refreshDevices")}</button>
      </Row>
      <Row anchor="exclusive" title={t("settings.exclusive")} settingKey="audio.exclusive"><Switch checked={audio.exclusive} onChange={(checked) => update({ exclusive: checked })} aria-label={t("settings.exclusive")} /></Row>
      <Row anchor="eq" title={t("settings.eq")} settingKey="audio.eq" stacked>
        <div className="eq" style={{ width: "100%" }}>
          <div className="row">
            <label className="switch"><Switch checked={audio.eq.enabled} onChange={(checked) => update({ eq: { ...audio.eq, enabled: checked, bands } })} /> {t("settings.eq")}</label>
            <label className="row"><span className="small muted">{t("settings.eqPreset")}</span>
              <Select value={audio.eq.preset ?? "custom"} onChange={(e) => { const p = PRESETS[e.target.value]; if (p) setBands(bands.map((b, i) => ({ ...b, gainDb: p[i] ?? 0 })), e.target.value); }}>
                <option value="custom">Custom</option>
                {Object.keys(PRESETS).map((p) => <option key={p} value={p}>{p === "flat" ? t("settings.eqFlat") : p}</option>)}
              </Select>
            </label>
            <label className="row"><span className="small muted">{t("settings.eqPreamp")}</span><Slider min={-12} max={12} step={0.5} value={audio.eq.preampDb} bubble={`${audio.eq.preampDb.toFixed(1)} dB`} onChange={(v) => update({ eq: { ...audio.eq, preampDb: v, bands } })} /><span className="mono small">{audio.eq.preampDb.toFixed(1)} dB</span></label>
            <button type="button" className="btn sm" onClick={() => setBands(bands.map((b) => ({ ...b, gainDb: 0 })), "flat")}>{t("settings.eqReset")}</button>
          </div>
          <EqCanvas bands={bands} onChange={(b) => setBands(b)} disabled={!audio.eq.enabled} />
          {/* The keyboard (and screen reader) way to set each band; the canvas is the pointer way. */}
          <div className="bands">{bands.map((b, i) => (
            <label key={b.frequencyHz} className="band">
              <span aria-hidden="true">{b.frequencyHz >= 1000 ? `${b.frequencyHz / 1000}k` : b.frequencyHz}</span>
              <Slider orientation="vertical" className="eq-slider" min={-15} max={15} step={0.5} value={b.gainDb} disabled={!audio.eq.enabled} bubble={`${b.gainDb > 0 ? "+" : ""}${b.gainDb.toFixed(1)}`}
                aria-label={t("a11y.eqBand", { freq: b.frequencyHz })} aria-valuetext={t("a11y.eqBandValue", { gain: `${b.gainDb > 0 ? "+" : ""}${b.gainDb.toFixed(1)}` })}
                onChange={(v) => setBands(bands.map((x, j) => (j === i ? { ...x, gainDb: v } : x)))} data-testid={`eq-band-${i}`} />
              <span className="mono" aria-hidden="true">{b.gainDb > 0 ? "+" : ""}{b.gainDb.toFixed(1)}</span>
            </label>
          ))}</div>
        </div>
      </Row>
    </>
  );
}

/** Frequency-response curve drawn on canvas with draggable band handles. Peaking biquad magnitude, log-frequency axis. */
function EqCanvas({ bands, onChange, disabled }: { bands: EqBand[]; onChange: (b: EqBand[]) => void; disabled: boolean }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [drag, setDrag] = useState<number | undefined>(undefined);
  const [local, setLocal] = useState(bands);
  useEffect(() => setLocal(bands), [bands]);
  const RANGE = 15;
  const fx = (f: number, w: number) => ((Math.log10(f) - Math.log10(20)) / (Math.log10(20000) - Math.log10(20))) * w;
  const gy = (g: number, h: number) => h / 2 - (g / RANGE) * (h / 2);
  useEffect(() => {
    const c = ref.current;
    if (!c) return;
    const dpr = window.devicePixelRatio || 1;
    const w = c.clientWidth;
    const h = c.clientHeight;
    c.width = w * dpr;
    c.height = h * dpr;
    const ctx = c.getContext("2d");
    if (!ctx) return;
    ctx.scale(dpr, dpr);
    const css = getComputedStyle(document.documentElement);
    const accent = css.getPropertyValue("--accent").trim() || DEFAULT_ACCENT;
    const faint = css.getPropertyValue("--fg-faint").trim() || "#888";
    ctx.clearRect(0, 0, w, h);
    ctx.strokeStyle = faint;
    ctx.globalAlpha = 0.25;
    for (const g of [-12, -6, 0, 6, 12]) { ctx.beginPath(); ctx.moveTo(0, gy(g, h)); ctx.lineTo(w, gy(g, h)); ctx.stroke(); }
    for (const f of [50, 100, 200, 500, 1000, 2000, 5000, 10000]) { ctx.beginPath(); ctx.moveTo(fx(f, w), 0); ctx.lineTo(fx(f, w), h); ctx.stroke(); }
    ctx.globalAlpha = disabled ? 0.4 : 1;
    // Response: sum of peaking-EQ magnitudes (dB) at each pixel column.
    const sr = 48000;
    ctx.beginPath();
    for (let x = 0; x <= w; x++) {
      const f = 20 * Math.pow(1000, x / w);
      let db = 0;
      for (const b of local) db += peakingDb(f, b.frequencyHz, b.gainDb, b.q, sr);
      const y = gy(Math.max(-RANGE, Math.min(RANGE, db)), h);
      if (x === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    }
    ctx.strokeStyle = accent;
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.lineTo(w, h / 2);
    ctx.lineTo(0, h / 2);
    ctx.closePath();
    ctx.fillStyle = accent;
    ctx.globalAlpha = disabled ? 0.08 : 0.15;
    ctx.fill();
    ctx.globalAlpha = disabled ? 0.4 : 1;
    local.forEach((b, i) => {
      ctx.beginPath();
      ctx.arc(fx(b.frequencyHz, w), gy(b.gainDb, h), drag === i ? 8 : 6, 0, Math.PI * 2);
      ctx.fillStyle = accent;
      ctx.fill();
      ctx.strokeStyle = "#fff";
      ctx.lineWidth = 1.5;
      ctx.stroke();
    });
  }, [local, drag, disabled]);
  const hit = (e: React.PointerEvent) => {
    const c = ref.current;
    if (!c) return undefined;
    const r = c.getBoundingClientRect();
    const x = e.clientX - r.left;
    const y = e.clientY - r.top;
    let best: number | undefined;
    let bd = 14;
    local.forEach((b, i) => {
      const d = Math.hypot(fx(b.frequencyHz, r.width) - x, gy(b.gainDb, r.height) - y);
      if (d < bd) { bd = d; best = i; }
    });
    return best;
  };
  const gainAt = (e: React.PointerEvent) => {
    const r = ref.current?.getBoundingClientRect();
    if (!r) return 0;
    const g = ((r.height / 2 - (e.clientY - r.top)) / (r.height / 2)) * RANGE;
    return Math.round(Math.max(-RANGE, Math.min(RANGE, g)) * 2) / 2;
  };
  return (
    <canvas ref={ref} role="img" aria-label={t("settings.eq")} data-testid="eq-canvas"
      onPointerDown={(e) => { if (disabled) return; const i = hit(e); if (i !== undefined) { setDrag(i); (e.target as HTMLElement).setPointerCapture(e.pointerId); } }}
      onPointerMove={(e) => { if (drag === undefined) return; const g = gainAt(e); setLocal((l) => l.map((b, i) => (i === drag ? { ...b, gainDb: g } : b))); }}
      onPointerUp={() => { if (drag !== undefined) { onChange(local); setDrag(undefined); } }}
      onDoubleClick={(e) => { const i = hit(e as unknown as React.PointerEvent); if (i !== undefined) onChange(local.map((b, j) => (j === i ? { ...b, gainDb: 0 } : b))); }}
    />
  );
}

/** Magnitude response in dB of an RBJ peaking EQ biquad at frequency f. */
export function peakingDb(f: number, f0: number, gainDb: number, q: number, sr: number): number {
  const A = Math.pow(10, gainDb / 40);
  const w0 = (2 * Math.PI * f0) / sr;
  const alpha = Math.sin(w0) / (2 * q);
  const b0 = 1 + alpha * A;
  const b1 = -2 * Math.cos(w0);
  const b2 = 1 - alpha * A;
  const a0 = 1 + alpha / A;
  const a1 = -2 * Math.cos(w0);
  const a2 = 1 - alpha / A;
  const w = (2 * Math.PI * f) / sr;
  const cos1 = Math.cos(w);
  const cos2 = Math.cos(2 * w);
  const sin1 = Math.sin(w);
  const sin2 = Math.sin(2 * w);
  const nr = b0 + b1 * cos1 + b2 * cos2;
  const ni = -(b1 * sin1 + b2 * sin2);
  const dr = a0 + a1 * cos1 + a2 * cos2;
  const di = -(a1 * sin1 + a2 * sin2);
  const mag = Math.sqrt((nr * nr + ni * ni) / (dr * dr + di * di));
  return 20 * Math.log10(Math.max(1e-9, mag));
}

function Transcoding() {
  const network = useApp((s) => s.network);
  const [format, setFormat] = useState("");
  const [bitrate, setBitrate] = useState(0);
  const [cannot, setCannot] = useState("ape, dsf, dff");
  const apply = () => bridge().dispatch({ type: "setTranscodingProfile", data: { network_id: network?.networkId, profile: { format: format || undefined, maxBitRate: bitrate || undefined, cannotDecode: cannot.split(",").map((s) => s.trim()).filter(Boolean) } } });
  return (
    <>
      <div className="muted small" style={{ marginBottom: 8 }}>{t("settings.transcodingNetwork")}: {network?.networkId ?? network?.kind ?? "–"}</div>
      <Row anchor="transcodingFormat" title={t("settings.transcodingFormat")} settingKey="transcoding">
        <Select value={format} aria-label={t("settings.transcodingFormat")} onChange={(e) => setFormat(e.target.value)}><option value="">{t("settings.transcodingOriginal")}</option>{["opus", "mp3", "aac", "flac"].map((f) => <option key={f} value={f}>{f}</option>)}</Select>
      </Row>
      <Row anchor="transcodingBitrate" title={t("settings.transcodingBitrate")} settingKey="transcoding">
        <Select value={bitrate} aria-label={t("settings.transcodingBitrate")} onChange={(e) => setBitrate(Number(e.target.value))}><option value={0}>{t("settings.transcodingUnlimited")}</option>{[96, 128, 192, 256, 320].map((b) => <option key={b} value={b}>{b} kbps</option>)}</Select>
      </Row>
      <Row anchor="transcodingCannotDecode" title={t("settings.transcodingCannotDecode")} settingKey="transcoding"><input className="input" value={cannot} aria-label={t("settings.transcodingCannotDecode")} onChange={(e) => setCannot(e.target.value)} style={{ width: 240 }} /></Row>
      <div className="row" style={{ marginTop: 10 }}><button type="button" className="btn primary" onClick={apply}>{t("dialog.ok")}</button></div>
    </>
  );
}

function Connect() {
  const connection = useApp((s) => s.connection);
  const devices = useApp((s) => s.devices);
  const meta = useApp((s) => s.meta);
  // The devices found on this network, while that is how this device is connected.
  const lanPeers = connection.tier === "lan" && connection.connected ? t("connect.peers", { count: connection.peerCount }) : undefined;
  return (
    <>
      <Row anchor="deviceName" title={t("settings.deviceName")} settingKey="device.name"><span className="muted">{meta?.deviceName}</span></Row>
      <Toggle anchor="lanDiscovery" settingKey={SK.connectLanDiscovery} title={t("settings.lanDiscovery")} desc={lanPeers} />
      <Toggle anchor="headphoneHandoff" settingKey={SK.headphoneHandoff} title={t("settings.headphoneHandoff")} desc={t("settings.headphoneHandoffDesc")} fallback />
      <CoordinatorSettings />
      <h2 className="section-title">{t("connect.title")}</h2>
      {devices.map((d) => <div key={d.id} className="setting-row"><div className="label"><div className="title">{d.name}{d.isSelf ? <span className="badge">{t("connect.thisDevice")}</span> : null}{d.playing ? <span className="badge ok">{t("connect.playing")}</span> : null}</div><div className="desc">{d.platform} · {d.appVersion} · {fmtRelative(d.lastSeen)}</div></div><div className="control" /></div>)}
    </>
  );
}

/**
 * Settings → Connect → Coordinator: its address (typed, or from a join link), whether this device
 * holds a join key for it, and the connection to it. A pasted join link (`hocket://coordinator?…`,
 * what `hocket-coordinator pair` prints) sets both; the core keeps the key.
 */
function CoordinatorSettings() {
  const connection = useApp((s) => s.connection);
  const current = connection.coordinatorUrl ?? "";
  const [url, setUrl] = useState(current);
  const [link, setLink] = useState("");
  const [linkError, setLinkError] = useState(false);
  // The core's address wins whenever it changes (a join link, another window, a reset).
  useEffect(() => setUrl(current), [current]);
  const connected = connection.tier === "coordinator" && connection.connected;
  const dirty = url.trim() !== current;
  const saveUrl = () => {
    const next = url.trim();
    bridge().dispatch({ type: "setCoordinatorUrl", data: { url: next || undefined } });
    if (!next) bridge().dispatch({ type: "disconnectCoordinator" });
  };
  const forget = () => {
    setUrl("");
    bridge().dispatch({ type: "setCoordinatorUrl", data: { url: undefined } });
    bridge().dispatch({ type: "disconnectCoordinator" });
  };
  const paste = () => {
    const parsed = parseCoordinatorJoinLink(link);
    if (!parsed) return setLinkError(true);
    setLinkError(false);
    setLink("");
    bridge().dispatch({ type: "setCoordinatorJoin", data: { url: parsed.url, join_key: parsed.key } });
  };
  return (
    <>
      {/* The settings search's "coordinator" entry lands here (`setting-coordinator`), on the address. */}
      <h2 className="section-title">{t("coordinator.title")}</h2>
      <div className="setting-row stacked coordinator-join" id="setting-coordinator" data-testid="coordinator-section">
        <div className="label">
          <div className="title">{t("coordinator.url")}</div>
          <div className="desc" data-testid="coordinator-status">{!current ? t("coordinator.none") : connected ? t("coordinator.connected", { peers: t("connect.peers", { count: connection.peerCount }), ms: connection.roundTripMs ?? "?" }) : t("coordinator.disconnected")}</div>
          {current && connection.error ? <div className="desc error" role="alert">{connection.error}</div> : null}
        </div>
        <form className="control" onSubmit={(e) => { e.preventDefault(); saveUrl(); }}>
          <input className="input coordinator-url" placeholder="wss://coordinator.example.org/ws" aria-label={t("coordinator.url")} value={url} onChange={(e) => setUrl(e.target.value)} data-testid="coordinator-url" />
          <button type="submit" className="btn sm" disabled={!dirty} data-testid="coordinator-url-save">{t("coordinator.save")}</button>
          {current
            ? connected
              ? <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "disconnectCoordinator" })} data-testid="coordinator-disconnect">{t("coordinator.disconnect")}</button>
              : <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "connectCoordinator" })} data-testid="coordinator-reconnect">{t("coordinator.reconnect")}</button>
            : null}
          {current ? <button type="button" className="btn sm" onClick={forget} data-testid="coordinator-forget">{t("coordinator.forget")}</button> : null}
        </form>
      </div>
      {current ? (
        <div className="setting-row" id="setting-coordinatorJoinKey" data-testid="coordinator-join-key">
          <div className="label"><div className="desc" data-testid="coordinator-join-key-status">{connection.joinKey ? t("coordinator.joinKeySet") : t("coordinator.joinKeyNone")}</div></div>
          <div className="control">
            {connection.joinKey ? <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "setCoordinatorJoin", data: { url: current, join_key: undefined } })} data-testid="coordinator-forget-key">{t("coordinator.forgetKey")}</button> : null}
          </div>
        </div>
      ) : null}
      <div className="setting-row stacked coordinator-join" id="setting-coordinatorJoinLink">
        <div className="label"><div className="title">{t("coordinator.link")}</div>{linkError ? <div className="desc error" role="alert" id="coordinator-link-error" data-testid="coordinator-link-error">{t("coordinator.linkInvalid")}</div> : null}</div>
        <form className="control" onSubmit={(e) => { e.preventDefault(); paste(); }}>
          <input className="input coordinator-url" placeholder="hocket://coordinator?url=…&key=…" aria-label={t("coordinator.link")} aria-invalid={linkError || undefined} aria-describedby={linkError ? "coordinator-link-error" : undefined} value={link} onChange={(e) => { setLink(e.target.value); setLinkError(false); }} data-testid="coordinator-link" />
          <button type="submit" className="btn sm" disabled={!link.trim()} data-testid="coordinator-link-paste">{t("coordinator.pasteLink")}</button>
        </form>
      </div>
    </>
  );
}

const GIB = 1024 ** 3;

function Storage() {
  const storage = useApp((s) => s.storage);
  const { data } = useQuery(() => ({ type: "storage" }), "storage", [], { static: true });
  const s = storage ?? data;
  const warn = useSetting<number | null>(SK.storageWarnThresholdBytes, null);
  const partial = s?.partialCacheBytes ?? 0;
  const budget = s?.cacheBudgetBytes ?? 0;
  return (
    <>
      <Row anchor="storageUsage" title={t("settings.storageUsage")} settingKey="storage"><span className="muted small" data-testid="storage-usage">{s ? t("settings.storageUsageDetail", { downloads: fmtBytes(s.downloadsBytes), images: fmtBytes(s.imagesBytes) }) : "–"}</span></Row>
      <Row anchor="cacheUsage" title={t("settings.cacheUsage")} settingKey="storage" stacked>
        <div className="cache-usage" data-testid="cache-usage">
          {/* The text says it all; the bar is a picture of it (complete, then partial, against the budget). */}
          <div className="cache-bar" aria-hidden="true">
            <div className="complete" style={{ width: `${budget ? Math.min(100, ((s?.cacheBytes ?? 0) - partial) / budget * 100) : 0}%` }} />
            <div className="partial" style={{ width: `${budget ? Math.min(100, partial / budget * 100) : 0}%` }} />
          </div>
          <span className="muted small">{s ? t("settings.cacheUsageDetail", { total: fmtBytes(s.cacheBytes), budget: budget ? fmtBytes(budget) : "–", complete: fmtBytes(Math.max(0, s.cacheBytes - partial)), partial: fmtBytes(partial) }) : "–"}</span>
        </div>
      </Row>
      <CacheBudgetRow budget={budget} auto={s?.cacheBudgetAuto ?? true} />
      <Row anchor="dataSaved" title={t("settings.dataSaved")} settingKey="storage" stacked>
        <div className="data-saved">
          <span className="figure" data-testid="data-saved">{fmtBytes(s?.dataSavedBytes ?? 0)}</span>
          <span className="muted small">{t("settings.dataSavedDetail", { served: fmtBytes(s?.servedFromDiskBytes ?? 0), fetched: fmtBytes(s?.fetchedBytes ?? 0) })}</span>
        </div>
      </Row>
      <Row anchor="storageWarn" title={t("settings.storageWarn")} settingKey={SK.storageWarnThresholdBytes}>
        <Select value={warn ? Math.round(warn / GIB) : 0} aria-label={t("settings.storageWarn")} onChange={(e) => bridge().dispatch({ type: "setStorageWarnThreshold", data: { bytes: Number(e.target.value) ? Number(e.target.value) * GIB : undefined } })}>
          <option value={0}>–</option>
          {warnChoices(warn ? Math.round(warn / GIB) : 0).map((g) => <option key={g} value={g}>{g} GB</option>)}
        </Select>
      </Row>
      <Row anchor="clearCache" title={t("downloads.clearCache")} settingKey="storage"><button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "clearStreamCache" })} data-testid="clear-cache">{t("downloads.clearCache")}</button></Row>
      <Row anchor="clearLyricsCache" title={t("settings.clearLyricsCache")} desc={t("settings.clearLyricsCacheDesc")} settingKey="storage"><button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "clearLyricsCache" })} data-testid="clear-lyrics-cache">{t("settings.clearLyricsCache")}</button></Row>
      <BatterySaverRows />
    </>
  );
}

/** Round to a quarter GB for the custom field. */
function toGb(bytes: number): number {
  return Math.max(0.25, Math.round((bytes / GIB) * 4) / 4);
}

/**
 * The stream cache budget: automatic (storage.cacheMaxBytes null, its
 * default; the core sizes it from the volume and reports it) or a custom size
 * in GB, any size (2 GB included) being the user's own.
 */
function CacheBudgetRow({ budget, auto }: { budget: number; auto: boolean }) {
  const set = useApp((s) => s.setSetting);
  const [custom, setCustom] = useState(!auto);
  const [draft, setDraft] = useState(() => String(toGb(budget || 4 * GIB)));
  useEffect(() => { setCustom(!auto); }, [auto]);
  useEffect(() => { if (!auto && budget) setDraft(String(toGb(budget))); }, [auto, budget]);
  const commit = (gb: number) => {
    if (!Number.isFinite(gb) || gb <= 0) return;
    set(SK.storageCacheMaxBytes, Math.round(gb * GIB));
  };
  const choose = (mode: string) => {
    if (mode === "auto") {
      setCustom(false);
      set(SK.storageCacheMaxBytes, null);
      return;
    }
    setCustom(true);
    // Starts from the current (automatic) size, which may well be 2 GB.
    const gb = toGb(budget || 4 * GIB);
    setDraft(String(gb));
    commit(gb);
  };
  return (
    <Row anchor="cacheBudget" title={t("settings.cacheBudget")} desc={t("settings.cacheBudgetDesc")} settingKey={SK.storageCacheMaxBytes}>
      <Select value={custom ? "custom" : "auto"} aria-label={t("settings.cacheBudget")} onChange={(e) => choose(e.target.value)} data-testid="cache-budget-mode">
        <option value="auto">{t("settings.cacheBudgetAuto", { size: auto && budget ? fmtBytes(budget) : "–" })}</option>
        <option value="custom">{t("settings.cacheBudgetCustom")}</option>
      </Select>
      {custom ? (
        <>
          <input className="input" type="number" min={0.25} step={0.25} style={{ width: 80 }} value={draft} aria-label={t("settings.cacheBudgetCustomValue")} onChange={(e) => setDraft(e.target.value)} onBlur={() => commit(Number(draft))} onKeyDown={(e) => { if (e.key === "Enter") commit(Number(draft)); }} data-testid="cache-budget-gb" />
          <span className="muted small">{t("settings.cacheBudgetGb")}</span>
        </>
      ) : null}
    </Row>
  );
}

const SAVER_PRESETS = ["light", "medium", "max"] as const;

/**
 * Battery saver: the level (battery.level), whether running on battery engages it
 * (battery.autoEngage) and at which level (battery.autoLevel). A custom level (its
 * features chosen on mobile) is listed only while it is the one set.
 */
function BatterySaverRows() {
  const level = useSetting<string>(SK.batteryLevel, "off");
  const autoEngage = useSetting(SK.batteryAutoEngage, true);
  const autoLevel = useSetting<string>(SK.batteryAutoLevel, "medium");
  const set = useApp((s) => s.setSetting);
  const label = (l: string) => t(`settings.batterySaverLevel.${l}` as never);
  return (
    <>
      <Row anchor="batterySaver" title={t("settings.batterySaver")} desc={t("settings.batterySaverNow")} settingKey={SK.batteryLevel}>
        <Select value={level} aria-label={t("settings.batterySaver")} onChange={(e) => set(SK.batteryLevel, e.target.value)} data-testid="setting-battery-level">
          {["off", ...SAVER_PRESETS, ...(level === "custom" ? ["custom"] : [])].map((l) => <option key={l} value={l}>{label(l)}</option>)}
        </Select>
      </Row>
      <Toggle anchor="batterySaverAuto" settingKey={SK.batteryAutoEngage} title={t("settings.batterySaverAuto")} fallback />
      <Row anchor="batterySaverAutoLevel" title={t("settings.batterySaverAutoLevel")} settingKey={SK.batteryAutoLevel}>
        <Select value={autoLevel} disabled={!autoEngage} aria-label={t("settings.batterySaverAutoLevel")} onChange={(e) => set(SK.batteryAutoLevel, e.target.value)} data-testid="setting-battery-auto-level">
          {[...SAVER_PRESETS, ...(autoLevel === "custom" ? ["custom"] : [])].map((l) => <option key={l} value={l}>{label(l)}</option>)}
        </Select>
      </Row>
    </>
  );
}

function LyricsSettings() {
  const external = useSetting(SK.lyricsExternalEnabled, false);
  const fps = useSetting(SK.displayLyricsFps, 30);
  const batteryFps = useSetting(SK.batteryLyricsFps, 30);
  const set = useApp((s) => s.setSetting);
  return (
    <>
      <Row anchor="externalLyrics" title={t("settings.externalLyrics")} desc={t("settings.externalLyricsPrivacy")} settingKey={SK.lyricsExternalEnabled}>
        <Switch checked={external} onChange={(checked) => bridge().dispatch({ type: "setExternalLyricsEnabled", data: { enabled: checked } })} aria-label={t("settings.externalLyrics")} data-testid="setting-external-lyrics" />
      </Row>
      <Row anchor="lyricsFps" title={t("settings.lyricsFps")} settingKey={SK.displayLyricsFps}>
        <Select value={fps} aria-label={t("settings.lyricsFps")} onChange={(e) => set(SK.displayLyricsFps, Number(e.target.value))}>{[30, 60, 120, 144].map((f) => <option key={f} value={f}>{f} fps</option>)}</Select>
      </Row>
      <Row anchor="lyricsFpsBattery" title={t("settings.lyricsFpsBattery")} settingKey={SK.batteryLyricsFps}>
        <Select value={batteryFps} aria-label={t("settings.lyricsFpsBattery")} onChange={(e) => set(SK.batteryLyricsFps, Number(e.target.value))}>{[15, 24, 30].map((f) => <option key={f} value={f}>{f} fps</option>)}</Select>
      </Row>
    </>
  );
}

function Appearance() {
  const theme = useSetting(SK.displayTheme, "system");
  const accent = useSetting<string | null>(SK.displayAccent, null) || DEFAULT_ACCENT;
  const immersive = useSetting(SK.displayImmersiveArtwork, "automatic");
  const set = useApp((s) => s.setSetting);
  return (
    <>
      <Row anchor="theme" title={t("settings.theme")} settingKey={SK.displayTheme}>
        <Select value={theme} aria-label={t("settings.theme")} onChange={(e) => set(SK.displayTheme, e.target.value)} data-testid="setting-theme">{["system", "light", "dark"].map((v) => <option key={v} value={v}>{t(`settings.theme.${v}` as never)}</option>)}</Select>
      </Row>
      <Row anchor="accent" title={t("settings.accent")} settingKey={SK.displayAccent}><input type="color" value={accent} onChange={(e) => set(SK.displayAccent, e.target.value)} aria-label={t("settings.accent")} /></Row>
      <Toggle anchor="dynamicAccent" settingKey={SK.displayDynamicColour} title={t("settings.dynamicAccent")} />
      <Toggle anchor="animatedBackground" settingKey={SK.displayAnimatedBackground} title={t("settings.animatedBackground")} />
      <Row anchor="immersiveArtwork" title={t("settings.immersiveArtwork")} settingKey={SK.displayImmersiveArtwork}>
        <Select value={immersive} aria-label={t("settings.immersiveArtwork")} onChange={(e) => set(SK.displayImmersiveArtwork, e.target.value)} data-testid="setting-immersive-artwork">{["automatic", "always", "never"].map((v) => <option key={v} value={v}>{t(`settings.immersiveArtwork.${v}` as never)}</option>)}</Select>
      </Row>
      <Toggle anchor="playerRating" settingKey={SK.displayPlayerRating} title={t("settings.playerRating")} />
      <Toggle anchor="albumTrackArtists" settingKey={SK.displayAlbumTrackArtists} title={t("settings.albumTrackArtists")} desc={t("settings.albumTrackArtistsDesc")} />
      <IdleHideRow />
      <LyricsSizeRow />
      <LyricsAnimatedRow />
    </>
  );
}

function IdleHideRow() {
  const on = useIdleHide();
  return (
    <div className="setting-row" id="setting-fullscreenIdleHide">
      <div className="label">
        <div className="title">{t("settings.fullscreenIdleHide")}<span className="badge">{t("settings.scope.local")}</span></div>
        <div className="desc" id="idle-hide-desc">{t("settings.fullscreenIdleHideDesc")}</div>
      </div>
      <div className="control">
        <Switch checked={on} onChange={(checked) => setIdleHide(checked)} aria-label={t("settings.fullscreenIdleHide")} aria-describedby="idle-hide-desc" data-testid="setting-fullscreen-idle-hide" />
      </div>
    </div>
  );
}

function LyricsAnimatedRow() {
  const on = useLyricsAnimated();
  return (
    <div className="setting-row" id="setting-lyricsAnimated">
      <div className="label">
        <div className="title">{t("settings.lyricsAnimated")}<span className="badge">{t("settings.scope.local")}</span></div>
        <div className="desc" id="lyrics-animated-desc">{t("settings.lyricsAnimatedDesc")}</div>
      </div>
      <div className="control">
        <Switch checked={on} onChange={(checked) => setLyricsAnimated(checked)} aria-label={t("settings.lyricsAnimated")} aria-describedby="lyrics-animated-desc" data-testid="setting-lyrics-animated" />
      </div>
    </div>
  );
}

function LyricsSizeRow() {
  const size = useLyricsSize();
  return (
    <div className="setting-row" id="setting-lyricsSize">
      <div className="label">
        <div className="title">{t("settings.lyricsSize")}<span className="badge" title="deviceLocal">{t("settings.scope.local")}</span></div>
        <div className="desc">{t("settings.lyricsSizeDesc")}</div>
      </div>
      <div className="control">
        <Select value={size} onChange={(e) => setLyricsSize(e.target.value as LyricsSize)} aria-label={t("settings.lyricsSize")} data-testid="setting-lyrics-size">
          {LYRICS_SIZES.map((v) => <option key={v} value={v}>{t(`lyrics.size.${v}` as never)}</option>)}
        </Select>
      </div>
    </div>
  );
}

function Customisation() {
  return (
    <>
      <OrderList surface="sidebar" anchor="sidebarItems" title={t("settings.sidebarItems")} />
      <MenuItemsList />
      <OrderList surface="mediaSession" anchor="mediaSessionButtons" title={t("settings.mediaSessionButtons")} />
    </>
  );
}

/**
 * Trackpad swipes: on or off (all, and each surface), what a song row's swipe does (the core's
 * synced swipe.* settings, the phone's too), and this device's direction, sensitivity and haptics
 * (lib/gesture-prefs).
 */
function Gestures() {
  const prefs = useGesturePrefs();
  const mac = useApp((s) => s.meta?.platform) === "macOs";
  const rtl = isRtl();
  const rightSide = sideKey(1, rtl);
  const leftSide = sideKey(-1, rtl);
  const surface = (id: keyof GesturePrefs["surfaces"], anchor: string, title: StringId, desc: StringId) => (
    <Row anchor={anchor} title={t(title)} desc={t(desc)} local>
      <Switch checked={prefs.surfaces[id]} disabled={!prefs.enabled} onChange={(checked) => setGesturePrefs({ surfaces: { [id]: checked } })} aria-label={t(title)} data-testid={`setting-gesture-${id}`} />
    </Row>
  );
  return (
    <>
      <div className="muted small" style={{ marginBottom: 12 }}>{t("settings.gestures.hint")}</div>
      <Row anchor="gesturesEnabled" title={t("settings.gestures.enabled")} desc={t("settings.gestures.enabledDesc")} local>
        <Switch checked={prefs.enabled} onChange={(checked) => setGesturePrefs({ enabled: checked })} aria-label={t("settings.gestures.enabled")} data-testid="setting-gestures" />
      </Row>
      {surface("rows", "gestureRows", "settings.gestures.rows", "settings.gestures.rowsDesc")}
      <SwipeChoice anchor="swipeListRight" settingKey={SWIPE_KEYS.list[rightSide]} fallback={SWIPE_DEFAULTS.list[rightSide]} choices={SWIPE_LIST_ACTIONS} title={t("settings.gestures.listRight")} testId="setting-swipe-list-right" />
      <SwipeChoice anchor="swipeListLeft" settingKey={SWIPE_KEYS.list[leftSide]} fallback={SWIPE_DEFAULTS.list[leftSide]} choices={SWIPE_LIST_ACTIONS} title={t("settings.gestures.listLeft")} testId="setting-swipe-list-left" />
      {surface("queue", "gestureQueue", "settings.gestures.queue", "settings.gestures.queueDesc")}
      <SwipeChoice anchor="swipeQueueRight" settingKey={SWIPE_KEYS.queue[rightSide]} fallback={SWIPE_DEFAULTS.queue[rightSide]} choices={SWIPE_QUEUE_ACTIONS} title={t("settings.gestures.queueRight")} testId="setting-swipe-queue-right" />
      <SwipeChoice anchor="swipeQueueLeft" settingKey={SWIPE_KEYS.queue[leftSide]} fallback={SWIPE_DEFAULTS.queue[leftSide]} choices={SWIPE_QUEUE_ACTIONS} title={t("settings.gestures.queueLeft")} testId="setting-swipe-queue-left" />
      {surface("stash", "gestureStash", "settings.gestures.stash", "settings.gestures.stashDesc")}
      <SwipeChoice anchor="swipeStashRight" settingKey={SWIPE_KEYS.stash[rightSide]} fallback={SWIPE_DEFAULTS.stash[rightSide]} choices={SWIPE_STASH_ACTIONS} title={t("settings.gestures.stashRight")} testId="setting-swipe-stash-right" />
      <SwipeChoice anchor="swipeStashLeft" settingKey={SWIPE_KEYS.stash[leftSide]} fallback={SWIPE_DEFAULTS.stash[leftSide]} choices={SWIPE_STASH_ACTIONS} title={t("settings.gestures.stashLeft")} testId="setting-swipe-stash-left" />
      {surface("cover", "gestureCover", "settings.gestures.cover", "settings.gestures.coverDesc")}
      {surface("page", "gesturePage", "settings.gestures.page", "settings.gestures.pageDesc")}
      <Row anchor="swipeDirection" title={t("settings.gestures.direction")} desc={t("settings.gestures.directionDesc")} local>
        <Select value={prefs.direction} disabled={!prefs.enabled} aria-label={t("settings.gestures.direction")} onChange={(e) => setGesturePrefs({ direction: e.target.value as GesturePrefs["direction"] })} data-testid="setting-swipe-direction">
          {(["system", "natural", "reversed"] as const).map((d) => <option key={d} value={d}>{t(`settings.gestures.direction.${d}`)}</option>)}
        </Select>
      </Row>
      <Row anchor="swipeSensitivity" title={t("settings.gestures.sensitivity")} desc={t("settings.gestures.sensitivityDesc")} local>
        <Select value={prefs.sensitivity} disabled={!prefs.enabled} aria-label={t("settings.gestures.sensitivity")} onChange={(e) => setGesturePrefs({ sensitivity: e.target.value as GesturePrefs["sensitivity"] })} data-testid="setting-swipe-sensitivity">
          {(["low", "medium", "high"] as const).map((v) => <option key={v} value={v}>{t(`settings.gestures.sensitivity.${v}`)}</option>)}
        </Select>
      </Row>
      <Row anchor="swipeHaptics" title={t("settings.gestures.haptics")} desc={mac ? t("settings.gestures.hapticsDesc") : `${t("settings.gestures.hapticsDesc")} ${t("settings.gestures.hapticsMacOnly")}`} local>
        <Switch checked={mac && prefs.haptics} disabled={!mac || !prefs.enabled} onChange={(checked) => setGesturePrefs({ haptics: checked })} aria-label={t("settings.gestures.haptics")} data-testid="setting-swipe-haptics" />
      </Row>
    </>
  );
}

/** What one side of a row's swipe does: the core's synced setting, from that list's choices. */
function SwipeChoice({ anchor, settingKey, fallback, choices, title, testId }: { anchor: string; settingKey: string; fallback: string; choices: readonly string[]; title: string; testId: string }) {
  const value = useSetting<string>(settingKey, fallback);
  const queueSection = useSetting<boolean>(SK.queueSection, true);
  const set = useApp((s) => s.setSetting);
  // Add to queue is offered with the queue section on (off, it runs as play later).
  const visible = visibleSwipeChoices(choices, queueSection, value);
  return (
    <Row anchor={anchor} title={title} desc={t("settings.gestures.actionsDesc")} settingKey={settingKey}>
      <Select value={value} aria-label={title} onChange={(e) => set(settingKey, e.target.value)} data-testid={testId}>
        {visible.map((id) => <option key={id} value={id}>{swipeChoiceLabel(id)}</option>)}
      </Select>
    </Row>
  );
}

/** Each item menu row's icon in the settings list (the core's MenuItemInfo names only the row). */
const MENU_ITEM_ICONS: Record<string, string> = {
  rating: "star", love: "heart", addToPlaylist: "playlistAdd", stash: "stash", pinToLibrary: "pin", addToLibrary: "library",
  restoreSavedQueue: "restore", pinSavedQueue: "pin", saveQueueAsPlaylist: "playlistAdd", goToAlbum: "album", goToArtist: "artist",
  download: "download", share: "share", info: "info", genius: "external", lyricsTiming: "lyrics",
  removeFromQueue: "remove", removeFromPlaylist: "remove", deleteSavedQueue: "trash", deletePlaylist: "trash",
  editPlaylist: "edit", changePlaylistCover: "image", moveToFolder: "folderMove", sortPlaylist: "sort", removePlaylistDuplicates: "dedupe", duplicatePlaylist: "copy",
};

/**
 * The item menus' rows (Query.MenuItems), grouped by section in menu order, each shown, under the
 * phone's More, or hidden (Command.SetMenuItem; the synced `menu.overrides`). The play strip isn't
 * listed: it is always there. Desktop shows every row that isn't hidden.
 */
function MenuItemsList() {
  const version = useApp((s) => s.actionsVersion);
  const set = useApp((s) => s.setSetting);
  const { data } = useQuery(() => ({ type: "menuItems" }), "menuItems", [version], { static: true });
  const groups = useMemo(() => {
    const out: { section: MenuSection; items: MenuItemInfo[] }[] = [];
    for (const it of data ?? []) {
      const last = out[out.length - 1];
      if (last?.section === it.section) last.items.push(it);
      else out.push({ section: it.section, items: [it] });
    }
    return out;
  }, [data]);
  const changed = (data ?? []).some((it) => it.tier !== it.defaultTier);
  return (
    <div style={{ marginBottom: 20 }} id="setting-contextMenuItems" data-testid="menu-items">
      <div className="row">
        <h2 className="section-title grow" id="menu-items-title">{t("settings.contextMenuItems")}</h2>
        <button type="button" className="btn sm ghost" disabled={!changed} onClick={() => set("menu.overrides", {})} data-testid="menu-items-reset">{t("settings.menuReset")}</button>
      </div>
      <div className="muted small" style={{ marginBottom: 8 }}>{t("settings.contextMenuItemsDesc")}</div>
      {groups.map((g) => (
        <section key={g.section} aria-labelledby={`menu-section-${g.section}`}>
          <div className="muted small" id={`menu-section-${g.section}`} style={{ margin: "8px 0 4px" }}>{t(`settings.menuSection.${g.section}` as StringId)}</div>
          <ul className="order-list plain-list" aria-labelledby={`menu-section-${g.section}`}>
            {g.items.map((it) => {
              const label = t(`menuItem.${it.id}` as StringId);
              return (
                <li key={it.id} className="order-item" data-testid={`menu-item-${it.id}`}>
                  <Icon name={MENU_ITEM_ICONS[it.id] ?? "song"} size={14} />
                  <span className="grow">{label}</span>
                  <Select value={it.tier} aria-label={label} onChange={(e) => bridge().dispatch({ type: "setMenuItem", data: { id: it.id, tier: e.target.value as MenuTier } })} data-testid={`menu-tier-${it.id}`}>
                    {it.choices.map((c) => <option key={c} value={c}>{t(`settings.menuTier.${c}`)}</option>)}
                  </Select>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}

function OrderList({ surface, anchor, title }: { surface: string; anchor: string; title: string }) {
  const version = useApp((s) => s.actionsVersion);
  const target: ActionTarget = { type: "none" };
  // The chosen ones, in order, from Query.Actions (an empty stored order = the default); the
  // switched-off rest of CUSTOMISABLE after them, described by the palette (which lists everything).
  const chosen = useQuery(() => ({ type: "actions", data: { surface, target } }), "actions", [surface, version], { static: true });
  const palette = useQuery(() => ({ type: "actions", data: { surface: "palette", target } }), "actions", [surface], { static: true });
  const [items, setItems] = useState<{ a: ActionDescriptor; on: boolean }[]>([]);
  const [dragIdx, setDragIdx] = useState<number | undefined>(undefined);
  useEffect(() => {
    if (!chosen.data || !palette.data) return;
    const hidden = new Set(NOT_LISTED[surface] ?? []);
    const shown = chosen.data.filter((a) => !hidden.has(a.id));
    const on = new Set(shown.map((a) => a.id));
    const off = (CUSTOMISABLE[surface] ?? []).filter((id) => !on.has(id) && !hidden.has(id)).flatMap((id) => palette.data?.filter((a) => a.id === id) ?? []);
    setItems([...shown.map((a) => ({ a, on: true })), ...off.map((a) => ({ a, on: false }))]);
  }, [chosen.data, palette.data, surface]);
  // The stored order ([] = the default), so ids this list can't show keep their places. Read raw:
  // useSetting would parse a new array on every store read.
  const storedRaw = useApp((s) => s.settings[`actions.order.${surface}`]?.value);
  const commit = (next: typeof items) => {
    setItems(next);
    let stored: unknown = [];
    try { stored = JSON.parse(storedRaw ?? "[]"); } catch { /* the default */ }
    const base = Array.isArray(stored) && stored.length ? (stored as string[]) : (DEFAULT_ORDER[surface] ?? []);
    const ids = mergeOrder(base, new Set(next.map((x) => x.a.id)), next.filter((x) => x.on).map((x) => x.a.id));
    bridge().dispatch({ type: "setActionOrder", data: { surface, action_ids: ids } });
  };
  const move = (from: number, to: number) => {
    const arr = [...items];
    const [m] = arr.splice(from, 1);
    if (m) arr.splice(to, 0, m);
    commit(arr);
  };
  return (
    <div style={{ marginBottom: 20 }} id={`setting-${anchor}`}>
      <h2 className="section-title" id={`order-${surface}-title`}>{title}</h2>
      <div className="muted small" style={{ marginBottom: 8 }}>{t("settings.customiseHint")}</div>
      {surface === "mediaSession" ? <div className="muted small" style={{ marginBottom: 8 }}>{t("settings.mediaSessionButtonsNote")}</div> : null}
      <ul className="order-list plain-list" aria-labelledby={`order-${surface}-title`} data-testid={`order-${surface}`}>
        {items.map((it, i) => (
          <li key={it.a.id} className="order-item" draggable onDragStart={() => setDragIdx(i)} onDragOver={(e) => e.preventDefault()} onDrop={() => { if (dragIdx !== undefined && dragIdx !== i) move(dragIdx, i); setDragIdx(undefined); }}>
            <span className="grip" aria-hidden="true"><Icon name="grip" size={14} /></span>
            <Switch checked={it.on} onChange={(checked) => commit(items.map((x, j) => (j === i ? { ...x, on: checked } : x)))} aria-label={it.a.label} />
            <Icon name={it.a.icon} size={14} />
            <span className="grow">{it.a.label}</span>
            <button type="button" className="btn icon sm" aria-label={t("a11y.moveUp", { label: it.a.label })} disabled={i === 0} onClick={() => move(i, i - 1)}><Icon name="chevronUp" size={12} /></button>
            <button type="button" className="btn icon sm" aria-label={t("a11y.moveDown", { label: it.a.label })} disabled={i === items.length - 1} onClick={() => move(i, i + 1)}><Icon name="chevronDown" size={12} /></button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function Shortcuts() {
  const shortcuts = useApp((s) => s.shortcuts);
  const platform = useApp((s) => s.meta?.platform ?? "linux");
  const keymap = useKeymap();
  const [recording, setRecording] = useState<string | undefined>(undefined);
  const labels = useMemo(() => new Map(DEFAULT_KEYMAP.map((k) => [k.actionId, t(k.labelId as never)])), []);
  const { data: paletteActions } = useQuery(() => ({ type: "actions", data: { surface: "palette", target: { type: "none" } } }), "actions", [], { static: true });
  const rows = useMemo(() => {
    const ids = new Set<string>([...DEFAULT_KEYMAP.map((k) => k.actionId), ...shortcuts.map((s) => s.actionId)]);
    return [...ids].filter((id) => id !== "redoAlt").map((id) => {
      const s = shortcuts.find((x) => x.actionId === id);
      const def = s?.defaultShortcut ?? DEFAULT_KEYMAP.find((k) => k.actionId === id)?.shortcut;
      const cur = s ? s.shortcut : def;
      const label = labels.get(id) ?? paletteActions?.find((a) => a.id === id)?.label ?? id;
      const category = DEFAULT_KEYMAP.find((k) => k.actionId === id)?.category ?? paletteActions?.find((a) => a.id === id)?.category ?? "other";
      return { id, label, category, current: cur, def };
    }).sort((a, b) => a.category.localeCompare(b.category) || a.label.localeCompare(b.label));
  }, [shortcuts, labels, paletteActions]);
  const conflicts = useMemo(() => new Map(keymap.conflicts().flatMap((c) => c.actionIds.map((id) => [id, c.actionIds.filter((x) => x !== id)] as const))), [keymap]);
  const onKey = (e: React.KeyboardEvent, id: string) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return setRecording(undefined);
    if (e.key === "Backspace" || e.key === "Delete") { bridge().dispatch({ type: "setShortcut", data: { action_id: id, shortcut: undefined } }); setRecording(undefined); return; }
    const chord = chordFromEvent(e.nativeEvent, platform);
    if (!chord) return;
    bridge().dispatch({ type: "setShortcut", data: { action_id: id, shortcut: chordToString(chord) } });
    setRecording(undefined);
  };
  // Rows are already sorted by category: one grouped list per category.
  const groups: { category: string; rows: typeof rows }[] = [];
  for (const r of rows) {
    const last = groups[groups.length - 1];
    if (last && last.category === r.category) last.rows.push(r);
    else groups.push({ category: r.category, rows: [r] });
  }
  return (
    <>
      <div className="row settings-lede"><span className="muted small grow">{t("settings.shortcutsHint")}</span><button type="button" className="btn sm" onClick={() => rows.forEach((r) => bridge().dispatch({ type: "setShortcut", data: { action_id: r.id, shortcut: r.def } }))}>{t("settings.shortcutResetAll")}</button></div>
      {groups.map((g) => (
        <section key={g.category} className="shortcut-group">
          <h2 className="section-title">{g.category}</h2>
          {g.rows.map((r) => {
            const chord = r.current ? parseChord(r.current) : undefined;
            const conf = conflicts.get(r.id);
            return (
              <div key={r.id} className="shortcut-row" data-testid={`shortcut-${r.id}`}>
                <div>{r.label}{conf?.length ? <div className="conflict">{t("settings.shortcutConflict", { action: conf.map((c) => labels.get(c) ?? c).join(", ") })}</div> : null}</div>
                <button type="button" className={`btn rec ${recording === r.id ? "recording" : ""}`} onClick={() => setRecording(r.id)} onKeyDown={recording === r.id ? (e) => onKey(e, r.id) : undefined} onBlur={() => recording === r.id && setRecording(undefined)} aria-label={`${r.label}: ${chord ? formatChord(chord, platform) : "unbound"}`}>
                  {recording === r.id ? t("settings.shortcutRecording") : chord ? <span className="kbd">{formatChord(chord, platform)}</span> : <span className="faint">—</span>}
                </button>
                <button type="button" className="btn sm ghost" disabled={r.current === r.def} onClick={() => bridge().dispatch({ type: "setShortcut", data: { action_id: r.id, shortcut: r.def } })}>{t("settings.shortcutReset")}</button>
              </div>
            );
          })}
        </section>
      ))}
    </>
  );
}

function Backup() {
  const exported = useApp((s) => s.exported);
  const [secrets, setSecrets] = useState(false);
  const [pending, setPending] = useState<string | undefined>(undefined);
  useEffect(() => {
    if (!pending || exported?.kind !== "config" || exported.at < Number(pending)) return;
    const doc = exported.document;
    setPending(undefined);
    // Main resolves the keystore references (with a plain-text warning) and
    // writes the file to a path the user picks; the page never sees a path.
    void bridge().config.export(doc).catch((err: unknown) => console.error("config export failed", err));
  }, [exported, pending]);
  // Main picks the file, confirms, signs in to the server whose password the file carries, then imports.
  const doImport = () => bridge().config.import().catch((err: unknown) => console.error("config import failed", err));
  return (
    <>
      <Row anchor="exportConfig" title={t("settings.exportConfig")} settingKey="backup">
        <button type="button" className="btn" onClick={() => { setPending(String(Date.now())); bridge().dispatch({ type: "exportConfig", data: { include_secrets: secrets } }); }} data-testid="export-config">{t("settings.exportConfig")}</button>
      </Row>
      <Row title={t("settings.exportConfigSecrets")}>
        <Switch checked={secrets} onChange={(checked) => setSecrets(checked)} aria-label={t("settings.exportConfigSecrets")} data-testid="export-secrets" />
      </Row>
      <Row anchor="importConfig" title={t("settings.importConfig")} settingKey="backup"><button type="button" className="btn" onClick={() => void doImport()} data-testid="import-config">{t("settings.importConfig")}</button></Row>
    </>
  );
}

function Diagnostics() {
  const meta = useApp((s) => s.meta);
  const { data } = useQuery(() => ({ type: "diagnostics" }), "text", [], { static: true });
  return (
    <>
      <Row anchor="copyDiagnostics" title={t("settings.copyDiagnostics")} settingKey="diagnostics"><button type="button" className="btn" onClick={() => void executeAction("ui.copyDiagnostics")} data-testid="copy-diagnostics">{t("settings.copyDiagnostics")}</button></Row>
      <Row title={meta?.mediaSession === "attached" ? t("settings.mediaSessionState.attached") : t("settings.mediaSessionState.unavailable")} settingKey="diagnostics"><span className={`badge ${meta?.mediaSession === "attached" ? "ok" : "warn"}`}>{meta?.mediaSession}</span></Row>
      <textarea className="textarea" readOnly value={data ?? ""} rows={16} style={{ width: "100%", marginTop: 12 }} aria-label={t("settings.section.diagnostics")} />
      <PaletteTelemetry />
    </>
  );
}

/** Opt-in, device-local telemetry for the command palette (lib/palette-telemetry): a summary, copy as JSON, clear. */
function PaletteTelemetry() {
  const on = useTelemetryEnabled();
  useTelemetryVersion();
  const events = telemetryEvents();
  const sum = summarise(events);
  const pct = (n: number) => (sum.picks ? `${Math.round((n / sum.picks) * 100)}%` : "–");
  const positions = ["0", "1", "2", "3", "4", "5+"].map((k) => `${k === "5+" ? k : Number(k) + 1}: ${sum.byPosition[k] ?? 0}`).join(" · ");
  return (
    <>
      <Row anchor="paletteTelemetry" title={t("settings.paletteTelemetry")} desc={t("settings.paletteTelemetryDesc")} local>
        <Switch checked={on} onChange={setTelemetryEnabled} aria-label={t("settings.paletteTelemetry")} data-testid="setting-palette-telemetry" />
      </Row>
      {on || events.length ? (
        <Row title={t("settings.paletteTelemetry.summary", { picks: sum.picks, notFirst: sum.notFirst, notFirstPct: pct(sum.notFirst), undos: sum.undos, dismissed: sum.dismissed })} desc={t("settings.paletteTelemetry.detail", { positions, mean: (sum.meanPosition + 1).toFixed(2), empty: sum.emptySearches, pending: sum.pendingPicks, errors: sum.errors, slow: sum.slowSearches })} stacked>
          <div className="row" style={{ gap: 8 }} data-testid="palette-telemetry-summary">
            <button type="button" className="btn" disabled={!events.length} onClick={() => bridge().clipboard.writeText(JSON.stringify(events, null, 2))} data-testid="palette-telemetry-copy">{t("settings.paletteTelemetry.copy")}</button>
            <button type="button" className="btn" disabled={!events.length} onClick={clearTelemetry} data-testid="palette-telemetry-clear">{t("settings.paletteTelemetry.clear")}</button>
          </div>
        </Row>
      ) : null}
    </>
  );
}

/** Advanced: developer mode (detailed logs and its shortcut) and the developer diagnostics page. */
function Advanced() {
  const account = useApp((s) => s.account);
  const openDialog = useApp((s) => s.openDialog);
  const navigate = useApp((s) => s.navigate);
  const shortcuts = useApp((s) => s.shortcuts);
  const platform = useApp((s) => s.meta?.platform ?? "linux");
  const id = "ui.developerDiagnostics";
  const bound = shortcuts.find((s) => s.actionId === id);
  const raw = bound ? bound.shortcut : DEFAULT_KEYMAP.find((k) => k.actionId === id)?.shortcut;
  const chord = raw ? parseChord(raw) : undefined;
  return (
    <>
      <Row anchor="refreshServer" title={t("settings.refreshServer")} desc={t("settings.refreshServerDesc")}>
        <button type="button" className="btn" disabled={!account} onClick={() => openDialog({ kind: "refreshServer" })} data-testid="refresh-server"><Icon name="sync" size={16} /> {t("settings.refreshServer")}</button>
      </Row>
      <Toggle anchor="developerMode" settingKey={SK.developerMode} title={t("settings.developerMode")} desc={t("settings.developerModeDesc", { shortcut: chord ? formatChord(chord, platform) : "—" })} />
      <Row anchor="developerOpen" title={t("settings.developerOpen")} desc={t("settings.developerOpenDesc")}>
        <button type="button" className="btn" onClick={() => navigate({ view: "developer" })} data-testid="open-developer"><Icon name="bug" size={16} /> {t("settings.developerOpen")}</button>
      </Row>
    </>
  );
}

function About() {
  const meta = useApp((s) => s.meta);
  return (
    <>
      <p className="settings-version">{t("settings.about", { version: meta?.version ?? "" })}</p>
      <p className="muted small">{t("settings.licence")}</p>
      <div className="row">
        <button type="button" className="btn" onClick={() => bridge().shell.openExternal("https://www.gnu.org/licenses/agpl-3.0.html")}><Icon name="external" size={13} /> {t("settings.licenceOpen")}</button>
        <button type="button" className="btn" onClick={() => bridge().shell.openExternal("https://github.com/ingoau/hocket")}><Icon name="external" size={13} /> {t("settings.sourceOpen")}</button>
      </div>
      <div className="muted small" style={{ marginTop: 16 }}>{t("app.name")} · {meta?.dataDir}</div>
    </>
  );
}

export type { Setting };
