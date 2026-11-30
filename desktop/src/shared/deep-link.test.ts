import { describe, expect, it } from "vitest";
import { formatDeepLink, parseCoordinatorJoinLink, parseDeepLink } from "./deep-link";

describe("deep links", () => {
  it("accepts the documented hosts with a single-segment id", () => {
    expect(parseDeepLink("hocket://album/al-1")).toEqual({ kind: "album", id: "al-1" });
    expect(parseDeepLink("hocket://artist/ar_2")).toEqual({ kind: "artist", id: "ar_2" });
    expect(parseDeepLink("hocket://playlist/pl.3")).toEqual({ kind: "playlist", id: "pl.3" });
    expect(parseDeepLink("hocket://track/t4")).toEqual({ kind: "track", id: "t4" });
    expect(parseDeepLink("hocket://open")).toEqual({ kind: "open" });
    expect(parseDeepLink("HOCKET://Track/t4")).toEqual({ kind: "track", id: "t4" });
  });

  it("rejects other schemes, hosts, nested paths and odd ids", () => {
    expect(parseDeepLink("https://album/x")).toBeUndefined();
    expect(parseDeepLink("hocket://settings/x")).toBeUndefined();
    expect(parseDeepLink("hocket://track/")).toBeUndefined();
    expect(parseDeepLink("hocket://track/a/b")).toBeUndefined();
    expect(parseDeepLink("hocket://track/a%20b")).toBeUndefined();
    expect(parseDeepLink("hocket://open/x")).toBeUndefined();
    expect(parseDeepLink("not a url")).toBeUndefined();
    expect(parseDeepLink("hocket://track/" + "x".repeat(300))).toBeUndefined();
  });

  it("round-trips through the canonical form", () => {
    for (const u of ["hocket://album/a1", "hocket://track/t1", "hocket://open"]) expect(formatDeepLink(parseDeepLink(u)!)).toBe(u);
  });
});

describe("coordinator join links", () => {
  const KEY = "0123456789abcdef".repeat(4);
  const URL_ENC = "wss%3A%2F%2Fc.example%3A8443%2Fws";

  it("reads a join link", () => {
    const text = `hocket://coordinator?url=${URL_ENC}&key=${KEY}`;
    expect(parseDeepLink(text)).toEqual({ kind: "coordinator", url: "wss://c.example:8443/ws", key: KEY });
    expect(parseCoordinatorJoinLink(text)).toEqual({ kind: "coordinator", url: "wss://c.example:8443/ws", key: KEY });
    expect(formatDeepLink(parseDeepLink(text)!)).toBe(text);
  });

  it("accepts the params in either order, an upper-case key and plain ws://", () => {
    expect(parseDeepLink(`hocket://coordinator?key=${KEY.toUpperCase()}&url=ws%3A%2F%2F10.0.0.2%3A7000`)).toEqual({
      kind: "coordinator",
      url: "ws://10.0.0.2:7000",
      key: KEY.toUpperCase(),
    });
  });

  it("decodes an encoded url, query and all", () => {
    const url = "wss://c.example/ws?room=a&x=1";
    expect(parseCoordinatorJoinLink(`hocket://coordinator?url=${encodeURIComponent(url)}&key=${KEY}`)?.url).toBe(url);
  });

  it("ignores extra params", () => {
    expect(parseCoordinatorJoinLink(`hocket://coordinator?v=2&url=${URL_ENC}&name=home&key=${KEY}`)).toEqual({
      kind: "coordinator",
      url: "wss://c.example:8443/ws",
      key: KEY,
    });
  });

  it("rejects a link without a key or url", () => {
    expect(parseDeepLink(`hocket://coordinator?url=${URL_ENC}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?url=${URL_ENC}&key=`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?key=${KEY}`)).toBeUndefined();
    expect(parseDeepLink("hocket://coordinator")).toBeUndefined();
  });

  it("rejects a bad key", () => {
    expect(parseDeepLink(`hocket://coordinator?url=${URL_ENC}&key=${KEY.slice(1)}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?url=${URL_ENC}&key=${KEY}0`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?url=${URL_ENC}&key=${"g".repeat(64)}`)).toBeUndefined();
  });

  it("rejects a url that isn't ws:// or wss://", () => {
    expect(parseDeepLink(`hocket://coordinator?url=https%3A%2F%2Fc.example&key=${KEY}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?url=wss%3A%2F%2F&key=${KEY}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator?url=c.example&key=${KEY}`)).toBeUndefined();
  });

  it("rejects the wrong scheme, host or a path", () => {
    expect(parseDeepLink(`https://coordinator?url=${URL_ENC}&key=${KEY}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://claim?url=${URL_ENC}&key=${KEY}`)).toBeUndefined();
    expect(parseDeepLink(`hocket://coordinator/x?url=${URL_ENC}&key=${KEY}`)).toBeUndefined();
    expect(parseCoordinatorJoinLink("hocket://album/a1")).toBeUndefined();
    expect(parseCoordinatorJoinLink("not a link")).toBeUndefined();
  });

  it("no longer reads pairing or claim links", () => {
    expect(parseDeepLink("hocket://pair?d=eyJpZGVudGl0eSI6ImFiYyJ9_-x")).toBeUndefined();
    expect(parseDeepLink("hocket://claim?url=wss%3A%2F%2Fc.example%2Fws&code=ABCD-EFGH")).toBeUndefined();
  });
});
