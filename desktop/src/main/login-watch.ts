// Whether the account's login has to be entered again: none is stored on this
// device (OS encryption unavailable, so it was kept in memory only), the stored
// one wouldn't decrypt, or the server (or Google) refused it. Main watches the
// core's events and the credential store; the page shows a prompt while there
// is a problem, and a sign-in the core accepts clears it.
import type { AccountInfo, Event } from "@core/api";
import type { LoginProblem } from "@shared/bridge-types";
import type { ServerCredentialStore } from "./credentials";

type Store = Pick<ServerCredentialStore, "accountChanged" | "ytmSignedIn" | "refused" | "loginFor">;

export interface LoginWatchOptions {
  /**
   * Whether the core needs a login to reach the account. The fake core keeps its account
   * without one, so nothing stored is no problem there (a refused login still is).
   */
  needsLogin: boolean;
  onChange: (problem: LoginProblem | undefined) => void;
}

export class LoginWatch {
  private account: AccountInfo | undefined;
  private problem: LoginProblem | undefined;

  constructor(
    private readonly store: Store,
    private readonly opts: LoginWatchOptions,
  ) {}

  get current(): LoginProblem | undefined {
    return this.problem;
  }

  /** The account the core started with, once the startup replay has been sent. */
  started(account: AccountInfo | null | undefined): void {
    this.account = account ?? undefined;
    this.check();
  }

  onEvent(event: Event): void {
    switch (event.type) {
      case "accountChanged": {
        const account = event.data.account ?? undefined;
        const accepted = this.store.accountChanged(account);
        this.account = account;
        // Logged out, another account, or a sign-in the core took: the problem is over.
        if (!account || accepted || (this.problem && this.problem.accountId !== account.id)) this.set(undefined);
        this.check();
        return;
      }
      case "error": {
        if (event.data.kind !== "auth") return;
        const id = event.data.account_id ?? undefined;
        this.store.refused(id, this.account);
        // About the account itself (not a refused sign-in to another one): its login is wrong.
        if (this.account && id === this.account.id) this.set({ accountId: id, reason: "rejected" });
        return;
      }
      case "ytmSignedIn":
        // The core checked this YouTube Music sign-in: its cookies are stored, and the problem is over.
        if (this.store.ytmSignedIn(event.data.account_id)) this.set(undefined);
        this.check();
        return;
      case "ytmSignInFailed":
        // A Google sign-in that didn't go through (refused cookies, another account): never stored.
        this.store.refused(undefined, this.account);
        return;
      case "ytmSignInExpired":
        if (this.account && event.data.account_id === this.account.id) this.set({ accountId: this.account.id, reason: "rejected" });
        return;
      default:
        return;
    }
  }

  private check(): void {
    if (this.problem || !this.account) return;
    const presence = this.store.loginFor(this.account);
    if (presence === "unreadable" || (presence === "missing" && this.opts.needsLogin)) this.set({ accountId: this.account.id, reason: presence });
  }

  private set(problem: LoginProblem | undefined): void {
    if (problem?.accountId === this.problem?.accountId && problem?.reason === this.problem?.reason) return;
    this.problem = problem;
    this.opts.onChange(problem);
  }
}
