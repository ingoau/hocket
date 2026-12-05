import { describe, expect, it } from "vitest";
import { decodeFolder, displayName, encodeFolder, findFolder, folderLabel, folderOf, folderTree, nameInFolder, segments } from "./playlist-folders";

// The core's vectors (crates/hocket-core/src/playlist_folders.rs), unchanged.
describe("segments", () => {
  it("splits on slashes", () => {
    expect(segments("Rock/90s/Grunge")).toEqual(["Rock", "90s", "Grunge"]);
    expect(segments("Plain")).toEqual(["Plain"]);
  });

  it("takes an escaped slash literally", () => {
    expect(segments("AC\\/DC/Best of")).toEqual(["AC/DC", "Best of"]);
    expect(segments("Rock/AC\\/DC")).toEqual(["Rock", "AC/DC"]);
    // A backslash not before a slash is kept.
    expect(segments("a\\b/c")).toEqual(["a\\b", "c"]);
    expect(segments("a\\\\/b")).toEqual(["a\\/b"]);
  });

  it("trims and drops empty segments", () => {
    expect(segments(" Rock / 90s ")).toEqual(["Rock", "90s"]);
    expect(segments("/Rock//90s/")).toEqual(["Rock", "90s"]);
    expect(segments("/")).toEqual(["/"]);
    expect(segments("")).toEqual([""]);
    expect(segments("  ")).toEqual(["  "]);
  });

  it("trims what Rust's char::is_whitespace calls space, and only that", () => {
    expect(segments("Rock\u0085/\u3000x")).toEqual(["Rock", "x"]);
    expect(segments("\u001Cx\uFEFF")).toEqual(["\u001Cx\uFEFF"]);
    expect(segments("\u00a0a\u2028/\u202fb\u205f")).toEqual(["a", "b"]);
  });
});

describe("displayName", () => {
  it("follows the setting", () => {
    expect(displayName("Rock/90s/Grunge", true)).toBe("Grunge");
    expect(displayName("Rock/90s/Grunge", false)).toBe("Rock/90s/Grunge");
    expect(displayName("AC\\/DC", true)).toBe("AC/DC");
    expect(displayName("AC\\/DC", false)).toBe("AC\\/DC");
  });
});

describe("folderOf / folderLabel", () => {
  it("is every segment but the last, and none with folders off", () => {
    expect(folderOf("Rock/90s/Grunge", true)).toEqual(["Rock", "90s"]);
    expect(folderOf("Plain", true)).toEqual([]);
    expect(folderOf("/", true)).toEqual([]);
    expect(folderOf("Rock/90s/Grunge", false)).toEqual([]);
    expect(folderLabel(["Rock", "90s"])).toBe("Rock › 90s");
    expect(folderLabel([])).toBe("");
  });
});

describe("nameInFolder", () => {
  it("escapes the folders' own slashes, so the name parses back into them", () => {
    expect(nameInFolder([], "Mix")).toBe("Mix");
    expect(nameInFolder(["Rock", "AC/DC"], "Live")).toBe("Rock/AC\\/DC/Live");
    expect(segments(nameInFolder(["Rock", "AC/DC"], "Live"))).toEqual(["Rock", "AC/DC", "Live"]);
  });
});

describe("encodeFolder / decodeFolder", () => {
  it("round-trips paths, slashes and backslashes included", () => {
    for (const path of [[], ["Rock"], ["Rock", "90s"], ["AC/DC", "a\\"], ["a\\/b"]]) expect(decodeFolder(encodeFolder(path))).toEqual(path);
    expect(encodeFolder([])).toBe("");
  });

  it("reads anything else as the top level", () => {
    expect(decodeFolder(undefined)).toEqual([]);
    expect(decodeFolder("not json")).toEqual([]);
    expect(decodeFolder("{\"a\":1}")).toEqual([]);
    expect(decodeFolder("[1,2]")).toEqual([]);
  });
});

describe("folderTree", () => {
  const p = (name: string) => ({ name });
  const names = (xs: { name: string }[]) => xs.map((x) => x.name);

  it("puts playlists in their folders, merging the same path, sorting folders by name", () => {
    const tree = folderTree([p("zed/One"), p("Top"), p("Rock / 90s/Grunge"), p("rock/Mix"), p("Rock/90s / Pop"), p("Rock/Best"), p("alpha/x")], true);
    expect(names(tree.playlists)).toEqual(["Top"]);
    expect(tree.count).toBe(7);
    // Case-insensitive order; the same name in another case is another folder.
    expect(names(tree.folders)).toEqual(["alpha", "Rock", "rock", "zed"]);
    const rock = findFolder(tree, ["Rock"]);
    expect(rock?.count).toBe(3);
    expect(rock?.path).toEqual(["Rock"]);
    expect(names(rock?.playlists ?? [])).toEqual(["Rock/Best"]);
    const nineties = findFolder(tree, ["Rock", "90s"]);
    expect(nineties?.path).toEqual(["Rock", "90s"]);
    // The order given is kept within a folder.
    expect(names(nineties?.playlists ?? [])).toEqual(["Rock / 90s/Grunge", "Rock/90s / Pop"]);
    expect(findFolder(tree, ["Rock", "80s"])).toBeUndefined();
    expect(findFolder(tree, [])).toBe(tree);
  });

  it("keeps an escaped slash in a folder's name", () => {
    const tree = folderTree([p("AC\\/DC/Live"), p("AC\\/DC")], true);
    expect(names(tree.folders)).toEqual(["AC/DC"]);
    expect(names(tree.playlists)).toEqual(["AC\\/DC"]);
    expect(findFolder(tree, ["AC/DC"])?.count).toBe(1);
  });

  it("is flat with folders off", () => {
    const tree = folderTree([p("Rock/90s"), p("Top")], false);
    expect(tree.folders).toEqual([]);
    expect(names(tree.playlists)).toEqual(["Rock/90s", "Top"]);
  });
});
