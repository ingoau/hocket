import { describe, expect, it } from "vitest";
import { NAV_VIEWS, canonicalActionId, sidebarPlaces } from "./keymap";

describe("sidebar places", () => {
  it("maps the phone's Library place to Recently added", () => {
    expect(NAV_VIEWS.navigateLibrary).toBe("recentlyAdded");
    expect(canonicalActionId("navigateLibrary")).toBe("navigateLibrary");
  });

  it("adds each extra place once, keeps unknown ids, and leaves out its own places, the Library and Settings", () => {
    const ids = ["navigateHome", "findInList", "navigateLibrary", "navigateStats", "navigateAlbums", "navigateSettings", "navigateDownloads", "navigateStats", "navigateTracks"];
    const places = sidebarPlaces(ids.map((id) => ({ id })));
    expect(places.map((p) => [p.id, p.view])).toEqual([
      ["findInList", undefined],
      ["navigateStats", "stats"],
      ["navigateDownloads", "downloads"],
    ]);
  });
});
