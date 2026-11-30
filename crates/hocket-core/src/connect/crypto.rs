//! The primitives Connect's handshake and LAN channel are built from: an
//! unambiguous byte encoding to MAC and hash, HMAC-SHA256, and sealed boxes
//! (ChaCha20-Poly1305).
//!
//! Everything public travels as lowercase hex (keys, MACs, hashes) or
//! base64 (ciphertext).

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 32 random bytes from the OS-seeded thread RNG.
pub fn random32() -> [u8; 32] {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    b
}

/// `n` random bytes, hex.
pub fn random_hex(n: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256(bytes))
}

/// `HMAC-SHA256(key, msg)`, hex.
pub fn hmac_hex(key: &[u8], msg: &[u8]) -> String {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac accepts any key length");
    m.update(msg);
    hex::encode(m.finalize().into_bytes())
}

/// Constant-time check of [`hmac_hex`].
pub fn hmac_verify(key: &[u8], msg: &[u8], mac_hex: &str) -> bool {
    let Ok(given) = hex::decode(mac_hex) else {
        return false;
    };
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac accepts any key length");
    m.update(msg);
    m.verify_slice(&given).is_ok()
}

/// A deterministic, unambiguous byte encoding for signing and hashing:
/// every field is a label and a length-prefixed value, so no two different
/// field lists encode alike.
#[derive(Default)]
pub struct Canon(Vec<u8>);

impl Canon {
    pub fn new(domain: &str) -> Canon {
        let mut c = Canon(Vec::with_capacity(256));
        c.bytes(domain.as_bytes());
        c
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(&(b.len() as u64).to_be_bytes());
        self.0.extend_from_slice(b);
        self
    }

    pub fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }

    pub fn num(&mut self, n: f64) -> &mut Self {
        self.bytes(&n.to_bits().to_be_bytes())
    }

    pub fn list<'a>(&mut self, items: impl IntoIterator<Item = &'a String>) -> &mut Self {
        let items: Vec<&String> = items.into_iter().collect();
        self.bytes(&(items.len() as u64).to_be_bytes());
        for i in items {
            self.str(i);
        }
        self
    }

    pub fn finish(&self) -> &[u8] {
        &self.0
    }
}

pub fn decode32(h: &str) -> Option<[u8; 32]> {
    let v = hex::decode(h).ok()?;
    v.try_into().ok()
}

/// Whether `s` is lowercase hex (the only spelling accepted, so a
/// signature or key has exactly one encoding and nothing hashed over it can
/// be duplicated by changing its case).
pub fn is_lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A secret sealed with ChaCha20-Poly1305 under a 32-byte key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sealed {
    /// 12 bytes, hex.
    pub nonce: String,
    /// Ciphertext and tag, base64.
    pub ct: String,
}

pub fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Sealed {
    use rand::RngCore;
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("chacha20poly1305 encrypts any length we use");
    Sealed {
        nonce: hex::encode(nonce),
        ct: base64::engine::general_purpose::STANDARD.encode(ct),
    }
}

pub fn open(key: &[u8; 32], aad: &[u8], sealed: &Sealed) -> Option<Vec<u8>> {
    let nonce = hex::decode(&sealed.nonce).ok()?;
    if nonce.len() != 12 {
        return None;
    }
    let ct = base64::engine::general_purpose::STANDARD
        .decode(&sealed.ct)
        .ok()?;
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(&nonce), Payload { msg: &ct, aad })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_round_trips_and_binds_its_aad() {
        let key = random32();
        let s = seal(&key, b"a", b"secret");
        assert_eq!(open(&key, b"a", &s).as_deref(), Some(&b"secret"[..]));
        assert!(open(&key, b"b", &s).is_none());
        assert!(open(&random32(), b"a", &s).is_none());
    }

    #[test]
    fn hmac_verifies_only_its_own_message() {
        let mac = hmac_hex(b"k", b"m");
        assert!(hmac_verify(b"k", b"m", &mac));
        assert!(!hmac_verify(b"k", b"n", &mac));
        assert!(!hmac_verify(b"j", b"m", &mac));
        assert!(!hmac_verify(b"k", b"m", "zz"));
    }

    #[test]
    fn canon_is_unambiguous() {
        let mut a = Canon::new("d");
        a.str("ab").str("c");
        let mut b = Canon::new("d");
        b.str("a").str("bc");
        assert_ne!(a.finish(), b.finish());
    }
}
