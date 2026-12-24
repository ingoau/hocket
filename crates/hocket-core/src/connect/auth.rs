//! Room authentication: a mutual HMAC challenge/response over nonces, keyed
//! by the room's pre-shared key (PSK).
//!
//! A room's scope is its account ([`crate::connect::wire::scope_key`] for a
//! Navidrome login, `ytm|<channelId>` or `ytm|anon` for YouTube Music), and
//! every device of that account derives the same PSK for it:
//!
//! - a Navidrome login stretches its password ([`derive_lan_key`]);
//! - a device holding a coordinator's join key derives it from that key
//!   ([`join_psk`]). The hosted coordinator holds its own join key, so it
//!   proves itself to (and admits) key holders the same way.
//!
//! ```text
//!   joiner                                         leader (room)
//!     │── Challenge{Nj, scope, eph?} ─────────────────▶│
//!     │◀─ Proof{leader, mac(leader, Nj), eph?} ────────│
//!     │◀─ Challenge{Nr} ────────────────────────────────│
//!     │   verify: only then                             │
//!     │── Proof{joiner, mac(joiner, Nr) | credential} ─▶│  verify, then admit
//!     │── Hello ───────────────────────────────────────▶│
//!     │◀─ Welcome ──────────────────────────────────────│
//! ```
//!
//! The joiner sends nothing but a nonce until the leader has proved it
//! knows the PSK, so a rogue listener on the LAN learns nothing. A rogue
//! joiner gets one MAC sample from an honest leader; the Navidrome PSK is
//! stretched so that sample is not a cheap offline password oracle. Roles
//! and the scope are bound into every MAC, so a proof can never be
//! reflected or replayed into another room.
//!
//! On the LAN (plain `ws://`) both sides also send an ephemeral X25519 key
//! bound into the MACs ([`bind_nonce`]), and every frame after the handshake
//! is sealed with keys from that exchange ([`crate::connect::channel`]), so
//! a relay in the middle can neither read nor inject.
//!
//! The hosted coordinator is reached over TLS. A Navidrome device without
//! the join key answers the coordinator's challenge with its Subsonic
//! token and salt ([`crate::connect::wire::Credential`], never the
//! password) instead of a MAC; the coordinator checks it with one `ping` to
//! the server it was started with (`--navidrome-url`). That device cannot
//! check the coordinator's proof, and relies on TLS: the credential is only
//! ever sent over `wss://` (or `ws://` to loopback, [`credential_url_ok`]).

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as _, Mac};
use sha2::Sha256;

use crate::connect::crypto::{self, Canon};

type HmacSha256 = Hmac<Sha256>;

/// Nonce length in bytes.
pub const NONCE_LEN: usize = 32;
/// PBKDF2 rounds for the Navidrome PSK. A few milliseconds once per
/// session open; makes a captured MAC sample an expensive password oracle.
pub const KEY_ROUNDS: u32 = 600_000;
/// Key derivation label for the Navidrome PSK; bump when it changes.
const LAN_KEY_LABEL: &str = "hocket-lan-v2";
/// HKDF info label for a join key's PSK.
const JOIN_KEY_LABEL: &str = "hocket-join-v1";
/// The device id the hosted coordinator proves itself as.
pub const COORDINATOR_ID: &str = "coordinator";

/// Who is proving: bound into every MAC so proofs cannot be reflected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The side that connected inbound and wants to be admitted.
    Joiner,
    /// The side serving the room.
    Leader,
}

impl Role {
    pub fn tag(self) -> &'static str {
        match self {
            Role::Joiner => "joiner",
            Role::Leader => "leader",
        }
    }
}

/// A room's pre-shared key. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Psk(pub [u8; 32]);

impl std::fmt::Debug for Psk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Psk(<redacted>)")
    }
}

impl Psk {
    /// A key straight from a label: tests and the simulation, never the app.
    pub fn test(label: &str) -> Psk {
        Psk(crypto::sha256(label.as_bytes()))
    }
}

/// A coordinator's join key: 32 random bytes, 64 lowercase hex characters
/// in a join link. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinKey(pub [u8; 32]);

impl std::fmt::Debug for JoinKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JoinKey(<redacted>)")
    }
}

impl JoinKey {
    pub fn generate() -> JoinKey {
        JoinKey(crypto::random32())
    }

