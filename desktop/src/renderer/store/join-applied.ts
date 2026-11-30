// A join link's confirmation waits for the core to take it: its ConnectionChanged naming the link's
// coordinator with a join key.
import { useApp } from "./app";

/**
 * Calls `applied` once, when a ConnectionChanged after now names `url` (as the core trims it) with a
 * join key, or at once when the connection already does (the link is the one in use: the core may
 * have nothing new to say). Returns the unsubscribe.
 */
export function whenJoinApplied(url: string, applied: () => void): () => void {
  const want = url.trim();
  const now = useApp.getState().connection;
  if (now.coordinatorUrl === want && now.joinKey) {
    applied();
    return () => undefined;
  }
  const off = useApp.subscribe((s, prev) => {
    if (s.connection === prev.connection || s.connection.coordinatorUrl !== want || !s.connection.joinKey) return;
    off();
    applied();
  });
  return off;
}
