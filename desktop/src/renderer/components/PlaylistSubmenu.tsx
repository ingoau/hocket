// The context menu's Add to playlist submenu: a search field (focused, filters live), New playlist,
// then the playlists you can add to grouped Pinned / Recent / All playlists (one Matches group while
// searching). Each row is a checkbox: ticked when the playlist holds the song(s), mixed when it holds
// some of several, a ×2 badge when it holds each more than once. Changes apply at once, each with a
// toast and Undo. A hover + (or Alt+click, or Shift+Enter) adds another copy; unticking a playlist
// that holds several copies asks Remove both / Remove one.
//
// Keyboard: focus stays in the search field; ↑↓ move through the rows (aria-activedescendant),
// Enter (or Space while the field is empty) toggles, Shift+Enter adds another copy, ← at the start
// of the field, Escape or the mouse's back button go back to the menu, Tab closes both.
//
// As a page (the command palette's actions menu), it takes the menu's place instead of opening beside
// it, Raycast-style: its title, the rows, then its search as the menu's filter field at the foot.
//
// With playlist folders on, All playlists starts with the top-level folders: each opens a submenu
// beside its row (on hover, a click, → or Enter), and on a page takes the list's place; ← or Escape
// closes it. Searching lists every match flat, each naming its folders.
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { ActionTarget, Playlist, TrackRef } from "@core/api";
import type { ExitProps } from "../lib/presence";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { executeAction } from "../store/actions";
import { usePins } from "../lib/use-pins";
import { showToast, toastUndoable } from "../lib/ui-toast";
import { clickIntent, keepLayout, layoutPlaylists, pickerGroups, pickerTree, refsWithIds, rowState, type PickerGroupId, type PickerLayout, type RowState } from "../lib/playlist-picker";
import { usePlaylistNamer } from "../lib/playlist-names";
import { encodeFolder, findFolder, samePath, type PlaylistFolder } from "@shared/playlist-folders";
import { placeFlyout, type FlyoutSide } from "../lib/flyout";
import { Icon } from "./Icon";
import { MOUSE_BACK } from "./MenuFlyout";

const GROUP_LABEL: Record<PickerGroupId, Parameters<typeof t>[0]> = { pinned: "picker.pinned", recent: "picker.recent", all: "picker.all", matches: "picker.matches" };

interface Props {
  tracks: TrackRef[];
  /**
   * Beside a menu: its left/right edges and the Add to playlist row's top. Opened on its own (with
   * [bottom]): the button it opens from, in window coordinates.
   */
  anchor: { left: number; right: number; top: number; bottom?: number };
  /** The menu is on its way out: the submenu leaves with it, inert. */
  closing: boolean;
  motion: string;
  /** Back to the menu (← or Escape); on its own, close. */
  onBack: () => void;
  /** Close the menu and the submenu, then run [then] (opening a dialog, say). */
  onClose: (then?: () => void) => void;
  /** On its own, the picker carries its own presence (lib/presence). */
  exitProps?: ExitProps<HTMLDivElement>;
  /** The playlist to start on (the one open behind the palette): its row is the active one when the list first draws. */
  initialPlaylistId?: string;
  /** "page": in place of the palette's actions menu (no placing; Tab stays put). */
  variant?: "flyout" | "page";
}

type PlaylistRow = { kind: "playlist"; playlist: Playlist; state: RowState; showFolder: boolean };
type FolderRow = { kind: "folder"; folder: PlaylistFolder<Playlist> };
type Row = { kind: "new" } | PlaylistRow | FolderRow;

/** An open folder (a submenu beside its row, or on a page the list it is drilled into) and its active row. */
interface Level {
  path: string[];
  active: number;
}

/** How long the pointer rests on a row before its folder opens (or the open one closes): passing over rows on the way to a submenu changes nothing. */
const HOVER_MS = 250;

/**
 * The folders to open, outermost first, to reach playlist [id] in [tree], each on the row of the next
 * (the last on the playlist's own); undefined when it's at the top level or not there.
 */
