// `hocket://` deep links, parsed once in main before anything is forwarded to
// a renderer. Only the four documented hosts plus `open` and `coordinator`
// are accepted; the id is a single path segment. Anything else is dropped.
//
// `coordinator` is a coordinator's join link, what `hocket-coordinator pair
// --url` prints as text and a QR code:
// `hocket://coordinator?url=<urlencoded ws(s) URL>&key=<64 hex chars>`.
// Settings → Coordinator → Paste join link reads the same form. Android
// reads it too.
import { DEEP_LINK_SCHEME } from "./constants";

export type CoordinatorJoinLink = { kind: "coordinator"; url: string; key: string };

export type DeepLink = { kind: "album" | "artist" | "playlist" | "track"; id: string } | { kind: "open" } | CoordinatorJoinLink;

const ID_RE = /^[A-Za-z0-9._~-]{1,256}$/;
/** A join key: 32 bytes as hex. */
const JOIN_KEY_RE = /^[0-9a-f]{64}$/i;
const WS_URL_RE = /^wss?:\/\/[^\s/?#]+[^\s]*$/i;

export function parseDeepLink(url: string): DeepLink | undefined {
  if (typeof url !== "string" || url.length > 8192) return undefined;
  let u: URL;
  try {
    u = new URL(url.trim());
  } catch {
    return undefined;
  }
  if (u.protocol !== `${DEEP_LINK_SCHEME}:`) return undefined;
  const kind = u.hostname.toLowerCase();
  const id = u.pathname.replace(/^\/+/, "");
  if (kind === "open") return id ? undefined : { kind: "open" };
  if (kind === "coordinator") {
    if (id) return undefined;
    const q = query(u.search);
    const target = q.get("url")?.trim() ?? "";
    const key = q.get("key")?.trim() ?? "";
    if (!WS_URL_RE.test(target) || !JOIN_KEY_RE.test(key)) return undefined;
    return { kind: "coordinator", url: target, key };
  }
  if (kind !== "album" && kind !== "artist" && kind !== "playlist" && kind !== "track") return undefined;
  if (!ID_RE.test(id)) return undefined;
  return { kind, id };
}

/** A pasted or scanned join link, or undefined when it isn't one. */
export function parseCoordinatorJoinLink(text: string): CoordinatorJoinLink | undefined {
  const link = parseDeepLink(text);
  return link?.kind === "coordinator" ? link : undefined;
}

/** Canonical form of a parsed link, the only string main forwards. */
export function formatDeepLink(link: DeepLink): string {
  if (link.kind === "open") return `${DEEP_LINK_SCHEME}://open`;
  if (link.kind === "coordinator") return `${DEEP_LINK_SCHEME}://coordinator?url=${encodeURIComponent(link.url)}&key=${link.key}`;
  return `${DEEP_LINK_SCHEME}://${link.kind}/${link.id}`;
}

/** A query string's values (not URLSearchParams: it reads "+" as a space). */
function query(search: string): Map<string, string> {
  const values = new Map<string, string>();
  for (const pair of search.replace(/^\?/, "").split("&")) {
    const i = pair.indexOf("=");
    if (i <= 0) continue;
    try {
      values.set(pair.slice(0, i), decodeURIComponent(pair.slice(i + 1)));
    } catch {
      // A malformed escape: as if the parameter were missing.
    }
  }
  return values;
}
