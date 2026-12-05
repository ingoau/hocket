// Top bar: the sidebar toggle, back/forward, search, the stash, jobs and (Linux) window controls; search (local-first
// with server results appended below a divider, container never shrinking),
// and the job/problems indicator with its popover.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Job, SearchResults, AccountInfo, SyncProgress, TrackRef } from "@core/api";
import { t } from "@shared/strings";
import { useApp, useOfflineReason, useSetting } from "../store/app";
import { bridge } from "../core/bridge";
import { clearSearches, forgetSearch, recentSearches, rememberSearch } from "../lib/recent-searches";
import { Artwork } from "./Artwork";
import { LyricSnippet } from "./LyricSnippet";
import { Icon } from "./Icon";
import { StashChip } from "./Stash";
import { fmtRelative } from "../lib/format";
import { usePresence } from "../lib/presence";
import { NARROW, useMediaQuery } from "../lib/media";
import { refOf } from "../lib/track-ref";
import { usePlaylistNamer } from "../lib/playlist-names";
import { isActive, isPending, isWaiting, jobStateLabel } from "../lib/jobs";
import { useUnreachableIds } from "../lib/unreachable";
import { SK } from "@shared/settings-keys";
import { Switch } from "./controls";
import { BOX_LIMIT, noteBoxSearch } from "../lib/search-handoff";

export function TopBar() {
  const platform = useApp((s) => s.meta?.platform ?? "linux");
  const back = useApp((s) => s.back);
  const forward = useApp((s) => s.forward);
  const canBack = useApp((s) => s.history.length > 0);
  const canForward = useApp((s) => s.future.length > 0);
  const collapsed = useApp((s) => s.panels.sidebarCollapsed);
  const setPanels = useApp((s) => s.setPanels);
  const narrow = useMediaQuery(NARROW);
  const toggleLabel = collapsed ? t("a11y.expandSidebar") : t("a11y.collapseSidebar");
  return (
    // The bar is the window's drag region (its empty stretch included); the system maximises on a double-click.
    <div className={`topbar ${platform === "macOs" ? "mac" : ""} ${platform === "windows" ? "win" : ""}`} data-testid="topbar">
      <div className="nav-buttons">
        {/* A narrow window is always a rail: nothing to toggle. */}
        {narrow ? null : <button type="button" className="btn icon" aria-label={toggleLabel} title={toggleLabel} aria-expanded={!collapsed} onClick={() => setPanels({ sidebarCollapsed: !collapsed })} data-testid="sidebar-toggle"><Icon name={collapsed ? "sidebarOpen" : "sidebarClose"} /></button>}
        <button type="button" className="btn icon" aria-label={t("action.back")} disabled={!canBack} onClick={back}><Icon name="chevronLeft" /></button>
        <button type="button" className="btn icon" aria-label={t("action.forward")} disabled={!canForward} onClick={forward}><Icon name="chevronRight" /></button>
      </div>
      <SearchBox />
      <div className="grow" />
      <StashChip />
      <JobsIndicator />
      <WindowControls platform={platform} />
    </div>
  );
}

/**
 * Minimise, maximise and close. macOS draws its traffic lights, Windows its caption buttons
 * (titleBarOverlay): only Linux's frameless window needs ours.
 */
function WindowControls({ platform }: { platform: string | undefined }) {
  const win = useApp((s) => s.windowState);
  if (!platform || platform === "macOs" || platform === "windows") return null;
  return (
    <div className="window-controls">
      <button type="button" className="btn icon" aria-label={t("misc.minimize")} onClick={() => bridge().window.minimize()}><Icon name="minimize" size={14} /></button>
      <button type="button" className="btn icon" aria-label={win.maximized ? t("misc.restore") : t("misc.maximize")} onClick={() => (win.maximized ? bridge().window.unmaximize() : bridge().window.maximize())}><Icon name={win.maximized ? "restoreWin" : "maximize"} size={13} /></button>
      <button type="button" className="btn icon close" aria-label={t("misc.close")} onClick={() => bridge().window.close()}><Icon name="close" size={14} /></button>
    </div>
  );
}

/**
 * The title bar of a screen shown without the app's top bar (setup, loading): the frameless
 * window's drag region and, on Linux, its window controls, so the window can still be moved,
 * maximised (double-click) and closed there.
 */