function folderStack(tree: PlaylistFolder<Playlist>, id: string): Level[] | undefined {
  const walk = (f: PlaylistFolder<Playlist>): Level[] | undefined => {
    const at = f.playlists.findIndex((p) => p.id === id);
    if (at >= 0) return [{ path: f.path, active: f.folders.length + at }];
    for (const [k, sub] of f.folders.entries()) {
      const deeper = walk(sub);
      if (deeper) return [{ path: f.path, active: k }, ...deeper];
    }
    return undefined;
  };
  // The top level is the submenu's own list, not a level to open.
  const found = walk(tree)?.slice(1);
  return found?.length ? found : undefined;
}

/** A row's element id: level 0 is the submenu's own list, level n the nth folder open. */
const rowId = (level: number, i: number) => (level === 0 ? `pp-row-${i}` : `pp-row-${level}-${i}`);

export function PlaylistSubmenu({ tracks, anchor, closing, motion, onBack, onClose, exitProps, initialPlaylistId, variant = "flyout" }: Props) {
  const page = variant === "page";
  const serverId = useApp((s) => s.account?.id);
  const trackIds = useMemo(() => tracks.map((r) => r.id), [tracks]);
  const dispatch = useApp((s) => s.dispatch);
  const pins = usePins();
  const names = usePlaylistNamer();
  const ids = JSON.stringify(tracks);
  const { data: playlists } = useQuery(() => (serverId ? { type: "playlists", data: { server_id: "" } } : null), "playlists", [serverId], { keep: true });
  const { data: membership } = useQuery(() => (serverId ? { type: "playlistMembership", data: { server_id: "", tracks } } : null), "membership", [serverId, ids], { keep: true });
  const [layout, setLayout] = useState<PickerLayout | undefined>(undefined);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(-1);
  /** The folders open, outermost first. */
  const [open, setOpen] = useState<Level[]>([]);
  /** The playlist whose Remove both / Remove one is open, and which of the two is active. */
  const [asking, setAsking] = useState<{ id: string; active: number; level: number } | null>(null);
  const [pos, setPos] = useState<{ x: number; y: number; side?: FlyoutSide } | undefined>(undefined);
  const own = useRef<HTMLDivElement>(null);
  const ref = exitProps?.ref ?? own;
  const input = useRef<HTMLInputElement>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(hoverTimer.current), []);

  // The order is taken when the submenu opens and kept while it is open (keepLayout).
  useEffect(() => {
    if (!playlists) return;
    const next = layoutPlaylists(playlists, pins, undefined, names);
    setLayout((prev) => (prev ? keepLayout(prev, next) : next));
  }, [playlists, pins, names]);

  const byId = useMemo(() => new Map((playlists ?? []).map((p) => [p.id, p])), [playlists]);
  const memberOf = useMemo(() => new Map((membership ?? []).map((m) => [m.playlistId, m])), [membership]);
  const tree = useMemo(() => (layout && names.folders ? pickerTree(layout, byId, names) : undefined), [layout, byId, names]);
  const groups = layout ? pickerGroups(layout, byId, query, names) : [];
  const playlistRow = (p: Playlist, showFolder: boolean): PlaylistRow => ({ kind: "playlist", playlist: p, state: rowState(trackIds, memberOf.get(p.id)), showFolder });
  const folderRow = (f: PlaylistFolder<Playlist>): FolderRow => ({ kind: "folder", folder: f });
  // Pinned, Recent and Matches mix playlists from every folder: those rows name their folders.
  const rows: Row[] = [{ kind: "new" }, ...groups.flatMap((g) => [...(g.folders ?? []).map(folderRow), ...g.playlists.map((p) => playlistRow(p, g.id !== "all"))])];
  const levels: Row[][] = open.map((l) => {
    const f = tree ? findFolder(tree, l.path) : undefined;
    return f ? [...f.folders.map(folderRow), ...f.playlists.map((p) => playlistRow(p, false))] : [];
  });
  const depth = open.length;
  const rowsAt = (level: number): Row[] => (level === 0 ? rows : (levels[level - 1] ?? []));
  const activeAt = (level: number) => (level === 0 ? active : (open[level - 1]?.active ?? -1));
  const setActiveAt = (level: number, i: number) => {
    if (level === 0) setActive(i);
    else setOpen((o) => o.map((l, k) => (k === level - 1 ? { ...l, active: i } : l)));
  };
  const ready = !!layout && !!membership;
  const typed = query.trim();

  // Start on the given playlist, once, as the list first draws (before it is placed and shown).
  const seeded = useRef(false);
  useLayoutEffect(() => {
    if (!ready || seeded.current) return;
    seeded.current = true;
    const i = initialPlaylistId ? rows.findIndex((r) => r.kind === "playlist" && r.playlist.id === initialPlaylistId) : -1;
    if (i >= 0) setActive(i);
    // In a folder (a page only: a submenu beside a menu isn't placed yet): that folder open, on its row.
    else if (initialPlaylistId && page && tree) {
      const stack = folderStack(tree, initialPlaylistId);
      const top = stack ? rows.findIndex((r) => r.kind === "folder" && samePath(r.folder.path, stack[0]?.path ?? [])) : -1;
      if (stack && top >= 0) {
        setActive(top);
        setOpen(stack);
      }
    }
  }, [ready]); // eslint-disable-line react-hooks/exhaustive-deps -- once, when the list is in

  // Beside the menu, level with the row; on the other side when there's no room. Placed once, when it
  // first draws in full, so filtering (a shorter list) doesn't move it.
  useLayoutEffect(() => {
    if (page || !ready || !ref.current) return;
    const w = ref.current.offsetWidth;
    const h = ref.current.offsetHeight;
    if (!pos && anchor.bottom !== undefined) {
      // From a button: under it, else above it (the player bar's), lined up with the button's left
      // edge, or its right edge when there's no room to the right.
      const x = Math.max(4, anchor.left + w <= window.innerWidth - 6 ? anchor.left : Math.min(anchor.right - w, window.innerWidth - w - 6));
      const y = anchor.bottom + 6 + h <= window.innerHeight - 6 ? anchor.bottom + 6 : Math.max(4, anchor.top - h - 6);
      setPos({ x, y });
    } else if (!pos) {
      setPos(placeFlyout(anchor, w, h, window.innerWidth, window.innerHeight));
    } else if (pos.y + h > window.innerHeight - 6) {
      // Grown past the bottom (the playlists arrived, a search was cleared): lift it, never lower it.
      setPos({ ...pos, y: Math.max(4, window.innerHeight - h - 6) });
    }
  }, [page, ready, pos, anchor, layout, query, membership]);

  // Focused once placed (a hidden field can't take focus).
  const placed = page || !!pos;
  useEffect(() => {
    if (placed) input.current?.focus({ preventScroll: true });
  }, [placed]);

  // Keep the active row in view in a long list.
  const current = activeAt(depth);
  useEffect(() => {
    if (current < 0) return;
    document.getElementById(rowId(depth, current))?.scrollIntoView({ block: "nearest" });
  }, [current, depth]);

  // A page draws its title and field at once (focus stays with it, Escape still goes back), its rows once in.
  if (!ready && !page) return null;

  const add = (p: Playlist, refs: TrackRef[], again: boolean) =>
    toastUndoable(t(again ? "toast.addedAgain" : "toast.addedToPlaylist", { playlist: names.name(p.name) }), () => dispatch({ type: "playlistAdd", data: { playlist_id: p.id, tracks: refs, at_index: undefined } }));
  const remove = (p: Playlist, indices: number[], one: boolean) => {
    setAsking(null);
    if (indices.length) toastUndoable(t(one ? "toast.removedOneFrom" : "toast.removedFrom", { playlist: names.name(p.name) }), () => dispatch({ type: "playlistRemove", data: { playlist_id: p.id, indices } }));
  };
  const addCopy = (p: Playlist, s: RowState) => {
    setAsking(null);
    add(p, tracks, s.checked !== false);
  };
  const toggle = (p: Playlist, s: RowState, level: number, i: number) => {
    switch (clickIntent(s)) {
      case "add":
        setAsking(null);
        add(p, tracks, false);
        return;
      case "addMissing":
        setAsking(null);
        // Membership names songs by id; back to the references (with their sources) to add them.
        add(p, refsWithIds(tracks, s.missing), false);
        return;
      case "remove":
        remove(p, s.indices, false);
        return;
      case "ask":
        setActiveAt(level, i);
        setAsking((a) => (a?.id === p.id && a.level === level ? null : { id: p.id, active: 0, level }));
    }
  };
  const createNew = () => {
    if (!typed) {
      // No name yet: the app's own New playlist dialog, with the songs.
      const target: ActionTarget = { type: "tracks", data: { tracks } };
      onClose(() => void executeAction("ui.newPlaylist", target));
      return;
    }
    if (!serverId) return;
    dispatch({ type: "createPlaylist", data: { name: typed, tracks } });
    showToast(t("toast.addedToPlaylist", { playlist: names.name(typed) }));
    setQuery("");
    setActive(-1);
  };
  /** Opens the folder on row [i] of [level] (closing any open below it); from the keyboard, on its first row. */
  const openFolder = (level: number, i: number, f: PlaylistFolder<Playlist>, keyboard: boolean) => {
    clearTimeout(hoverTimer.current);
    setAsking(null);
    if (level === 0) setActive(i);
    setOpen((o) => {
      const kept = o.slice(0, level).map((l, k) => (k === level - 1 ? { ...l, active: i } : l));
      const was = o[level];
      return [...kept, was && samePath(was.path, f.path) && !keyboard ? was : { path: f.path, active: keyboard ? 0 : -1 }];
    });
  };
  /** Closes the folders open below [level]. */
  const closeTo = (level: number) => {
    clearTimeout(hoverTimer.current);
    setAsking(null);
    setOpen((o) => (o.length > level ? o.slice(0, level) : o));
  };
  const activate = (level: number, i: number, e?: { altKey?: boolean; shiftKey?: boolean; keyboard?: boolean }) => {
    const r = rowsAt(level)[i];
    if (!r) return;
    if (r.kind === "new") createNew();
    else if (r.kind === "folder") openFolder(level, i, r.folder, !!e?.keyboard);
    else if (e?.altKey || e?.shiftKey) addCopy(r.playlist, r.state);
    else toggle(r.playlist, r.state, level, i);
  };
  /** The pointer on row [i] of [level]: it's the active row, and after a rest its folder opens, or the folders open below close. */
  const hover = (level: number, i: number, r: Row) => {
    if (activeAt(level) !== i) setActiveAt(level, i);
    if (asking && (r.kind !== "playlist" || asking.id !== r.playlist.id || asking.level !== level)) setAsking(null);
    if (page) return;
    clearTimeout(hoverTimer.current);
    const opens = r.kind === "folder";
    if (opens ? depth === level + 1 && samePath(open[level]?.path ?? [], r.folder.path) : depth === level) return;
    hoverTimer.current = setTimeout(() => (r.kind === "folder" ? openFolder(level, i, r.folder, false) : closeTo(level)), HOVER_MS);
  };

  // The row it was asked from: a playlist can be on two levels (Pinned or Recent, and its folder).
  const askLevel = asking && asking.level <= depth ? asking.level : -1;
  const askRow = askLevel >= 0 ? rowsAt(askLevel).findIndex((r) => r.kind === "playlist" && r.playlist.id === asking?.id) : -1;
  const askFor = askRow >= 0 ? (rowsAt(askLevel)[askRow] as PlaylistRow) : undefined;
  const askChoices = askFor ? [() => remove(askFor.playlist, askFor.state.indices, false), () => remove(askFor.playlist, askFor.state.lastCopies, true)] : [];

  const onKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    // A key wins over where the pointer was resting: a folder about to open (or close) stays as it is.
    clearTimeout(hoverTimer.current);
    if (!ready && e.key !== "Escape" && e.key !== "ArrowLeft") return;
    if (asking && askFor) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setAsking({ ...asking, active: asking.active ? 0 : 1 });
        return;
      }
      if (e.key === "Enter" || (e.key === " " && !query)) {
        e.preventDefault();
        askChoices[asking.active]?.();
        return;
      }
      if (e.key === "Escape" || e.key === "ArrowLeft") {
        e.preventDefault();
        setAsking(null);
        return;
      }
    }
    if (e.key === "Tab") {
      e.preventDefault();
      // A page has nowhere else to go: the palette's actions keep the field as their one stop.
      if (!page) onClose();
      return;
    }
    // Escape and ← close the innermost folder open, then go back to the menu.
    if (e.key === "Escape") {
      e.preventDefault();
      if (depth) closeTo(depth - 1);
      else onBack();
      return;
    }
    if (e.key === "ArrowLeft" && e.currentTarget.selectionStart === 0 && e.currentTarget.selectionEnd === 0) {
      e.preventDefault();
      if (depth) closeTo(depth - 1);
      else onBack();
      return;
    }
    const list = rowsAt(depth);
    const here = list[current];
    if (e.key === "ArrowRight" && here?.kind === "folder") {
      e.preventDefault();
      openFolder(depth, current, here.folder, true);
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = list.length;
      if (n) setActiveAt(depth, e.key === "ArrowDown" ? (current + 1) % n : current <= 0 ? n - 1 : current - 1);
      return;
    }
    if (e.key === "Home" && current >= 0 && !query) {
      e.preventDefault();
      setActiveAt(depth, 0);
      return;
    }
    if (e.key === "End" && current >= 0 && !query) {
      e.preventDefault();
      setActiveAt(depth, list.length - 1);
      return;
    }
    if ((e.key === "Enter" || (e.key === " " && !query)) && current >= 0) {
      e.preventDefault();
      activate(depth, current, { shiftKey: e.shiftKey && e.key === "Enter", keyboard: true });
    }
  };

  /** Row [i] of [level]: a folder to open, or a playlist's checkbox (and its add-another-copy +). */
  const renderRow = (level: number, r: Row, i: number) => {
    const id = rowId(level, i);
    const on = activeAt(level) === i;
    if (r.kind === "new") return null;
    if (r.kind === "folder") {
      const f = r.folder;
      const opened = !page && !!open[level] && samePath(open[level].path, f.path);
      return (
        <div key={`f${encodeFolder(f.path)}`} role="none" className={`cm-prow ${on ? "active" : ""} ${opened ? "asking" : ""}`} onMouseMove={(e) => { if (e.movementX || e.movementY) hover(level, i, r); }}>
          <div id={id} role="menuitem" aria-haspopup="menu" aria-expanded={page ? undefined : opened} aria-label={`${f.name}, ${f.count === 1 ? t("playlists.folderCount.one") : t("playlists.folderCount.other", { count: f.count })}`} title={f.name} className="cm-prow-main"
            onClick={() => activate(level, i)} data-testid="playlist-folder-row" data-folder={f.name}>
            <Icon name="folder" size={16} className="cm-folder-icon" />
            <span className="grow truncate">{f.name}</span>
            <Icon name="chevronRight" size={14} className="cm-chev" />
          </div>
        </div>
      );
    }
    const p = r.playlist;
    const s = r.state;
    const name = names.name(p.name);
    const folder = r.showFolder ? names.folder(p.name) : "";
    return (
      <div key={p.id} role="none" className={`cm-prow ${on ? "active" : ""} ${asking?.id === p.id && asking.level === level ? "asking" : ""}`} onMouseMove={(e) => { if (e.movementX || e.movementY) hover(level, i, r); }}>
        <div
          id={id}
          role="menuitemcheckbox"
          aria-checked={s.checked}
          aria-haspopup={s.copies > 1 ? "menu" : undefined}
          aria-expanded={s.copies > 1 ? asking?.id === p.id && asking.level === level : undefined}
          aria-label={[name, folder, s.copies > 1 ? t("picker.copiesLabel", { n: s.copies }) : ""].filter(Boolean).join(", ")}
          title={folder ? `${name} · ${folder}` : name}
          className="cm-prow-main"
          onClick={(e) => activate(level, i, { altKey: e.altKey })}
          data-testid="playlist-row"
          data-playlist={p.id}
        >
          <span className={`cm-box ${s.checked === true ? "on" : s.checked === "mixed" ? "mixed" : ""}`} aria-hidden="true">
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" strokeWidth="3.4" strokeLinecap="round" strokeLinejoin="round">
              {s.checked === "mixed" ? <path d="M6 12h12" /> : <path d="M5 12.5l4.5 4.5L19 7.5" />}
            </svg>
          </span>
          <span className="grow truncate">{name}{folder ? <span className="cm-prow-folder"> · {folder}</span> : null}</span>
          {s.copies > 1 ? <span className="cm-badge" aria-hidden="true">{t("picker.copies", { n: s.copies })}</span> : null}
        </div>
        <div role="menuitem" tabIndex={-1} className="cm-plus" aria-label={t("picker.addCopyTo", { playlist: name })} title={t("picker.addCopy")} onClick={() => addCopy(p, s)} data-testid="playlist-add-copy">
          <Icon name="plus" size={14} />
        </div>
      </div>
    );
  };

  const noMatches = ready && !!typed && !groups.length;
  // On a page, an open folder takes the list's place (drilled into); beside a menu, each opens a submenu of its own.
  const drilled = page && depth > 0 ? open[depth - 1] : undefined;
  let at = 0;
  const field = (
    <input
      ref={input}
      type="text"
      className={page ? "pa-filter" : undefined}
      value={query}
      placeholder={t("picker.search")}
      spellCheck={false}
      aria-label={page ? t("picker.search") : undefined}
      aria-controls="pp-list"
      aria-activedescendant={asking && askFor ? `pp-ask-${asking.active}` : current >= 0 ? rowId(depth, current) : undefined}
      // Searching lists every match flat: the folders close.
      onChange={(e) => { setQuery(e.target.value); setActive(-1); setAsking(null); closeTo(0); }}
      onKeyDown={onKey}
      data-testid="playlist-search"
    />
  );
  return (
    <>
      <div
        ref={ref}
        className={page ? "pa-page" : `menu cm cm-sub ${motion}`}
        style={page ? undefined : { left: pos?.x ?? -9999, top: pos?.y ?? 0, visibility: pos ? undefined : "hidden" }}
        inert={closing || undefined}
        onAnimationEnd={exitProps?.onAnimationEnd}
        role={anchor.bottom !== undefined ? "dialog" : undefined}
        aria-label={anchor.bottom !== undefined ? t("menu.addToPlaylist") : undefined}
        data-context-layer=""
        data-side={pos?.side}
        data-testid="playlist-submenu"
        onMouseUp={(e) => { if (e.button === MOUSE_BACK) { e.preventDefault(); if (depth) closeTo(depth - 1); else onBack(); } }}
        // Clicks on rows keep the focus in the field.
        onMouseDown={(e) => { if (e.target !== input.current) e.preventDefault(); }}
      >
        {page ? (
          drilled ? (
            <div className="pa-title pa-folder truncate" role="button" tabIndex={-1} onClick={() => closeTo(depth - 1)} data-testid="playlist-folder-back"><Icon name="back" size={12} /> {drilled.path.at(-1)}</div>
          ) : (
            <div className="pa-title truncate">{t("menu.addToPlaylist")}</div>
          )
        ) : (
          <label className="cm-search">
            <Icon name="search" size={15} />
            <span className="sr-only">{t("picker.search")}</span>
            {field}
          </label>
        )}
        <div className="cm-sub-list" role="menu" id="pp-list" aria-label={drilled ? drilled.path.at(-1) : t("menu.addToPlaylist")} onScroll={() => { if (!page && depth) closeTo(0); }}>
          {drilled ? (levels[depth - 1] ?? []).map((r, i) => renderRow(depth, r, i)) : (
            <>
              {ready ? (
                <div id={rowId(0, at++)} role="menuitem" className={`${page ? "pa-item" : "mi"} cm-new ${active === 0 ? "active" : ""}`} onMouseMove={(e) => { if (e.movementX || e.movementY) hover(0, 0, { kind: "new" }); }} onClick={createNew} data-testid="playlist-new">
                  <Icon name="plus" size={16} />
                  <span className="grow truncate">{typed ? t("picker.newNamed", { query: typed }) : t("picker.new")}</span>
                </div>
              ) : null}
              {(ready ? groups : []).map((g) => (
                <div key={g.id} role="group" aria-labelledby={`pp-group-${g.id}`}>
                  <div className="sep" role="separator" />
                  <div className="cm-group-label" id={`pp-group-${g.id}`}>
                    {g.id === "pinned" ? <Icon name="pin" size={12} /> : null}
                    {t(GROUP_LABEL[g.id])}
                  </div>
                  {[...(g.folders ?? []), ...g.playlists].map(() => {
                    const i = at++;
                    return renderRow(0, rows[i] as Row, i);
                  })}
                </div>
              ))}
            </>
          )}
        </div>
        {noMatches ? (
          <>
            <div className="sep" role="separator" />
            <div className="cm-empty truncate" role="status">{t("picker.none", { query: typed })}</div>
          </>
        ) : null}
        {page ? field : null}
      </div>
      {page ? null : open.map((l, k) => {
        // Level k + 1, beside its folder's row on level k.
        const from = rowsAt(k).findIndex((r) => r.kind === "folder" && samePath(r.folder.path, l.path));
        if (from < 0) return null;
        return (
          <FolderFlyout key={encodeFolder(l.path)} name={l.path.at(-1) ?? ""} anchorId={rowId(k, from)} closing={closing} onBack={() => closeTo(k)} onScroll={() => closeTo(k + 1)}>
            {(levels[k] ?? []).map((r, i) => renderRow(k + 1, r, i))}
          </FolderFlyout>
        );
      })}
      {/* After the folders' submenus, so it draws over the one its row is in. */}
      {askFor ? <AskMenu key={`${askLevel}:${askFor.playlist.id}`} name={names.name(askFor.playlist.name)} copies={askFor.state.copies} active={asking?.active ?? 0} rowId={rowId(askLevel, askRow)} closing={closing} onPick={(k) => askChoices[k]?.()} /> : null}
    </>
  );
}

