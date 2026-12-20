import { useCallback, useEffect, useRef, useState } from "react";
import type { PublicShare, Query } from "@core/api";
import { t } from "@shared/strings";
import { useApp, useOfflineReason, type MenuItem } from "../store/app";
import { bridge } from "../core/bridge";
import { Artwork } from "../components/Artwork";
import { EmptyState } from "../components/EmptyState";
import { Icon } from "../components/Icon";
import { openItemsMenu, openItemsMenuFromButton } from "../components/ContextMenu";
import { showToast, withBusyToast } from "../lib/ui-toast";
import { fmtDate } from "../lib/format";
import { EXTEND_DAYS, canExtend, expiryLabel, extendedExpiry, isExpired, shareContents, shareName, shareSongCount, splitShares, visitsLabel } from "../lib/shares";

const EXTEND_LABEL = { 7: "shares.extendWeek", 30: "shares.extendMonth", 365: "shares.extendYear" } as const;

/** The account's public Navidrome links: copy, open, describe, extend or revoke each (Query.Shares). */
export function Shares() {
  const offline = useOfflineReason();
  // Shares are Navidrome's: another kind of account has none to show.
  const supported = useApp((s) => s.account?.kind !== "youtubeMusic");
  const [shares, setShares] = useState<PublicShare[] | undefined>(undefined);
  const [failed, setFailed] = useState(false);
  const [loading, setLoading] = useState(false);
  // A change on its way: another waits for it, so two extends don't both start from the same expiry.
  const [busy, setBusy] = useState(false);
  const seq = useRef(0);

  /** Send `q` (Shares, or a change that answers with the list after it) and show its answer. */
  const run = useCallback(async (q: Query): Promise<boolean> => {
    const mine = ++seq.current;
    try {
      const r = await bridge().query(q);
      if (mine === seq.current && r.type === "shares") {
        setShares(r.data);
        setFailed(false);
      }
      return true;
    } catch {
      return false;
    }
  }, []);

  const load = useCallback(async () => {
    setLoading(true);
    setFailed(false);
    const ok = await run({ type: "shares" });
    if (!ok) setFailed(true);
    setLoading(false);
  }, [run]);

  useEffect(() => {
    if (!offline && supported) void load();
  }, [offline, supported, load]);

  const change = (q: Query, done: string) => {
    setBusy(true);
    const bulk = q.type === "revokeUnopenedShares";
    void withBusyToast(t(bulk ? "shares.revokingUnopened" : "shares.changing"), () => run(q)).then((ok) => {
      setBusy(false);
      showToast(ok ? done : t(bulk ? "shares.unopenedFailed" : "shares.changeFailed"));
      // It may have gone through before the list could be read back: show what the server has.
      if (!ok) void load();
    });
  };

  const copy = (s: PublicShare) => {
    bridge().clipboard.writeText(s.url);
    showToast(t("toast.linkCopied"));
  };

  const editDescription = (s: PublicShare) =>
    useApp.getState().openDialog({
      kind: "prompt", title: t("shares.editDescription"), label: t("shares.descriptionLabel"), initial: s.description, confirmLabel: t("dialog.save"), allowEmpty: true,
      onConfirm: (description) => {
        if (description !== s.description) change({ type: "updateShare", data: { id: s.id, description } }, t("shares.saved"));
      },
    });

  const extend = (s: PublicShare & { expires: number }, days: number) => {
    const expires = extendedExpiry(s.expires, days, Date.now());
    change({ type: "updateShare", data: { id: s.id, description: s.description, expires } }, t("shares.extended", { date: fmtDate(expires) }));
  };

  const revoke = (s: PublicShare) =>
    useApp.getState().openDialog({
      kind: "confirm", title: t("shares.revokeTitle"), message: t("shares.revokeMessage", { name: shareName(s) }), confirmLabel: t("shares.revoke"), destructive: true,
      onConfirm: () => change({ type: "deleteShare", data: { id: s.id } }, t("shares.revoked")),
    });

  // What changes the link needs the server, and no other change on its way.
  const canChange = !offline && !busy;
  const menu = (s: PublicShare): MenuItem[] => [
    { id: "copyShare", label: t("shares.copy"), icon: "copy", enabled: true, run: () => copy(s) },
    { id: "openShare", label: t("shares.open"), icon: "external", enabled: true, run: () => bridge().shell.openExternal(s.url) },
    { id: "describeShare", label: t("shares.editDescription"), icon: "edit", enabled: canChange, run: () => editDescription(s) },
    // A link that never expires keeps that: Navidrome can't take an expiry away.
    ...(canExtend(s) ? EXTEND_DAYS.map((d) => ({ id: `extendShare${d}`, label: t(EXTEND_LABEL[d]), icon: "schedule", enabled: canChange, run: () => extend(s, d) })) : []),
    { id: "revokeShare", label: t("shares.revoke"), icon: "trash", enabled: canChange, destructive: true, run: () => revoke(s) },
  ];

  const now = Date.now();
  const { active, expired } = splitShares(shares ?? [], now);
  const unopened = (shares ?? []).filter((s) => s.visitCount === 0).map((s) => s.id);
  const revokeUnopened = () =>
    useApp.getState().openDialog({
      kind: "confirm",
      title: t(unopened.length === 1 ? "shares.revokeUnopened.one" : "shares.revokeUnopened.other", { count: unopened.length }),
      message: t("shares.revokeUnopenedMessage"),
      confirmLabel: t("shares.revokeUnopened"),
      destructive: true,
      onConfirm: () => change({ type: "revokeUnopenedShares", data: { ids: unopened } }, t("shares.unopenedRevoked")),
    });
  const row = (s: PublicShare) => {
    const name = shareName(s);
    const what = s.description ? shareContents(s) : s.contents === "song" ? "" : shareSongCount(s);
    return (
      <li key={s.id} className={`share-row ${isExpired(s, now) ? "expired" : ""}`} data-testid="share-row" onContextMenu={(e) => openItemsMenu(e, menu(s))}>
        <Artwork id={s.coverArt} size={96} className="art" />
        <div className="text">
          <div className="t1 truncate">{name}</div>
          <div className="t2 truncate">{[what, s.url].filter(Boolean).join(" · ")}</div>
          <div className="t3 truncate"><span className={isExpired(s, now) ? "share-expired" : ""}>{expiryLabel(s, now)}</span> · {visitsLabel(s)}</div>
        </div>
        <div className="share-actions">
          <button type="button" className="btn icon sm" aria-label={`${t("shares.copy")}: ${name}`} title={t("shares.copy")} onClick={() => copy(s)} data-testid="share-copy"><Icon name="copy" size={18} /></button>
          <button type="button" className="btn icon sm" aria-label={`${t("shares.open")}: ${name}`} title={t("shares.open")} onClick={() => bridge().shell.openExternal(s.url)}><Icon name="external" size={18} /></button>
          <button type="button" className="btn icon sm" aria-label={`${t("misc.more")}: ${name}`} aria-haspopup="menu" title={t("misc.more")} onClick={(e) => openItemsMenuFromButton(e, menu(s))} data-testid="share-more"><Icon name="more" size={18} /></button>
        </div>
      </li>
    );
  };

  return (
    <div className="view page-shares" data-testid="view-shares">
      <div className="view-header">
        <h1 className="brand-type">{t("shares.heading")}</h1>
        <div className="actions">
          {supported && unopened.length > 0 && (
            <button type="button" className="btn" disabled={!canChange || loading} onClick={revokeUnopened} data-testid="shares-revoke-unopened"><Icon name="trash" size={18} /> {t("shares.revokeUnopened")}</button>
          )}
          <button type="button" className="btn" disabled={!supported || !!offline || loading || busy} onClick={() => void load()} data-testid="shares-refresh"><Icon name="refresh" size={18} /> {t("shares.refresh")}</button>
        </div>
      </div>
      <div className="view-body">
        {!supported ? <EmptyState message={t("shares.unsupported")} icon="share" /> : null}
        {supported && offline && !shares ? <EmptyState message={t("shares.offline")} icon="offline" /> : null}
        {supported && !offline && loading && !failed && !shares ? <EmptyState message={t("shares.loading")} icon="share" testId="shares-loading" /> : null}
        {supported && !offline && failed && !shares ? <EmptyState message={t("shares.loadFailed")} icon="warn" action={<button type="button" className="btn" onClick={() => void load()}>{t("shares.refresh")}</button>} testId="shares-failed" /> : null}
        {shares && !shares.length ? <EmptyState message={t("shares.empty")} icon="share" testId="shares-empty" /> : null}
        {active.length ? <ul className="plain-list share-rows" aria-label={t("shares.heading")}>{active.map(row)}</ul> : null}
        {expired.length ? (
          <section aria-labelledby="shares-expired">
            <h2 className="share-section" id="shares-expired">{t("shares.expiredHeading")}</h2>
            <ul className="plain-list share-rows" aria-labelledby="shares-expired">{expired.map(row)}</ul>
          </section>
        ) : null}
      </div>
    </div>
  );
}
