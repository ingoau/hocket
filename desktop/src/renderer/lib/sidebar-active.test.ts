import { describe, expect, it } from "vitest";
import type { Route, ViewName } from "../store/app";
import { isSidebarItemActive } from "./sidebar-active";

const ALL: ViewName[] = ["home", "recentlyAdded", "albums", "artists", "playlists", "songs", "genres", "filters", "downloads", "stats"];
const active = (route: Route, listedOpen = false) => ALL.filter((v) => isSidebarItemActive(v, route, listedOpen));

describe("the highlighted sidebar item", () => {
  it("is the list's item on its items' pages", () => {
    expect(active({ view: "album", id: "a1" })).toEqual(["albums"]);
    expect(active({ view: "artist", id: "ar1" })).toEqual(["artists"]);
    expect(active({ view: "playlist", id: "p1" })).toEqual(["playlists"]);
    expect(active({ view: "genre", id: "Rock" })).toEqual(["genres"]);
    expect(active({ view: "filter", id: "f1" })).toEqual(["filters"]);
  });

  it("is the page's own item on list pages", () => {
    expect(active({ view: "songs" })).toEqual(["songs"]);
    expect(active({ view: "albums" })).toEqual(["albums"]);
    expect(active({ view: "home" })).toEqual(["home"]);
    expect(active({ view: "recentlyAdded" })).toEqual(["recentlyAdded"]);
    expect(active({ view: "playlists", param: "[\"Rock\"]" })).toEqual(["playlists"]);
  });

  it("is nothing among the places when a row of Your library is the open page (the row is)", () => {
    expect(active({ view: "album", id: "a1" }, true)).toEqual([]);
  });

  it("is nothing on pages outside the lists", () => {
    expect(active({ view: "search" })).toEqual([]);
    expect(active({ view: "settings" })).toEqual([]);
  });
});
