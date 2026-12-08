// The now playing side panel (docs/design.md, "Desktop layout"): one floating,
// scrolling pane. The overview shows the artwork, the title and artist with
// add to playlist and More, then three cards: Lyrics (the previous, current
// and next lines, following playback), Up next (the next three songs) and
// About (album, genre, plays, format). A cover whose bottom edge carries on
// (lib/immersive.ts, as on the phone's player) runs edge to edge at the top,
// its continuation behind the title and the cards; others are a rounded card.
// Each card's link drills in to its own
// view, with a back arrow: Lyrics (the synced lyrics), Queue (the queue
// selector, Autoplay and the timeline), About this song, and Recent queues.
// The player bar's lyrics and queue buttons open those views directly.
// Resizable by its left edge; below 900px it is a drawer over the content.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import type { ActiveTransition, ArtworkEdge, ImmersiveArtwork, QueueEntry, Track, TrackRef } from "@core/api";
import { t } from "@shared/strings";
import { SK } from "@shared/settings-keys";
import { showSideView, sidePanelShown, useApp, useSetting, type Route, type SideView } from "../store/app";
import { useQuery } from "../store/queries";
import { usePositionValue } from "../store/position";
import { bridge } from "../core/bridge";
import { executeAction } from "../store/actions";
import { fmtTime } from "../lib/format";
import { upcomingEntries } from "../lib/queue-view";
import { mapLyrics } from "../lib/lyrics-map";
import { NARROW, useMediaQuery, usePrefersReducedMotion } from "../lib/media";
import { usePresence } from "../lib/presence";
import { openContextMenu, openMenuFromButton } from "./ContextMenu";
import { QueuePanel } from "./QueuePanel";
import { SavedQueues } from "./SavedQueues";
import { LyricsView } from "./LyricsView";
import { EmptyState } from "./EmptyState";
import { Artwork } from "./Artwork";
import { useActiveMix, useMixAlpha } from "../lib/automix-fade";
import { useCoverSwipe } from "../lib/cover-swipe";
import { AboutSong, formatLine } from "./AboutSong";
import { ArtistChooser } from "./ArtistChooser";
import { Icon } from "./Icon";
import { LyricsOptionsButton } from "./LyricsOptions";
import { drawContinuation, endColour, isFlat, prepareScene, sceneKey, scrimOver, toneForText, useScene, withTone, type Scene } from "../lib/immersive";
import { refOf } from "../lib/track-ref";
import { dragSource, type DragPayload } from "../lib/drag";

/** The song playing, as a drag (to a playlist, or onto the queue to hear it again). */
function nowDrag(ref: TrackRef, title: string): DragPayload {
  return { target: { type: "tracks", data: { tracks: [ref] } }, label: title };
}

const MIN_W = 300;
const MAX_W = 560;
/** A double-click on the edge goes back to this (store/app's default). */
const DEFAULT_W = 360;

/**
 * The panel's column as laid out, and the widest it can go: the window holds it narrower than the
 * width chosen while the content would drop under --content-min (global.css .app-body).
 */
function shownWidth(): { width: number; max: number } {
  const body = document.querySelector<HTMLElement>('[data-testid="app-body"]');
  if (!body) return { width: useApp.getState().panels.rightWidth, max: MAX_W };
  const style = getComputedStyle(body);
  const [, content = 0, right = 0] = style.gridTemplateColumns.split(" ").map(parseFloat);
  const contentMin = parseFloat(style.getPropertyValue("--content-min")) || 400;
  return { width: Math.round(right), max: Math.max(MIN_W, Math.min(MAX_W, Math.floor(right + content - contentMin))) };
}
/** Where each drill-in goes back to. */
const PARENT: Record<Exclude<SideView, "overview">, SideView> = { lyrics: "overview", queue: "overview", about: "overview", recent: "queue" };
const TITLES: Record<Exclude<SideView, "overview">, Parameters<typeof t>[0]> = { lyrics: "lyrics.title", queue: "queue.title", about: "nowPlaying.aboutSong", recent: "queue.recentTitle" };