export function BareTitleBar() {
  // Until main has said which platform this is (the loading screen), no controls rather than the wrong ones.
  const platform = useApp((s) => s.meta?.platform);
  return (
    <div className={`topbar bare-titlebar ${platform === "macOs" ? "mac" : ""} ${platform === "windows" ? "win" : ""}`} data-testid="bare-titlebar">
      <div className="grow" />
      <WindowControls platform={platform} />
    </div>
  );
}

function SearchBox() {
  const serverId = useApp((s) => s.account?.id);
  const focusNonce = useApp((s) => s.searchFocusNonce);
  const navigate = useApp((s) => s.navigate);
  const serverBatch = useApp((s) => s.lastServerSearch);
  const [q, setQ] = useState("");
  const [open, setOpen] = useState(false);
  const [local, setLocal] = useState<SearchResults | undefined>(undefined);
  const [server, setServer] = useState<SearchResults | undefined>(undefined);
  const [minHeight, setMinHeight] = useState(0);
  const [active, setActive] = useState(-1);
  const input = useRef<HTMLInputElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const reqId = useRef("");
  const [recent, setRecent] = useState<string[]>(() => recentSearches());
  const route = useApp((s) => s.route);

  // The field says what the page shows: a search page's query (Back to one brings it back), and
  // nothing once the user has gone elsewhere, unless they are typing in it.
  useEffect(() => {
    if (route.view === "search") setQ(route.param ?? "");
    else if (document.activeElement !== input.current) setQ("");
  }, [route]);

  useEffect(() => {
    if (focusNonce) {
      input.current?.focus();
      input.current?.select();
    }
  }, [focusNonce]);

  useEffect(() => {
    if (!serverId || !q.trim()) {
      setLocal(undefined);
      setServer(undefined);
      setMinHeight(0);
      return;
    }
    const id = `s-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    reqId.current = id;
    const h = setTimeout(() => {
      // The core asks the server once typing pauses (a newer search replaces this one).
      noteBoxSearch(id, q);
      void bridge().query({ type: "search", data: { server_id: "", query: q, limit: BOX_LIMIT, include_server: true, request_id: id } }).then((r) => {
        if (reqId.current !== id || r.type !== "search") return;
        setLocal(r.data);
        // Drop the previous query's server batch, but not this request's: an
        // empty one (server search skipped) can arrive before this reply.
        setServer((prev) => (prev?.requestId === id ? prev : undefined));
      });
    }, 80);
    return () => clearTimeout(h);
  }, [q, serverId]);

  useEffect(() => {
    if (serverBatch && serverBatch.requestId === reqId.current && serverBatch.fromServer) setServer(serverBatch);
  }, [serverBatch]);

  // The container never shrinks between the local and server batches.
  useLayoutEffect(() => {
    if (pop.current && open) setMinHeight((h) => Math.max(h, pop.current?.offsetHeight ?? 0));
  }, [local, server, open]);
  useEffect(() => {
    if (!q.trim()) setMinHeight(0);
  }, [q]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!pop.current?.contains(e.target as Node) && e.target !== input.current) setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open]);

  const names = usePlaylistNamer();
  type Row = { key: string; kind: string; label: string; sub?: string; lyric?: { line: string; start: number; end: number }; cover?: string; go: () => void };
  const rows = (r: SearchResults | undefined): Row[] => {
    if (!r) return [];
    const playLyric = (track: TrackRef, startMs: number | undefined) => {
      bridge().dispatch({ type: "playTracks", data: { tracks: [track], start_index: 0, label: r.query, shuffle: false, start_position_ms: startMs ?? 0 } });
    };
    return [
      ...r.tracks.map((x) => ({ key: `t${x.id}`, kind: t("search.tracks"), label: x.title, sub: x.artist, cover: x.coverArt, go: () => bridge().dispatch({ type: "playTracks", data: { tracks: [refOf(x)], start_index: 0, label: x.title, shuffle: false } }) })),
      ...(r.lyrics ?? []).map((x) => ({ key: `ly${x.track.id}`, kind: t("search.lyrics"), label: x.track.title, sub: x.track.artist, lyric: { line: x.line, start: x.matchStart, end: x.matchEnd }, cover: x.track.coverArt, go: () => playLyric(refOf(x.track), x.startMs) })),
      ...r.albums.map((x) => ({ key: `a${x.id}`, kind: t("search.albums"), label: x.name, sub: x.artist, cover: x.coverArt, go: () => navigate({ view: "album", id: x.id }) })),
      ...r.artists.map((x) => ({ key: `r${x.id}`, kind: t("search.artists"), label: x.name, cover: x.coverArt, go: () => navigate({ view: "artist", id: x.id }) })),
      ...r.playlists.map((x) => ({ key: `p${x.id}`, kind: t("search.playlists"), label: names.name(x.name), sub: names.folder(x.name) || undefined, cover: x.coverArt, go: () => navigate({ view: "playlist", id: x.id }) })),
    ];
  };
  const localRows = rows(local);
  const serverRows = rows(server);
  const all = [...localRows, ...serverRows];
  const searchFor = (query: string) => {
    setActive(-1);
    setRecent(rememberSearch(query));
    setQ(query);
    navigate({ view: "search", param: query });
    setOpen(false);
  };
  const pick = (r: Row) => {
    if (q.trim()) setRecent(rememberSearch(q));
    r.go();
    setOpen(false);
    input.current?.blur();
  };
  const onKey = (e: React.KeyboardEvent) => {
    // Escape steps back one thing at a time: the open sheet, then the query, then (the app's
    // Escape in a text field) out of the field.
    if (e.key === "Escape") {
      if (expanded) { e.preventDefault(); setOpen(false); setActive(-1); }
      else if (q) { e.preventDefault(); setQ(""); }
      return;
    }
    const count = showRecent ? recent.length : all.length;
    // Delete forgets the highlighted recent search (the rows' × does the same for the pointer).
    if (showRecent && e.key === "Delete" && recent[active]) { e.preventDefault(); forget(recent[active]); return; }
    if (e.key === "ArrowDown") { e.preventDefault(); setOpen(true); setActive((a) => Math.min(count - 1, a + 1)); }
    if (e.key === "ArrowUp") { e.preventDefault(); setActive((a) => Math.max(-1, a - 1)); }
    if (e.key === "Enter") {
      e.preventDefault();
      if (showRecent) { const r = recent[active]; if (r) searchFor(r); return; }
      const r = all[active];
      if (r) pick(r);
      else if (q.trim()) searchFor(q);
    }
  };
  const renderRow = (r: Row, i: number) => (
    <div key={r.key} id={`search-opt-${i}`} className={`result-row ${i === active ? "active" : ""}`} role="option" aria-selected={i === active} onMouseMove={(e) => { if (e.movementX || e.movementY) setActive(i); }} onMouseDown={(e) => { e.preventDefault(); pick(r); }} data-testid="search-result">
      <Artwork id={r.cover} size={64} className="art" />
      <div className="grow truncate">{r.label}{r.sub ? <span className="muted"> · {r.sub}</span> : null}{r.lyric ? <div className="small"><LyricSnippet line={r.lyric.line} start={r.lyric.start} end={r.lyric.end} /></div> : null}</div>
      <span className="kind">{r.kind}</span>
    </div>
  );
  // Focused with nothing typed: the recent searches (this device's own).
  const showRecent = open && !q.trim() && recent.length > 0;
  const forget = (query: string) => {
    const next = forgetSearch(query);
    setRecent(next);
    setActive((a) => Math.min(a, next.length - 1));
  };
  const expanded = (open && !!q.trim()) || showRecent;
  // The sheet lifts away on Escape, an outside click or a pick; when the query
  // is cleared there is nothing left to show, so it goes at once.
  const sheet = usePresence(expanded || undefined, pop, { instant: !q.trim() && !showRecent });
  // The highlighted row stays in view as the arrow keys move through a long list.
  useEffect(() => {
    if (expanded && active >= 0) document.getElementById(`search-opt-${active}`)?.scrollIntoView({ block: "nearest", behavior: "instant" });
  }, [active, expanded]);
  return (
    <div className="search" role="search">
      <Icon name="search" size={14} />
      <input ref={input} className="input" type="search" placeholder={t("search.placeholder")} value={q} onChange={(e) => { const v = e.target.value; setQ(v); setOpen((o) => o || !!v); setActive(-1); }} onFocus={() => { setRecent(recentSearches()); setOpen(true); }} onBlur={(e) => { if (!pop.current?.contains(e.relatedTarget as Node | null)) { setOpen(false); setActive(-1); } }} onClick={() => setOpen(true)} onKeyDown={onKey} aria-label={t("search.placeholder")} role="combobox" aria-autocomplete="list" aria-expanded={expanded} aria-controls={expanded ? "search-results" : undefined} aria-activedescendant={expanded && active >= 0 ? `search-opt-${active}` : undefined} data-testid="search-input" />
      {sheet.value ? (
        <div {...sheet.exitProps} id={showRecent ? undefined : "search-results"} className={`search-popover ${sheet.motion}`} role={showRecent ? undefined : "listbox"} aria-label={showRecent ? undefined : t("a11y.searchResults")} style={{ minHeight: showRecent ? undefined : minHeight }} data-testid="search-popover">
          {showRecent ? (
            <>
              <div className="search-recent-head">
                <span className="grow" id="search-recent-title"><span className="search-recent-title">{t("search.recent")}</span> <span className="muted">· {t("search.recentLocal")}</span></span>
                <button type="button" className="btn text sm" tabIndex={-1} onMouseDown={(e) => { e.preventDefault(); setActive(-1); setRecent(clearSearches()); }} data-testid="search-recent-clear">{t("search.recentClear")}</button>
              </div>
              {/* The rows alone are the listbox; the header and its Clear sit outside it. */}
              <div id="search-results" role="listbox" aria-labelledby="search-recent-title">
                {recent.map((r, i) => (
                  <div key={r} id={`search-opt-${i}`} className={`result-row ${i === active ? "active" : ""}`} role="option" aria-selected={i === active} aria-description={t("search.recentForgetHint")} onMouseMove={(e) => { if (e.movementX || e.movementY) setActive(i); }} onMouseDown={(e) => { e.preventDefault(); searchFor(r); }} data-testid="search-recent">
                    <Icon name="restore" size={18} className="search-recent-icon" />
                    <div className="grow truncate">{r}</div>
                    {/* For the pointer only (Delete does it from the keyboard), so not a control inside the option. */}
                    <span className="search-recent-forget" aria-hidden="true" title={t("search.recentForget", { query: r })} onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); forget(r); }} data-testid="search-recent-forget"><Icon name="close" size={16} /></span>
                  </div>
                ))}
              </div>
            </>
          ) : null}
          {!showRecent && local && !localRows.length && !serverRows.length ? <div className="search-divider" role="presentation">{t("search.noResults", { query: q })}</div> : null}
          {/* Where lyrics were looked for heads the lyric matches, not the whole list. */}
          {!showRecent && localRows.length ? <div className="search-section" role="group" aria-label={t("nav.library")}>{localRows.map((r, i) => (r.lyric && !localRows[i - 1]?.lyric ? [<div key="lyrics-scope" className="search-divider" role="presentation">{t("search.lyricsScope")}</div>, renderRow(r, i)] : renderRow(r, i)))}</div> : null}
          {!showRecent && local && (!server || serverRows.length) ? <div className="search-divider" role="presentation" data-testid="search-divider">{server ? t("search.server") : t("search.searching")}</div> : null}
          {!showRecent && serverRows.length ? <div className="search-section" role="group" aria-label={t("search.server")} data-testid="search-server-batch">{serverRows.map((r, i) => renderRow(r, localRows.length + i))}</div> : null}
        </div>
      ) : null}
    </div>
  );
}

function JobsIndicator() {
  const jobs = useApp((s) => s.jobs);
  const problems = useApp((s) => s.problems);
  const sync = useApp((s) => s.syncProgress);
  const server = useApp((s) => s.account);
  // Library syncs are summarised as one row (last result only), not listed one row per run.
  const others = jobs.filter((j) => j.kind !== "librarySync");
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const running = jobs.filter(isActive);
  const waiting = jobs.filter(isWaiting);
  const failed = jobs.some((j) => j.state === "failed") || problems.length > 0;
  const offline = useOfflineReason();
  const offlineMode = useSetting(SK.networkOfflineMode, false);
  const setSetting = useApp((s) => s.setSetting);
  // Out of reach with the network up for a while: a quiet mark on the icon, the server's row says which.
  const unreachableIds = useUnreachableIds();
  const unreachable = server && unreachableIds.includes(server.id) ? server : undefined;
  const popover = usePresence<true, HTMLDivElement>(open || undefined);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => { if (!ref.current?.contains(e.target as Node)) setOpen(false); };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open]);
  const cmd = (type: "cancelJob" | "retryJob" | "pauseJob" | "resumeJob", id: string) => bridge().dispatch({ type, data: { id } } as never);
  const label = problems.length ? t("jobs.problems", { count: problems.length })
    : running.length ? t("jobs.running", { count: running.length })
    : waiting.length ? t("jobs.waiting", { count: waiting.length })
    : offline ? t(offline === "offlineMode" ? "misc.offlineMode" : "misc.noConnection")
    : unreachable ? t("misc.serverUnreachable", { server: unreachable.name })
    : t("jobs.idle");
  return (
    <div ref={ref} style={{ position: "relative" }} onKeyDown={(e) => { if (e.key === "Escape" && open) { e.preventDefault(); e.stopPropagation(); setOpen(false); button.current?.focus(); } }}>
      <button ref={button} type="button" className="btn icon jobs-btn" aria-label={`${t("jobs.title")}: ${label}`} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen((o) => !o)} data-testid="jobs-button">
        <Icon name={running.length ? "spinner" : failed ? "warn" : offline ? "offline" : "cloud"} className={running.length ? "spin" : ""} />
        {running.length || failed || unreachable ? <span className={`dot ${failed || unreachable ? "problem" : ""}`} /> : null}
      </button>
      {popover.value ? (
        <div {...popover.exitProps} className={`popover ${popover.motion}`} role="dialog" aria-label={t("jobs.title")} data-testid="jobs-popover">
          <div className="item row" data-testid="offline-mode-row">
            <span className="grow">{t("settings.offlineMode")}</span>
            <Switch checked={offlineMode} onChange={(checked) => setSetting(SK.networkOfflineMode, checked)} aria-label={t("settings.offlineMode")} data-testid="jobs-offline-mode" />
          </div>
          {server ? <SyncRow server={server} job={jobs.filter((j) => j.kind === "librarySync").sort((a, b) => b.createdAt - a.createdAt)[0]} sync={sync} unreachable={!!unreachable} /> : null}
          {!server && !others.length && !problems.length ? <div className="item muted">{t("jobs.idle")}</div> : null}
          {others.length ? <div className="section-title">{t("jobs.jobsHeading")}</div> : null}
          {others.slice(0, 20).map((j: Job) => (
            <div key={j.id} className="item" data-testid="job-row">
              <div className="row">
                <span className="grow truncate">{j.label}</span>
                <span className={`badge ${j.state === "failed" ? "warn" : j.state === "done" ? "ok" : ""}`} data-testid="job-state">{t(jobStateLabel(j))}</span>
              </div>
              <div className={`progress ${j.state === "failed" ? "failed" : ""}`}><div style={{ width: j.total ? `${Math.min(100, (j.done / j.total) * 100)}%` : j.state === "done" ? "100%" : "30%" }} /></div>
              <div className="row small muted">
                <span className="grow">{j.total ? t("jobs.progress", { done: j.done, total: j.total }) : t("jobs.progressUnknown", { done: j.done })}{j.failed ? ` · ${t("jobs.failedCount", { failed: j.failed })}` : ""}</span>
                {j.state === "running" && j.cancellable ? <button type="button" className="btn sm" onClick={() => cmd("pauseJob", j.id)}>{t("jobs.pause")}</button> : null}
                {j.state === "paused" ? <button type="button" className="btn sm" onClick={() => cmd("resumeJob", j.id)}>{t("jobs.resume")}</button> : null}
                {isPending(j) && j.cancellable ? <button type="button" className="btn sm" onClick={() => cmd("cancelJob", j.id)}>{t("jobs.cancel")}</button> : null}
                {j.state === "failed" || j.state === "cancelled" ? <button type="button" className="btn sm" onClick={() => cmd("retryJob", j.id)}>{t("jobs.retry")}</button> : null}
              </div>
            </div>
          ))}
          {problems.length ? (
            <>
              <div className="section-title row"><span className="grow">{t("jobs.problemsHeading")}</span><button type="button" className="btn sm ghost" onClick={() => bridge().dispatch({ type: "dismissAllProblems" })}>{t("jobs.dismissAll")}</button></div>
              {problems.map((p) => (
                <div key={p.id} className="item" data-testid="problem-row">
                  <div className="row"><Icon name="warn" size={14} style={{ color: "var(--warn)" }} /><span className="grow">{p.summary}</span><span className="faint xs">{fmtRelative(p.createdAt)}</span></div>
                  {p.detail ? <div className="small muted">{p.detail}</div> : null}
                  <div className="row">
                    <span className="grow" />
                    {p.retryable ? <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "retryProblem", data: { id: p.id } })}>{t("jobs.retry")}</button> : null}
                    <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "dismissProblem", data: { id: p.id } })}>{t("jobs.dismiss")}</button>
                  </div>
                </div>
              ))}
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** The server's sync as one row: what it is doing or when it last finished, the library size or live count, one action. */
function SyncRow({ server, job, sync, unreachable }: { server: AccountInfo; job: Job | undefined; sync: SyncProgress | undefined | null; unreachable: boolean }) {
  const active = job && isPending(job) ? job : undefined;
  const held = !!active && isWaiting(active);
  // lastSync is only stamped on success, so a failed or cancelled run newer than it is the latest word.
  const unsuccessful = job && (job.state === "failed" || job.state === "cancelled") && job.updatedAt > (server.lastSync ?? 0) ? job : undefined;
  // A failed or cancelled run never reports finished, so its last progress lingers: only a job that
  // is running (or paused, for its count) owns it, and a queued one hasn't started yet.
  const live = sync && !sync.finished && sync.serverId === server.id && (active?.state === "running" || active?.state === "paused") ? sync : undefined;
  const total = live?.total || undefined;
  // Other phases report against the track total too (albums by album offset), so only tracks get a fraction.
  const fraction = live && total && live.phase === "tracks" ? Math.min(1, Math.max(0, live.done / total)) : undefined;
  const failed = unsuccessful?.state === "failed";
  const headline = active?.state === "paused" ? t("sync.paused")
    : active && live ? t("sync.phase", { phase: live.phase })
    : active && held ? t(jobStateLabel(active))
    : active ? t("sync.waiting")
    : unsuccessful ? t(failed ? "sync.failedWhen" : "sync.cancelledWhen", { when: fmtRelative(unsuccessful.updatedAt) })
    : server.lastSync ? t("sync.syncedWhen", { when: fmtRelative(server.lastSync) })
    : t("sync.never");
  const tracks = server.lastSyncTracks;
  // Only tracks get a count (other phases report against the track total too), and after a failure
  // the last good run's size would read as the failed run's.
  const supporting = active && live && total && live.phase === "tracks" ? t("jobs.progress", { done: live.done, total })
    : !active && !unsuccessful && tracks != null ? t(tracks === 1 ? "sync.serverTrack" : "sync.serverTracks", { server: server.name, count: tracks })
    : server.name;
  const dispatch = bridge().dispatch;
  return (
    <div className="item" data-testid="sync-summary">
      <div className="row">
        <div className="grow" style={{ minWidth: 0 }}>
          <div className="truncate" style={{ fontWeight: 600, color: failed ? "var(--warn)" : undefined }}>{headline}</div>
          <div className="small muted truncate">{supporting}{unreachable ? <span data-testid="server-unreachable" style={{ color: "var(--warn)" }}>{` · ${t("settings.serverUnreachable")}`}</span> : null}</div>
        </div>
        {!active && failed ? <button type="button" className="btn sm ghost" onClick={() => dispatch({ type: "retryJob", data: { id: unsuccessful.id } })}>{t("jobs.retry")}</button>
          : !active ? <button type="button" className="btn icon sm ghost" aria-label={t("sync.now")} title={t("sync.now")} data-testid="sync-now" onClick={() => dispatch({ type: "syncLibrary", data: { full: false } })}><Icon name="sync" size={16} /></button>
          : active.state === "paused" ? <button type="button" className="btn sm ghost" onClick={() => dispatch({ type: "resumeJob", data: { id: active.id } })}>{t("jobs.resume")}</button>
          : active.cancellable ? <button type="button" className="btn sm ghost" onClick={() => dispatch({ type: "cancelJob", data: { id: active.id } })}>{t("jobs.cancel")}</button>
          : null}
      </div>
      {active && !held ? <div className="progress"><div style={{ width: fraction != null ? `${fraction * 100}%` : active.state === "paused" ? "0%" : "30%" }} /></div> : null}
    </div>
  );
}
