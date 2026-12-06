import { describe, expect, it } from "vitest";
import { displayName, folderOf, segments } from "@shared/playlist-folders";
import { renamedPlaylist } from "./playlist-names";

describe("renamedPlaylist", () => {
  it("keeps the playlist in its folder with folders on", () => {
    expect(renamedPlaylist("Rock/90s/Grunge", "Seattle", true)).toBe("Rock/90s/Seattle");
    expect(renamedPlaylist("Grunge", "Seattle", true)).toBe("Seattle");
    // A folder name with a slash in it stays escaped.
    expect(renamedPlaylist("AC\\/DC/Best of", "Live", true)).toBe("AC\\/DC/Live");
  });

  it("makes a slash typed in the name part of the name, not a new folder", () => {
    const name = renamedPlaylist("Rock/Grunge", "Pearl Jam / Soundgarden", true);
    expect(folderOf(name, true)).toEqual(["Rock"]);
    expect(displayName(name, true)).toBe("Pearl Jam / Soundgarden");
    expect(segments(name)).toHaveLength(2);
  });

  it("sends the name as typed with folders off", () => {
    expect(renamedPlaylist("Rock/Grunge", "Rock/Seattle", false)).toBe("Rock/Seattle");
  });
});
