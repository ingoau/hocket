// ServerCredentialStore: the core keeps the password in memory only (token+salt
// auth needs it), so the platform stores an OS-encrypted blob and replays
// SignIn on every start, for the one account the core says it is signed in to.
// A SignIn's password is only stored once the core accepted it (see
// `accountChanged`, and `ytmSignedIn` for YouTube Music's cookies): a
// mistyped password, or a sign-in the core refused ("log out first"), never
// reaches disk. See design.md "Server baseline → Auth".
//
// "OS-encrypted" has to mean it: on Linux, Electron's safeStorage reports
// encryption as available even when it fell back to the `basic_text` backend
// (no recognised keyring), which uses a fixed key. That backend is treated as
// unavailable here, so the password stays in memory for the session and the
// UI warns that it won't be remembered. HOCKET_INSECURE_CREDENTIAL_STORE=1
// opts back in (used by the e2e suite on a keyring-less display server).
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { safeStorage } from "electron";
import type { AccountInfo, Command } from "@core/api";
import type { CredentialStorage } from "@shared/bridge-types";
import { accountIdFor } from "./account-id";

/**
 * YouTube Music on this device is one entry under a fixed key: its account id
 * (a channel id) is only known once the core checked the sign-in. The
 * "password" is the sign-in's cookie header, empty for anonymous use.
 */
export const YTM_KEY = "ytm";
export const YTM_URL = "https://music.youtube.com";

interface StoredCredential {
  url: string;
  username: string;
  name?: string;
  /** `ytm` for YouTube Music. */
  kind?: "ytm";
  /** base64 of safeStorage.encryptStringAsync(password). */
  blob: string;
}

/** A credential this session knows, decrypted. `blob` is unset until its encryption lands. */
interface KnownCredential {
  url: string;
  username: string;
  name?: string;
  kind?: "ytm";
  password: string;
  blob?: string;
}

export type { CredentialStorage };

/** The anonymous YouTube Music account's id: it needs no stored sign-in. */
export const YTM_ANON = "ytm:anon";

/** Whether this device holds a login for the account: `unreadable` when one is stored but wouldn't decrypt. */
export type LoginPresence = "present" | "missing" | "unreadable";

/** What `accountChanged` needs of the core's `AccountInfo`. */
export type AccountFacts = Pick<AccountInfo, "id" | "kind" | "reachable">;

/** The subset of `safeStorage` the store uses; injectable for tests. */
export interface SafeStorageLike {
  isAsyncEncryptionAvailable(): Promise<boolean>;
  getSelectedStorageBackend?(): string;
  encryptStringAsync(plain: string): Promise<Buffer>;
  decryptStringAsync(blob: Buffer): Promise<{ result: string; shouldReEncrypt: boolean }>;
}

export interface CredentialStoreOptions {
  storage?: SafeStorageLike;
  platform?: NodeJS.Platform;
  /** Accept the fixed-key `basic_text` backend on Linux anyway. */
  allowInsecure?: boolean;
}

/** Whether `storage` really encrypts with an OS-held key on this platform. */
export async function encryptionUsable(storage: SafeStorageLike, platform: NodeJS.Platform, allowInsecure = false): Promise<boolean> {
  try {
    if (!(await storage.isAsyncEncryptionAvailable())) return false;
  } catch (err) {
    console.error("[credentials] couldn't reach the OS keystore", err);
    return false;
  }
  if (platform !== "linux" || allowInsecure) return true;
  const backend = storage.getSelectedStorageBackend?.();
  return backend !== "basic_text" && backend !== "unknown";
}

/**
 * Passwords are decrypted once, when the store opens, and kept in memory: the
 * core needs them anyway, and lookups (replay, config secrets) stay synchronous.
 * Encryption is asynchronous, so a new password reaches disk a moment after
 * `remember`; the stale blob for that server is gone from memory at once and
 * from disk by then.
 */
