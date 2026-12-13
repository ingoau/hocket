// Setup: the entire first screen, nothing else. "Where's your music?" offers a
// card per source: one Navidrome server, or YouTube Music (signed in with Google,
// or without an account). The install keeps that
// one source until Settings → Account logs out. The Navidrome card's form takes
// the server's address, then username and password. Once the source answers, the
// card turns into what was found (the Navidrome version, who is signed in where,
// which features it offers) while the first library sync runs, then the app.
import { useEffect, useState, useSyncExternalStore } from "react";
import type { AccountInfo } from "@core/api";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { bridge } from "../core/bridge";
import { normaliseServerUrl } from "../lib/server-url";
import { CredentialWarning } from "../components/CredentialWarning";
import { Icon } from "../components/Icon";
import { BrandMark } from "../components/BrandMark";
import { BareTitleBar } from "../components/TopBar";

// Whether this window is showing setup's summary over an account just signed in to. Set when
// Connect is pressed, cleared by Continue. App keeps Setup on screen while it is set.
let summaryOpen = false;
// When Connect was pressed: the summary's sync is the first library sync queued after it.
let openedAt = 0;
type Choice = "navidrome" | "ytm";
// "Use a different server" was pressed: the summary stays up until the account is gone (so the
// app behind it never shows for an account being logged out of), then gives way to the cards.
let leaving = false;
const listeners = new Set<() => void>();
function notify(): void {
  for (const l of listeners) l();
}
function setSummary(open: boolean): void {
  summaryOpen = open;
  if (open) openedAt = Date.now();
  notify();
}
/** True from pressing Connect until Continue on the summary. */
export function useSetupSummary(): boolean {
  return useSyncExternalStore((l) => { listeners.add(l); return () => listeners.delete(l); }, () => summaryOpen);
}

export function Setup() {
  const server = useApp((s) => s.account);
  const summary = useSetupSummary();
  useEffect(() => {
    if (leaving && !server) {
      leaving = false;
      setSummary(false);
    }
  }, [server]);
  return (
    <div className="setup-shell">
      <BareTitleBar />
      <main className="setup" data-testid="setup">
        {/* The lockup (docs/brand.md): the bare wave and the lowercase word mark, read once as "Hocket". */}
        <p className="brand brand-lockup setup-lockup"><BrandMark /><span aria-hidden="true">hocket</span><span className="sr-only">{t("app.name")}</span></p>
        {!server || !summary ? <Sources /> : <Summary server={server} />}
      </main>
    </div>
  );
}

/** "Where's your music?": a card per kind of source. The Navidrome card is the sign-in form itself. */
function Sources() {
  const [choice, setChoice] = useState<Choice>("navidrome");
  const body = choice === "ytm" ? <YtmCard /> : <ConnectForm />;
  return (
    <div className="setup-sources" data-testid="setup-sources">
      <h1 className="setup-heading">{t("setup.sources.title")}</h1>
      {body}
      {choice !== "navidrome" ? (
        <button type="button" className="setup-source" onClick={() => setChoice("navidrome")} data-testid="setup-source-navidrome">
          <Icon name="library" size={24} />
          <span className="setup-source-text"><span className="setup-source-title">{t("setup.sources.navidrome")}</span><span className="setup-hint">{t("setup.sources.navidromeHint")}</span></span>
        </button>
      ) : null}
      {choice !== "ytm" ? (
        <button type="button" className="setup-source" onClick={() => setChoice("ytm")} data-testid="setup-source-ytm">
          <Icon name="cloud" size={24} />
          <span className="setup-source-text"><span className="setup-source-title">{t("setup.sources.ytm")}</span><span className="setup-hint">{t("setup.sources.ytmHint")}</span></span>
        </button>
      ) : null}
    </div>
  );
}

