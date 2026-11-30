import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AccountInfo, Event } from "@core/api";
import type { LoginProblem } from "@shared/bridge-types";
import { accountIdFor } from "./account-id";

vi.mock("electron", () => ({ safeStorage: undefined }));
const { ServerCredentialStore } = await import("./credentials");
const { LoginWatch } = await import("./login-watch");

const storage = {
  isAsyncEncryptionAvailable: async () => true,
  getSelectedStorageBackend: () => "gnome_libsecret",
  encryptStringAsync: async (s: string) => Buffer.from(`enc:${s}`),
  decryptStringAsync: async (b: Buffer) => {
    const t = b.toString();
    if (!t.startsWith("enc:")) throw new Error("bad blob");
    return { result: t.slice(4), shouldReEncrypt: false };
  },
};

const alice = { id: accountIdFor("https://a.example", "alice"), kind: "navidrome", reachable: true, name: "Home", url: "https://a.example", username: "alice" } as AccountInfo;
const ytm = { id: "UCme", kind: "youtubeMusic", reachable: true, name: "YouTube Music" } as AccountInfo;
const accountChanged = (account: AccountInfo | undefined): Event => ({ type: "accountChanged", data: { account } });
const authError = (account_id: string | undefined): Event => ({ type: "error", data: { kind: "auth", message: "Wrong username or password", detail: undefined, account_id } });
const signIn = (password: string) => ({ type: "signIn", data: { setup: { type: "navidrome", data: { url: "https://a.example", username: "alice", password, name: undefined } } } }) as const;

describe("LoginWatch", () => {
  let dir: string;
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "hocket-login-"));
    vi.spyOn(console, "log").mockImplementation(() => undefined);
  });
  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    vi.restoreAllMocks();
  });

  const watch = async (needsLogin = true) => {
    const store = await ServerCredentialStore.open(dir, { storage, platform: "linux" });
    const changes: (LoginProblem | undefined)[] = [];
    const w = new LoginWatch(store, { needsLogin, onChange: (p) => changes.push(p) });
    return { store, w, changes };
  };

  it("an account the core started with but no stored login is missing one, until a sign-in is accepted", async () => {
    const { store, w, changes } = await watch();
    w.started(alice);
    expect(w.current).toEqual({ accountId: alice.id, reason: "missing" });
    store.intercept(signIn("pw"));
    w.onEvent(accountChanged({ ...alice, reachable: false }));
    expect(w.current?.reason).toBe("missing");
    w.onEvent(accountChanged(alice));
    expect(w.current).toBeUndefined();
    expect(changes).toEqual([{ accountId: alice.id, reason: "missing" }, undefined]);
  });

  it("the fake core needs no stored login", async () => {
    const { w } = await watch(false);
    w.started(alice);
    expect(w.current).toBeUndefined();
  });

  it("a password the server refuses for the account is a problem; one refused for another account is not", async () => {
    const { store, w } = await watch();
    await store.remember("https://a.example", "alice", "pw");
    w.started(alice);
    expect(w.current).toBeUndefined();
    // "Log out first": a different account's id.
    w.onEvent(authError(accountIdFor("https://b.example", "bob")));
    expect(w.current).toBeUndefined();
    w.onEvent(authError(alice.id));
    expect(w.current).toEqual({ accountId: alice.id, reason: "rejected" });
    // The stored login went with it (the core's contract), and a later AccountChanged doesn't hide the problem.
    expect(store.loginFor(alice)).toBe("missing");
    w.onEvent(accountChanged({ ...alice, reachable: false }));
    expect(w.current?.reason).toBe("rejected");
    // Signed in again with the right password.
    store.intercept(signIn("right"));
    w.onEvent(accountChanged(alice));
    expect(w.current).toBeUndefined();
  });

  it("an expired YouTube Music sign-in is a problem until Google signs the account in again; logging out ends it", async () => {
    const { store, w } = await watch();
    await store.remember("https://music.youtube.com", "", "SID=x", undefined, "ytm");
    w.started(ytm);
    w.onEvent({ type: "ytmSignInExpired", data: { account_id: ytm.id } });
    expect(w.current).toEqual({ accountId: ytm.id, reason: "rejected" });
    // An AccountChanged without a new sign-in leaves it.
    w.onEvent(accountChanged(ytm));
    expect(w.current?.reason).toBe("rejected");
    store.intercept({ type: "signIn", data: { setup: { type: "youtubeMusic", data: { cookies: "SID=y", js_host: true } } } });
    // Nor does one while the new sign-in is being checked: only the core's answer to it ends it.
    w.onEvent(accountChanged(ytm));
    expect(w.current?.reason).toBe("rejected");
    w.onEvent({ type: "ytmSignedIn", data: { account_id: ytm.id } });
    expect(w.current).toBeUndefined();
    w.onEvent({ type: "ytmSignInExpired", data: { account_id: ytm.id } });
    w.onEvent(accountChanged(undefined));
    expect(w.current).toBeUndefined();
  });
});
