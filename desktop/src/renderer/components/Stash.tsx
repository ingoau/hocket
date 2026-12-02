// The song stash (#150) in the top bar: a chip that grows in once something is stashed (a fan of
// the first two covers and the count) and opens a popover listing the stash, with actions on the
// whole of it or on a selection within it. Acting on the stash keeps it; Clear empties it (the core
// toasts an Undo). The list reorders by drag and removes with ×, Delete or a two-finger swipe (the
// synced swipe.stash.* settings, remove by default either way).
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ActionTarget, StashItem } from "@core/api";
import { t } from "@shared/strings";
import { ARTWORK_SIZES } from "@shared/constants";
import { SK } from "@shared/settings-keys";
import { useApp, useSetting } from "../store/app";
import { bridge } from "../core/bridge";
import { executeAction } from "../store/actions";
import { usePresence } from "../lib/presence";
import { showToast } from "../lib/ui-toast";
import { copyShareLinks } from "../lib/share";
import { fmtTime } from "../lib/format";
import { Artwork } from "./Artwork";
import { Icon } from "./Icon";
import { openContextMenu, openItemsMenuFromButton } from "./ContextMenu";
import { refOf } from "../lib/track-ref";
import { usePrefersReducedMotion } from "../lib/media";
import { useSurfaceTuning } from "../lib/gesture-prefs";
import { useSettle, useSwipe } from "../lib/swipe-hook";
import { isRtl, rowSwipeAction, runRowSwipe, SWIPE_DEFAULTS, SWIPE_KEYS, type RowSwipeAction } from "../lib/swipe-actions";
import type { Side } from "../lib/swipe";
import { SwipeReveal } from "./SwipeReveal";

const count = (n: number) => (n === 1 ? t("stash.countOne") : t("stash.count", { count: n }));

/** Clicks on these don't close the popover: what it opened (the playlist picker, a menu, a dialog, toasts). */
const KEEP_OPEN = '[data-context-layer], [data-testid="toasts"], .overlay, .dialog';

export function StashChip() {
  const items = useApp((s) => s.stash);
  const open = useApp((s) => s.stashOpen);
  const setOpen = useApp((s) => s.setStashOpen);
  const has = items.length > 0;
  // The presence values hold the last non-empty stash, so the exits still show its covers and count.
  const chip = usePresence<StashItem[], HTMLDivElement>(has ? items : undefined);
  const popover = usePresence<StashItem[], HTMLDivElement>(open && has ? items : undefined);
  const ref = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  // Emptied (cleared here or elsewhere): nothing left to show.
  useEffect(() => {
    if (!has && open) setOpen(false);
  }, [has, open, setOpen]);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const at = e.target as Element | null;
      if (ref.current?.contains(at as Node) || at?.closest?.(KEEP_OPEN)) return;
      setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open, setOpen]);
  // Opened from the shortcut or palette: focus the list.
  useEffect(() => {
    if (open) requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>(".stash-row")?.focus());
  }, [open]);
  if (!chip.value) return null;
  const shown = chip.value;
  // The two newest covers, the newest in front: each song stashed drops in as the front card.
  const first = shown[shown.length - 1];
  const second = shown[shown.length - 2];
  return (
    <div
      ref={ref}
      className="stash-anchor"
      onKeyDown={(e) => {
        if (e.key === "Escape" && open) {
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
          button.current?.focus();
        }
      }}
    >
      <div {...chip.exitProps} className={`stash-chip-wrap ${chip.motion}`}>
        <button
          ref={button}
          type="button"
          className={`stash-chip ${open ? "on" : ""}`}
          aria-label={t("stash.chip", { count: shown.length })}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          data-testid="stash-chip"
        >
          <span className={`stash-fan ${second ? "two" : ""}`} aria-hidden="true">
            {second ? <Fanned key={second.entryId} item={second} back /> : null}
            {first ? <Fanned key={first.entryId} item={first} /> : null}
          </span>
          <span key={shown.length} className="stash-count" data-testid="stash-count">{shown.length}</span>
        </button>
      </div>
      {popover.value ? <StashPopover items={popover.value} exitProps={popover.exitProps} motion={popover.motion} close={() => setOpen(false)} /> : null}
    </div>
  );
}

function Fanned({ item, back }: { item: StashItem; back?: boolean }) {
  return (
    <span className={`stash-card ${back ? "back" : "front"}`}>
      <Artwork id={item.track.coverArt ?? undefined} size={ARTWORK_SIZES.thumb} className="art" />
    </span>
  );
}