/** YouTube Music: sign in with Google (a window of its own), or carry on anonymously. */
function YtmCard() {
  const [busy, setBusy] = useState<"signIn" | "anon" | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  const [startedAt, setStartedAt] = useState(0);
  const [personalise, setPersonalise] = useState(false);
  // The core checks a Google sign-in before it becomes the account; one it couldn't use says why.
  const failed = useApp((s) => s.ytmSignInFailed);
  useEffect(() => {
    if (busy !== "signIn" || !failed || failed.at < startedAt) return;
    setBusy(undefined);
    setSummary(false);
    setError(failed.message);
  }, [failed, busy, startedAt]);
  const signIn = () => {
    setBusy("signIn");
    setStartedAt(Date.now());
    setError(undefined);
    bridge()
      .ytm.signIn()
      .then((r) => {
        if (r === "signedIn") {
          setSummary(true);
        } else {
          // "busy": another sign-in window was open (main focused it); nothing failed here.
          setBusy(undefined);
          if (r === "cancelled") setError(t("setup.ytm.cancelled"));
        }
      })
      .catch((err: unknown) => {
        console.error("YouTube Music sign-in failed", err);
        setBusy(undefined);
      });
  };
  const anonymous = () => {
    setBusy("anon");
    setSummary(true);
    bridge().dispatch({ type: "signIn", data: { setup: { type: "youtubeMusic", data: { cookies: undefined, js_host: true, personalise } } } });
  };
  return (
    <section className="setup-card" aria-labelledby="setup-ytm-title" data-testid="setup-ytm">
      <h2 id="setup-ytm-title" className="setup-title">{t("setup.ytm.title")}</h2>
      <p className="setup-subtitle">{t("setup.ytm.subtitle")}</p>
      {error ? <div className="error" role="alert" data-testid="setup-error"><Icon name="warn" size={18} filled />{error}</div> : null}
      <button type="button" className="btn connect primary" disabled={!!busy} onClick={signIn} autoFocus data-testid="setup-ytm-signin">{busy === "signIn" ? <Icon name="spinner" size={20} className="spin" /> : null}{busy === "signIn" ? t("setup.ytm.signingIn") : t("setup.ytm.signIn")}</button>
      <div className="setup-check">
        <input type="checkbox" id="setup-ytm-personalise" checked={personalise} disabled={!!busy} onChange={(e) => setPersonalise(e.target.checked)} aria-describedby="setup-ytm-personalise-hint" data-testid="setup-ytm-personalise" />
        <div>
          <label htmlFor="setup-ytm-personalise">{t("setup.ytm.personalise")}</label>
          <span className="setup-hint" id="setup-ytm-personalise-hint">{t("setup.ytm.personaliseHint")}</span>
        </div>
      </div>
      <button type="button" className="btn tonal" disabled={!!busy} onClick={anonymous} data-testid="setup-ytm-anon">{t("setup.ytm.anonymous")}</button>
    </section>
  );
}

