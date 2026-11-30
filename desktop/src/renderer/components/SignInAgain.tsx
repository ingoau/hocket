// Signing the install's one account in again: a changed or lost password, or
// an expired YouTube Music sign-in. It is always the same account (the server
// and username are fixed, Google's sign-in has to pick the same channel), so its
// library and downloads stay. The core refuses another account ("log out
// first"), and that refusal is shown here. Opened from Settings → Account and
// from the banner that shows while main reports a login problem.
import { useCallback, useEffect, useState } from "react";
import type { AccountInfo } from "@core/api";
import type { LoginProblem } from "@shared/bridge-types";
import { t } from "@shared/strings";
import { useApp } from "../store/app";
import { bridge } from "../core/bridge";
import { showToast } from "../lib/ui-toast";
import { Icon } from "./Icon";

/** The anonymous YouTube Music account: signing it "in again" is its first Google sign-in. */
export function isAnonymousYtm(account: Pick<AccountInfo, "id" | "kind">): boolean {
  return account.kind === "youtubeMusic" && account.id === "ytm:anon";
}

/** Opens the sign-in-again dialog for the current account. */
export function openSignInAgain(): void {
  useApp.getState().openDialog({ kind: "signInAgain" });
}

/** What the banner and the dialog say about why the login is needed. */
export function loginProblemText(problem: LoginProblem, account: AccountInfo): string {
  const ytm = account.kind === "youtubeMusic";
  switch (problem.reason) {
    case "missing":
      return t(ytm ? "login.missingYtm" : "login.missing", { name: account.name });
    case "unreadable":
      return t(ytm ? "login.unreadableYtm" : "login.unreadable", { name: account.name });
    case "rejected":
      return t(ytm ? "login.rejectedYtm" : "login.rejected", { name: account.name });
  }
}

/**
 * While the account's login is missing or refused: says so above the app, with the way to
 * sign in again.
 */
export function LoginBanner() {
  const account = useApp((s) => s.account);
  const problem = useApp((s) => s.loginProblem);
  if (!account || !problem || problem.accountId !== account.id) return null;
  return (
    <div className="login-banner" role="alert" data-testid="login-banner" data-reason={problem.reason}>
      <Icon name="key" size={16} />
      <span data-testid="login-banner-text">{loginProblemText(problem, account)}</span>
      <button type="button" className="btn sm tonal" onClick={openSignInAgain} data-testid="login-banner-signin">{t("login.signInAgain")}</button>
    </div>
  );
}

/**
 * The outcome of the sign-in just sent: the core accepted it (a new AccountChanged with the
 * account reachable), or an error arrived (a wrong password, "log out first", no server).
 */
function useOutcome(sent: Sent | undefined): { done: boolean; error: string | undefined } {
  const account = useApp((s) => s.account);
  const lastError = useApp((s) => s.lastError);
  const [outcome, setOutcome] = useState<{ done: boolean; error: string | undefined }>({ done: false, error: undefined });
  useEffect(() => {
    if (!sent) return setOutcome({ done: false, error: undefined });
    if (lastError && lastError.at >= sent.at) {
      setOutcome({ done: false, error: lastError.detail && lastError.detail !== lastError.message ? `${lastError.message}: ${lastError.detail}` : lastError.message });
      return;
    }
    setOutcome({ done: !!account && account !== sent.account && account.reachable, error: undefined });
  }, [sent, account, lastError]);
  return outcome;
}

/** A sign-in on its way: when it was started, and the account as it was then (any later AccountChanged is the core's answer). */
interface Sent {
  at: number;
  account: AccountInfo | undefined;
}

function startSend(): Sent {
  return { at: Date.now(), account: useApp.getState().account };
}

export function SignInAgainDialog() {
  const account = useApp((s) => s.account);
  const problem = useApp((s) => s.loginProblem);
  const close = useApp((s) => s.closeDialog);
  const name = account?.name ?? "";
  const done = useCallback(() => {
    close();
    showToast(t("login.done", { name }));
  }, [close, name]);
  if (!account) return null;
  const why = problem && problem.accountId === account.id ? loginProblemText(problem, account) : undefined;
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{isAnonymousYtm(account) ? t("login.titleGoogle") : t("login.title", { name: account.name })}</h2>
      {why ? <p className="dialog-body" data-testid="signin-again-why">{why}</p> : null}
      {account.kind === "youtubeMusic" ? <YtmAgain anonymous={isAnonymousYtm(account)} onDone={done} /> : <PasswordAgain account={account} onDone={done} />}
    </>
  );
}

