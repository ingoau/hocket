import { useEffect, useState } from "react";
import { t } from "@shared/strings";
import { bridge } from "../core/bridge";
import { showError } from "../lib/ui-toast";
import { loadErrata } from "../lib/errata";
import { useApp } from "../store/app";
import { Switch } from "./controls";

export function ErrataSettings() {
  const server = useApp((s) => s.prefs.errataOrigin);
  const previous = useApp((s) => s.history.at(-1)?.view);
  const openDialog = useApp((s) => s.openDialog);
  const [enabled, setEnabled] = useState(() => localStorage.getItem("errata.enabled") === "1");
  const [connected, setConnected] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!enabled) return;
    const update = () => { void loadErrata().then((sdk) => setConnected(sdk.isConnected())).catch(() => showError(t("errata.failed"))); };
    update();
    window.addEventListener("errata-closed", update);
    return () => window.removeEventListener("errata-closed", update);
  }, [enabled]);
  async function toggle(on: boolean) {
    const sdk = await loadErrata();
    sdk.setEnabled(on);
    setEnabled(sdk.isEnabled());
  }
  async function apply(value: string) {
    try {
      await bridge().prefs.set({ errataOrigin: value.trim() });
    } catch {
      setError(t("errata.invalid"));
    }
  }
  return <section className="card developer-section">
    <div className="developer-room-head">
      <h2 className="card-title">{t("errata.title")}</h2>
      <Switch checked={enabled} onChange={(on) => void toggle(on).catch(() => showError(t("errata.failed")))} aria-label={t("errata.title")} data-testid="errata-enable" />
    </div>
    {enabled && <>
      {server && <div className="developer-actions">
        <button className="btn primary" data-testid="errata-open" onClick={() => openDialog({ kind: "errata", screen: previous ?? "developer", at: Date.now() })}>{t("action.errata")}</button>
        <span className="muted small">{connected ? t("errata.connected") : t("errata.pair")}</span>
        {connected && <button className="btn" onClick={async () => { (await loadErrata()).disconnect(); setConnected(false); }}>{t("errata.disconnect")}</button>}
      </div>}
      <div>
        <p className="muted small">{t("errata.intro")}</p>
        <form className="developer-actions" onSubmit={(e) => { e.preventDefault(); void apply(String(new FormData(e.currentTarget).get("origin"))); }}>
          <input className="input" type="url" readOnly={connected} name="origin" required aria-label={t("errata.server")} placeholder="https://errata.example.com" defaultValue={server} />
          <button className="btn" disabled={connected} type="submit">{t("errata.save")}</button>
        </form>
        {error && <p role="alert">{error}</p>}
      </div>
    </>}
  </section>;
}