function ConnectForm() {
  const [url, setUrl] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const lastError = useApp((s) => s.lastError);
  const [submittedAt, setSubmittedAt] = useState(0);

  useEffect(() => {
    if (lastError && lastError.at >= submittedAt && busy) {
      setBusy(false);
      setSummary(false);
      setError(t("setup.failed", { message: lastError.detail && lastError.detail !== lastError.message ? `${lastError.message}: ${lastError.detail}` : lastError.message }));
    }
  }, [lastError, submittedAt, busy]);

  const cleartext = /^http:\/\/./i.test(url.trim());
  const connect = (rawUrl: string, user: string, pass: string) => {
    const u = normaliseServerUrl(rawUrl);
    if (!u) return setError(t("setup.errorUrl"));
    if (!user.trim() || !pass) return setError(t("setup.errorCredentials"));
    setError(undefined);
    setBusy(true);
    setSubmittedAt(Date.now());
    setSummary(true);
    bridge().dispatch({ type: "signIn", data: { setup: { type: "navidrome", data: { url: u, username: user.trim(), password: pass, name: undefined } } } });
  };
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    connect(url, username, password);
  };
  const ready = !!url.trim() && !!username.trim() && !!password;
  return (
    <form className="setup-card" onSubmit={submit} aria-labelledby="setup-title" aria-describedby="setup-subtitle">
      <h2 id="setup-title" className="setup-title">{t("setup.sources.navidrome")}</h2>
      <p className="setup-subtitle" id="setup-subtitle">{t("setup.subtitle")}</p>
      <CredentialWarning />
      <label className="setup-field">{t("setup.url")}<input className="input" type="url" aria-required="true" aria-invalid={error === t("setup.errorUrl") || undefined} aria-describedby={[error ? "setup-error" : "", "setup-url-hint", cleartext ? "setup-cleartext" : ""].filter(Boolean).join(" ")} placeholder={t("setup.urlPlaceholder")} value={url} onChange={(e) => setUrl(e.target.value)} autoFocus data-testid="setup-url" /><span className="setup-hint" id="setup-url-hint">{t("setup.urlHint")}</span></label>
      {cleartext ? <div className="setup-cleartext" id="setup-cleartext" data-testid="setup-cleartext"><Icon name="warn" size={18} />{t("setup.cleartext")}</div> : null}
      <div className="setup-pair">
        <label className="setup-field">{t("setup.username")}<input className="input" aria-required="true" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" data-testid="setup-username" /></label>
        <label className="setup-field">{t("setup.password")}
          <span className="setup-password">
            <input className="input" type={showPassword ? "text" : "password"} aria-required="true" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" data-testid="setup-password" />
            <button type="button" className="btn icon sm" aria-label={showPassword ? t("setup.hidePassword") : t("setup.showPassword")} title={showPassword ? t("setup.hidePassword") : t("setup.showPassword")} aria-pressed={showPassword} onClick={() => setShowPassword(!showPassword)}><Icon name={showPassword ? "visibilityOff" : "visibility"} size={20} /></button>
          </span>
        </label>
      </div>
      {error ? <div className="error" id="setup-error" role="alert" data-testid="setup-error"><Icon name="warn" size={18} filled />{error}</div> : null}
      <button type="submit" className={`btn connect ${ready || busy ? "primary" : "tonal"}`} disabled={busy} data-testid="setup-connect">{busy ? <Icon name="spinner" size={20} className="spin" /> : null}{busy ? t("setup.connecting") : t("setup.connect")}</button>
      <div className="setup-foot">
        <button type="button" className="btn text" onClick={() => void bridge().config.import().catch((err: unknown) => console.error("config import failed", err))} data-testid="setup-import"><Icon name="restore" size={18} />{t("setup.import")}</button>
        <span className="setup-hint" aria-hidden="true">{t("setup.enterHint")}</span>
      </div>
    </form>
  );
}

/** What the server turned out to be, while the first sync runs. */
function Summary({ server }: { server: AccountInfo }) {
  if (server.kind === "youtubeMusic") return <YtmSummary account={server} />;
  return <NavidromeSummary server={server} />;
}

/** A YouTube Music account: who is signed in (or nobody), what it offers, its first sync. */
function YtmSummary({ account }: { account: AccountInfo }) {
  const jobs = useApp((s) => s.jobs);
  const signedIn = account.features.librarySync;
  const sync = jobs.filter((j) => j.kind === "librarySync" && j.createdAt >= openedAt - 1000).sort((a, b) => b.createdAt - a.createdAt)[0];
  const synced = sync ? sync.state === "done" : !!account.lastSync;
  const failed = sync?.state === "failed" || sync?.state === "cancelled";
  const pct = synced ? 100 : sync?.total ? Math.min(100, Math.round((sync.done / sync.total) * 100)) : 0;
  const premium = account.capabilities.serverVersion === "premium";
  const caps: [string, boolean][] = [[t("setup.ytm.cap.search"), true], [t("setup.ytm.cap.lyrics"), true], [t("setup.ytm.cap.library"), signedIn], [t("setup.ytm.cap.premium"), premium]];
  // Anonymous, finished plays go to YouTube Music only when personalised (a signed-in account's history is its own).
  if (!signedIn) caps.push([t("setup.ytm.cap.personalised"), account.features.reportPlay]);
  const different = () => { leaving = true; bridge().dispatch({ type: "signOut" }); };
  return (
    <section className="setup-card setup-summary" aria-labelledby="setup-found" data-testid="setup-summary">
      <h1 id="setup-found" className="setup-version">{t("setup.ytm.title")}</h1>
      <p className="setup-who" data-testid="setup-ytm-who">{signedIn ? t("setup.ytm.who", { name: account.username || account.name }) : t("setup.ytm.anon")}</p>
      <ul className="plain-list setup-caps" aria-label={t("setup.capabilities")}>
        {caps.map(([label, ok]) => <li key={label} className={`setup-cap ${ok ? "ok" : ""}`}><Icon name={ok ? "check" : "close"} size={18} />{label}<span className="sr-only">, {ok ? t("setup.cap.yes") : t("setup.cap.no")}</span></li>)}
      </ul>
      {!signedIn ? null : failed ? <div className="setup-old" role="alert" data-testid="setup-sync-failed">{t("setup.syncFailed")}</div> : (
        <>
          <div className="setup-sync" role="status"><span>{synced ? t("setup.synced") : t("setup.syncing")}</span><span>{pct}%</span></div>
          <div className="setup-meter" role="progressbar" aria-label={t("setup.syncing")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct}><span style={{ width: `${pct}%` }} /></div>
        </>
      )}
      <div className="setup-buttons">
        <button type="button" className="btn tonal" onClick={different} data-testid="setup-different">{t("setup.different")}</button>
        <button type="button" className="btn primary" onClick={() => setSummary(false)} autoFocus data-testid="setup-continue">{t("setup.continue")}</button>
      </div>
    </section>
  );
}