/** An open folder's submenu, beside its row (on the other side when there's no room, or when the cascade already turned left). */
function FolderFlyout({ name, anchorId, closing, onBack, onScroll, children }: { name: string; anchorId: string; closing: boolean; onBack: () => void; onScroll: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ x: number; y: number; side?: FlyoutSide } | undefined>(undefined);
  useLayoutEffect(() => {
    const row = document.getElementById(anchorId);
    const menu = row?.closest(".menu");
    const box = ref.current;
    if (!row || !menu || !box) return;
    const m = menu.getBoundingClientRect();
    const place = placeFlyout({ left: m.left, right: m.right, top: row.getBoundingClientRect().top }, box.offsetWidth, box.offsetHeight, window.innerWidth, window.innerHeight);
    // Once the cascade has turned left it carries on left while there's room, as native menus do,
    // rather than doubling back over the menus it came from.
    const leftX = m.left - box.offsetWidth + 4;
    setPos(menu.getAttribute("data-side") === "left" && place.side === "right" && leftX >= 4 ? { ...place, x: leftX, side: "left" } : place);
  }, [anchorId]);
  return (
    <div
      ref={ref}
      className="menu cm cm-sub fade-in"
      style={{ left: pos?.x ?? -9999, top: pos?.y ?? 0, visibility: pos ? undefined : "hidden" }}
      inert={closing || undefined}
      data-context-layer=""
      data-side={pos?.side}
      data-testid="playlist-folder-menu"
      onMouseUp={(e) => { if (e.button === MOUSE_BACK) { e.preventDefault(); onBack(); } }}
      // Clicks on rows keep the focus in the submenu's field.
      onMouseDown={(e) => e.preventDefault()}
    >
      <div className="cm-sub-list" role="menu" aria-label={name} onScroll={onScroll}>{children}</div>
    </div>
  );
}