    /// Parse the hex form (surrounding blanks ignored, either case).
    pub fn parse(s: &str) -> Option<JoinKey> {
        let s = s.trim().to_ascii_lowercase();
        (s.len() == 64)
            .then(|| crypto::decode32(&s))
            .flatten()
            .map(JoinKey)
    }

    /// The hex form, for the join link and the key file.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// The Navidrome PSK for a scope: PBKDF2-HMAC-SHA256 of the account
/// password, salted with a label and the scope.
pub fn derive_lan_key(scope: &str, password: &str) -> Psk {
    let mut salt = Vec::with_capacity(LAN_KEY_LABEL.len() + 1 + scope.len());
    salt.extend_from_slice(LAN_KEY_LABEL.as_bytes());
    salt.push(b'|');
    salt.extend_from_slice(scope.as_bytes());
    Psk(pbkdf2_sha256(password.as_bytes(), &salt, KEY_ROUNDS))
}

/// What a kept LAN key ([`derive_lan_key`]'s result, stored by a platform)
/// is tagged with: the label and rounds, so a key kept from before a change
/// to either is never taken for the new derivation's.
pub fn lan_key_format() -> String {
    format!("{LAN_KEY_LABEL}r{KEY_ROUNDS}")
}

/// A join key's PSK for a scope: `HKDF-SHA256(joinKey, info = label || scope)`.
pub fn join_psk(key: &JoinKey, scope: &str) -> Psk {
    let hk = Hkdf::<Sha256>::new(None, &key.0);
    let mut info = Vec::with_capacity(JOIN_KEY_LABEL.len() + 1 + scope.len());
    info.extend_from_slice(JOIN_KEY_LABEL.as_bytes());
    info.push(b'|');
    info.extend_from_slice(scope.as_bytes());
    let mut out = [0u8; 32];
    hk.expand(&info, &mut out)
        .expect("32 bytes is a valid HKDF-SHA256 length");
    Psk(out)
}

/// PBKDF2 with HMAC-SHA256, one 32-byte block. Rounds after the first
/// HMAC a 32-byte value, which is always one padded block on top of the
/// keyed inner and outer states: those are computed once, and each round is
/// two bare SHA-256 compressions ([`sha2::block_api::compress256`], optimised even in
/// debug builds; see the root `Cargo.toml`).
fn pbkdf2_sha256(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    const IV: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        sha2::block_api::compress256(state, std::slice::from_ref(block));
    }
    // HMAC's key block: the password, or its hash when longer than a block.
    let mut key = [0u8; 64];
    if password.len() > 64 {
        key[..32].copy_from_slice(&crypto::sha256(password));
    } else {
        key[..password.len()].copy_from_slice(password);
    }
    let keyed = |pad: u8| {
        let mut block = [0u8; 64];
        for (b, k) in block.iter_mut().zip(key.iter()) {
            *b = k ^ pad;
        }
        let mut state = IV;
        compress(&mut state, &block);
        state
    };
    let (inner, outer) = (keyed(0x36), keyed(0x5c));

    let mut mac = HmacSha256::new_from_slice(password).expect("hmac accepts any key length");
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut out: [u8; 32] = mac.finalize().into_bytes().into();
    // The round's message: U (32 bytes) after the 64-byte key block, then
    // the padding and the length in bits (96 * 8 = 768).
    let mut block = [0u8; 64];
    block[..32].copy_from_slice(&out);
    block[32] = 0x80;
    block[62..].copy_from_slice(&768u16.to_be_bytes());
    let mut acc = [0u32; 8];
    for (i, a) in acc.iter_mut().enumerate() {
        *a = u32::from_be_bytes([out[4 * i], out[4 * i + 1], out[4 * i + 2], out[4 * i + 3]]);
    }
    // Plain index loops: this runs 600k times and stays quick unoptimised.
    let mut state;
    for _ in 1..rounds.max(1) {
        state = inner;
        compress(&mut state, &block);
        let mut i = 0;
        while i < 8 {
            let b = state[i].to_be_bytes();
            block[4 * i] = b[0];
            block[4 * i + 1] = b[1];
            block[4 * i + 2] = b[2];
            block[4 * i + 3] = b[3];
            i += 1;
        }
        state = outer;
        compress(&mut state, &block);
        // U_i goes back into the block for the next round, and into the sum.
        let mut i = 0;
        while i < 8 {
            let b = state[i].to_be_bytes();
            block[4 * i] = b[0];
            block[4 * i + 1] = b[1];
            block[4 * i + 2] = b[2];
            block[4 * i + 3] = b[3];
            acc[i] ^= state[i];
            i += 1;
        }
    }
    for (i, a) in acc.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&a.to_be_bytes());
    }
    out
}