function NavidromeSummary({ server }: { server: AccountInfo }) {
  const jobs = useApp((s) => s.jobs);
  // This server's first sync; until the core queues it, it is about to start (0%), not done.
  const sync = jobs.filter((j) => j.kind === "librarySync" && j.createdAt >= openedAt - 1000).sort((a, b) => b.createdAt - a.createdAt)[0];
  const failed = sync?.state === "failed" || sync?.state === "cancelled";
  const synced = sync ? sync.state === "done" : !!server.lastSync;
  const pct = synced ? 100 : sync?.total ? Math.min(100, Math.round((sync.done / sync.total) * 100)) : 0;
  const c = server.capabilities;
  const host = server.url.replace(/^https?:\/\//, "").replace(/\/$/, "");
  const caps: [string, boolean][] = [[t("setup.cap.lyrics"), c.songLyrics], [t("setup.cap.similar"), c.sonicSimilarity], [t("setup.cap.smart"), c.nativeApi]];
  const different = () => { leaving = true; bridge().dispatch({ type: "signOut" }); };
  return (
    <section className="setup-card setup-summary" aria-labelledby="setup-found" data-testid="setup-summary">
      <h1 id="setup-found" className={`setup-version ${c.meetsFloor ? "" : "old"}`}>{c.serverVersion ? t("setup.version", { version: c.serverVersion }) : t("setup.connected")}</h1>
      <p className="setup-who">{t("setup.who", { user: server.username, host })}</p>
      {!c.meetsFloor ? <div className="setup-old" role="alert">{t("setup.tooOld", { version: c.serverVersion ?? "?" })}</div> : null}
      <ul className="plain-list setup-caps" aria-label={t("setup.capabilities")}>
        {caps.map(([label, ok]) => <li key={label} className={`setup-cap ${ok ? "ok" : ""}`}><Icon name={ok ? "check" : "close"} size={18} />{label}<span className="sr-only">, {ok ? t("setup.cap.yes") : t("setup.cap.no")}</span></li>)}
      </ul>
      {failed ? <div className="setup-old" role="alert" data-testid="setup-sync-failed">{t("setup.syncFailed")}</div> : (
        <>
          <div className="setup-sync" role="status"><span>{synced ? t("setup.synced") : t("setup.syncing")}</span><span>{pct}%</span></div>
          <div className="setup-meter" role="progressbar" aria-label={t("setup.syncing")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct}><span style={{ width: `${pct}%` }} /></div>
        </>
      )}
      {/* An older server still works, with fewer features (the warning above says which), so Continue is always offered. */}
      <div className="setup-buttons">
        <button type="button" className="btn tonal" onClick={different} data-testid="setup-different">{t("setup.different")}</button>
        <button type="button" className="btn primary" onClick={() => setSummary(false)} autoFocus data-testid="setup-continue">{t("setup.continue")}</button>
      </div>
    </section>
  );
}
