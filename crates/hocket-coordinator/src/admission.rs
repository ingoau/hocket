//! Who gets into a room ([`hocket_core::connect::auth`]):
//!
//! - **Join key holders.** The coordinator keeps a random join key in
//!   `<data-dir>/join-key` (in memory without a data dir). Every room's key
//!   is `HKDF(joinKey, scope)`, so a device holding the key is admitted to
//!   its own account's room (and the coordinator proves it holds the key
//!   too). `hocket-coordinator pair --url wss://…` prints the join link
//!   (`hocket://coordinator?url=…&key=…`) as text and a QR code.
//! - **Navidrome logins** (with `--navidrome-url`): a device without the key
//!   answers the challenge with its Subsonic token and salt; the coordinator
//!   checks them with one `ping` to that server (and only that one: the URL
//!   is the operator's, never the client's) and admits the device to the
//!   room of that login (`scope_key(navidrome-url, username)`). The
//!   credential is used for that one request and dropped. Wrong passwords
//!   are limited per account ([`PingLimiter`]): after
//!   [`PING_FAILURES_ALLOWED`] in [`PING_FAILURE_WINDOW_MS`], logins of that
//!   account are refused without a `ping` for a while that doubles each
//!   time. Join key holders are never affected.
//!
//! `--diagnostics-user` names accounts (a Navidrome username, or
//! `ytm:<channelId>`) whose devices get this process's whole log in
//! developer diagnostics.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tracing::debug;

use hocket_core::connect::auth::JoinKey;
use hocket_core::connect::wire::{scope_key, server_key, Credential};

/// How long the proxied `ping` may take.
pub const VERIFY_TIMEOUT: Duration = Duration::from_secs(10);
/// The most of a `ping` answer read.
pub const VERIFY_BODY_CAP: usize = 64 * 1024;
/// The join key's file in the data dir.
pub const JOIN_KEY_FILE: &str = "join-key";
/// The longest scope a socket may name.
pub const SCOPE_MAX: usize = 512;
/// Failed `ping`s per account allowed within [`PING_FAILURE_WINDOW_MS`]
/// before its logins are refused for a while.
pub const PING_FAILURES_ALLOWED: usize = 5;
/// The window failed `ping`s are counted over.
pub const PING_FAILURE_WINDOW_MS: u64 = 10 * 60_000;
/// The first lockout; each one after it (until a quiet day) doubles.
pub const PING_LOCKOUT_MS: u64 = 5 * 60_000;
/// The longest lockout.
pub const PING_LOCKOUT_MAX_MS: u64 = 24 * 60 * 60_000;
/// Accounts tracked at most; quiet ones are forgotten first.
const PING_LIMITER_CAP: usize = 4096;