function PasswordAgain({ account, onDone }: { account: AccountInfo; onDone: () => void }) {
  const close = useApp((s) => s.closeDialog);
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [sent, setSent] = useState<Sent | undefined>(undefined);
  const { done, error } = useOutcome(sent);
  const busy = sent !== undefined && !done && !error;
  useEffect(() => {
    if (done) onDone();
  }, [done, onDone]);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!password || busy) return;
    setSent(startSend());
    bridge().dispatch({ type: "signIn", data: { setup: { type: "navidrome", data: { url: account.url, username: account.username, password, name: account.name } } } });
  };
  return (
    <form onSubmit={submit} data-testid="signin-again-form">
      <div className="muted small" data-testid="signin-again-account">{t("login.account", { user: account.username, url: account.url })}</div>
      <label>
        {t("setup.password")}
        <span className="setup-password">
          <input className="input" type={showPassword ? "text" : "password"} aria-required="true" aria-invalid={!!error || undefined} aria-describedby={error ? "signin-again-error" : undefined} value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" data-testid="signin-again-password" />
          <button type="button" className="btn icon sm" aria-label={showPassword ? t("setup.hidePassword") : t("setup.showPassword")} title={showPassword ? t("setup.hidePassword") : t("setup.showPassword")} aria-pressed={showPassword} onClick={() => setShowPassword(!showPassword)}><Icon name={showPassword ? "visibilityOff" : "visibility"} size={20} /></button>
        </span>
      </label>
      {error ? <div className="error" id="signin-again-error" role="alert" data-testid="signin-again-error"><Icon name="warn" size={18} filled />{error}</div> : null}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="submit" className="btn primary" disabled={!password || busy} data-testid="signin-again-submit">{busy ? <Icon name="spinner" size={18} className="spin" /> : null}{busy ? t("setup.connecting") : t("login.signIn")}</button>
      </div>
    </form>
  );
}

function YtmAgain({ anonymous, onDone }: { anonymous: boolean; onDone: () => void }) {
  const close = useApp((s) => s.closeDialog);
  const [sent, setSent] = useState<Sent | undefined>(undefined);
  const [opening, setOpening] = useState(false);
  const [cancelled, setCancelled] = useState(false);
  const outcome = useOutcome(sent);
  // Only the core's answer to this sign-in decides: YtmSignedIn once it checked these cookies and
  // signed in with them, YtmSignInFailed when it didn't (refused, another account). An account
  // update meanwhile (signing in to the same Google account again changes nothing in it) is not one.
  const failed = useApp((s) => (sent && s.ytmSignInFailed && s.ytmSignInFailed.at >= sent.at ? s.ytmSignInFailed.message : undefined));
  const signedIn = useApp((s) => !!sent && !!s.ytmSignedIn && s.ytmSignedIn.at >= sent.at);
  const done = signedIn && !failed;
  const error = failed ?? outcome.error;
  const busy = opening || (sent !== undefined && !done && !error);
  useEffect(() => {
    if (done) onDone();
  }, [done, onDone]);
  const signIn = () => {
    setOpening(true);
    setCancelled(false);
    // Taken before the window opens: the core may answer before this promise does.
    const started = startSend();
    bridge()
      .ytm.signIn()
      .then((r) => {
        setOpening(false);
        // Main sent the sign-in to the core: what it makes of it decides.
        if (r === "signedIn") setSent(started);
        else if (r === "cancelled") setCancelled(true);
      })
      .catch((err: unknown) => {
        console.error("YouTube Music sign-in failed", err);
        setOpening(false);
      });
  };
  const message = error ?? (cancelled ? t("setup.ytm.cancelled") : undefined);
  return (
    <>
      <p className="dialog-body">{t(anonymous ? "login.ytmBodyAnon" : "login.ytmBody")}</p>
      {message ? <div className="error" role="alert" data-testid="signin-again-error"><Icon name="warn" size={18} filled />{message}</div> : null}
      <div className="buttons">
        <button type="button" className="btn" onClick={close}>{t("dialog.cancel")}</button>
        <button type="button" className="btn primary" disabled={busy} onClick={signIn} data-autofocus data-testid="signin-again-ytm">{busy ? <Icon name="spinner" size={18} className="spin" /> : null}{busy ? t("setup.ytm.signingIn") : t("setup.ytm.signIn")}</button>
      </div>
    </>
  );
}
