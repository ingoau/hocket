// The core's `connect::auth::coordinator_url_check`, for the fake core: which
// coordinator addresses a device may use. `wss://` anywhere; `ws://` to the
// loopback host, or to a private host when `allowInsecure`
// (`connect.allowInsecureCoordinator`); nothing else. Returns why not, or
// undefined when the address is fine. The messages are the core's.

/** Loopback, RFC 1918, link-local, CGNAT, unspecified, broadcast, multicast. */
function ipv4Private(o: number[]): boolean {
  const [a = 0, b = 0] = o;
  return a === 127 || a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254) || o.every((x) => x === 0) || o.every((x) => x === 255) || (a >= 224 && a <= 239) || (a === 100 && b >= 64 && b <= 127) || a === 0;
}

function parseIpv4(host: string): number[] | undefined {
  if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(host)) return undefined;
  const o = host.split(".").map(Number);
  return o.every((x) => x <= 255) ? o : undefined;
}

/** The eight 16-bit groups of a bracketless IPv6 address as WHATWG URL serialises it. */
function parseIpv6(host: string): number[] | undefined {
  if (!host.includes(":")) return undefined;
  const [head = "", tail] = host.split("::");
  const part = (s: string) => (s ? s.split(":").map((g) => parseInt(g, 16)) : []);
  const h = part(head);
  const t = tail === undefined ? [] : part(tail);
  const groups = tail === undefined ? h : [...h, ...Array<number>(8 - h.length - t.length).fill(0), ...t];
  return groups.length === 8 && groups.every((g) => Number.isInteger(g) && g >= 0 && g <= 0xffff) ? groups : undefined;
}

function ipv6Private(s: number[]): boolean {
  // v4-mapped (::ffff:a.b.c.d): as the IPv4 address.
  if (s.slice(0, 5).every((g) => g === 0) && s[5] === 0xffff) return ipv4Private([(s[6] ?? 0) >> 8, (s[6] ?? 0) & 0xff, (s[7] ?? 0) >> 8, (s[7] ?? 0) & 0xff]);
  const first = s[0] ?? 0;
  const loopback = s.slice(0, 7).every((g) => g === 0) && s[7] === 1;
  return loopback || s.every((g) => g === 0) || (first & 0xff00) === 0xff00 || (first & 0xfe00) === 0xfc00 || (first & 0xffc0) === 0xfe80;
}

function isLoopback(host: string): boolean {
  const v4 = parseIpv4(host);
  if (v4) return v4[0] === 127;
  const v6 = parseIpv6(host);
  if (v6) return v6.slice(0, 7).every((g) => g === 0) && v6[7] === 1;
  const d = host.replace(/\.+$/, "").toLowerCase();
  return d === "localhost" || d.endsWith(".localhost");
}

function isPrivate(host: string): boolean {
  const v4 = parseIpv4(host);
  if (v4) return ipv4Private(v4);
  const v6 = parseIpv6(host);
  if (v6) return ipv6Private(v6);
  const d = host.replace(/\.+$/, "").toLowerCase();
  return d === "localhost" || [".localhost", ".local", ".lan", ".home.arpa", ".internal"].some((s) => d.endsWith(s));
}

export function coordinatorUrlCheck(url: string, allowInsecure: boolean): string | undefined {
  let u: URL;
  try {
    u = new URL(url);
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
  if (u.username || u.password) return "coordinator URL must not contain credentials";
  const host = u.hostname.replace(/^\[|\]$/g, "");
  if (!host) return "coordinator URL needs a host";
  if (u.protocol === "wss:") return undefined;
  if (u.protocol !== "ws:") return "expected a wss:// URL";
  if (isLoopback(host)) return undefined;
  if (isPrivate(host)) return allowInsecure ? undefined : "ws:// to a private host needs connect.allowInsecureCoordinator";
  return "coordinator URL must be wss:// (ws:// only on the local network)";
}
