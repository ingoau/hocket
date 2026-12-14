// What the Shares page shows for each of the account's public Navidrome links (Query.Shares):
// its name, what it plays, when it expires and how often it was opened.
import type { PublicShare } from "@core/api";
import { t } from "@shared/strings";
import { fmtDate, fmtRelative } from "./format";

const DAY = 86_400_000;

/** How far "Extend" pushes an expiry, in days. */
export const EXTEND_DAYS = [7, 30, 365] as const;

/** What the link plays: `Title – Artist`, the album's, or the first song's title and how many more. */
export function shareContents(s: PublicShare): string {
  if (!s.title) return t("shares.nothing");
  const named = s.artist ? `${s.title} – ${s.artist}` : s.title;
  if (s.contents === "songs" && s.others > 0) return t("shares.andMore", { title: s.title, count: s.others });
  return named;
}

/** The row's name: the link's description, else what it plays. */
export function shareName(s: PublicShare): string {
  return s.description || shareContents(s);
}

/** How many songs, for an album or a set of songs. */
export function shareSongCount(s: PublicShare): string {
  return t(s.songCount === 1 ? "shares.songs.one" : "shares.songs.other", { count: s.songCount });
}

export function isExpired(s: PublicShare, now: number): boolean {
  return s.expires !== undefined && s.expires !== null && s.expires <= now;
}

/** Calendar days from `now` to `at`, in local time (tomorrow at any hour is 1). */
function daysUntil(at: number, now: number): number {
  const day = (ms: number) => { const d = new Date(ms); return Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()); };
  return Math.round((day(at) - day(now)) / DAY);
}

/** "Expires today", "Expires tomorrow", "Expires in 5 days", "Expires 3 Mar 2027", "Expired 1 Feb 2026", or "Never expires". */
export function expiryLabel(s: PublicShare, now: number): string {
  const at = s.expires;
  if (at === undefined || at === null) return t("shares.neverExpires");
  if (at <= now) return t("shares.expiredOn", { date: fmtDate(at) });
  const days = daysUntil(at, now);
  if (days <= 0) return t("shares.expiresToday");
  if (days === 1) return t("shares.expiresTomorrow");
  if (days < 31) return t("shares.expiresInDays", { count: days });
  return t("shares.expiresOn", { date: fmtDate(at) });
}

/** "Not opened yet", or "Opened 3 times, last 2 d ago". */
export function visitsLabel(s: PublicShare): string {
  if (!s.visitCount) return t("shares.notOpened");
  const count = t(s.visitCount === 1 ? "shares.opened.one" : "shares.opened.other", { count: s.visitCount });
  return s.lastVisited ? t("shares.openedLast", { count, when: fmtRelative(s.lastVisited) }) : count;
}

/** Whether "Extend" applies: Navidrome can't take an expiry away, so extending a link that never expires would cut it short. */
export function canExtend(s: PublicShare): s is PublicShare & { expires: number } {
  return s.expires !== undefined && s.expires !== null;
}

/** The expiry `days` after the current one, or after now when it has passed. */
export function extendedExpiry(expires: number, days: number, now: number): number {
  return Math.max(expires, now) + days * DAY;
}

/** Live links first (the newest first, as the core sends them), then the expired ones. */
export function splitShares(shares: PublicShare[], now: number): { active: PublicShare[]; expired: PublicShare[] } {
  return { active: shares.filter((s) => !isExpired(s, now)), expired: shares.filter((s) => isExpired(s, now)) };
}