/** Remove both (or all N) / Remove one, under the row it is for (above it near the window's bottom). */
function AskMenu({ name, copies, active, rowId, closing, onPick }: { name: string; copies: number; active: number; rowId: string; closing: boolean; onPick: (k: number) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState<{ left: number; top: number } | undefined>(undefined);
  useLayoutEffect(() => {
    const row = document.getElementById(rowId)?.parentElement;
    const box = ref.current;
    if (!row || !box) return;
    const r = row.getBoundingClientRect();
    const h = box.offsetHeight;
    const top = r.bottom - 4 + h <= window.innerHeight - 6 ? r.bottom - 4 : Math.max(4, r.top - h + 4);
    setAt({ left: r.right - box.offsetWidth - 6, top });
  }, [rowId]);
  const labels = [copies === 2 ? t("picker.removeBoth") : t("picker.removeAll", { n: copies }), t("picker.removeOne")];
  return (
    <div ref={ref} className="menu cm cm-ask fade-in" role="menu" aria-label={t("picker.removeFrom", { playlist: name })} style={{ left: at?.left ?? 0, top: at?.top ?? 0, visibility: at ? undefined : "hidden" }} inert={closing || undefined}
      // Part of the submenu: clicks on it keep the menu open and the focus in the field.
      data-context-layer="" onMouseDown={(e) => e.preventDefault()} data-testid="playlist-ask">
      {labels.map((l, k) => (
        <div key={l} id={`pp-ask-${k}`} role="menuitem" className={`mi ${k === 0 ? "destructive" : ""} ${active === k ? "active" : ""}`} onClick={() => onPick(k)} data-testid={k === 0 ? "playlist-remove-all" : "playlist-remove-one"}>
          <span className="grow truncate">{l}</span>
        </div>
      ))}
    </div>
  );
}
