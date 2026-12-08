// The top of the Genres list: a Pinned group and a Recent group (each a single row of cards), hidden
// when empty, then the whole list under its own header with the sort control (lib/list-groups.ts has
// the rules, lib/list-sort.ts the sorts). The other lists put their pins first in the list itself.
import { useMemo, type ReactNode } from "react";
import type { ActionTarget, PlayHistoryEntry } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { useQuery } from "../store/queries";
import { usePins, useResolvedPins, type ResolvedPin } from "../lib/use-pins";
import type { PinKind } from "../lib/library-pins";

/** One item of a group, however its list draws it. */
export interface GroupItem {
  key: string;
  title: string;
  subtitle?: string;
  coverArt?: string;
  round?: boolean;
  open: () => void;
  play?: () => void;
  menu?: (e: React.MouseEvent) => void;
  /** Drag onto the queue. */
  dragTarget?: ActionTarget;
}

/** A list part's header: its title, and for the whole list the sort control. */
export function ListHeader({ id, title, actions, className = "" }: { id: string; title: string; actions?: ReactNode; className?: string }) {
  return (
    <div className={`list-section-head ${className}`}>
      <h2 className="section-heading" id={id}>{title}</h2>
      {actions ? <div className="list-section-actions">{actions}</div> : null}
    </div>
  );
}

/** A titled part of a list page: Pinned, Recent, or the whole list when it isn't a grid of its own. */
export function ListSection({ id, title, actions, children, testId, className = "" }: { id: string; title: string; actions?: ReactNode; children: ReactNode; testId?: string; className?: string }) {
  return (
    <section className={`list-section ${className}`} aria-labelledby={id} data-testid={testId}>
      <ListHeader id={id} title={title} actions={actions} />
      {children}
    </section>
  );
}

/**
 * Pinned and Recent over a list, each only when it has something. They share a band: side by side
 * when both fit (a few pins beside the recent row), else Recent wraps under Pinned.
 */
export function ListGroups({ list, pinned, recent, render }: { list: string; pinned: GroupItem[]; recent: GroupItem[]; render: (items: GroupItem[], label: string, testId: string) => ReactNode }) {
  if (!pinned.length && !recent.length) return null;
  return (
    <div className="list-groups">
      {pinned.length ? <ListSection id={`${list}-pinned`} title={t("lists.pinned")} testId={`${list}-pinned`} className="pinned">{render(pinned, t("lists.pinned"), "group-pinned-item")}</ListSection> : null}
      {recent.length ? <ListSection id={`${list}-recent`} title={t("lists.recent")} testId={`${list}-recent`} className="recent">{render(recent, t("lists.recent"), "group-recent-item")}</ListSection> : null}
    </div>
  );
}

const NO_PINS: ResolvedPin[] = [];

/** The Library pins of one kind, in pin order (none until they're resolved). */
export function usePinsOf(kind: PinKind): ResolvedPin[] {
  return useResolvedPins(kind) ?? NO_PINS;
}

/**
 * The ids pinned of one kind, straight from the setting: what Recent leaves out, so a pin isn't shown
 * there while the pins are still resolving.
 */
export function usePinnedIds(kind: PinKind): ReadonlySet<string> {
  const pins = usePins();
  return useMemo(() => new Set(pins.filter((p) => p.kind === kind).map((p) => p.id)), [pins, kind]);
}

/** The recently played songs, newest first (refreshed as the current song changes, as Home's). */
export function useRecentHistory(): PlayHistoryEntry[] | undefined {
  const nowId = useApp((s) => s.session?.current?.track.id);
  return useQuery(() => ({ type: "recentlyPlayed", data: { limit: 100 } }), "history", [nowId]).data;
}