export function NowPlayingSidebar() {
  const panels = useApp((s) => s.panels);
  const setPanels = useApp((s) => s.setPanels);
  const [widthDrag, setWidthDrag] = useState<{ x: number; w: number; max: number } | undefined>(undefined);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!widthDrag) return;
    // Pinned at the shown width (a window holding a wider chosen one), the choice stands until moved.
    let moved = false;
    const move = (e: MouseEvent) => {
      const next = Math.max(MIN_W, Math.min(widthDrag.max, widthDrag.w - (e.clientX - widthDrag.x)));
      moved ||= next !== widthDrag.w;
      if (moved) setPanels({ rightWidth: next });
    };
    const up = () => setWidthDrag(undefined);
    // The resize cursor everywhere, and nothing under the pointer lighting up (as the sidebar's edge).
    document.documentElement.dataset.resizing = "col";
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
    return () => {
      delete document.documentElement.dataset.resizing;
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
  }, [widthDrag, setPanels]);

  const narrow = useMediaQuery(NARROW);
  const setDrawerOpen = useApp((s) => s.setDrawerOpen);
  const reveal = useApp((s) => s.queueDropReveal);
  // The drawer withdraws before it unmounts; the docked panel is part of the
  // layout (the content pane widens the moment it closes), so it just goes.
  // With nothing playing it isn't shown at all (store/app.ts sidePanelShown).
  const open = useApp((s) => sidePanelShown(s, narrow));
  const presence = usePresence(open || undefined, ref, { instant: !narrow });
  if (!presence.value) return null;
  const view = reveal ? "queue" : panels.rightView;
  return (
    <aside {...presence.exitProps} id="side-panel" className={`right-panel ${narrow ? "drawer" : ""} ${presence.closing ? "closing" : ""}`} aria-label={t("a11y.sidePanel")} data-view={view} data-drop-reveal={reveal || undefined} data-testid="right-panel"
      onKeyDown={narrow ? (e) => { if (e.key === "Escape" && !e.defaultPrevented) { e.preventDefault(); e.stopPropagation(); setDrawerOpen(false); document.querySelector<HTMLElement>('[data-testid="toggle-side-panel"]')?.focus(); } } : undefined}>
      <div className={`resize-handle ${widthDrag ? "dragging" : ""}`} style={{ left: -3, right: "auto" }}
        // From the width shown (the window may hold it under the one chosen), so the edge never lags the pointer.
        onMouseDown={(e) => { if (e.button !== 0) return; e.preventDefault(); const shown = shownWidth(); setWidthDrag({ x: e.clientX, w: shown.width, max: shown.max }); }}
        onDoubleClick={() => setPanels({ rightWidth: DEFAULT_W })}
        role="separator" aria-orientation="vertical" aria-label={t("a11y.resizeSidePanel")} aria-valuenow={panels.rightWidth} aria-valuemin={MIN_W} aria-valuemax={MAX_W} tabIndex={0}
        onKeyDown={(e) => { const d = e.key === "ArrowLeft" ? 16 : e.key === "ArrowRight" ? -16 : 0; if (!d) return; e.preventDefault(); e.stopPropagation(); const shown = shownWidth(); const next = Math.max(MIN_W, Math.min(shown.max, shown.width + d)); if (next !== shown.width) setPanels({ rightWidth: next }); }} data-testid="side-panel-resize" />
      <div className="side-pane">
        <SideViews view={view} />
      </div>
    </aside>
  );
}

/** The current view, sliding in from the right when drilling in and from the left when going back (M3 shared axis). */
const depth = (v: SideView) => (v === "overview" ? 0 : v === "recent" ? 2 : 1);

