import { describe, expect, it } from "vitest";
import type { ShareLink } from "@core/api";
import { formatShareLinks, geniusSearch, shareChoices, shareFormatOf, shareTarget, songLinkIds } from "./share";

describe("share", () => {
  it("offers a Navidrome link, Squigly and the file for one song", () => {
    expect(shareChoices({ kind: "song", count: 1 })).toEqual({ navidrome: true, songLink: true, file: true });
    expect(shareChoices({ kind: "song", count: 3 })).toEqual({ navidrome: true, songLink: false, file: false });
  });

  it("offers Squigly for one album, and only Navidrome links for artists and playlists", () => {
    expect(shareChoices({ kind: "album", count: 1 })).toEqual({ navidrome: true, songLink: true, file: false });
    expect(shareChoices({ kind: "album", count: 2 })).toEqual({ navidrome: true, songLink: false, file: false });
    expect(shareChoices({ kind: "artist", count: 1 })).toEqual({ navidrome: true, songLink: false, file: false });
    expect(shareChoices({ kind: "artist", count: 2 })).toEqual({ navidrome: true, songLink: false, file: false });
    expect(shareChoices({ kind: "playlist", count: 1 })).toEqual({ navidrome: true, songLink: false, file: false });
    expect(shareChoices(undefined)).toEqual({ navidrome: false, songLink: false, file: false });
  });

  it("asks the core for a Squigly link by the song's or the album's id", () => {
    expect(songLinkIds({ type: "tracks", data: { tracks: [{ source: "s", id: "t1" }] } }, { kind: "song", count: 1, trackIds: ["t9"] })).toEqual({ track_id: "t9" });
    expect(songLinkIds({ type: "tracks", data: { tracks: [{ source: "s", id: "t1" }] } }, { kind: "song", count: 1 })).toEqual({ track_id: "t1" });
    expect(songLinkIds({ type: "albums", data: { ids: ["al1"] } }, { kind: "album", count: 1 })).toEqual({ album_id: "al1" });
    expect(songLinkIds({ type: "artists", data: { ids: ["ar1"] } }, { kind: "artist", count: 1 })).toBeUndefined();
  });

  it("builds a Genius search URL with spaces as %20", () => {
    expect(geniusSearch("Roygbiv", "Boards of Canada")).toBe("https://genius.com/search?q=%22Roygbiv%22%20%22Boards%20of%20Canada%22");
    expect(geniusSearch("  ", "Boards of Canada")).toBeUndefined();
  });

  const links: ShareLink[] = [
    { kind: "song", id: "t1", label: "Roygbiv – Boards of Canada", url: "https://n.example/share/a" },
    { kind: "album", id: "al1", label: "", url: "https://n.example/share/b" },
    { kind: "song", id: "t2", label: "Gone", url: undefined },
    { kind: "artist", id: "ar1", label: " Burial ", url: "https://n.example/share/c" },
  ];

  it("puts the links made one per line or on one line, named or bare", () => {
    expect(formatShareLinks(links, { separator: "newline", labels: false })).toBe("https://n.example/share/a\nhttps://n.example/share/b\nhttps://n.example/share/c");
    expect(formatShareLinks(links, { separator: "space", labels: false })).toBe("https://n.example/share/a https://n.example/share/b https://n.example/share/c");
    // A link the library can't name stays bare; one that wasn't made is left out.
    expect(formatShareLinks(links, { separator: "newline", labels: true })).toBe("Roygbiv – Boards of Canada: https://n.example/share/a\nhttps://n.example/share/b\nBurial: https://n.example/share/c");
  });

  it("reads the synced share format, falling back to bare links on their own lines", () => {
    expect(shareFormatOf("space", true)).toEqual({ separator: "space", labels: true });
    expect(shareFormatOf(undefined, "yes")).toEqual({ separator: "newline", labels: false });
  });

  it("shares the menu's songs when the target names none", () => {
    const tracks = [{ source: "s", id: "t1" }];
    expect(shareTarget({ type: "none" }, { kind: "song", count: 1, trackRefs: tracks })).toEqual({ type: "tracks", data: { tracks } });
    expect(shareTarget({ type: "albums", data: { ids: ["al1"] } }, { kind: "album", count: 1 })).toEqual({ type: "albums", data: { ids: ["al1"] } });
  });
});