export class ServerCredentialStore {
  /** Persisted credentials, and those on their way to disk. Insertion order is replay order. */
  private known = new Map<string, KnownCredential>();
  /** Stored credentials that wouldn't decrypt (a locked keyring, say): kept on disk, never replayed. */
  private undecryptable = new Map<string, StoredCredential>();
  /** Passwords entered this session when OS encryption isn't available. */
  private volatile = new Map<string, string>();
  /**
   * Credentials the core hasn't reported yet: loaded from disk (until the
   * startup replay picks the one to keep) or just remembered. An
   * AccountChanged that predates their SignIn must not prune them.
   */
  private unconfirmed = new Set<string>();
  /** Keys loaded from disk this start, settled by the startup replay. */
  private loaded = new Set<string>();
  /**
   * Sign-ins sent to the core that it hasn't accepted yet, in memory only:
   * stored once an AccountChanged shows the core took them, dropped when it
   * refuses them.
   */
  private pending = new Map<string, KnownCredential>();

  private constructor(
    private readonly path: string,
    private readonly storage: SafeStorageLike,
    private readonly usable: boolean,
  ) {}

  static async open(userData: string, opts: CredentialStoreOptions = {}): Promise<ServerCredentialStore> {
    const storage = opts.storage ?? safeStorage;
    const platform = opts.platform ?? process.platform;
    const allowInsecure = opts.allowInsecure ?? process.env.HOCKET_INSECURE_CREDENTIAL_STORE === "1";
    const usable = await encryptionUsable(storage, platform, allowInsecure);
    const backend = platform === "linux" ? storage.getSelectedStorageBackend?.() : undefined;
    console.log(`[credentials] OS encryption ${usable ? "usable" : "NOT usable"}${backend ? ` (backend: ${backend})` : ""}; passwords are ${usable ? "persisted encrypted" : "kept in memory for this session only"}`);
    const store = new ServerCredentialStore(join(userData, "credentials.json"), storage, usable);
    await store.load();
    return store;
  }

  /** What the UI should tell the user about where passwords go. */
  get storageKind(): CredentialStorage {
    return this.usable ? "os" : "volatile";
  }

  /** Credentials are keyed by the account they sign in (the core's `AccountId`). */
  static key(url: string, username: string, kind?: "ytm"): string {
    return kind === "ytm" ? YTM_KEY : accountIdFor(url, username);
  }

  /** The key of the credential that signs in to `account`. */
  static keyFor(account: { id: string; kind?: string }): string {
    return account.kind === "youtubeMusic" ? YTM_KEY : account.id;
  }

  /** Observe commands on their way to the core: a SignIn's login waits for the core to accept it. */
  intercept(command: Command): void {
    if (command.type === "signIn" && command.data.setup.type === "navidrome") {
      const s = command.data.setup.data;
      this.pending.set(ServerCredentialStore.key(s.url, s.username), { url: s.url, username: s.username, name: s.name, password: s.password });
    }
    if (command.type === "signIn" && command.data.setup.type === "youtubeMusic") {
      // This device's YouTube Music: signed in (its cookies) or anonymous ("").
      this.pending.set(YTM_KEY, { url: YTM_URL, username: "", password: command.data.setup.data.cookies ?? "", kind: "ytm" });
    }
    // Logging out ends the account here too: nothing is replayed on the next start.
    if (command.type === "signOut") this.clear();
  }

  /**
   * The core reported its account (AccountChanged). A pending Navidrome
   * sign-in for it is stored once the account is reachable (the core checked
   * the password). YouTube Music's cookies wait for `ytmSignedIn`: an account
   * update says nothing about them (signing in to the same Google account
   * again changes nothing in it). Then every other stored login is pruned, as
   * `retainOnly`. True when a pending sign-in was accepted.
   */
  accountChanged(account: AccountFacts | null | undefined): boolean {
    if (!account) return false;
    const key = ServerCredentialStore.keyFor(account);
    const p = this.pending.get(key);
    let accepted = false;
    if (p && p.kind !== "ytm" && account.reachable) {
      this.pending.delete(key);
      void this.remember(p.url, p.username, p.password, p.name, p.kind);
      accepted = true;
    }
    this.retainOnly(account);
    return accepted;
  }

  /**
   * The core checked the YouTube Music sign-in it was sent and is signed in
   * to `accountId` with it (YtmSignedIn, the answer tied to that sign-in). The
   * pending cookies are stored when they are the ones for it: a Google
   * sign-in for a channel, or none for anonymous use. True when stored.
   */
  ytmSignedIn(accountId: string): boolean {
    const p = this.pending.get(YTM_KEY);
    if (!p) return false;
    this.pending.delete(YTM_KEY);
    if ((p.password !== "") !== (accountId !== YTM_ANON)) return false;
    void this.remember(p.url, p.username, p.password, p.name, p.kind);
    this.retainOnly({ id: accountId, kind: "youtubeMusic" });
    return true;
  }