function SideViews({ view }: { view: SideView }) {
  const [shown, setShown] = useState<{ view: SideView; from?: SideView; direction?: "forward" | "back" }>({ view });
  if (shown.view !== view) setShown({ view, from: shown.view, direction: depth(view) >= depth(shown.view) ? "forward" : "back" });
  const ref = useRef<HTMLDivElement>(null);
  // Moving between views from inside the panel (a card's link, the back arrow), focus follows:
  // onto the back arrow going in, onto the link that went in coming back. Focus elsewhere (the
  // player bar's buttons) stays where it is.
  useLayoutEffect(() => {
    const from = shown.from;
    if (!from) return;
    const active = document.activeElement;
    if (active && active !== document.body && !ref.current?.parentElement?.contains(active)) return;
    const back = shown.direction === "back" ? ref.current?.querySelector<HTMLElement>(`[data-drill="${from}"]`) : undefined;
    (back ?? ref.current?.querySelector<HTMLElement>('[data-testid="sidebar-back"]'))?.focus({ preventScroll: true });
  }, [shown]);
  return (
    <div ref={ref} key={view} className={`side-view ${shown.direction ? `enter-${shown.direction}` : ""}`} data-testid={`sidebar-${view}`}>
      {view === "overview" ? <Overview /> : <DrillIn view={view} />}
    </div>
  );
}

function DrillIn({ view }: { view: Exclude<SideView, "overview"> }) {
  const now = useApp((s) => s.nowPlaying);
  const navigate = useApp((s) => s.navigate);
  return (
    <section className={`side-drill side-drill-${view}`} aria-labelledby={`side-title-${view}`}>
      <div className="side-drill-head">
        <button type="button" className="side-icon-btn" aria-label={t("nowPlaying.back")} title={t("nowPlaying.back")} onClick={() => showSideView(PARENT[view])} data-testid="sidebar-back"><Icon name="back" size={22} /></button>
        <h2 className="side-drill-title" id={`side-title-${view}`}>{t(TITLES[view])}</h2>
        <span className="spacer" />
        {view === "lyrics" ? <LyricsOptionsButton className="side-icon-btn" placement="below" /> : null}
        {view === "queue" ? <button type="button" className="side-icon-btn" title={t("queue.clear")} aria-label={t("queue.clear")} onClick={() => bridge().dispatch({ type: "clearQueue" })} data-testid="queue-clear"><Icon name="trash" size={20} /></button> : null}
      </div>
      <div className="side-drill-body">
        {view === "lyrics" ? <LyricsPane /> : null}
        {view === "queue" ? <QueuePanel /> : null}
        {view === "recent" ? <SavedQueues /> : null}
        {view === "about" ? <div className="side-scroll"><AboutSong variant="side" track={now ? refOf(now.track) : undefined} onNavigate={(r: Route) => navigate(r)} /></div> : null}
      </div>
    </section>
  );
}

/** How long the side panel's width holds still before its continuation is drawn again. */
const RESIZE_SETTLE_MS = 160;
/** Without any card under the title, how long a reflection's fade runs below it. */
const NO_CARD_FADE = 180;
/** Muted text's opacity over the continuation (--fg-muted there): the scrim is sized for it. */
const MUTED_ALPHA = 0.8;