/// The nonce a proof MACs when it also binds a LAN channel transcript
/// ([`crate::connect::channel`]): the nonce and the binding together.
pub fn bind_nonce(nonce: &str, binding: &str) -> String {
    format!("{nonce}.{binding}")
}

fn proof_bytes(role: Role, scope: &str, nonce: &str, device_id: &str) -> Vec<u8> {
    let mut c = Canon::new("hocket-room-proof-v1");
    c.str(role.tag()).str(scope).str(nonce).str(device_id);
    c.finish().to_vec()
}

/// A proof: `HMAC-SHA256(psk, role, scope, nonce, device id)`, hex.
pub fn prove(psk: &Psk, role: Role, scope: &str, nonce: &str, device_id: &str) -> String {
    crypto::hmac_hex(&psk.0, &proof_bytes(role, scope, nonce, device_id))
}

/// Constant-time check of a proof against the nonce we issued.
pub fn verify(psk: &Psk, role: Role, scope: &str, nonce: &str, device_id: &str, mac: &str) -> bool {
    crypto::is_lower_hex(mac)
        && crypto::hmac_verify(&psk.0, &proof_bytes(role, scope, nonce, device_id), mac)
}

/// A Subsonic credential for the coordinator's `ping` check: the token for
/// a fresh salt, never the password.
pub fn mint_credential(username: &str, password: &str) -> crate::connect::wire::Credential {
    let salt = crypto::random_hex(8);
    crate::connect::wire::Credential {
        username: username.to_string(),
        token: crate::subsonic::auth::token(password, &salt),
        salt,
    }
}

/// A fresh random nonce, hex encoded (what travels in `Msg::Challenge`).
pub fn new_nonce() -> String {
    crypto::random_hex(NONCE_LEN)
}

/// A well-formed nonce: exactly [`NONCE_LEN`] bytes of hex.
pub fn nonce_valid(nonce: &str) -> bool {
    nonce.len() == NONCE_LEN * 2 && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether a coordinator URL may be used: `wss://`
/// always; `ws://` only to the loopback host, or to a private/link-local
/// host when `allow_insecure` (the `connect.allowInsecureCoordinator`
/// setting) is on. Anything else, or any URL with userinfo or an unknown
/// scheme, is rejected with the reason.
pub fn coordinator_url_check(url: &str, allow_insecure: bool) -> Result<(), String> {
    let u = url::Url::parse(url).map_err(|e| e.to_string())?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err("coordinator URL must not contain credentials".into());
    }
    let Some(host) = u.host() else {
        return Err("coordinator URL needs a host".into());
    };
    match u.scheme() {
        "wss" => Ok(()),
        "ws" => {
            if host_is_loopback(&host) {
                Ok(())
            } else if host_is_private(&host) {
                if allow_insecure {
                    Ok(())
                } else {
                    Err("ws:// to a private host needs connect.allowInsecureCoordinator".into())
                }
            } else {
                Err("coordinator URL must be wss:// (ws:// only on the local network)".into())
            }
        }
        _ => Err("expected a wss:// URL".into()),
    }
}

/// Whether a Subsonic credential may travel to this coordinator URL:
/// `wss://`, or `ws://` to the loopback host (the traffic never leaves the
/// machine; the coordinator's own tests use it). Never plain `ws://` to a
/// private host, even with `connect.allowInsecureCoordinator`: anyone on that
/// network could read the token and salt and replay them against the
/// server. A device without the join key then stays off the coordinator.
pub fn credential_url_ok(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url.trim()) else {
        return false;
    };
    match (u.scheme(), u.host()) {
        ("wss", Some(_)) => true,
        ("ws", Some(h)) => host_is_loopback(&h),
        _ => false,
    }
}

/// A coordinator URL in one canonical form, for telling whether two name
/// the same coordinator: scheme and host lowercased, a default port
/// dropped, trailing slashes trimmed, the fragment ignored. Unparseable
/// input is only trimmed.
pub fn coordinator_url_key(url: &str) -> String {
    let url = url.trim();
    let Ok(u) = url::Url::parse(url) else {
        return url.trim_end_matches('/').to_string();
    };
    // `url` lowercases the scheme and host and drops the scheme's default
    // port (80 for ws, 443 for wss) already.
    let mut out = format!("{}://{}", u.scheme(), u.host_str().unwrap_or(""));
    if let Some(port) = u.port() {
        out.push_str(&format!(":{port}"));
    }
    out.push_str(u.path().trim_end_matches('/'));
    if let Some(q) = u.query() {
        out.push('?');
        out.push_str(q);
    }
    out
}