/// The join key in `dir`, made (owner-only) on first use.
pub fn load_or_create_join_key(dir: &Path) -> anyhow::Result<JoinKey> {
    let path = dir.join(JOIN_KEY_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => JoinKey::parse(&text)
            .ok_or_else(|| anyhow::anyhow!("{} is not a join key", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir)?;
            let key = JoinKey::generate();
            write_atomic(&path, format!("{}\n", key.to_hex()).as_bytes())?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

/// Write `bytes` readable by this user only, atomically (a temporary
/// file renamed over the target).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    // A leftover could have other permissions; `create_new` won't reuse it.
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// The join link for `url`.
pub fn join_link(url: &str, key: &JoinKey) -> String {
    format!(
        "hocket://coordinator?url={}&key={}",
        url::form_urlencoded::byte_serialize(url.as_bytes()).collect::<String>(),
        key.to_hex()
    )
}

/// What `hocket-coordinator pair` prints: the join link as text and as a
/// QR code (the bare key when the address isn't known).
pub fn pair_text(key: &JoinKey, url: Option<&str>) -> String {
    let payload = match url {
        Some(u) => join_link(u, key),
        None => key.to_hex(),
    };
    let qr = qrcode::QrCode::new(payload.as_bytes())
        .map(|c| {
            c.render::<qrcode::render::unicode::Dense1x2>()
                .dark_color(qrcode::render::unicode::Dense1x2::Light)
                .light_color(qrcode::render::unicode::Dense1x2::Dark)
                .build()
        })
        .unwrap_or_default();
    let mut out = match url {
        Some(_) => String::from(
            "Join link for this coordinator. In Hocket: Settings → Connect → Coordinator → Scan or paste join link.\nAnyone with it can use this coordinator: share it only with your own devices.\n\n",
        ),
        None => String::from(
            "Join key for this coordinator (pass --url wss://…/ws for a link Hocket can scan).\n\n",
        ),
    };
    out.push_str(&qr);
    out.push('\n');
    out.push_str(&format!("{payload}\n"));
    out
}

/// The account a room scope names: `(server, user)` for a Navidrome scope
/// (`scope_key(url, user)`), `("ytm", channel)` for YouTube Music.
pub fn split_scope(scope: &str) -> (&str, &str) {
    scope.rsplit_once('|').unwrap_or(("", scope))
}

/// Online password guessing through the coordinator: failed `ping`s are
/// counted per room scope (one account), and an account with too many is
/// locked out of login admission for a growing while. Checks in flight
/// count as failures until they come back, so a burst of parallel sockets
/// can't get past the limit. Times are epoch milliseconds.
#[derive(Debug, Default)]
pub struct PingLimiter {
    accounts: HashMap<String, PingFailures>,
}

#[derive(Debug, Default)]
struct PingFailures {
    /// When the recent failures happened (within the window).
    recent: Vec<u64>,
    in_flight: usize,
    /// Lockouts so far; forgotten after a quiet day.
    lockouts: u32,
    locked_until: u64,
    last_failure: u64,
}

impl PingFailures {
    fn quiet(&self, now: u64) -> bool {
        self.in_flight == 0
            && now >= self.locked_until
            && now.saturating_sub(self.last_failure) >= PING_LOCKOUT_MAX_MS
    }
}

impl PingLimiter {
    /// May a login of `scope` be checked now? `Err`: how long it stays
    /// locked out (ms). On `Ok` the check counts as in flight until
    /// [`PingLimiter::finish`].
    pub fn begin(&mut self, scope: &str, now: u64) -> Result<(), u64> {
        if self.accounts.len() >= PING_LIMITER_CAP && !self.accounts.contains_key(scope) {
            self.accounts.retain(|_, f| !f.quiet(now));
        }
        let f = self.accounts.entry(scope.to_string()).or_default();
        f.recent
            .retain(|t| now.saturating_sub(*t) < PING_FAILURE_WINDOW_MS);
        if now < f.locked_until {
            return Err(f.locked_until - now);
        }
        if f.recent.len() + f.in_flight >= PING_FAILURES_ALLOWED {
            // Too many already out: the next one would break the limit.
            return Err(1_000);
        }
        f.in_flight += 1;
        Ok(())
    }

    /// A check [`PingLimiter::begin`] allowed came back.
    pub fn finish(&mut self, scope: &str, ok: bool, now: u64) {
        let Some(f) = self.accounts.get_mut(scope) else {
            return;
        };
        f.in_flight = f.in_flight.saturating_sub(1);
        if ok {
            // Doesn't clear the count: the account's own devices log in
            // all the time, and each would hand a guesser a fresh allowance.
            return;
        }
        if now.saturating_sub(f.last_failure) >= PING_LOCKOUT_MAX_MS {
            f.lockouts = 0;
        }
        f.last_failure = now;
        f.recent.push(now);
        if f.recent.len() >= PING_FAILURES_ALLOWED {
            let lockout = PING_LOCKOUT_MS
                .saturating_mul(1u64 << f.lockouts.min(16))
                .min(PING_LOCKOUT_MAX_MS);
            f.lockouts += 1;
            f.locked_until = now + lockout;
            f.recent.clear();
        }
    }
}

/// Whether a device's Navidrome server (the server half of its room scope)
/// is `--navidrome-url`: [`server_key`] (case, blanks, trailing `/`) and a
/// default port (`:443`, `:80`) don't count.
pub fn same_server(scope_server: &str, base: &str) -> bool {
    canonical_server(scope_server) == canonical_server(base)
}

fn canonical_server(url: &str) -> String {
    let key = server_key(url);
    let Ok(u) = url::Url::parse(&key) else {
        return key;
    };
    match (u.scheme(), u.host_str()) {
        (scheme @ ("http" | "https"), Some(host)) => {
            // `url` already dropped a default port.
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            let query = u.query().map(|q| format!("?{q}")).unwrap_or_default();
            format!(
                "{scheme}://{host}{port}{}{query}",
                u.path().trim_end_matches('/')
            )
        }
        _ => key,
    }
}

/// One `--diagnostics-user`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticsUser {
    /// A Navidrome username (on `--navidrome-url` when that is set).
    Navidrome(String),
    /// A YouTube Music channel id (`ytm:<channelId>`).
    Ytm(String),
}

impl DiagnosticsUser {
    pub fn parse(spec: &str) -> anyhow::Result<DiagnosticsUser> {
        let spec = spec.trim();
        let user = match spec.strip_prefix("ytm:") {
            Some(c) => DiagnosticsUser::Ytm(c.to_string()),
            None => DiagnosticsUser::Navidrome(spec.to_string()),
        };
        match &user {
            DiagnosticsUser::Navidrome(u) | DiagnosticsUser::Ytm(u) if u.is_empty() => {
                anyhow::bail!("--diagnostics-user {spec:?} names nobody")
            }
            _ => Ok(user),
        }
    }

    /// Whether a room of `scope` belongs to this account. A Navidrome
    /// scope's server must be `navidrome_url` when that is set.
    pub fn matches(&self, scope: &str, navidrome_url: Option<&str>) -> bool {
        let (server, user) = split_scope(scope);
        match self {
            DiagnosticsUser::Ytm(c) => server == "ytm" && user == c,
            DiagnosticsUser::Navidrome(u) => {
                server != "ytm"
                    && user == u
                    && navidrome_url.is_none_or(|url| same_server(server, url))
            }
        }
    }
}

/// The checked `--navidrome-url`: its `ping` endpoint.
#[derive(Debug, Clone)]
pub struct NavidromeTarget {
    /// The base URL as given (what scopes are keyed on).
    pub base: String,
    pub ping: url::Url,
}

impl NavidromeTarget {
    /// The `ping` endpoint of a Subsonic base URL: `http(s)`, a host, no
    /// credentials; the path is set structurally, so a `#` or `?` in the
    /// base cannot swallow it. Private addresses are fine: the operator
    /// chose it.
    pub fn parse(base: &str) -> anyhow::Result<NavidromeTarget> {
        let mut url = url::Url::parse(base.trim())?;
        if !matches!(url.scheme(), "http" | "https") {
            anyhow::bail!("--navidrome-url must be http or https");
        }
        if !url.username().is_empty() || url.password().is_some() {
            anyhow::bail!("--navidrome-url must not carry credentials");
        }
        if url.host_str().is_none() {
            anyhow::bail!("--navidrome-url needs a host");
        }
        url.set_fragment(None);
        url.set_query(None);
        let path = format!("{}/rest/ping.view", url.path().trim_end_matches('/'));
        url.set_path(&path);
        Ok(NavidromeTarget {
            base: base.trim().to_string(),
            ping: url,
        })
    }

    /// The room a login of this server belongs to.
    pub fn scope_for(&self, username: &str) -> String {
        scope_key(&self.base, username)
    }

    /// Whether a login of `username` may enter the room `scope`: the scope
    /// names that user on this server ([`same_server`]). `Err`: why not, for
    /// the device to show.
    pub fn admits(&self, scope: &str, username: &str) -> Result<(), String> {
        let (server, user) = split_scope(scope);
        if !same_server(server, &self.base) {
            return Err(format!(
                "this coordinator checks logins for {}, not {server}",
                self.base
            ));
        }
        if user != username {
            return Err("the login is for another account than this room".into());
        }
        Ok(())
    }
}

/// A client that never follows redirects.
pub fn http_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(VERIFY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Check a credential with one `ping` to the target.
pub async fn ping(
    client: &reqwest::Client,
    target: &NavidromeTarget,
    credential: &Credential,
) -> bool {
    let params =
        credential.ping_params(&format!("hocket-coordinator/{}", env!("CARGO_PKG_VERSION")));
    let host = target.ping.host_str().unwrap_or("?").to_string();
    match client.get(target.ping.clone()).query(&params).send().await {
        Ok(resp) => {
            let status = resp.status();
            match read_capped(resp, VERIFY_BODY_CAP).await {
                Ok(body) => {
                    let ok = serde_json::from_slice::<serde_json::Value>(&body)
                        .map(|v| v["subsonic-response"]["status"].as_str() == Some("ok"))
                        .unwrap_or(false);
                    if !ok {
                        debug!(%host, %status, "ping rejected");
                    }
                    ok
                }
                Err(e) => {
                    debug!(%host, error = %e, "ping response unusable");
                    false
                }
            }
        }
        Err(e) => {
            // Never the URL: reqwest's Display would print the query, and
            // the query is the credential.
            debug!(%host, error = %e.without_url(), "ping failed");
            false
        }
    }
}

/// Read a response body up to `cap` bytes; anything longer is an error.
async fn read_capped(mut resp: reqwest::Response, cap: usize) -> anyhow::Result<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > cap as u64 {
            anyhow::bail!("response body of {len} bytes exceeds the cap");
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > cap {
            anyhow::bail!("response body exceeds the cap");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_users_parse_and_match() {
        let nd = DiagnosticsUser::parse("ann").unwrap();
        let yt = DiagnosticsUser::parse("ytm:UC1").unwrap();
        assert!(DiagnosticsUser::parse(" ").is_err());
        assert!(DiagnosticsUser::parse("ytm:").is_err());
        let scope = scope_key("https://Music.example/", "ann");
        assert!(nd.matches(&scope, None));
        assert!(nd.matches(&scope, Some("https://music.example")));
        assert!(!nd.matches(&scope, Some("https://other.example")));
        assert!(!nd.matches(&scope_key("https://music.example", "bob"), None));
        assert!(!nd.matches("ytm|ann", None));
        assert!(yt.matches("ytm|UC1", Some("https://music.example")));
        assert!(!yt.matches("ytm|UC2", None));
        assert!(!yt.matches(&scope_key("https://m", "UC1"), None));
    }

    #[test]
    fn targets_are_built_structurally() {
        let t = NavidromeTarget::parse("http://127.0.0.1:4533/nav/#frag?x=1").unwrap();
        assert_eq!(t.ping.as_str(), "http://127.0.0.1:4533/nav/rest/ping.view");
        for bad in ["ftp://h", "http://u:p@h", "not a url"] {
            assert!(NavidromeTarget::parse(bad).is_err(), "{bad}");
        }
        // Rooms are keyed on the URL as the operator gave it, as devices key
        // their scope on the URL they signed in with.
        let t = NavidromeTarget::parse("https://Music.example/").unwrap();
        assert_eq!(
            t.scope_for("ann"),
            scope_key("https://music.example", "ann")
        );
    }

    #[test]
    fn trivially_different_server_urls_are_the_same_server() {
        let t = NavidromeTarget::parse("https://music.example").unwrap();
        for scope in [
            "https://music.example|ann",
            "https://Music.Example/|ann",
            "https://music.example:443|ann",
        ] {
            assert_eq!(t.admits(scope, "ann"), Ok(()), "{scope}");
        }
        let err = t
            .admits("https://music.example:4533|ann", "ann")
            .unwrap_err();
        assert_eq!(
            err,
            "this coordinator checks logins for https://music.example, not https://music.example:4533"
        );
        assert!(t.admits("http://music.example|ann", "ann").is_err());
        assert!(t.admits("https://music.example/Nav|ann", "ann").is_err());
        assert!(t.admits("https://music.example|ann", "bob").is_err());
        assert!(t.admits("ytm|ann", "ann").is_err());
        let d = DiagnosticsUser::parse("ann").unwrap();
        assert!(d.matches(
            "https://music.example:443|ann",
            Some("https://music.example/")
        ));
    }

    #[test]
    fn wrong_passwords_lock_an_account_out_for_a_growing_while() {
        let mut l = PingLimiter::default();
        let s = "https://m|ann";
        let mut now = 1_000_000;
        for _ in 0..PING_FAILURES_ALLOWED {
            l.begin(s, now).unwrap();
            l.finish(s, false, now);
            now += 1_000;
        }
        // locked out, even with the right password; other accounts aren't
        assert!(l.begin(s, now).is_err());
        l.begin("https://m|bob", now).unwrap();
        now += PING_LOCKOUT_MS;
        for _ in 0..PING_FAILURES_ALLOWED {
            l.begin(s, now).unwrap();
            l.finish(s, false, now);
        }
        // the second lockout is twice as long
        assert_eq!(l.begin(s, now), Err(2 * PING_LOCKOUT_MS));
        now += 2 * PING_LOCKOUT_MS;
        // a success doesn't count, nor clear the count; checks in flight
        // count against it
        l.begin(s, now).unwrap();
        l.finish(s, false, now);
        l.begin(s, now).unwrap();
        l.finish(s, true, now);
        for _ in 0..PING_FAILURES_ALLOWED - 1 {
            l.begin(s, now).unwrap();
        }
        assert!(l.begin(s, now).is_err());
        // failures age out of the window
        let mut l = PingLimiter::default();
        for i in 0..PING_FAILURES_ALLOWED as u64 - 1 {
            l.begin(s, i).unwrap();
            l.finish(s, false, i);
        }
        let later = PING_FAILURE_WINDOW_MS + 10;
        l.begin(s, later).unwrap();
        l.finish(s, false, later);
        assert!(l.begin(s, later).is_ok());
    }

    #[test]
    fn the_join_key_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let a = load_or_create_join_key(dir.path()).unwrap();
        let b = load_or_create_join_key(dir.path()).unwrap();
        assert_eq!(a, b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(JOIN_KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
        let text = pair_text(&a, Some("wss://c.example/ws"));
        assert!(text.contains(&join_link("wss://c.example/ws", &a)));
        assert!(text.contains("hocket://coordinator?url=wss%3A%2F%2Fc.example%2Fws&key="));
    }
}