function Overview() {
  const now = useApp((s) => s.nowPlaying);
  const navigate = useApp((s) => s.navigate);
  const track = now?.track;
  const { mix, clockOffsetMs } = useActiveMix();
  const scene = useOverviewScene(track?.coverArt, mix);
  const overview = useRef<HTMLDivElement>(null);
  useMixAlpha(overview, mix, clockOffsetMs);
  const art = useRef<HTMLDivElement>(null);
  const coverSwipe = useCoverSwipe(art);
  const immersive = !!scene.edge;
  // A reflection fades into its end colour behind the first card under the title row (Lyrics, or
  // Up next without lyrics): from the title row's bottom to that card's bottom. Kept on the
  // overview for the stylesheet as the content and the width change.
  useLayoutEffect(() => {
    const el = overview.current;
    if (!el || !immersive) return;
    const place = () => {
      const title = el.querySelector<HTMLElement>(".side-title-row");
      if (!title) return;
      const start = title.offsetTop + title.offsetHeight;
      const first = title.nextElementSibling as HTMLElement | null;
      const end = first ? first.offsetTop + first.offsetHeight : start + NO_CARD_FADE;
      el.style.setProperty("--side-fade-at", `${start}px`);
      el.style.setProperty("--side-fade-len", `${Math.max(1, end - start)}px`);
    };
    place();
    const ro = new ResizeObserver(place);
    ro.observe(el);
    return () => ro.disconnect();
  }, [immersive]);
  if (!track || !now) return <div className="side-scroll"><EmptyState message={t("player.nothingPlaying")} icon="music" action={<span className="small muted">{t("player.nothingPlayingHint")}</span>} testId="sidebar-empty" /></div>;
  const { layers, edge, fading, mixing, settle } = scene;
  // The overview takes the cover's colour to the end of the scroll: an extension its own (under its
  // scrim), a reflection the colour it fades into, both toned for the text over them; every card
  // sits on it in the edge's tone.
  // Mid-mix, the edge is the playing scene's: its colour comes from that scene's image.
  const img = (mixing ? layers.find((l) => l.edge === edge) : undefined)?.scene?.img ?? layers.at(-1)?.scene?.img;
  const style = edge ? ({ "--side-fill": fillOf(edge, img) } as CSSProperties) : undefined;
  const fill = !!edge;
  const hasBackdrop = layers.some((l) => l.edge);
  return (
    <div className="side-scroll" data-fill={fill ? "" : undefined} style={style} data-testid="sidebar-scroll">
      <div ref={overview} className={`side-overview ${edge ? "immersive" : ""}`} data-style={edge?.style} data-tone={edge ? (edge.light ? "light" : "dark") : undefined} data-flat={edge && isFlat(edge) ? "" : undefined} data-fill={fill ? "" : undefined} data-testid="side-overview">
      {hasBackdrop ? (
        <div className="side-backdrop" aria-hidden="true">
          {layers.map((l, i) => (l.edge ? <SideContinuation key={l.key} img={l.scene?.img} edge={l.edge} entering={!mixing && fading && i === layers.length - 1} mixRole={l.mixRole} /> : null))}
        </div>
      ) : null}
      <div ref={art} className={`side-art ${coverSwipe.className}`} style={coverSwipe.style} data-testid="sidebar-art" data-immersive={edge ? edge.style : undefined} data-automix-fade={mixing ? "true" : undefined} {...dragSource(nowDrag(now.item.track, track.title), { allowControls: true })}>
        {layers.length ? layers.map((l, i) => {
          const animClass = l.mixRole === "in" ? "side-mix-in" : !mixing && fading && i === layers.length - 1 ? "fade-in-art" : "";
          return l.scene?.url ? (
            <img key={l.key} src={l.scene.url} alt="" draggable={false} className={animClass} onAnimationEnd={mixing ? undefined : settle} />
          ) : (
            <div key={l.key} className={`placeholder ${animClass}`}><Icon name="music" size={48} /></div>
          );
        }) : <div className="placeholder"><Icon name="music" size={48} /></div>}
      </div>
      <div className="side-title-row">
        <div className="side-titles" {...dragSource(nowDrag(now.item.track, track.title), { allowControls: true })} data-testid="sidebar-titles">
          <h2 className="side-title" title={track.title}>{track.albumId ? <button type="button" className="side-text-link" onClick={() => navigate({ view: "album", id: track.albumId as string })}>{track.title}</button> : track.title}</h2>
          <div className="side-artist"><ArtistChooser track={track} className="artist-chooser" onNavigate={navigate} testId="sidebar-artist" /></div>
        </div>
        <button type="button" className="side-icon-btn" aria-label={t("action.addToPlaylist")} title={t("action.addToPlaylist")} onClick={(e) => void executeAction("addToPlaylist", undefined, { anchor: e.currentTarget })} aria-haspopup="menu" data-testid="sidebar-add"><Icon name="playlistAdd" size={22} /></button>
        <button type="button" className="side-icon-btn" aria-label={t("misc.more")} title={t("misc.more")} aria-haspopup="menu" onClick={(e) => openMenuFromButton(e, { type: "queueItems", data: { keys: [now.item.key] } }, { screen: "nowPlaying" })} data-testid="sidebar-more"><Icon name="more" size={22} /></button>
      </div>
      <LyricsCard trackId={track.id} durationMs={track.durationMs} />
      <UpNextCard />
      <AboutCard track={refOf(track)} />
      </div>
    </div>
  );
}

/**
 * The overview's colour past the canvas, as `r, g, b`: for an extension its base colour under its
 * scrim (exactly what its canvas ends in); for a reflection the colour it ends up at (the cover's
 * bottom strip averaged), toned, keeping its hue, so the text over it reaches 4.5:1.
 */