fn host_is_loopback(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Ipv4(a) => a.is_loopback(),
        url::Host::Ipv6(a) => a.is_loopback(),
        url::Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
    }
}

/// Private, link-local or LAN-only names (including loopback).
pub fn host_is_private(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Ipv4(a) => ipv4_is_private(*a),
        url::Host::Ipv6(a) => ipv6_is_private(*a),
        url::Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost"
                || [".localhost", ".local", ".lan", ".home.arpa", ".internal"]
                    .iter()
                    .any(|s| d.ends_with(s))
        }
    }
}

/// Loopback, RFC 1918, link-local, CGNAT, unspecified, broadcast, multicast.
pub fn ipv4_is_private(a: std::net::Ipv4Addr) -> bool {
    let o = a.octets();
    a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_unspecified()
        || a.is_broadcast()
        || a.is_multicast()
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || o[0] == 0
}

/// Loopback, unique-local, link-local, unspecified, multicast, and v4-mapped
/// forms of the same.
pub fn ipv6_is_private(a: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = a.to_ipv4_mapped() {
        return ipv4_is_private(v4);
    }
    let s = a.segments();
    a.is_loopback()
        || a.is_unspecified()
        || a.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
}

/// Whether an address should never be a verification target chosen by an
/// unauthenticated client.
pub fn ip_is_private(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(a) => ipv4_is_private(a),
        std::net::IpAddr::V6(a) => ipv6_is_private(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proofs_bind_role_scope_nonce_and_device() {
        let k = Psk::test("k");
        let nonce = new_nonce();
        assert!(nonce_valid(&nonce));
        let mac = prove(&k, Role::Joiner, "s", &nonce, "a");
        assert!(verify(&k, Role::Joiner, "s", &nonce, "a", &mac));
        assert!(!verify(&k, Role::Leader, "s", &nonce, "a", &mac));
        assert!(!verify(&k, Role::Joiner, "t", &nonce, "a", &mac));
        assert!(!verify(&k, Role::Joiner, "s", &new_nonce(), "a", &mac));
        assert!(!verify(&k, Role::Joiner, "s", &nonce, "b", &mac));
        assert!(!verify(
            &Psk::test("other"),
            Role::Joiner,
            "s",
            &nonce,
            "a",
            &mac
        ));
        assert!(!verify(
            &k,
            Role::Joiner,
            "s",
            &nonce,
            "a",
            &mac.to_uppercase()
        ));
        assert!(!verify(&k, Role::Joiner, "s", &nonce, "a", "zz"));
    }

    #[test]
    fn keys_depend_on_the_scope_and_the_secret() {
        let a = derive_lan_key("https://m|ann", "pw");
        assert_eq!(a, derive_lan_key("https://m|ann", "pw"));
        assert_ne!(a, derive_lan_key("https://m|bob", "pw"));
        assert_ne!(a, derive_lan_key("https://m|ann", "pw2"));
        let j = JoinKey::generate();
        assert_eq!(join_psk(&j, "ytm|anon"), join_psk(&j, "ytm|anon"));
        assert_ne!(join_psk(&j, "ytm|anon"), join_psk(&j, "ytm|UC1"));
        assert_ne!(
            join_psk(&j, "ytm|anon"),
            join_psk(&JoinKey::generate(), "ytm|anon")
        );
        assert!(!format!("{a:?}{j:?}").contains(&j.to_hex()));
    }

    #[test]
    fn join_keys_parse_from_hex_only() {
        let j = JoinKey::generate();
        assert_eq!(JoinKey::parse(&j.to_hex()), Some(j.clone()));
        assert_eq!(
            JoinKey::parse(&format!(" {} ", j.to_hex().to_uppercase())),
            Some(j)
        );
        assert_eq!(JoinKey::parse("abc"), None);
        assert_eq!(JoinKey::parse(&"g".repeat(64)), None);
    }

    #[test]
    fn credentials_carry_a_token_not_the_password() {
        let c = mint_credential("ann", "secret");
        assert_eq!(c.token, crate::subsonic::auth::token("secret", &c.salt));
        assert!(!format!("{c:?}").contains(&c.token));
        assert_ne!(c.salt, mint_credential("ann", "secret").salt);
    }

    #[test]
    fn nonces_are_unique_and_well_formed() {
        assert_ne!(new_nonce(), new_nonce());
        assert!(!nonce_valid("abc"));
        assert!(!nonce_valid(&"g".repeat(64)));
    }

    #[test]
    fn coordinator_url_rules() {
        assert!(coordinator_url_check("wss://c.example/ws", false).is_ok());
        assert!(coordinator_url_check("ws://127.0.0.1:7373/ws", false).is_ok());
        assert!(coordinator_url_check("ws://localhost:7373/ws", false).is_ok());
        assert!(coordinator_url_check("ws://[::1]:7373/ws", false).is_ok());
        assert!(coordinator_url_check("ws://192.168.1.10:7373/ws", false).is_err());
        assert!(coordinator_url_check("ws://192.168.1.10:7373/ws", true).is_ok());
        assert!(coordinator_url_check("ws://nas.local:7373/ws", true).is_ok());
        assert!(coordinator_url_check("ws://c.example/ws", true).is_err());
        assert!(coordinator_url_check("wss://user:pw@c.example/ws", false).is_err());
        assert!(coordinator_url_check("https://c.example/ws", false).is_err());
        assert!(coordinator_url_check("not a url", false).is_err());
    }

    #[test]
    fn credentials_go_over_tls_or_loopback_only() {
        assert!(credential_url_ok("wss://c.example/ws"));
        assert!(credential_url_ok("ws://127.0.0.1:7373/ws"));
        assert!(credential_url_ok("ws://localhost:7373/ws"));
        assert!(!credential_url_ok("ws://192.168.1.10:7373/ws"));
        assert!(!credential_url_ok("ws://nas.local:7373/ws"));
        assert!(!credential_url_ok("ws://c.example/ws"));
        assert!(!credential_url_ok("https://c.example/ws"));
        assert!(!credential_url_ok("not a url"));
    }

    #[test]
    fn coordinator_urls_compare_canonically() {
        let k = coordinator_url_key("wss://c.example/ws");
        for same in [
            "wss://c.example/ws/",
            " WSS://C.Example:443/ws ",
            "wss://c.example/ws#x",
        ] {
            assert_eq!(coordinator_url_key(same), k, "{same}");
        }
        assert_eq!(
            coordinator_url_key("ws://H:80/"),
            coordinator_url_key("ws://h")
        );
        assert_ne!(coordinator_url_key("wss://c.example/WS"), k);
        assert_ne!(coordinator_url_key("wss://c.example:8443/ws"), k);
        assert_ne!(coordinator_url_key("ws://c.example/ws"), k);
    }

    #[test]
    fn pbkdf2_matches_the_published_vectors() {
        // The common PBKDF2-HMAC-SHA256 test vectors (as Python's hashlib gives them).
        let hex = |b: [u8; 32]| hex::encode(b);
        assert_eq!(
            hex(pbkdf2_sha256(b"password", b"salt", 1)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            hex(pbkdf2_sha256(b"password", b"salt", 2)),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
        assert_eq!(
            hex(pbkdf2_sha256(b"password", b"salt", 4096)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn pbkdf2_matches_hashlib_for_long_passwords_and_many_rounds() {
        let long = [b'x'; 100];
        assert_eq!(
            hex::encode(pbkdf2_sha256(&long, b"hocket", 1000)),
            "a515ec4f60f4118255cc7a567a56b0d2cc1a1853889d5958baa82818ec1ddb53"
        );
    }

    /// How long one Navidrome key takes in this build (`--ignored --nocapture`).
    #[test]
    #[ignore]
    fn time_one_lan_key() {
        let t = std::time::Instant::now();
        let _ = derive_lan_key("https://m|ann", "pw");
        eprintln!("{KEY_ROUNDS} rounds: {:?}", t.elapsed());
    }

    #[test]
    fn private_ip_classification() {
        use std::net::IpAddr;
        for s in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.5.5",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(ip_is_private(s.parse::<IpAddr>().unwrap()), "{s}");
        }
        for s in ["8.8.8.8", "1.1.1.1", "2606:4700::1111", "172.32.0.1"] {
            assert!(!ip_is_private(s.parse::<IpAddr>().unwrap()), "{s}");
        }
    }
}