  /**
   * The core refused a login (an `auth` Error naming `accountId`, or none for
   * a YouTube Music sign-in whose channel it hadn't learned): the pending
   * sign-in it was about is never stored. When `current` is the account it
   * names, the stored login is wrong now too and goes (the core's contract:
   * the platform drops that account's stored login, no other).
   */
  refused(accountId: string | undefined, current?: { id: string; kind?: string } | null): void {
    // A Navidrome sign-in names its account; a YouTube Music one names a channel, anonymous, or nothing.
    if (accountId === undefined || !this.pending.delete(accountId)) this.pending.delete(YTM_KEY);
    if (accountId !== undefined && current && current.id === accountId && current.kind !== "youtubeMusic") this.forgetKey(accountId);
  }

  /** Whether this device holds a login for `account` (a pending sign-in counts). */
  loginFor(account: { id: string; kind?: string }): LoginPresence {
    if (account.kind === "youtubeMusic" && account.id === YTM_ANON) return "present";
    const key = ServerCredentialStore.keyFor(account);
    if (this.pending.has(key) || this.volatile.has(key) || this.known.has(key)) return "present";
    return this.undecryptable.has(key) ? "unreadable" : "missing";
  }

  /** Resolves once the password is on disk, or known not to be going there. Never rejects. */
  async remember(url: string, username: string, password: string, name?: string, kind?: "ytm"): Promise<void> {
    const key = ServerCredentialStore.key(url, username, kind);
    // Whatever was persisted for this server is stale now: never replay an
    // old password on the next start because the new one couldn't be stored.
    const hadBlob = this.known.get(key)?.blob !== undefined || this.undecryptable.has(key);
    this.known.delete(key);
    this.undecryptable.delete(key);
    this.loaded.delete(key);
    if (!this.usable) {
      console.warn("[credentials] OS encryption unavailable; password kept in memory for this session only");
      this.volatile.set(key, password);
      this.unconfirmed.add(key);
      if (hadBlob) this.flush();
      return;
    }
    this.volatile.delete(key);
    this.unconfirmed.add(key);
    const entry: KnownCredential = { url, username, name, password, kind };
    this.known.set(key, entry);
    // Off disk now, not once the new blob lands: a quit in between must not replay the old password.
    if (hadBlob) this.flush();
    try {
      entry.blob = (await this.storage.encryptStringAsync(password)).toString("base64");
    } catch (err) {
      console.error(`[credentials] couldn't encrypt the password for ${url}; it is kept for this session only`, err);
    }
    // Forgotten, or replaced by a newer password, while encrypting: that change already flushed.
    if (this.known.get(key) === entry) this.flush();
  }

  forget(url: string, username: string): void {
    this.forgetKey(ServerCredentialStore.key(url, username));
  }

  private forgetKey(key: string): void {
    this.known.delete(key);
    this.undecryptable.delete(key);
    this.volatile.delete(key);
    this.flush();
  }

  /** Forgets every credential, the YouTube Music sign-in included. */
  clear(): void {
    const had = this.known.size > 0 || this.undecryptable.size > 0;
    this.known.clear();
    this.undecryptable.clear();
    this.volatile.clear();
    this.unconfirmed.clear();
    this.loaded.clear();
    this.pending.clear();
    if (had) this.flush();
  }

  /**
   * Keep only the credential for the account the core is signed in to, and
   * those remembered this session that the core hasn't answered yet. No
   * account prunes nothing: the core also starts without one when its account
   * table couldn't be read, and that must not log the user out (logging out
   * clears the store on its own, see `intercept`).
   */
  retainOnly(account: { id: string; kind?: string } | null | undefined): void {
    if (!account) return;
    const key = ServerCredentialStore.keyFor(account);
    this.unconfirmed.delete(key);
    this.dropAllBut(new Set([key, ...this.unconfirmed]));
  }