function fillOf(edge: ArtworkEdge, img: HTMLImageElement | undefined): string {
  const base = { r: (edge.baseColor >> 16) & 255, g: (edge.baseColor >> 8) & 255, b: edge.baseColor & 255 };
  const under = edge.light ? 255 : 0;
  const scrimmed = { r: base.r * (1 - edge.scrim) + under * edge.scrim, g: base.g * (1 - edge.scrim) + under * edge.scrim, b: base.b * (1 - edge.scrim) + under * edge.scrim };
  const c = edge.style === "mirror" ? toneForText((img && endColour(img)) ?? scrimmed, edge.light, MUTED_ALPHA) : { r: Math.round(scrimmed.r), g: Math.round(scrimmed.g), b: Math.round(scrimmed.b) };
  return `${c.r}, ${c.g}, ${c.b}`;
}

/** The latest a new cover's scene has faded in over the last (side-art-in is quicker). */
const SCENE_FADE_MS = 2000;

/**
 * The overview's artwork, one scene per cover (lib/immersive.ts): its layout's bottom edge decides
 * between edge to edge (with its continuation, in the tone the text follows) and a rounded card.
 * The next cover's scene is prepared ahead; a new one fades in over the last, which stays beneath
 * only when laid out the same way.
 */
type MixRole = "base" | "in" | "out";

function useOverviewScene(coverArt: string | undefined, mix: ActiveTransition | undefined) {
  const preference = useSetting<ImmersiveArtwork>(SK.displayImmersiveArtwork, "automatic");
  const themeSetting = useSetting<"system" | "light" | "dark">(SK.displayTheme, "system");
  const systemDark = useMediaQuery("(prefers-color-scheme: dark)");
  const dark = themeSetting === "dark" || (themeSetting === "system" && systemDark);
  const scene = useScene(coverArt, preference, dark);
  const mixFrom = useScene(mix?.fromCoverArt, preference, dark);
  const mixTo = useScene(mix?.toCoverArt, preference, dark);
  const next = useApp((s) => upcomingEntries(s.queue)[0]?.track.coverArt);
  useEffect(() => {
    if (next) void prepareScene(next, preference, dark);
  }, [next, preference, dark]);
  const edgeOf = (s: Scene | undefined): ArtworkEdge | undefined => {
    const e = s?.layout?.bottom;
    return e && e.style !== "card" ? withTone(e, e.light, MUTED_ALPHA) : undefined;
  };
  const [state, setState] = useState<{ shown: Scene[]; mixToCover?: string }>({ shown: [] });
  if (mix) {
    const target = scene ? [scene] : [];
    const sameShown = state.shown.length === target.length && state.shown[0] === target[0];
    if (!sameShown || state.mixToCover !== mix.toCoverArt) {
      setState({ shown: target, mixToCover: mix.toCoverArt });
    }
  } else if (scene ? state.shown.at(-1) !== scene : state.shown.length > 0) {
    const settledFromMix = state.mixToCover !== undefined && scene?.coverArt === state.mixToCover;
    setState({
      shown: scene ? (settledFromMix ? [scene] : [...state.shown.slice(-1), scene]) : [],
      mixToCover: undefined,
    });
  } else if (state.mixToCover !== undefined) {
    setState({ shown: state.shown, mixToCover: undefined });
  }
  const settle = () => setState((s) => ({ ...s, shown: s.shown.slice(-1) }));
  useEffect(() => {
    if (state.shown.length < 2) return;
    const id = window.setTimeout(settle, SCENE_FADE_MS);
    return () => window.clearTimeout(id);
  }, [state.shown]);
  const edge = edgeOf(scene);
  if (mix) {
    const fromEdge = edgeOf(mixFrom);
    const toEdge = edgeOf(mixTo);
    const layers: { key: string; scene: Scene | undefined; edge: ArtworkEdge | undefined; mixRole: MixRole }[] = [
      { key: mixFrom ? sceneKey(mixFrom) : "mix-from:none", scene: mixFrom, edge: fromEdge, mixRole: fromEdge ? "out" : "base" },
      { key: mixTo ? sceneKey(mixTo) : "mix-to:none", scene: mixTo, edge: toEdge, mixRole: "in" },
    ];
    return { layers, edge: edge ?? fromEdge ?? toEdge, fading: false, mixing: true, settle };
  }
  const layers = state.shown
    .filter((s, i) => i === state.shown.length - 1 || !edgeOf(s) === !edge)
    .map((s) => ({ key: sceneKey(s), scene: s as Scene | undefined, edge: edgeOf(s), mixRole: undefined as MixRole | undefined }));
  return { layers, edge, fading: layers.length > 1, mixing: false, settle };
}

