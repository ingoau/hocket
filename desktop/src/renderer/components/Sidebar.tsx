import { useEffect, useMemo, useRef, useState } from "react";
import { t } from "@shared/strings";
import { SIDEBAR_PLACES, sidebarPlaces } from "@shared/keymap";
import { executeAction } from "../store/actions";
import { SIDEBAR_MAX, SIDEBAR_MIN, useApp, type ViewName } from "../store/app";
import { useActions } from "../store/queries";
import { Icon } from "./Icon";
import { Artwork } from "./Artwork";
import { usePins, useResolvedPins, type ResolvedPin } from "../lib/use-pins";
import { isSidebarItemActive } from "../lib/sidebar-active";
import { NARROW, useMediaQuery } from "../lib/media";
import { usePlaylistNamer } from "../lib/playlist-names";
import { sidebarRows, entryKey, folderKey } from "../lib/sidebar-library";
import { decodeFolder } from "@shared/playlist-folders";
import { SidebarLibrary, useLibraryEntries, useLibraryView, useOpenFolders } from "./SidebarLibrary";

const clampWidth = (w: number) => Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, w));
/** How far past its narrowest the splitter is dragged before the sidebar becomes the rail. */
const SNAP_TO_RAIL = 80;

// The sidebar, one scrolling column: the places (Home, Recently added and the lists, plain icon and
// text rows, then any the Settings' Sidebar items add), then Your library (SidebarLibrary): the pins
// first, then everything else, playlists in their folders. Scrolled past the places, Your library's
// header (title, filter, sort, chips) sticks at the top. Settings stays at the foot. Collapsed (the
// top bar's first button, Mod+B), or in a narrow window, it is a rail: icons and covers, the names as tooltips.
export function Sidebar() {
  const route = useApp((s) => s.route);
  const navigate = useApp((s) => s.navigate);
  const narrow = useMediaQuery(NARROW);
  const panels = useApp((s) => s.panels);
  const setPanels = useApp((s) => s.setPanels);
  const navActions = useActions("sidebar", { type: "none" });
  const [dragging, setDragging] = useState(false);
  const startX = useRef(0);
  const startW = useRef(0);

  useEffect(() => {
    if (!dragging) return;
    // Dragged well past its narrowest, the sidebar snaps to the rail (back out, it opens again).
    const move = (e: MouseEvent) => {
      const w = startW.current + e.clientX - startX.current;
      const cur = useApp.getState().panels;
      if (w < SIDEBAR_MIN - SNAP_TO_RAIL) {
        if (!cur.sidebarCollapsed) setPanels({ sidebarCollapsed: true });
      } else if (cur.sidebarCollapsed || cur.sidebarWidth !== clampWidth(w)) setPanels({ sidebarCollapsed: false, sidebarWidth: clampWidth(w) });
    };
    const up = () => setDragging(false);
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
    // The resize cursor holds over the whole window while dragging, as a native splitter's does.
    document.documentElement.dataset.resizing = "col";
    return () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      delete document.documentElement.dataset.resizing;
    };
  }, [dragging, setPanels]);

  const items = [
    ...SIDEBAR_PLACES.map((p) => ({ id: `nav-${p.view}`, label: t(`nav.${p.view}` as never), icon: p.icon, view: p.view as ViewName })),
    ...sidebarPlaces(navActions.map((a) => ({ id: a.id, label: a.label, icon: a.icon }))).map((it) => ({ ...it, view: it.view as ViewName | undefined })),
  ];
  const rail = narrow || panels.sidebarCollapsed;
  // What the list leaves out of its other rows: the pins straight from the setting, so nothing doubles up while they resolve.
  const rawPins = usePins();
  const pins = useResolvedPins();
  const pinnedKeys = useMemo(() => new Set(rawPins.map((p) => `${p.kind}:${p.id}`)), [rawPins]);
  const pinRows = useMemo(() => (pins ?? []).map((rp) => ({ kind: rp.kind, id: rp.pin.id, title: rp.title })), [pins]);
  const library = useLibraryEntries();
  const libView = useLibraryView(rail);
  const names = usePlaylistNamer();
  const folders = useMemo(() => new Map(library.flatMap((e) => (e.folder ? [[entryKey(e), e.folder] as const] : []))), [library]);
  const [openFolders, toggleFolder] = useOpenFolders();
  const rows = useMemo(
    () => sidebarRows(library, pinRows, pinnedKeys, rail ? { sort: libView.view.sort } : { ...libView.view, query: libView.query }, { folders: names.folders, open: openFolders, rail }),
    [library, pinRows, pinnedKeys, libView.view, libView.query, names.folders, openFolders, rail],
  );
  // State, not a ref: Your library's virtualiser needs the element once it exists.
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  // A row of Your library that is open is the highlight; its list's place isn't as well. Open from
  // elsewhere (not listed, or filtered out), the place is.
  const openKey = route.view === "playlists" && route.param ? folderKey(decodeFolder(route.param)) : route.id ? `${route.view}:${route.id}` : "";
  const listedOpen = !!openKey && rows.some((r) => (r.type === "pin" ? isPinActive(pins?.[r.pin]) : r.type === "entry" ? entryKey(r.entry) === openKey : r.key === openKey));
  const isActive = (v: ViewName | undefined) => isSidebarItemActive(v, route, listedOpen);
  function isPinActive(rp: ResolvedPin | undefined): boolean {
    const view = !rp || rp.kind === "track" ? undefined : rp.kind;
    return !!view && route.view === view && route.id === rp?.pin.id;
  }

  return (
    <nav className={`sidebar ${rail ? "rail" : ""}`} aria-label={t("a11y.sidebar")} data-testid="sidebar" data-rail={rail || undefined}>
      {/* One scrolling column: the places scroll away with the rest, and Your library's header sticks at the top once it reaches it. */}
      <div ref={setScroller} className="sidebar-scroll">
        <div className="sidebar-places">
          {items.map((it) => (
            <a key={it.id} href="#" className={`nav-item ${isActive(it.view) ? "active" : ""}`} aria-current={isActive(it.view) ? "page" : undefined} title={it.label} onClick={(e) => { e.preventDefault(); if (it.view) navigate({ view: it.view }); else void executeAction(it.id); }} data-testid={`nav-${it.view ?? it.id}`}>
              <Icon name={it.icon} size={20} filled={isActive(it.view)} />
              <span>{it.label}</span>
            </a>
          ))}
        </div>
        <SidebarLibrary rail={rail} rows={rows} pins={pins ?? []} folders={folders} lib={libView} scroller={scroller} toggleFolder={toggleFolder} isPinActive={isPinActive} />
      </div>
      {/* Pinned below the scrolling list, like a native source list's footer. */}
      <div className="sidebar-foot">
        <a href="#" className={`nav-item ${route.view === "settings" ? "active" : ""}`} aria-current={route.view === "settings" ? "page" : undefined} title={t("nav.settings")} onClick={(e) => { e.preventDefault(); navigate({ view: "settings" }); }} data-testid="nav-settings">
          <Icon name="settings" size={18} filled={route.view === "settings"} />
          <span>{t("nav.settings")}</span>
        </a>
      </div>
      {rail ? null : <div className={`resize-handle ${dragging ? "dragging" : ""}`} onMouseDown={(e) => { e.preventDefault(); startX.current = e.clientX; startW.current = panels.sidebarWidth; setDragging(true); }} role="separator" aria-orientation="vertical" aria-label={t("a11y.resizeSidebar")} aria-valuenow={panels.sidebarWidth} aria-valuemin={SIDEBAR_MIN} aria-valuemax={SIDEBAR_MAX} tabIndex={0}
        onKeyDown={(e) => { const d = e.key === "ArrowRight" ? 16 : e.key === "ArrowLeft" ? -16 : 0; if (!d) return; e.preventDefault(); e.stopPropagation(); setPanels({ sidebarWidth: clampWidth(panels.sidebarWidth + d) }); }}
        data-testid="sidebar-resize" />}
    </nav>
  );
}

/** A pin's artwork in its kind's shape; genres and filters (no cover) draw their icon. [large]: Edit pins' tiles. */
export function PinThumb({ rp, large = false }: { rp: ResolvedPin; large?: boolean }) {
  const cls = `pin-thumb ${large ? "lg" : ""}`;
  if (rp.kind === "genre" || rp.kind === "filter") return <span className={`${cls} icon-thumb ${rp.kind}`} aria-hidden="true"><Icon name={rp.kind} size={large ? 28 : 16} /></span>;
  return <span className={`${cls} ${rp.kind}`} aria-hidden="true"><Artwork id={rp.coverArt} size={large ? 128 : 64} round={rp.kind === "artist"} /></span>;
}
