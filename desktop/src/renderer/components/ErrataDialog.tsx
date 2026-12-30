import { useEffect, useState } from "react";
import type { DiagnosticsSourceStatus, RoomDiagnosticsStatus } from "@core/api";
import { SK } from "@shared/settings-keys";
import { t } from "@shared/strings";
import { bridge } from "../core/bridge";
import { loadErrata, logFile } from "../lib/errata";
import { showError } from "../lib/ui-toast";
import { fmtBytes } from "../lib/format";
import { useApp, useSetting } from "../store/app";

function progress(s: DiagnosticsSourceStatus) {
  return t(`developer.state.${s.state}`, { received: s.partsReceived, parts: s.parts, size: fmtBytes(s.bytes) });
}

export function ErrataDialog({ screen, at }: { screen: string; at: number }) {
  const devMode = useSetting(SK.developerMode, false);
  const live = useApp((s) => s.roomDiagnostics);
  // A fresh renderer can join a collection completed in main before it loaded.
  const [collected, setCollected] = useState<RoomDiagnosticsStatus>();
  const room = devMode ? live ?? collected : undefined;
  const close = useApp((s) => s.closeDialog);
  const [selected, setSelected] = useState<string[]>(["local"]);
  const [local, setLocal] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => {
    void bridge().diagnostics.local().then(setLocal).catch(() => setError(true));
    if (devMode) void bridge().diagnostics.collect().then(setCollected).catch(() => setError(true));
  }, [devMode]);

  const rows = [
    { key: "local", name: t("errata.local"), detail: local ? t("errata.ready") : t("developer.loading"), ready: !!local, disabled: false, source: undefined },
    ...[...(room?.coordinator ? [room.coordinator] : []), ...(room?.devices ?? [])].map((s) => ({
      key: `remote:${s.id}`, name: s.name, source: s, ready: s.state === "received",
      disabled: ["declined", "incomplete", "noAnswer"].includes(s.state),
      detail: s === room?.coordinator && s.state === "received" ? (room.coordinatorLog ? t("errata.allRooms") : t("developer.coordinatorVersion")) : progress(s),
    })),
  ];
  const checked = rows.filter((r) => !r.disabled && selected.includes(r.key));
  const ready = checked.filter((r) => r.ready);
  const pending = checked.filter((r) => !r.ready);
  async function proceed(skip: boolean) {
    setBusy(true);
    setError(false);
    try {
      const sdk = await loadErrata();
      const attachments: File[] = [];
      const used = new Set<string>();
      if (!skip) for (const { source, name } of ready) {
        let text = local;
        if (source && room) {
          const r = await bridge().query({ type: "diagnosticsSource", data: { request_id: room.requestId, source_id: source.id } });
          if (r.type !== "text" || !r.data) throw new Error("Diagnostics unavailable");
          text = r.data;
        }
        attachments.push(logFile(source ? name : "Desktop", at, text, used));
      }
      const dialog = useApp.getState().dialog;
      if (dialog?.kind !== "errata" || dialog.at !== at) return;
      close();
      await sdk.open({ screen, attachments }).catch(() => showError(t("errata.failed")));
      window.dispatchEvent(new Event("errata-closed"));
    } catch {
      setBusy(false);
      setError(true);
    }
  }
  return <>
    <h2 className="dialog-title" id="dialog-title">{t("errata.include")}</h2>
    <p className="dialog-body">{t("errata.hint")}</p>
    {room?.done && room.roomAnswered && room.startedAt < at && <p className="muted small">{t("errata.cached", { time: new Date(room.startedAt).toLocaleTimeString() })}</p>}
    <div className="errata-sources">
      {rows.map((r) => <label className="developer-source" key={r.key}>
        <input type="checkbox" disabled={busy || r.disabled} checked={!r.disabled && selected.includes(r.key)}
          onChange={() => setSelected((prev) => prev.includes(r.key) ? prev.filter((k) => k !== r.key) : [...prev, r.key])} />
        <span className="developer-source-text">{r.name}</span>
        <span className="muted small">{r.detail}</span>
      </label>)}
    </div>
    {devMode && (!room || !room.roomAnswered && !room.done) && <span role="status">{t("developer.othersAsking")}</span>}
    {pending.length > 0 && <p className="muted small" role="status">{t("errata.pending", { names: pending.map((r) => r.name).join(", ") })}</p>}
    {error && <p role="alert">{t("errata.failed")}</p>}
    <div className="buttons">
      <button className="btn" disabled={busy} onClick={close}>{t("dialog.cancel")}</button>
      <button className="btn" disabled={busy} onClick={() => void proceed(true)}>{t("errata.skip")}</button>
      <button className="btn primary" disabled={busy || !ready.length} onClick={() => void proceed(false)}>{t("errata.next", { n: ready.length })}</button>
    </div>
  </>;
}
