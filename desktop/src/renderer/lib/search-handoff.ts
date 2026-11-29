// The search box's request, for the search page that Enter opens on the same query: the page
// takes the request over instead of asking the servers a second time.
import type { SearchResults } from "@core/api";

/** How many of each kind the search box asks for (and so the servers return, at most). */
export const BOX_LIMIT = 6;

export interface BoxSearch {
  /** The box's request id: a page reusing it replaces the box's server search, not adds one. */
  id: string;
  query: string;
}

let last: BoxSearch | undefined;

/** The search box sent `query` as request `id` (across all accounts). */
export function noteBoxSearch(id: string, query: string): void {
  last = { id, query };
}

/** The box's request for `query`, when that is what it last searched. */
export function boxSearchFor(query: string): BoxSearch | undefined {
  return last?.query === query ? last : undefined;
}

/**
 * Whether the box's server batch is the whole answer: the servers were asked and all answered, with
 * fewer than [BOX_LIMIT] of every kind, so each had no more to give and a larger page would get the
 * same back. A batch the servers never answered (not asked, one failed, replaced) is no answer.
 */
export function boxBatchComplete(batch: SearchResults): boolean {
  return (
    batch.serverAnswered === true &&
    [batch.tracks, batch.albums, batch.artists, batch.playlists].every((l) => l.length < BOX_LIMIT)
  );
}

/** Tests. */
export function resetBoxSearch(): void {
  last = undefined;
}