/**
 * The continuation under an edge-to-edge artwork: a canvas the artwork's width and twice its
 * height (the artwork, then as long again carried on), drawn once per cover and width; past it
 * the overview carries on in the edge's base colour, and both fade into the pane below the
 * Lyrics card (CSS).
 */
function SideContinuation({ img, edge, entering, mixRole }: { img: HTMLImageElement | undefined; edge: ArtworkEdge; entering: boolean; mixRole?: MixRole }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [width, setWidth] = useState(0);
  /** The width last drawn at. */
  const drawn = useRef(0);
  // The first size draws at once; later ones (dragging the panel's edge) only once the width has
  // held for a moment, the last drawing stretched to fit meanwhile: a draw blurs several large
  // working canvases and reads one back, too much for every frame of a drag.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    let timer = 0;
    const ro = new ResizeObserver(() => {
      window.clearTimeout(timer);
      const w = el.clientWidth;
      if (!drawn.current) setWidth(w);
      else timer = window.setTimeout(() => setWidth(w), RESIZE_SETTLE_MS);
    });
    ro.observe(el);
    return () => {
      ro.disconnect();
      window.clearTimeout(timer);
      // Give the bitmap back now, not at the next collection.
      el.width = el.height = 0;
    };
  }, []);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !width) return;
    const dpr = window.devicePixelRatio || 1;
    el.width = Math.round(width * dpr);
    el.height = Math.round(width * 2 * dpr);
    drawn.current = width;
    drawContinuation(el, img, edge, "bottom", undefined, { bottomFade: false, baseFill: true });
    // Under the title and the first card, where the artwork's own detail still shows, as much more
    // scrim as the text needs there: eased in under the artwork's fading edge, out again before
    // the canvas ends in the overview's colour.
    const S = el.width;
    const extra = scrimOver(el, S, S * 1.45, edge.light, MUTED_ALPHA);
    const ctx = el.getContext("2d");
    if (ctx && extra > 0.005) {
      const rgb = edge.light ? "255,255,255" : "0,0,0";
      const g = ctx.createLinearGradient(0, S * 0.7, 0, S * 1.9);
      const stops: [number, number][] = [[0, 0], [0.25, 1], [0.625, 1], [1, 0]];
      for (let i = 0; i < stops.length - 1; i++) {
        const [p0, a0] = stops[i]!;
        const [p1, a1] = stops[i + 1]!;
        for (let k = 0; k < 8; k++) {
          const t = k / 8;
          g.addColorStop(p0 + (p1 - p0) * t, `rgba(${rgb},${(a0 + (a1 - a0) * t * t * (3 - 2 * t)) * extra})`);
        }
      }
      g.addColorStop(1, `rgba(${rgb},0)`);
      ctx.fillStyle = g;
      ctx.fillRect(0, S * 0.7, el.width, S * 1.2);
    }
  }, [img, edge, width]);
  const cls = mixRole === "in" ? "side-mix-in" : mixRole === "out" ? "side-mix-out" : entering ? "fade-in-art" : "";
  return <canvas ref={ref} className={`side-continuation ${cls}`} aria-hidden="true" data-testid="sidebar-continuation" data-style={edge.style} data-drawn={width || undefined} />;
}

