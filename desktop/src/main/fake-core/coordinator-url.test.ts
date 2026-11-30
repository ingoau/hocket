import { describe, expect, it } from "vitest";
import { coordinatorUrlCheck } from "./coordinator-url";

// The cases of the core's `coordinator_urls_are_checked` (connect/auth.rs), and a few more.
describe("coordinatorUrlCheck", () => {
  it("takes wss:// anywhere and ws:// to the loopback host", () => {
    for (const url of ["wss://c.example/ws", "ws://127.0.0.1:7373/ws", "ws://localhost:7373/ws", "ws://[::1]:7373/ws", "ws://dev.localhost/ws"]) expect(coordinatorUrlCheck(url, false), url).toBeUndefined();
  });

  it("takes ws:// to a private host only when insecure coordinators are allowed", () => {
    for (const url of ["ws://192.168.1.10:7373/ws", "ws://nas.local:7373/ws", "ws://10.0.0.2/ws", "ws://100.64.1.1/ws", "ws://[fd00::1]/ws", "ws://[::ffff:192.168.0.1]/ws"]) {
      expect(coordinatorUrlCheck(url, false), url).toContain("connect.allowInsecureCoordinator");
      expect(coordinatorUrlCheck(url, true), url).toBeUndefined();
    }
  });

  it("refuses ws:// off the local network, other schemes, credentials and garbage", () => {
    expect(coordinatorUrlCheck("ws://203.0.113.5/ws", true)).toBe("coordinator URL must be wss:// (ws:// only on the local network)");
    expect(coordinatorUrlCheck("ws://c.example/ws", true)).toContain("wss://");
    expect(coordinatorUrlCheck("https://c.example/ws", true)).toBe("expected a wss:// URL");
    expect(coordinatorUrlCheck("wss://u:p@c.example/ws", true)).toBe("coordinator URL must not contain credentials");
    expect(coordinatorUrlCheck("not a url", true)).toBeTruthy();
  });
});
