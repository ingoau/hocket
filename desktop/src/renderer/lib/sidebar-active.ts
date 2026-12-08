import type { Route, ViewName } from "../store/app";

/** Whether the sidebar item for [view] is the current page's (a list's item lights up on its items' pages too). */
function ownActive(view: ViewName, route: Route): boolean {
  if (route.view === view) return !(view === "downloads" && route.param === "offline");
  return (view === "albums" && route.view === "album")
    || (view === "artists" && route.view === "artist")
    || (view === "playlists" && route.view === "playlist" && !route.param)
    || (view === "genres" && route.view === "genre")
    || (view === "filters" && route.view === "filter");
}

/**
 * Whether the sidebar item for [view] is highlighted. Only one item ever is: an open row of Your
 * library ([listedOpen]: a pin, an item or a folder) is the page's most specific item, so it claims
 * the page from the places.
 */
export function isSidebarItemActive(view: ViewName | undefined, route: Route, listedOpen: boolean): boolean {
  if (!view || listedOpen) return false;
  return ownActive(view, route);
}