function Card({ id, title, link, linkLabel, onLink, children, testId, drill }: { id: string; title: string; link: string; linkLabel?: string; onLink: () => void; children: React.ReactNode; testId: string; drill: SideView }) {
  return (
    <section className="side-card" aria-labelledby={`side-card-${id}`} data-card={id} data-testid={testId}>
      <div className="side-card-head">
        <h3 className="side-card-title" id={`side-card-${id}`}>{title}</h3>
        <button type="button" className="side-card-link" aria-label={linkLabel} onClick={onLink} data-drill={drill} data-testid={`${testId}-link`}>{link}</button>
      </div>
      {children}
    </section>
  );
}

/** The previous, current and next lines, following playback (static for unsynced lyrics). Hidden when the song has none. */
function LyricsCard({ trackId, durationMs }: { trackId: string; durationMs: number | undefined }) {
  const lyrics = useApp((s) => (s.lyrics && s.lyrics.trackId === trackId ? s.lyrics.lyrics : undefined));
  const mapped = useMemo(() => (lyrics ? mapLyrics(lyrics) : undefined), [lyrics]);
  const lines = useMemo(() => mapped?.lines.filter((l) => !l.isBG && l.words.some((w) => w.word.trim())) ?? [], [mapped]);
  const peekLines = useMemo(() => lines.map((l) => ({ text: l.words.map((w) => w.word).join(""), start: l.startTime })), [lines]);
  if (!mapped || !lines.length) return null;
  return (
    <Card id="lyrics" title={t("lyrics.title")} link={t("nowPlaying.showLyrics")} onLink={() => showSideView("lyrics")} drill="lyrics" testId="sidebar-lyrics-card">
      {mapped.synced ? <SyncedPeek lines={peekLines} durationMs={durationMs} /> : (
        <ol className="lyrics-peek" aria-label={t("lyrics.title")}>
          {lines.slice(0, 3).map((l, i) => <li key={i} className="peek-line">{l.words.map((w) => w.word).join("")}</li>)}
        </ol>
      )}
    </Card>
  );
}

function SyncedPeek({ lines, durationMs }: { lines: { text: string; start: number }[]; durationMs: number | undefined }) {
  const stamp = useApp((s) => s.transport.position);
  const offset = useApp((s) => s.connection.clockOffsetMs);
  // Behind the fullscreen player nothing here shows: no need to follow the frames.
  const covered = useApp((s) => s.fullscreen);
  const lineAt = useCallback((pos: number) => {
    let at = -1;
    for (let i = 0; i < lines.length; i++) {
      if ((lines[i]?.start ?? 0) <= pos) at = i;
      else break;
    }
    return at;
  }, [lines]);
  // Re-renders only when the current line changes, and follows playback only while it plays.
  const active = usePositionValue(stamp, durationMs, offset, lineAt, !covered);
  const reduced = usePrefersReducedMotion();
  // The whole song in a fixed window: the current line (before the first, the first) held at its
  // middle, the lines above and below fading out (lyrics-peek's mask), gliding as it moves on.
  const centre = Math.max(0, active);
  const view = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const [shift, setShift] = useState(0);
  // The first placement for a song (a mount, a new track, lyrics arriving mid-song) jumps straight
  // there; only the moves after it glide.
  const [glide, setGlide] = useState(false);
  const placedFor = useRef<unknown>(null);
  useLayoutEffect(() => {
    const v = view.current;
    const ol = list.current;
    if (!v || !ol) return;
    const place = () => {
      const li = ol.children[centre] as HTMLElement | undefined;
      if (li) setShift(Math.round(v.clientHeight / 2 - (li.offsetTop + li.offsetHeight / 2)));
    };
    place();
    if (placedFor.current !== lines) {
      placedFor.current = lines;
      setGlide(false);
      requestAnimationFrame(() => requestAnimationFrame(() => setGlide(true)));
    }
    // The card resizing, the lines rewrapping (the current one grows) and the font arriving all move the middle.
    const ro = new ResizeObserver(place);
    ro.observe(v);
    ro.observe(ol);
    void document.fonts.ready.then(place);
    return () => ro.disconnect();
  }, [centre, active, lines]);
  return (
    <div ref={view} className={`lyrics-peek-view ${glide && !reduced ? "moving" : ""}`}>
      <ol ref={list} className="lyrics-peek synced" aria-label={t("lyrics.title")} data-active={active} style={{ transform: `translateY(${shift}px)` }}>
        {lines.map((line, i) => {
          const current = i === active;
          return <li key={i} className={`peek-line ${current ? "current" : ""}`} aria-current={current ? "true" : undefined}>{line.text}</li>;
        })}
      </ol>
    </div>
  );
}