function StashPopover({ items, exitProps, motion, close }: { items: StashItem[]; exitProps: ReturnType<typeof usePresence<StashItem[], HTMLDivElement>>["exitProps"]; motion: string; close: () => void }) {
  const [selected, setSelected] = useState<Set<string>>(new Set());
  // The dragged entry by id (its index may change if the stash syncs mid-drag) and the drop slot.
  const [drag, setDrag] = useState<{ id: string; over: number } | undefined>();
  const listRef = useRef<HTMLUListElement>(null);
  // The row to focus once the list has changed (after a keyboard remove or move).
  const refocus = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    const id = refocus.current;
    if (!id) return;
    refocus.current = undefined;
    listRef.current?.querySelector<HTMLElement>(`[data-entry="${CSS.escape(id)}"]`)?.focus();
  }, [items]);
  const live = useMemo(() => new Set(items.map((i) => i.entryId)), [items]);
  // Entries removed elsewhere drop out of the selection.
  const picked = items.filter((i) => selected.has(i.entryId));
  useEffect(() => {
    if ([...selected].some((id) => !live.has(id))) setSelected(new Set([...selected].filter((id) => live.has(id))));
  }, [live, selected]);
  const acting = picked.length ? picked : items;
  const ids = acting.map((i) => refOf(i.track));
  const target: ActionTarget = { type: "tracks", data: { tracks: ids } };
  const play = (shuffle: boolean, from = 0, list = ids) =>
    bridge().dispatch({ type: "playTracks", data: { tracks: list, start_index: from, label: t("stash.title"), shuffle } });
  const queue = (next: boolean) => {
    useApp.getState().runAction(next ? "playNext" : "playLater", target);
    const n = ids.length;
    showToast(next ? (n === 1 ? t("stash.addedNextOne") : t("stash.addedNext", { count: n })) : n === 1 ? t("stash.addedOne") : t("stash.added", { count: n }));
  };
  const remove = (entryIds: string[]) => bridge().dispatch({ type: "stashRemove", data: { entry_ids: entryIds } });
  /** Once these entries leave the list, focus the row after (or before) the last of them. */
  const focusAfterRemoving = (entryIds: string[]) => {
    const gone = new Set(entryIds);
    const at = Math.max(...items.map((x, i) => (gone.has(x.entryId) ? i : -1)));
    refocus.current = items.slice(at + 1).find((x) => !gone.has(x.entryId))?.entryId ?? [...items.slice(0, at)].reverse().find((x) => !gone.has(x.entryId))?.entryId;
  };
  // Two-finger swipes on a row run the swipe.stash.* settings' actions on that one song, whatever is
  // selected (remove by default, which slides the row out; the core's toast offers Undo).
  const swipeTuning = useSurfaceTuning("stash");
  const reducedMotion = usePrefersReducedMotion();
  const settle = useSettle(swipeTuning, reducedMotion);
  const queueSection = useSetting<boolean>(SK.queueSection, true);
  const swipeStart = useSetting<string>(SWIPE_KEYS.stash.startToEnd, SWIPE_DEFAULTS.stash.startToEnd);
  const swipeEnd = useSetting<string>(SWIPE_KEYS.stash.endToStart, SWIPE_DEFAULTS.stash.endToStart);
  /** The actions a row's swipe right and left run (right is start-to-end in left-to-right text). */
  const swipeActions = (item: StashItem | undefined): { right: RowSwipeAction | null; left: RowSwipeAction | null } => {
    if (!item) return { right: null, left: null };
    const tr = item.track;
    const facts = { loved: !!tr.loved, downloaded: tr.offline === "downloaded", queueSection };
    const rtl = isRtl();
    return { right: rowSwipeAction(rtl ? swipeEnd : swipeStart, facts), left: rowSwipeAction(rtl ? swipeStart : swipeEnd, facts) };
  };
  /** A row swiped away: it slides out, then the core drops it from the stash. */
  const [leaving, setLeaving] = useState<{ id: string; side: Side } | undefined>(undefined);
  const swipe = useSwipe<string>(listRef, {
    tuning: swipeTuning,
    disabled: !!drag,
    begin: (ev) => {
      const id = (ev.target as Element | null)?.closest<HTMLElement>(".stash-row[data-entry]")?.dataset.entry;
      const a = swipeActions(id ? items.find((x) => x.entryId === id) : undefined);
      return id && id !== leaving?.id && (a.right || a.left) ? { key: id, sides: { start: !!a.right, end: !!a.left } } : null;
    },
    onCommit: (side, _how, id) => {
      const item = id ? items.find((x) => x.entryId === id) : undefined;
      const a = item ? (side > 0 ? swipeActions(item).right : swipeActions(item).left) : null;
      if (!id || !item || !a) return;
      const row = listRef.current?.querySelector<HTMLElement>(`[data-entry="${CSS.escape(id)}"]`) ?? null;
      const ref = refOf(item.track);
      const run = () => runRowSwipe(a, { type: "tracks", data: { tracks: [ref] } }, ref, row);
      if (!a.dismisses) return run();
      // Focus on the row (it has it when the popover opens) moves on, so Escape and the arrows still work.
      if (row?.contains(document.activeElement)) focusAfterRemoving([id]);
      setLeaving({ id, side });
      // Let the row slide out before the list drops it.
      window.setTimeout(run, reducedMotion ? 0 : 200);
      window.setTimeout(() => setLeaving((l) => (l?.id === id ? undefined : l)), 1500);
    },
  });
  // Gone from the list: done leaving (an Undo brings it back at rest).
  useEffect(() => {
    if (leaving && !live.has(leaving.id)) setLeaving(undefined);
  }, [live, leaving]);
  /** Where a row's content is drawn while swiped or sliding out, and what it uncovers. */
  const swipeOf = (item: StashItem): { reveal: RowSwipeAction | null; side: Side; armed: boolean; style: React.CSSProperties } | undefined => {
    if (leaving?.id === item.entryId) {
      return { reveal: leaving.side > 0 ? swipeActions(item).right : swipeActions(item).left, side: leaving.side, armed: true, style: { translate: `${leaving.side * 105}% 0`, transition: reducedMotion ? undefined : "translate 180ms cubic-bezier(.3,0,.8,.15)" } };
    }
    if (swipe.key !== item.entryId || !(swipe.stage === "tracking" || swipe.settling)) return undefined;
    const tracking = swipe.stage === "tracking";
    const side = swipe.side;
    const reveal = side === 0 ? null : side > 0 ? swipeActions(item).right : swipeActions(item).left;
    return { reveal, side: side === 0 ? 1 : side, armed: swipe.armed !== 0, style: { translate: `${tracking ? swipe.offset : 0}px 0`, transition: tracking || settle === "none" ? undefined : settle } };
  };
  const toggle = (id: string) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  };
  const dragFrom = drag ? items.findIndex((x) => x.entryId === drag.id) : -1;
  const drop = () => {
    if (drag && dragFrom >= 0 && dragFrom !== drag.over) {
      const to = drag.over > dragFrom ? drag.over - 1 : drag.over;
      bridge().dispatch({ type: "stashMove", data: { entry_id: drag.id, to_index: to } });
    }
    setDrag(undefined);
  };
  /** Remove from the keyboard: focus moves to the row after (or before) the last one removed. */
  const removeFromKeyboard = (entryIds: string[]) => {
    focusAfterRemoving(entryIds);
    remove(entryIds);
  };
  return (
    <div {...exitProps} className={`popover stash-popover ${motion}`} role="dialog" aria-label={t("stash.title")} data-testid="stash-popover">
      <div className="stash-head">
        <div className="grow">
          <div className="stash-title">{t("stash.title")}</div>
          <div className="small muted" aria-live="polite">{picked.length ? t("stash.selected", { count: picked.length }) : count(items.length)}</div>
        </div>
        {picked.length ? <button type="button" className="btn sm ghost" onClick={() => setSelected(new Set())}>{t("stash.clearSelection")}</button> : null}
        <button type="button" className="btn sm ghost" onClick={() => bridge().dispatch({ type: "stashClear" })} data-testid="stash-clear">
          <Icon name="trash" size={16} />
          {t("stash.clear")}
        </button>
      </div>
      <div className="stash-actions" role="toolbar" aria-label={picked.length ? t("stash.selectionHint") : t("stash.title")}>
        <button type="button" className="btn primary sm" onClick={() => play(false)} data-testid="stash-play"><Icon name="play" size={18} />{t("stash.playAll")}</button>
        <button type="button" className="btn icon" aria-label={t("stash.shuffle")} title={t("stash.shuffle")} onClick={() => play(true)}><Icon name="shuffle" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("action.playNext")} title={t("action.playNext")} onClick={() => queue(true)} data-testid="stash-play-next"><Icon name="playNext" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("action.playLater")} title={t("action.playLater")} onClick={() => queue(false)} data-testid="stash-play-later"><Icon name="playLater" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("action.addToPlaylist")} title={t("action.addToPlaylist")} aria-haspopup="menu" onClick={(e) => void executeAction("addToPlaylist", target, { anchor: e.currentTarget })} data-testid="stash-add-to-playlist"><Icon name="playlistAdd" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("stash.newPlaylist")} title={t("stash.newPlaylist")} onClick={() => void executeAction("ui.newPlaylist", target)} data-testid="stash-new-playlist"><Icon name="plus" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("action.download")} title={t("action.download")} onClick={() => void executeAction("download", target)}><Icon name="download" size={18} /></button>
        <button type="button" className="btn icon" aria-label={t("stash.share")} title={t("stash.share")} aria-haspopup="menu" onClick={(e) => openItemsMenuFromButton(e, [
          { id: "stash-share-navidrome", label: t("menu.shareNavidrome"), icon: "share", enabled: true, run: () => void copyShareLinks(target, "navidrome", { wholeAlbums: true }) },
          { id: "stash-share-squigly", label: t("menu.shareSongLink"), icon: "song", enabled: true, run: () => void copyShareLinks(target, "squigly", { wholeAlbums: true }) },
        ])} data-testid="stash-share"><Icon name="share" size={18} /></button>
      </div>
      <ul ref={listRef} className="plain-list stash-list" aria-label={t("stash.title")} onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node)) setDrag((d) => (d ? { ...d, over: dragFrom } : d)); }}>
        {items.map((item, i) => {
          const on = selected.has(item.entryId);
          const before = drag && drag.over === i && dragFrom !== i && dragFrom !== i - 1;
          const after = drag && i === items.length - 1 && drag.over === items.length && dragFrom !== i;
          const swiped = swipeOf(item);
          return (
            <li
              key={item.entryId}
              className={`stash-row ${on ? "selected" : ""} ${dragFrom === i ? "dragging" : ""} ${before ? "drop-before" : ""} ${after ? "drop-after" : ""} ${swiped ? "swiping" : ""}`}
              tabIndex={0}
              draggable
              data-entry={item.entryId}
              data-testid="stash-row"
              onClick={() => toggle(item.entryId)}
              onDoubleClick={() => play(false, i, items.map((x) => refOf(x.track)))}
              onKeyDown={(e) => {
                // Enter and Space on the row's × button are the button's.
                if (e.target !== e.currentTarget && (e.key === "Enter" || e.key === " ")) return;
                if (e.key === "Delete" || e.key === "Backspace") { e.preventDefault(); removeFromKeyboard(picked.length && on ? picked.map((p) => p.entryId) : [item.entryId]); }
                else if (e.key === "Enter") { e.preventDefault(); play(false, i, items.map((x) => refOf(x.track))); }
                else if (e.key === " ") { e.preventDefault(); toggle(item.entryId); }
                else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                  e.preventDefault();
                  const sib = (e.key === "ArrowDown" ? e.currentTarget.nextElementSibling : e.currentTarget.previousElementSibling) as HTMLElement | null;
                  if (e.altKey) {
                    const to = e.key === "ArrowDown" ? i + 1 : i - 1;
                    if (to >= 0 && to < items.length) refocus.current = item.entryId;
                    if (to >= 0 && to < items.length) bridge().dispatch({ type: "stashMove", data: { entry_id: item.entryId, to_index: to } });
                  } else sib?.focus();
                }
              }}
              onContextMenu={(e) => void openContextMenu(e, { type: "tracks", data: { tracks: on && picked.length ? picked.map((p) => refOf(p.track)) : [refOf(item.track)] } })}
              onDragStart={(e) => { e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", item.entryId); setDrag({ id: item.entryId, over: i }); }}
              onDragOver={(e) => {
                if (!drag) return;
                e.preventDefault();
                const r = e.currentTarget.getBoundingClientRect();
                const over = e.clientY > r.top + r.height / 2 ? i + 1 : i;
                if (over !== drag.over) setDrag({ ...drag, over });
              }}
              onDrop={(e) => { e.preventDefault(); drop(); }}
              onDragEnd={() => setDrag(undefined)}
            >
              {swiped?.reveal ? <SwipeReveal action={swiped.reveal} side={swiped.side} armed={swiped.armed} /> : null}
              <div className="stash-row-body" style={swiped?.style}>
              <Icon name="grip" size={16} className="stash-grip" />
              <Artwork id={item.track.coverArt ?? undefined} size={ARTWORK_SIZES.thumb} className="art" />
              <span className="stash-text">
                <span className="truncate">{item.track.title}{on ? <span className="sr-only"> ({t("stash.picked")})</span> : null}</span>
                <span className="small muted truncate">{item.track.artist ?? ""}</span>
              </span>
              <span className="small faint">{item.track.durationMs ? fmtTime(item.track.durationMs) : ""}</span>
              <button
                type="button"
                className="btn icon sm stash-remove"
                aria-label={`${t("stash.remove")}: ${item.track.title}`}
                title={t("stash.remove")}
                onClick={(e) => { e.stopPropagation(); if (e.detail === 0) removeFromKeyboard([item.entryId]); else remove([item.entryId]); }}
                onDoubleClick={(e) => e.stopPropagation()}
                data-testid="stash-remove"
              >
                <Icon name="close" size={16} />
              </button>
              </div>
            </li>
          );
        })}
      </ul>
      <button type="button" className="sr-only" onClick={close}>{t("misc.close")}</button>
    </div>
  );
}