  /**
   * The SignIn to replay at startup: only the credential for `account`, the
   * one the core's Started snapshot reports (after its migration to a single
   * account, the one it kept). Any other stored credential belongs to an
   * account the core dropped; it is pruned, never replayed (the core would
   * refuse it: "Log out first"). Without an account nothing is replayed or pruned.
   */
  replayFor(account: { id: string; kind?: string } | null | undefined): Command[] {
    if (!account) return [];
    const key = ServerCredentialStore.keyFor(account);
    // What was loaded from disk is settled now; only sign-ins typed since stay unconfirmed.
    for (const k of this.loaded) this.unconfirmed.delete(k);
    this.loaded.clear();
    this.unconfirmed.delete(key);
    this.dropAllBut(new Set([key, ...this.unconfirmed]));
    const e = this.known.get(key);
    if (!e) return [];
    return [
      e.kind === "ytm"
        ? { type: "signIn", data: { setup: { type: "youtubeMusic", data: { cookies: e.password || undefined, js_host: true } } } }
        : { type: "signIn", data: { setup: { type: "navidrome", data: { url: e.url, username: e.username, password: e.password, name: e.name } } } },
    ];
  }

  private dropAllBut(keep: Set<string>): void {
    let dropped = false;
    for (const map of [this.known, this.undecryptable])
      for (const key of [...map.keys()])
        if (!keep.has(key)) {
          map.delete(key);
          dropped = true;
        }
    for (const key of [...this.volatile.keys()]) if (!keep.has(key)) this.volatile.delete(key);
    if (dropped) this.flush();
  }

  /** The password known for a server this session (persisted or volatile). */
  passwordFor(url: string, username: string): string | undefined {
    const key = ServerCredentialStore.key(url, username);
    return this.volatile.get(key) ?? this.known.get(key)?.password;
  }

  /** The credentials replayFor would choose from (tests, diagnostics). */
  storedKeys(): string[] {
    return [...this.known.keys()];
  }

  hasAny(): boolean {
    return this.known.size > 0 || this.undecryptable.size > 0 || this.volatile.size > 0;
  }

  private async load(): Promise<void> {
    let stored: StoredCredential[] = [];
    try {
      if (existsSync(this.path)) stored = JSON.parse(readFileSync(this.path, "utf8")) as StoredCredential[];
    } catch (err) {
      console.warn("[credentials] unreadable store, ignoring", err);
    }
    let reEncrypted = false;
    const decrypted = await Promise.all(
      stored.map(async (e): Promise<KnownCredential | StoredCredential> => {
        let decryption: { result: string; shouldReEncrypt: boolean };
        try {
          decryption = await this.storage.decryptStringAsync(Buffer.from(e.blob, "base64"));
        } catch (err) {
          console.error(`[credentials] couldn't decrypt credential for ${e.url}; it will need to be re-entered`, err);
          return e;
        }
        const known: KnownCredential = { url: e.url, username: e.username, name: e.name, kind: e.kind, password: decryption.result, blob: e.blob };
        // The OS rotated the key, or offers a better one: store the blob it would write now.
        if (decryption.shouldReEncrypt && this.usable) {
          try {
            known.blob = (await this.storage.encryptStringAsync(known.password)).toString("base64");
            reEncrypted = true;
          } catch (err) {
            console.warn(`[credentials] couldn't re-encrypt the credential for ${e.url}; keeping the old blob`, err);
          }
        }
        return known;
      }),
    );
    for (const e of decrypted) {
      const key = ServerCredentialStore.key(e.url, e.username, e.kind);
      if ("password" in e) {
        this.known.set(key, e);
        this.unconfirmed.add(key);
        this.loaded.add(key);
      } else this.undecryptable.set(key, e);
    }
    if (reEncrypted) this.flush();
  }

  /** Writes the credentials whose encryption has landed, and those that wouldn't decrypt. */
  private flush(): void {
    const entries: StoredCredential[] = [...this.undecryptable.values()];
    for (const e of this.known.values()) if (e.blob !== undefined) entries.push({ url: e.url, username: e.username, name: e.name, kind: e.kind, blob: e.blob });
    try {
      mkdirSync(dirname(this.path), { recursive: true });
      const tmp = `${this.path}.tmp`;
      writeFileSync(tmp, JSON.stringify(entries), { mode: 0o600 });
      renameSync(tmp, this.path);
    } catch (err) {
      console.error("[credentials] write failed", err);
    }
  }
}