function UpNextCard() {
  const queue = useApp((s) => s.queue);
  const next: QueueEntry[] = upcomingEntries(queue).slice(0, 3);
  const d = bridge().dispatch;
  return (
    <Card id="upnext" title={t("nowPlaying.upNext")} link={t("nowPlaying.openQueue")} onLink={() => showSideView("queue")} drill="queue" testId="sidebar-upnext-card">
      {next.length ? (
        <ul className="plain-list upnext-list">
          {next.map((e) => (
            // A double-click plays the song, like a queue row; so do Enter and Space (a button,
            // which the pointer's single click leaves alone).
            <li key={e.item.key}>
              <button type="button" className="upnext-row" {...dragSource({ target: { type: "queueItems", data: { keys: [e.item.key] } }, label: e.track.title })} onClick={(ev) => { if (ev.detail === 0) d({ type: "jumpToQueueItem", data: { key: e.item.key } }); }} onDoubleClick={() => d({ type: "jumpToQueueItem", data: { key: e.item.key } })} onContextMenu={(ev) => void openContextMenu(ev, { type: "queueItems", data: { keys: [e.item.key] } })} data-testid="sidebar-upnext-row">
                <Artwork id={e.track.coverArt} size={100} className="art" />
                <span className="text">
                  <span className="t1">{e.track.title}</span>
                  <span className="t2">{e.item.source.type === "autoplay" ? t("queue.autoplayFrom", { reason: e.item.source.data.reason }) : e.track.artist}</span>
                </span>
                <span className="dur">{fmtTime(e.track.durationMs)}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : <p className="side-card-empty">{t("nowPlaying.nothingNext")}</p>}
    </Card>
  );
}

function AboutCard({ track }: { track: TrackRef }) {
  const { data } = useQuery(() => ({ type: "track", data: { track } }), "trackDetail", [track.source, track.id]);
  const tr = data as Track | undefined;
  const facts: [string, string | number | undefined][] = tr ? [
    [t("about.album"), tr.album],
    [t("about.genre"), tr.genre],
    [t("about.playCount"), tr.playCount],
    [t("about.format"), formatLine(tr, true) || undefined],
  ] : [];
  return (
    <Card id="about" title={t("nowPlaying.view.about")} link={t("nowPlaying.moreAbout")} linkLabel={t("nowPlaying.moreAboutLabel")} onLink={() => showSideView("about")} drill="about" testId="sidebar-about-card">
      <dl className="side-facts">
        {facts.filter(([, v]) => v !== undefined && v !== "").map(([k, v]) => (
          <div key={k} className="side-fact"><dt>{k}</dt><dd>{v}</dd></div>
        ))}
      </dl>
    </Card>
  );
}

export function LyricsPane({ variant = "compact" }: { variant?: "compact" | "large" }) {
  const now = useApp((s) => s.nowPlaying);
  const lyrics = useApp((s) => s.lyrics);
  const external = useApp((s) => s.settings[SK.lyricsExternalEnabled]?.value === "true");
  if (!now) return <EmptyState message={t("lyrics.nothingPlaying")} icon="lyrics" />;
  const current = lyrics && lyrics.trackId === now.track.id ? lyrics.lyrics : undefined;
  if (!current) {
    // Refetch lyrics: asks the sources again past the cache (the core says so itself when that fails).
    const refetch = <button type="button" className="btn sm" onClick={() => bridge().dispatch({ type: "fetchLyrics", data: { track_id: now.track.id } })} data-testid="lyrics-refetch">{t("lyrics.refetch")}</button>;
    return <EmptyState message={t("lyrics.none")} icon="lyrics" action={<>{refetch}{!external ? <span className="small faint">{t("lyrics.noneHint")}</span> : null}</>} testId="lyrics-empty" />;
  }
  return <LyricsView lyrics={current} variant={variant} />;
}
