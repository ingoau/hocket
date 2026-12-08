//! The Connect wire protocol: JSON over WebSocket.
//!
//! Every frame is one [`WireMessage`] envelope: `{"protocolVersion": n, "msg": {"type": ..., "data": ...}}`.
//! The `msg` payload is an adjacently tagged [`Msg`], exactly like the FFI
//! types in [`crate::api`], so a protocol log reads the same way an event
//! log does.
//!
//! Compatibility rules (see `docs/design.md`, "Wire format and migrations"):
//!
//! - The handshake negotiates the highest protocol both ends speak and refuses
//!   anything below [`PROTOCOL_MIN`]. See [`negotiate`].
//! - Unknown *fields* round-trip untouched. The envelope and the structured
//!   payloads that a device stores and re-sends carry a flattened `extra` map,
//!   so a stale device never strips state added by a newer one.
//! - Unknown *messages* decode to [`Msg::Unknown`] and are ignored, never
//!   treated as an error.
//! - No `u64`/`i64`, no tuples, no `serde_json::Value` outside the `extra`
//!   maps (which typeshare skips).
//!
//! Topology: every device talks to exactly one *room* (the coordinator role,
//! see [`crate::connect::room`]), which relays, orders and replicates. Client
//! to room messages are documented as "→ room", room to client as "→ client".

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use typeshare::typeshare;

use crate::api::{
    AnalysisRecord, AutoplayProvider, Command, DeviceId, DeviceInfo, DeviceVolume, EpochMs,
    LibraryItemState, Ms, PlayContextArgs, Playlist, PlaylistId, PositionStamp, QueueKey,
    RepeatMode, SavedQueue, SavedQueueDeletions, SessionDocument, SessionId, Setting, StashEntry,
    TrackId, TrackRef, TransportLease, UndoEntry,
};

/// Highest protocol version this build speaks.
///
/// History: 1 = initial; 2 = LAN rooms authenticate with
/// [`Msg::Challenge`]/[`Msg::Proof`] and a `Hello` on the LAN never carries a
/// credential. Version 1 peers are refused (they would hand a credential to
/// any LAN host); 3 = the flat queue model (one list with a pointer, no
/// queue modes, keyed moves, the "Next in queue" group). Version 2 peers
/// reduce ops differently and can't share a session with this one.
/// (AutoMix's analysis messages and `Welcome.analysis_store` were added
/// without a bump: they are optional, and peers ignore what they don't know.)
/// 4 = track references: every track id names its source (`TrackRef`), so a
/// queue can mix accounts. 5 = identities: rooms are keyed by a Hocket
/// identity, every handshake (LAN and coordinator) is a mutual device
/// signature over nonces with the member list's head, `Hello` carries no
/// credential, and pairing, identity sync and coordinator claims ride the
/// protocol. AutoMix records are keyed by a provider-aware fingerprint.
/// 6 = the LAN channel: the handshake exchanges ephemeral X25519 keys bound
/// into both proofs, and every LAN frame after it is [`Msg::Sealed`]
/// ([`crate::connect::channel`]). Version 5 peers would talk in the clear.
/// 7 = account rooms: rooms are keyed by the account again (no identities),
/// and the handshake is a mutual HMAC over the nonces keyed by the room's
/// pre-shared key ([`crate::connect::auth`]); a Navidrome device may answer
/// the hosted coordinator with a [`Credential`] instead.
/// 8 = CBOR + raw-deflate binary frames, conditional hash-checked Welcome,
/// delta sync for settings/stash/saved queues, and merged Heartbeat/HeartbeatAck.
pub const PROTOCOL: u32 = 8;
/// Hard floor. The handshake refuses anything older.
pub const PROTOCOL_MIN: u32 = 8;

/// Maximum encoded / inflated binary frame size accepted on the wire (matches
/// `MAX_FRAME_BYTES` in the transport and coordinator).
pub const MAX_DECODED_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Maximum raw-deflate expansion ratio accepted from a peer (guards against
/// zip bombs inflating a tiny frame into megabytes of serde buffering).
const MAX_DEFLATE_RATIO: usize = 64;
const MIN_DEFLATE_CAP: usize = 4096;

/// Extra fields preserved verbatim. Typeshare never sees it.
pub type Extra = HashMap<String, Value>;

/// One frame on the wire.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WireMessage {
    /// The sender's protocol version (not the negotiated one), so a log line
    /// says who speaks what.
    pub protocol_version: u32,
    pub msg: Msg,
    /// Unknown envelope fields from newer peers, round-tripped untouched.
    #[typeshare(skip)]
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: Extra,
}

impl WireMessage {
    /// Wrap a message with this build's protocol version.
    pub fn new(msg: Msg) -> Self {
        WireMessage {
            protocol_version: PROTOCOL,
            msg,
            extra: HashMap::new(),
        }
    }

    /// Serialise to one JSON text frame.
    pub fn encode(&self) -> Result<String, WireError> {
        serde_json::to_string(self).map_err(WireError::Json)
    }

    /// Serialise to one compact binary WebSocket frame:
    /// - `[0x00][cbor...]` for small frames (<= 192 B) or when deflate does not shrink it
    /// - `[0x01][raw_deflate(cbor)...]` when compression saves bytes
    pub fn encode_frame(&self) -> Result<Vec<u8>, WireError> {
        use std::io::Write;
        let mut cbor = Vec::with_capacity(128);
        ciborium::into_writer(self, &mut cbor).map_err(|e| WireError::Frame(e.to_string()))?;
        if cbor.len() > MAX_DECODED_FRAME_BYTES {
            return Err(WireError::Frame(format!(
                "encoded CBOR frame too large ({} bytes)",
                cbor.len()
            )));
        }
        const COMPRESS_THRESHOLD: usize = 192;
        if cbor.len() > COMPRESS_THRESHOLD {
            let mut enc = flate2::write::DeflateEncoder::new(
                Vec::with_capacity(cbor.len() / 2 + 1),
                flate2::Compression::fast(),
            );
            enc.write_all(&cbor)
                .map_err(|e| WireError::Frame(e.to_string()))?;
            let compressed = enc.finish().map_err(|e| WireError::Frame(e.to_string()))?;
            if compressed.len() < cbor.len() {
                let mut out = Vec::with_capacity(1 + compressed.len());
                out.push(FRAME_CBOR_DEFLATE);
                out.extend_from_slice(&compressed);
                return Ok(out);
            }
        }
        let mut out = Vec::with_capacity(1 + cbor.len());
        out.push(FRAME_CBOR_RAW);
        out.extend_from_slice(&cbor);
        Ok(out)
    }

    /// Parse one binary WebSocket frame produced by [`Self::encode_frame`] (or
    /// fall back to JSON UTF-8 if the frame starts with `{`).
    pub fn decode_frame(bytes: &[u8]) -> Result<Self, WireError> {
        Self::decode_frame_checked(bytes, true)
    }

    /// Same as [`Self::decode_frame`], with `allow_deflate = false` for
    /// unadmitted sockets so unauthenticated peers cannot trigger decompression
    /// work before completing the handshake.
    pub fn decode_frame_checked(bytes: &[u8], allow_deflate: bool) -> Result<Self, WireError> {
        use std::io::Read;
        let Some((&tag, rest)) = bytes.split_first() else {
            return Err(WireError::Frame("empty frame".into()));
        };
        match tag {
            b'{' => {
                if bytes.len() > MAX_DECODED_FRAME_BYTES {
                    return Err(WireError::Frame("frame too large".into()));
                }
                let text =
                    std::str::from_utf8(bytes).map_err(|e| WireError::Frame(e.to_string()))?;
                Self::decode(text)
            }
            FRAME_CBOR_RAW => {
                if rest.len() > MAX_DECODED_FRAME_BYTES {
                    return Err(WireError::Frame("frame too large".into()));
                }
                Self::decode_cbor(rest)
            }
            FRAME_CBOR_DEFLATE => {
                if !allow_deflate {
                    return Err(WireError::Frame(
                        "compressed frames require admission".into(),
                    ));
                }
                // Guard against zip bombs: cap both absolute inflated size and
                // expansion ratio relative to the compressed payload.
                let cap = rest
                    .len()
                    .saturating_mul(MAX_DEFLATE_RATIO)
                    .clamp(MIN_DEFLATE_CAP, MAX_DECODED_FRAME_BYTES);
                let mut dec = flate2::read::DeflateDecoder::new(rest);
                let mut buf = Vec::new();
                dec.by_ref()
                    .take((cap + 1) as u64)
                    .read_to_end(&mut buf)
                    .map_err(|e| WireError::Frame(e.to_string()))?;
                if buf.len() > cap {
                    return Err(WireError::Frame("decompressed frame too large".into()));
                }
                Self::decode_cbor(&buf)
            }
            other => Err(WireError::Frame(format!("unknown frame tag 0x{other:02x}"))),
        }
    }

    fn decode_cbor(bytes: &[u8]) -> Result<Self, WireError> {
        // Parse once into ciborium::Value to (a) reject non-finite floats
        // (NaN / ±Inf cannot exist in JSON and would corrupt LWW merges and
        // JSON replica persistence) and (b) fall back to Msg::Unknown without
        // parsing the payload a second time.
        let mut val: ciborium::Value =
            ciborium::from_reader(bytes).map_err(|e| WireError::Frame(e.to_string()))?;
        check_cbor_finite(&val)?;
        match val.deserialized::<Self>() {
            Ok(m) => Ok(m),
            Err(first_err) => {
                let unknown = cbor_map_get(&val, "msg")
                    .and_then(|m| cbor_map_get(m, "type"))
                    .and_then(|t| t.as_text())
                    .map(|t| !Msg::is_known(t))
                    .unwrap_or(false);
                if unknown {
                    if let ciborium::Value::Map(entries) = &mut val {
                        for (k, v) in entries.iter_mut() {
                            if k.as_text() == Some("msg") {
                                *v = ciborium::Value::Map(vec![(
                                    ciborium::Value::Text("type".into()),
                                    ciborium::Value::Text("unknown".into()),
                                )]);
                                break;
                            }
                        }
                    }
                    val.deserialized::<Self>()
                        .map_err(|e| WireError::Frame(e.to_string()))
                } else {
                    Err(WireError::Frame(first_err.to_string()))
                }
            }
        }
    }

    /// Parse one JSON text frame. Unknown message types become
    /// [`Msg::Unknown`] (whatever payload they carry); a malformed envelope
    /// or a malformed known message is an error.
    pub fn decode(text: &str) -> Result<Self, WireError> {
        let mut v: Value = serde_json::from_str(text).map_err(WireError::Json)?;
        let unknown = v
            .get("msg")
            .and_then(|m| m.get("type"))
            .and_then(|t| t.as_str())
            .map(|t| !Msg::is_known(t))
            .unwrap_or(false);
        if unknown {
            v["msg"] = serde_json::json!({ "type": "unknown" });
        }
        serde_json::from_value(v).map_err(WireError::Json)
    }
}

const FRAME_CBOR_RAW: u8 = 0x00;
const FRAME_CBOR_DEFLATE: u8 = 0x01;

fn check_cbor_finite(v: &ciborium::Value) -> Result<(), WireError> {
    match v {
        ciborium::Value::Float(f) if !f.is_finite() => {
            Err(WireError::Frame("non-finite float in CBOR frame".into()))
        }
        ciborium::Value::Array(items) => {
            for item in items {
                check_cbor_finite(item)?;
            }
            Ok(())
        }
        ciborium::Value::Map(entries) => {
            for (k, val) in entries {
                check_cbor_finite(k)?;
                check_cbor_finite(val)?;
            }
            Ok(())
        }
        ciborium::Value::Tag(_, inner) => check_cbor_finite(inner),
        _ => Ok(()),
    }
}

fn cbor_map_get<'a>(v: &'a ciborium::Value, key: &str) -> Option<&'a ciborium::Value> {
    let ciborium::Value::Map(entries) = v else {
        return None;
    };
    entries
        .iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

/// `Hello.extra` key: `[saved_queues_hash, settings_hash, stash_hash, scrobbles_hash]`
/// so the room omits matching sections from `Welcome`.
pub const HELLO_HASHES_KEY: &str = "sh";
/// `Hello.extra` / `Welcome.extra` key: desired / accepted keepalive cadence (ms).
pub const HELLO_CADENCE_KEY: &str = "cm";
/// `Welcome.extra` key: bitmask of `UC_*` flags for sections omitted as unchanged.
pub const WELCOME_UNCHANGED_KEY: &str = "uc";

pub const UC_DOCUMENT: u64 = 1 << 0;
pub const UC_SAVED_QUEUES: u64 = 1 << 1;
pub const UC_SETTINGS: u64 = 1 << 2;
pub const UC_STASH: u64 = 1 << 3;
pub const UC_SCROBBLES: u64 = 1 << 4;

fn fnv_write(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

fn fnv_u64(h: &mut u64, v: u64) {
    fnv_write(h, &v.to_le_bytes());
}

fn fnv_f64(h: &mut u64, v: f64) {
    // Normalize -0.0 and NaN deterministically.
    let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
    fnv_u64(h, bits);
}

fn fnv_str(h: &mut u64, s: &str) {
    fnv_u64(h, s.len() as u64);
    fnv_write(h, s.as_bytes());
}

struct FnvWriter(u64);

impl FnvWriter {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl std::io::Write for FnvWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        fnv_write(&mut self.0, buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Deterministic fingerprint of a `SessionDocument`'s synced state (every
/// field except `transport`, which `Welcome` always carries).
pub fn hash_session_doc(doc: &SessionDocument) -> u64 {
    let mut w = FnvWriter::new();
    let _ = ciborium::into_writer(
        &(
            doc.schema_version,
            &doc.session_id,
            &doc.scope,
            doc.revision,
            &doc.context,
            &doc.history,
            &doc.current,
            &doc.upcoming,
            doc.shuffle,
            doc.repeat,
            doc.autoplay,
            &doc.saved_queues,
            &doc.saved_queue_deletions,
        ),
        &mut w,
    );
    fnv_u64(&mut w.0, doc.extra.len() as u64);
    if !doc.extra.is_empty() {
        let mut keys: Vec<&str> = doc.extra.keys().map(String::as_str).collect();
        keys.sort_unstable();
        for k in keys {
            fnv_str(&mut w.0, k);
            fnv_str(&mut w.0, &doc.extra[k]);
        }
    }
    w.0
}

/// Deterministic order-independent fingerprint of a saved-queue LWW set.
pub fn hash_saved_queues(queues: &[SavedQueue], deletions: &SavedQueueDeletions) -> u64 {
    let mut items: Vec<(&str, u64)> = queues
        .iter()
        .map(|q| {
            let mut w = FnvWriter::new();
            let _ = ciborium::into_writer(q, &mut w);
            (q.id.as_str(), w.0)
        })
        .collect();
    items.sort_unstable_by_key(|(id, _)| *id);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv_u64(&mut h, items.len() as u64);
    for (_, ih) in items {
        fnv_u64(&mut h, ih);
    }
    fnv_f64(&mut h, deletions.cleared_at);
    let mut tombs: Vec<(&str, f64)> = deletions
        .tombstones
        .iter()
        .map(|t| (t.identity.as_str(), t.deleted_at))
        .collect();
    tombs.sort_unstable_by_key(|(k, _)| *k);
    fnv_u64(&mut h, tombs.len() as u64);
    for (k, v) in tombs {
        fnv_str(&mut h, k);
        fnv_f64(&mut h, v);
    }
    h
}

/// Deterministic order-independent fingerprint of synced settings.
pub fn hash_settings(settings: &[Setting]) -> u64 {
    let mut items: Vec<&Setting> = settings.iter().collect();
    items.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv_u64(&mut h, items.len() as u64);
    for s in items {
        fnv_str(&mut h, &s.key);
        fnv_str(&mut h, &s.value);
        fnv_f64(&mut h, s.updated_at);
    }
    h
}

/// Deterministic order-independent fingerprint of a stash LWW set.
pub fn hash_stash(entries: &[StashEntry]) -> u64 {
    let mut items: Vec<&StashEntry> = entries.iter().collect();
    items.sort_unstable_by(|a, b| a.entry_id.cmp(&b.entry_id));
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv_u64(&mut h, items.len() as u64);
    for e in items {
        fnv_str(&mut h, &e.entry_id);
        fnv_str(&mut h, &e.track.source);
        fnv_str(&mut h, &e.track.id);
        fnv_f64(&mut h, e.sort_key);
        fnv_f64(&mut h, e.updated_at);
        fnv_u64(&mut h, u64::from(e.removed));
    }
    h
}

/// Deterministic order-independent fingerprint of known scrobbles `(track, started_at, device)`.
pub fn hash_scrobbles<'a>(
    records: impl IntoIterator<Item = (&'a TrackRef, EpochMs, &'a str)>,
) -> u64 {
    let mut hashes: Vec<u64> = records
        .into_iter()
        .map(|(track, started_at, dev)| {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            fnv_str(&mut h, &track.source);
            fnv_str(&mut h, &track.id);
            fnv_u64(&mut h, started_at.round() as u64);
            fnv_str(&mut h, dev);
            h
        })
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv_u64(&mut h, hashes.len() as u64);
    for x in hashes {
        fnv_u64(&mut h, x);
    }
    h
}

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("wire json: {0}")]
    Json(#[source] serde_json::Error),
    #[error("wire frame: {0}")]
    Frame(String),
    #[error("protocol {offered_min}..={offered_max} not compatible with {ours_min}..={ours_max}")]
    Incompatible {
        offered_min: u32,
        offered_max: u32,
        ours_min: u32,
        ours_max: u32,
    },
}

/// Pick the highest protocol both ranges contain, refusing anything below the
/// hard floor on either side.
pub fn negotiate(their_min: u32, their_max: u32) -> Result<u32, WireError> {
    let ours_min = PROTOCOL_MIN;
    let ours_max = PROTOCOL;
    let low = their_min.max(ours_min);
    let high = their_max.min(ours_max);
    if their_max < PROTOCOL_MIN || low > high {
        return Err(WireError::Incompatible {
            offered_min: their_min,
            offered_max: their_max,
            ours_min,
            ours_max,
        });
    }
    Ok(high)
}

// ---------------------------------------------------------------------------
// Handshake payloads
// ---------------------------------------------------------------------------

/// A Navidrome login's key (`url|user`, normalised): what its account id
/// ([`account_id_for_scope`]) is derived from on every device.
pub fn scope_key(server_url: &str, username: &str) -> String {
    format!("{}|{username}", server_key(server_url))
}

/// The account id (`api::AccountId`) of a session scope: deterministic on
/// every device, so a coordinator can tell which source a scope's track
/// references belong to.
pub fn account_id_for_scope(scope: &str) -> String {
    use md5::{Digest, Md5};
    let d = Md5::digest(scope.as_bytes());
    hex::encode(&d[..8])
}

/// A Navidrome server's URL normalised the way [`scope_key`] does it: what
/// the coordinator's analysis store keys records on. Surrounding blanks and
/// trailing slashes go and the scheme and host are lowercased; the path keeps
/// its case (a reverse proxy may tell `/Music` from `/music`).
pub fn server_key(server_url: &str) -> String {
    let url = server_url.trim().trim_end_matches('/');
    // The authority ends at the first `/`, `?` or `#` after `scheme://`.
    let authority_start = url.find("://").map_or(0, |i| i + 3);
    let authority_end = url[authority_start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| authority_start + i);
    let (head, path) = url.split_at(authority_end);
    format!("{}{path}", head.to_ascii_lowercase())
}

/// A Subsonic login for the hosted coordinator's `ping` check
/// ([`crate::connect::auth::mint_credential`]): the token for one fresh
/// salt, never the password. Anyone who reads it can replay it against the
/// server, so it is only ever sent to the coordinator over `wss://` (or
/// `ws://` to loopback, [`crate::connect::auth::credential_url_ok`]), never
/// on the LAN.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    pub username: String,
    /// `md5(password + salt)`, hex.
    pub token: String,
    pub salt: String,
}

/// Never prints the token or salt: this type travels inside `Msg`, which
/// gets logged.
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("username", &self.username)
            .field("token", &"<redacted>")
            .field("salt", &"<redacted>")
            .finish()
    }
}

impl Credential {
    /// Query parameters for a Subsonic `ping` (`f=json` included).
    pub fn ping_params(&self, client: &str) -> Vec<(String, String)> {
        vec![
            ("u".into(), self.username.clone()),
            ("t".into(), self.token.clone()),
            ("s".into(), self.salt.clone()),
            ("c".into(), client.into()),
            ("v".into(), "1.16.1".into()),
            ("f".into(), "json".into()),
        ]
    }
}

/// Most track ids one [`Msg::AnalysisFetch`] may name; the coordinator drops
/// the rest.
pub const ANALYSIS_FETCH_MAX: usize = 64;
/// Most records one [`Msg::AnalysisUpload`] (or [`Msg::AnalysisRecords`])
/// carries; the coordinator drops the rest of an upload.
pub const ANALYSIS_BATCH_MAX: usize = 16;

/// Where an analysis record is valid, independent of accounts: the
/// provider instance (`navidrome:<server>`, `ytm`) and a fingerprint of the
/// audio within it (for Navidrome the track id, file size and suffix). The
/// coordinator's store is keyed by it, so every account using the same
/// server shares records.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisKey {
    pub provider: String,
    pub fingerprint: String,
}

/// The longest provider or fingerprint the coordinator keeps.
pub const ANALYSIS_KEY_MAX: usize = 512;

impl AnalysisKey {
    /// A Navidrome track's key: the server (normalised URL) and the file.
    pub fn navidrome(
        server_url: &str,
        track_id: &str,
        size_bytes: Option<f64>,
        suffix: Option<&str>,
    ) -> AnalysisKey {
        AnalysisKey {
            provider: format!("navidrome:{}", server_key(server_url)),
            fingerprint: format!(
                "{track_id}|{}|{}",
                size_bytes.map(|s| format!("{s:.0}")).unwrap_or_default(),
                suffix.unwrap_or_default().to_ascii_lowercase()
            ),
        }
    }

    /// A YouTube Music video's key: one provider for every account (video
    /// ids are global) and the format (itag) the audio was analysed from.
    pub fn ytm(video_id: &str, itag: u32) -> AnalysisKey {
        AnalysisKey {
            provider: "ytm".into(),
            fingerprint: format!("{video_id}|{itag}"),
        }
    }

    pub fn valid(&self) -> bool {
        !self.provider.is_empty()
            && !self.fingerprint.is_empty()
            && self.provider.len() <= ANALYSIS_KEY_MAX
            && self.fingerprint.len() <= ANALYSIS_KEY_MAX
    }
}

/// A track the client wants a record for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisWant {
    pub track_id: TrackRef,
    pub key: AnalysisKey,
}

/// One track's analysis record on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisEntry {
    pub track_id: TrackRef,
    pub key: AnalysisKey,
    pub record: AnalysisRecord,
}

/// The replica a room holds. See `docs/design.md`, "Resume and recovery".
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplicaState {
    pub document: SessionDocument,
    /// LWW set keyed on context identity.
    #[serde(default)]
    pub saved_queues: Vec<SavedQueue>,
    /// What was deleted from the saved queues; see [`merge_saved_sets`].
    #[serde(default)]
    pub saved_queue_deletions: SavedQueueDeletions,
    /// LWW set keyed on setting key (account-synced keys only).
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// The account's song stash: LWW set keyed on entry id, tombstones included
    /// (`crate::stash`).
    #[serde(default)]
    pub stash: Vec<StashEntry>,
    /// Per-device last seen.
    #[serde(default)]
    pub devices: Vec<DeviceLease>,
    pub transport_lease: TransportLease,
    /// `(position, takenAt, isPlaying)` as last received, with who sent it.
    pub last_stamp: Option<LastStamp>,
    /// Short dedupe log of submitted scrobbles.
    #[serde(default)]
    pub scrobbles: Vec<ScrobbleRecord>,
    /// Shared listening history: plays every device reported, so a play on
    /// one shows in the others' history and stats. Never sent in `Welcome`
    /// (a joiner asks for what it lacks with `PlaysRequest`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play_log: Vec<PlayRecord>,
    /// Identity of this room's play log, so a device keeps one catch-up
    /// mark per log and a reset (a new id) starts it over. Empty until the
    /// first play arrives.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub play_log_id: String,
    /// Last `seq` handed out in `play_log`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub play_seq: u32,
    pub updated_at: EpochMs,
    #[typeshare(skip)]
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: Extra,
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLease {
    pub device: DeviceInfo,
    pub last_seen: EpochMs,
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastStamp {
    pub device_id: DeviceId,
    pub device_name: String,
    pub key: Option<QueueKey>,
    pub position: PositionStamp,
    pub played_ms: Ms,
    /// When the current play of `key` started (session clock), for scrobble identity.
    pub started_at: EpochMs,
    pub scrobbled: bool,
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScrobbleRecord {
    pub track_id: TrackRef,
    pub started_at: EpochMs,
    pub device_id: DeviceId,
    pub recorded_at: EpochMs,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One play in the shared listening history. Its identity is
/// `(trackId, playedAt)`: the track (with its source, the account id every
/// device of the identity derives alike) and the play's start, which every
/// device that held it shares (the same pair the scrobble dedupe log and the
/// server use).
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayRecord {
    pub track_id: TrackRef,
    /// Epoch ms the play started.
    pub played_at: EpochMs,
    /// How much of it was heard.
    #[serde(default)]
    pub played_ms: Ms,
    /// The device that recorded it.
    pub device_id: DeviceId,
    /// Position in the room's log, assigned by the room (0 on the way in).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: u32,
}

impl PlayRecord {
    pub fn same_play(&self, other: &PlayRecord) -> bool {
        self.track_id == other.track_id && self.played_at == other.played_at
    }
}

/// How far a device has read one room's play log.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlayLogMark {
    pub log_id: String,
    pub seq: u32,
}

#[typeshare]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RefuseReason {
    ProtocolTooOld,
    ProtocolTooNew,
    Unauthorised,
    ScopeMismatch,
    Full,
    ShuttingDown,
    Duplicate,
    /// The account's server said the login (a Navidrome username and
    /// password) is wrong: it isn't sent again until it changes.
    LoginRejected,
}

#[typeshare]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RejectReason {
    /// `baseRevision` did not match the room's revision.
    Stale,
    /// The reducer could not apply the op to the current document.
    Unapplicable,
    /// The op carried a stale transport epoch.
    Fenced,
}

/// Remote control forwarded to whoever owns transport.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "type", content = "data")]
pub enum TransportCommand {
    Play,
    Pause,
    TogglePlay,
    Stop,
    SeekTo {
        position_ms: Ms,
    },
    SeekBy {
        delta_ms: i32,
    },
    /// Set the owner's volume. `muted` is absent from older peers (set the
    /// level, which also unmutes); a mute toggle sends the level it knows.
    SetVolume {
        volume: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        muted: Option<bool>,
    },
}

// ---------------------------------------------------------------------------
// Session ops
// ---------------------------------------------------------------------------

/// One autoplay result as it travels in an op.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoplayOpItem {
    pub track_id: TrackRef,
    pub provider: AutoplayProvider,
    pub reason: String,
    pub score: Option<f64>,
}

/// A session-document mutation as it travels between devices. Mirrors
/// [`crate::session::QueueOp`] variant for variant (the adapter in
/// [`crate::connect::session_adapter`] is a mechanical match) plus
/// [`SessionOp::Replace`] for whole-document pushes. Everything a replica
/// needs to apply an op *deterministically* (queue keys, shuffle seeds) is
/// derived from the op id every replica sees, never from local randomness.
#[typeshare]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "type", content = "data")]
pub enum SessionOp {
    PlayContext {
        args: PlayContextArgs,
        /// The outgoing queue has played out (decided by the sender, which knows its position):
        /// it is dropped rather than saved, unless pinned. See `saved::drop_finished`.
        #[serde(default)]
        outgoing_finished: bool,
    },
    PlayTracks {
        track_ids: Vec<TrackRef>,
        start_index: u32,
        label: String,
        shuffle: bool,
        save_outgoing: bool,
        /// Where the chosen track starts. Absent on older peers, who start at 0.
        #[serde(default)]
        start_position_ms: Ms,
        /// The outgoing queue has played out (decided by the sender, which knows its position):
        /// it is dropped rather than saved, unless pinned. See `saved::drop_finished`.
        #[serde(default)]
        outgoing_finished: bool,
    },
    /// `queued`: into the "Next in queue" group (the sender's Queue section
    /// setting), decided by the sender so every replica agrees.
    PlayNext {
        track_ids: Vec<TrackRef>,
        keys: Vec<QueueKey>,
        queued: bool,
    },
    AddToQueue {
        track_ids: Vec<TrackRef>,
        keys: Vec<QueueKey>,
    },
    PlayLater {
        track_ids: Vec<TrackRef>,
        keys: Vec<QueueKey>,
    },
    /// After `after`, in or out of the group (see `Command::InsertTracks`).
    InsertTracks {
        track_ids: Vec<TrackRef>,
        keys: Vec<QueueKey>,
        after: QueueKey,
        in_group: bool,
    },
    JumpToQueueItem {
        key: QueueKey,
    },
    RemoveQueueItems {
        keys: Vec<QueueKey>,
    },
    MoveQueueItem {
        key: QueueKey,
        after: QueueKey,
        in_group: bool,
    },
    /// AutoMix's order: see `QueueOp::PromoteForMix`.
    PromoteForMix {
        key: QueueKey,
        after: QueueKey,
    },
    ClearQueue {
        /// The outgoing queue has played out (decided by the sender, which knows its position):
        /// it is dropped rather than saved, unless pinned. See `saved::drop_finished`.
        #[serde(default)]
        outgoing_finished: bool,
    },
    ClearQueueGroup,
    SetShuffle {
        enabled: bool,
    },
    Reshuffle,
    SetRepeat {
        mode: RepeatMode,
    },
    SetAutoplay {
        enabled: bool,
    },
    Next,
    Previous,
    /// Mark unplayable and advance; never scrobbles.
    SkipUnavailable {
        key: QueueKey,
    },
    AppendAutoplay {
        items: Vec<AutoplayOpItem>,
    },
    TrackEnded,
    RestoreSavedQueue {
        id: String,
        tracks: Option<Vec<TrackRef>>,
        /// The outgoing queue has played out (decided by the sender, which knows its position):
        /// it is dropped rather than saved, unless pinned. See `saved::drop_finished`.
        #[serde(default)]
        outgoing_finished: bool,
    },
    SetContextTracks {
        tracks: Vec<TrackRef>,
    },
    PinCurrentQueue {
        pinned: bool,
    },
    ClearSavedQueues,
    PinSavedQueue {
        id: String,
        pinned: bool,
    },
    DeleteSavedQueue {
        id: String,
    },
    RenameQueue {
        id: Option<String>,
        label: String,
    },
    TouchSavedQueue {
        id: String,
    },
    /// LWW merge of a saved-queue set (and its deletions) into the document's.
    MergeSavedQueues {
        remote: Vec<SavedQueue>,
        #[serde(default)]
        deletions: SavedQueueDeletions,
    },
    /// Whole-document replacement: undo snapshot restore, initial push into an
    /// empty room, a returning device's fast-forward. `revision`, `sessionId`
    /// and `scope` of the target are kept.
    Replace {
        document: SessionDocument,
        /// Where the restored current item starts if it differs from the one
        /// playing: an undo carries the outgoing track's position so the device
        /// that plays resumes there. 0 for every other replacement.
        #[serde(default)]
        start_position_ms: Ms,
    },
}

impl SessionOp {
    /// The wire op for a public command, or `None` when the command does not
    /// touch the session document.
    pub fn from_command(cmd: &Command) -> Option<SessionOp> {
        Some(match cmd {
            Command::PlayContext { args } => SessionOp::PlayContext {
                args: args.clone(),
                outgoing_finished: false,
            },
            Command::PlayTracks {
                tracks,
                start_index,
                label,
                shuffle,
                start_position_ms,
            } => SessionOp::PlayTracks {
                track_ids: tracks.clone(),
                start_index: *start_index,
                label: label.clone(),
                shuffle: *shuffle,
                save_outgoing: true,
                start_position_ms: *start_position_ms,
                outgoing_finished: false,
            },
            Command::PlayNext { tracks, keys } => SessionOp::PlayNext {
                track_ids: tracks.clone(),
                keys: keys.clone(),
                queued: true,
            },
            Command::AddToQueue { tracks, keys } => SessionOp::AddToQueue {
                track_ids: tracks.clone(),
                keys: keys.clone(),
            },
            Command::PlayLater { tracks, keys } => SessionOp::PlayLater {
                track_ids: tracks.clone(),
                keys: keys.clone(),
            },
            Command::InsertTracks {
                tracks,
                keys,
                after,
                in_group,
            } => SessionOp::InsertTracks {
                track_ids: tracks.clone(),
                keys: keys.clone(),
                after: after.clone(),
                in_group: *in_group,
            },
            Command::JumpToQueueItem { key } => SessionOp::JumpToQueueItem { key: key.clone() },
            Command::RemoveQueueItems { keys } => {
                SessionOp::RemoveQueueItems { keys: keys.clone() }
            }
            Command::MoveQueueItem {
                key,
                after,
                in_group,
            } => SessionOp::MoveQueueItem {
                key: key.clone(),
                after: after.clone(),
                in_group: *in_group,
            },
            Command::ClearQueue => SessionOp::ClearQueue {
                outgoing_finished: false,
            },
            Command::ClearQueueGroup => SessionOp::ClearQueueGroup,
            Command::SetShuffle { enabled } => SessionOp::SetShuffle { enabled: *enabled },
            Command::SetRepeat { mode } => SessionOp::SetRepeat { mode: *mode },
            Command::SetAutoplay { enabled } => SessionOp::SetAutoplay { enabled: *enabled },
            Command::Next => SessionOp::Next,
            Command::Previous | Command::PreviousTrack => SessionOp::Previous,
            Command::SkipUnavailable { key } => SessionOp::SkipUnavailable { key: key.clone() },
            Command::RestoreSavedQueue { id } => SessionOp::RestoreSavedQueue {
                id: id.clone(),
                tracks: None,
                outgoing_finished: false,
            },
            Command::PinSavedQueue { id, pinned } => SessionOp::PinSavedQueue {
                id: id.clone(),
                pinned: *pinned,
            },
            Command::DeleteSavedQueue { id } => SessionOp::DeleteSavedQueue { id: id.clone() },
            Command::PinCurrentQueue { pinned } => SessionOp::PinCurrentQueue { pinned: *pinned },
            Command::ClearSavedQueues => SessionOp::ClearSavedQueues,
            Command::RenameQueue {
                saved_queue_id,
                label,
            } => SessionOp::RenameQueue {
                id: saved_queue_id.clone(),
                label: label.clone(),
            },
            _ => return None,
        })
    }

    /// The op with its track lists cut to what the reducer would keep of
    /// them (see `session::MAX_QUEUE_LEN`), so a huge selection or context
    /// can't make a frame over the transport's limit. Lists that start
    /// playback are windowed around the chosen track; queued lists keep
    /// their first `MAX_QUEUE_LEN`. `doc` is the document the op applies to.
    pub fn within_caps(self, doc: &SessionDocument) -> SessionOp {
        use crate::session::{window_around, window_tracks, MAX_QUEUE_LEN};
        fn cut<T>(mut v: Vec<T>) -> Vec<T> {
            v.truncate(MAX_QUEUE_LEN);
            v
        }
        match self {
            SessionOp::PlayContext {
                mut args,
                outgoing_finished,
            } => {
                let len = args.context.tracks.len();
                let window = window_tracks(len, args.start_index.unwrap_or(0) as usize);
                if window.len() < len {
                    args.context.tracks.truncate(window.end);
                    args.context.tracks.drain(..window.start);
                    args.start_index = args
                        .start_index
                        .map(|s| (s as usize).saturating_sub(window.start) as u32);
                }
                SessionOp::PlayContext {
                    args,
                    outgoing_finished,
                }
            }
            SessionOp::PlayTracks {
                mut track_ids,
                start_index,
                label,
                shuffle,
                save_outgoing,
                start_position_ms,
                outgoing_finished,
            } => {
                let len = track_ids.len();
                let window = window_tracks(len, start_index as usize);
                let mut start_index = start_index;
                if window.len() < len {
                    track_ids.truncate(window.end);
                    track_ids.drain(..window.start);
                    start_index = (start_index as usize).saturating_sub(window.start) as u32;
                }
                SessionOp::PlayTracks {
                    track_ids,
                    start_index,
                    label,
                    shuffle,
                    save_outgoing,
                    start_position_ms,
                    outgoing_finished,
                }
            }
            SessionOp::PlayNext {
                track_ids,
                keys,
                queued,
            } => SessionOp::PlayNext {
                track_ids: cut(track_ids),
                keys: cut(keys),
                queued,
            },
            SessionOp::AddToQueue { track_ids, keys } => SessionOp::AddToQueue {
                track_ids: cut(track_ids),
                keys: cut(keys),
            },
            SessionOp::PlayLater { track_ids, keys } => SessionOp::PlayLater {
                track_ids: cut(track_ids),
                keys: cut(keys),
            },
            SessionOp::InsertTracks {
                track_ids,
                keys,
                after,
                in_group,
            } => SessionOp::InsertTracks {
                track_ids: cut(track_ids),
                keys: cut(keys),
                after,
                in_group,
            },
            SessionOp::SetContextTracks { mut tracks } => {
                window_around(&mut tracks, doc.current.as_ref());
                SessionOp::SetContextTracks { tracks }
            }
            SessionOp::RestoreSavedQueue {
                id,
                tracks: Some(mut tracks),
                outgoing_finished,
            } => {
                let current = doc
                    .saved_queues
                    .iter()
                    .find(|q| q.id == id)
                    .and_then(|q| q.current.as_ref());
                window_around(&mut tracks, current);
                SessionOp::RestoreSavedQueue {
                    id,
                    tracks: Some(tracks),
                    outgoing_finished,
                }
            }
            op => op,
        }
    }

    /// Whether the op replaces the whole queue (and so saves the outgoing one).
    pub fn replaces_context(&self) -> bool {
        matches!(
            self,
            SessionOp::PlayContext { .. }
                | SessionOp::PlayTracks { .. }
                | SessionOp::RestoreSavedQueue { .. }
                | SessionOp::ClearQueue { .. }
        )
    }

    /// Mark the outgoing queue of a replacing op as played out. No-op for other ops.
    pub fn set_outgoing_finished(&mut self, finished: bool) {
        match self {
            SessionOp::PlayContext {
                outgoing_finished, ..
            }
            | SessionOp::PlayTracks {
                outgoing_finished, ..
            }
            | SessionOp::RestoreSavedQueue {
                outgoing_finished, ..
            }
            | SessionOp::ClearQueue { outgoing_finished } => *outgoing_finished = finished,
            _ => {}
        }
    }

    /// True for ops that change what is playing (track change) rather than
    /// only the queue around it. Used for the replica write cadence.
    pub fn changes_current(&self) -> bool {
        matches!(
            self,
            SessionOp::PlayContext { .. }
                | SessionOp::PlayTracks { .. }
                | SessionOp::Next
                | SessionOp::Previous
                | SessionOp::JumpToQueueItem { .. }
                | SessionOp::ClearQueue { .. }
                | SessionOp::SkipUnavailable { .. }
                | SessionOp::TrackEnded
                | SessionOp::RestoreSavedQueue { .. }
                | SessionOp::Replace { .. }
        )
    }

    /// Edits addressed by queue key whose intent survives someone else's op
    /// committing first, and which are harmless if the room also took the
    /// original: they are replayed after a conflict instead of dropped, so a
    /// reorder on one device is not lost to a skip on another. (AutoMix's
    /// `PromoteForMix` isn't: the owner decides again on the new document.)
    pub fn replays_after_conflict(&self) -> bool {
        matches!(
            self,
            SessionOp::MoveQueueItem { .. } | SessionOp::RemoveQueueItems { .. }
        )
    }

    /// Where a `PlayTracks` or an undo's `Replace` should start. Other ops
    /// start at the beginning.
    pub fn start_position_ms(&self) -> Ms {
        match self {
            SessionOp::PlayTracks {
                start_position_ms, ..
            }
            | SessionOp::Replace {
                start_position_ms, ..
            } => *start_position_ms,
            _ => 0,
        }
    }

    /// What the op is and the queue keys it names, for a log line (never the
    /// track lists a queue replacement carries).
    pub fn summary(&self) -> String {
        match self {
            SessionOp::MoveQueueItem {
                key,
                after,
                in_group,
            } => {
                let place = if *in_group { "in group" } else { "" };
                format!("moveQueueItem {key} after {after} {place}")
                    .trim_end()
                    .to_string()
            }
            SessionOp::RemoveQueueItems { keys } => format!("removeQueueItems {}", keys.join(" ")),
            SessionOp::JumpToQueueItem { key } => format!("jumpToQueueItem {key}"),
            SessionOp::SkipUnavailable { key } => format!("skipUnavailable {key}"),
            SessionOp::PromoteForMix { key, after } => format!("promoteForMix {key} after {after}"),
            SessionOp::PlayNext {
                track_ids, keys, ..
            } => {
                format!("playNext ({} tracks)", track_ids.len() + keys.len())
            }
            SessionOp::AddToQueue {
                track_ids, keys, ..
            } => {
                format!("addToQueue ({} tracks)", track_ids.len() + keys.len())
            }
            SessionOp::PlayLater {
                track_ids, keys, ..
            } => {
                format!("playLater ({} tracks)", track_ids.len() + keys.len())
            }
            SessionOp::InsertTracks {
                track_ids,
                keys,
                after,
                in_group,
                ..
            } => {
                let place = if *in_group { " in group" } else { "" };
                format!(
                    "insertTracks ({} tracks) after {after}{place}",
                    track_ids.len() + keys.len()
                )
            }
            other => serde_json::to_value(other)
                .ok()
                .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
                .unwrap_or_else(|| "op".into()),
        }
    }

    /// Ops only the transport owner issues (they follow playback itself).
    pub fn is_owner_op(&self) -> bool {
        matches!(
            self,
            SessionOp::TrackEnded
                | SessionOp::SkipUnavailable { .. }
                | SessionOp::PromoteForMix { .. }
        )
    }
}

/// One playlist in a [`Msg::LibraryEdited`]: its row and order as the
/// sender's mirror holds them now. `playlist: None` means it was deleted;
/// `trackIds: None` means only its details changed (a rename), so the
/// receiver keeps its own order. `playlist.serverId` is the sender's and is
/// replaced by the receiver's own.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistEdit {
    pub playlist_id: PlaylistId,
    #[serde(default)]
    pub playlist: Option<Playlist>,
    #[serde(default)]
    pub track_ids: Option<Vec<TrackId>>,
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Everything that crosses the wire. Struct variants keep the JSON readable.
/// Leave to create reports on the hosted coordinator (`POST /reports`,
/// `docs/reports.md`), good until `expires_in_ms` after it was sent.
#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportGrant {
    pub token: String,
    pub expires_in_ms: u64,
}

#[typeshare]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "type", content = "data")]
pub enum Msg {
    // -- handshake ------------------------------------------------------
    /// Either direction. "Prove you know this room's key": answer with
    /// [`Msg::Proof`] over this nonce. The joiner sends one first (before
    /// anything else); the room answers with its own proof and its own
    /// challenge. See [`crate::connect::auth`].
    Challenge {
        /// 32 random bytes, hex.
        nonce: String,
        /// The room the joiner wants (the first challenge to the
        /// coordinator only; a LAN joiner leaves it out, as the frame is in
        /// clear and the scope names the account).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
        /// A LAN joiner's ephemeral X25519 key (hex): the room answers with
        /// its own in its proof, and frames after the handshake are sealed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eph: Option<String>,
    },
    /// Either direction. `mac` is [`crate::connect::auth::prove`] over the
    /// other side's nonce (role, scope, nonce, the prover's device id) with
    /// the room's key. A joiner without the hosted coordinator's join key
    /// sends `credential` instead (the coordinator only).
    Proof {
        device_id: DeviceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mac: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential: Option<Credential>,
        /// A LAN room's ephemeral X25519 key (hex), answering the joiner's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eph: Option<String>,
    },
    /// Either direction on the LAN, after the handshake: the next frame,
    /// sealed with the channel key ([`crate::connect::channel`]).
    Sealed {
        seq: u64,
        /// 12 bytes, hex.
        nonce: String,
        /// Ciphertext and tag, base64.
        ct: String,
    },
    /// → room. First message after the mutual proof.
    Hello {
        device: DeviceInfo,
        protocol_min: u32,
        protocol_max: u32,
        /// The room's scope (the account, [`crate::connect::auth`]).
        scope: String,
        session_id: Option<SessionId>,
        session_revision: u32,
        /// The transport epoch this device last held, to reclaim inside the window.
        held_epoch: Option<u32>,
        #[typeshare(skip)]
        #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
        extra: Extra,
    },
    /// → client. Admitted.
    Welcome {
        session_clock_ms: EpochMs,
        accepted_protocol: u32,
        /// `None` when the room has nothing yet: the joiner pushes its document.
        replica: Option<ReplicaState>,
        /// Currently connected devices, excluding the joiner.
        members: Vec<DeviceInfo>,
        /// The hosted coordinator keeps AutoMix analysis records for this
        /// server: [`Msg::AnalysisFetch`] and [`Msg::AnalysisUpload`] are
        /// worth sending. Never set by a LAN room.
        #[serde(default)]
        analysis_store: bool,
        #[typeshare(skip)]
        #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
        extra: Extra,
    },
    /// → client. Not admitted; the room closes the connection afterwards.
    Refuse {
        reason: RefuseReason,
        message: String,
    },
    /// Either direction. Sent before closing on purpose.
    Bye {
        reason: String,
    },

    // -- session ops ----------------------------------------------------
    /// → room. Targets `baseRevision`; `epoch` is set for ops the transport owner issues
    /// (auto-advance) so a fenced device cannot push them. `at` (session clock) and
    /// `positionMs` are the originator's, and every replica applies the op with
    /// them so time-derived fields come out identical everywhere.
    Op {
        base_revision: u32,
        op: SessionOp,
        device_id: DeviceId,
        op_id: String,
        epoch: Option<u32>,
        #[serde(default)]
        at: EpochMs,
        #[serde(default)]
        position_ms: Ms,
    },
    /// → client (the originator).
    OpAck {
        op_id: String,
        revision: u32,
    },
    /// → client (the originator). Carries the current document for rollback.
    OpReject {
        op_id: String,
        current_revision: u32,
        reason: RejectReason,
        document: SessionDocument,
    },
    /// → client (everyone but the originator). An op the room accepted.
    OpCommitted {
        op: SessionOp,
        revision: u32,
        device_id: DeviceId,
        op_id: String,
        #[serde(default)]
        at: EpochMs,
        #[serde(default)]
        position_ms: Ms,
    },
    /// → client. Full document (join, resync).
    Document {
        document: SessionDocument,
    },
    /// → room. Ask for a full document.
    SyncRequest,

    // -- transport ------------------------------------------------------
    /// → room, relayed → client. Only on change, never on a timer.
    TransportStamp {
        device_id: DeviceId,
        key: Option<QueueKey>,
        position: PositionStamp,
        played_ms: Ms,
        started_at: EpochMs,
        scrobbled: bool,
        epoch: u32,
        /// The owner's volume, so the other devices' volume controls can
        /// show it. Absent from older peers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<DeviceVolume>,
        /// The remote renderer (a Cast device) the owner plays through.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renderer: Option<String>,
    },
    /// → room, relayed to the owner: a non-owner's remote control.
    TransportRequest {
        command: TransportCommand,
        from: DeviceId,
    },
    /// → room, relayed to the transport owner: prime the first seconds of
    /// this track into your stream cache (the album primer; the owner
    /// decides with its own network and battery state). Peers that do not
    /// know it ignore it.
    PrimeRequest {
        track_id: TrackRef,
        from: DeviceId,
    },
    /// → room. Every keepalive period (5 s unless a slower [`Msg::Cadence`]
    /// was accepted) while owning transport. `sentAt` (sender's clock) is
    /// echoed back as `ackOf` so the owner knows exactly which heartbeat was
    /// answered.
    LeaseHeartbeat {
        epoch: u32,
        #[serde(default)]
        sent_at: EpochMs,
    },
    /// → room. `epochExpected` is the epoch a reconnecting device believes it holds.
    /// `takeover` is a deliberate pick from the picker and always wins.
    LeaseClaim {
        epoch_expected: Option<u32>,
        takeover: bool,
        #[serde(default)]
        sent_at: EpochMs,
    },
    /// → room. Owner gives transport up.
    LeaseRelease {
        epoch: u32,
    },
    /// → client (broadcast on every change, and to the owner on renewal).
    /// `ackOf` echoes the `sentAt` of the heartbeat/claim this answers.
    LeaseGranted {
        lease: TransportLease,
        #[serde(default)]
        ack_of: Option<EpochMs>,
    },
    /// → client. A stamp, heartbeat or op carried a stale epoch.
    LeaseFenced {
        current_epoch: u32,
        lease: TransportLease,
    },

    // -- presence and clock ---------------------------------------------
    /// → client. Presence means connected; sleeping devices are absent.
    Presence {
        devices: Vec<DeviceInfo>,
    },
    /// → room. Combined lease renewal + clock ping (replaces sending separate
    /// `LeaseHeartbeat` and `ClockPing` frames while owning transport).
    Heartbeat {
        epoch: u32,
        t0: EpochMs,
    },
    /// → client. Answers [`Msg::Heartbeat`] with the renewed lease and room clock.
    HeartbeatAck {
        lease: TransportLease,
        t0: EpochMs,
        t1: EpochMs,
    },
    /// → room.
    ClockPing {
        t0: EpochMs,
    },
    /// → client. `t1` receive time, `t2` send time, both on the session clock.
    ClockPong {
        t0: EpochMs,
        t1: EpochMs,
        t2: EpochMs,
    },
    /// → room. This member's keepalive period from now on: it sends a clock
    /// ping (and, while owning transport, a lease heartbeat) at least this
    /// often. The room clamps it ([`crate::connect::lease::clamp_cadence`]),
    /// scales the member's timeout and lease window by it and answers with
    /// [`Msg::CadenceAck`]. A member only slows down once acknowledged, so a
    /// room that doesn't know the message keeps it at the normal 5 s.
    Cadence {
        interval_ms: f64,
    },
    /// → client. The cadence the room now holds the member to (the clamped
    /// [`Msg::Cadence`]).
    CadenceAck {
        interval_ms: f64,
    },

    // -- handoff --------------------------------------------------------
    /// → room, relayed. The source opened its picker.
    HandoffPickerOpen {
        from: DeviceId,
    },
    HandoffPickerClose {
        from: DeviceId,
    },
    /// → room, routed to `target`. Pre-buffer this item at this position; the
    /// target resolves its own stream URL.
    HandoffPrepare {
        from: DeviceId,
        target: DeviceId,
        key: QueueKey,
        track_id: TrackRef,
        position_ms: Ms,
    },
    /// → room, routed to `from`. Target reports readiness.
    HandoffReady {
        from: DeviceId,
        target: DeviceId,
        key: QueueKey,
        ready: bool,
    },
    /// → room (source), then routed to `target` with `lease` filled in by the
    /// room after it transferred ownership.
    HandoffTakeover {
        from: DeviceId,
        target: DeviceId,
        key: QueueKey,
        track_id: TrackRef,
        position_ms: Ms,
        played_ms: Ms,
        started_at: EpochMs,
        scrobbled: bool,
        epoch: u32,
        lease: Option<TransportLease>,
    },
    /// → room, relayed to the transport owner: a non-owner picked `target`
    /// (itself, to pull playback here, or a third device). The owner hands
    /// off as if it had picked `target` from its own picker. Peers that do
    /// not know it ignore it.
    HandoffRequest {
        target: DeviceId,
        from: DeviceId,
    },
    /// → room. Source finished releasing after a takeover.
    HandoffRelease {
        epoch: u32,
    },

    // -- scrobbling -----------------------------------------------------
    /// → room. Record a submitted scrobble in the dedupe log.
    ScrobbleSubmitted {
        track_id: TrackRef,
        started_at: EpochMs,
        device_id: DeviceId,
    },
    /// → room. Claim a pair before submitting; the room records it if new.
    ScrobbleDedupeQuery {
        query_id: String,
        track_id: TrackRef,
        started_at: EpochMs,
        device_id: DeviceId,
    },
    /// → client.
    ScrobbleDedupeAnswer {
        query_id: String,
        duplicate: bool,
    },

    // -- LWW sets -------------------------------------------------------
    /// Either direction. Merged LWW on `updatedAt` per context identity.
    SavedQueuesSync {
        queues: Vec<SavedQueue>,
        /// What was deleted from them; see [`merge_saved_sets`].
        #[serde(default)]
        deletions: SavedQueueDeletions,
    },
    /// Either direction. Merged LWW on `updatedAt` per key.
    SettingsSync {
        settings: Vec<Setting>,
    },
    /// Either direction. The song stash, merged LWW on `updatedAt` per entry id
    /// (`crate::stash::merge`). Older builds drop it.
    StashSync {
        entries: Vec<StashEntry>,
    },

    // -- undo -----------------------------------------------------------
    /// Either direction. A session-tier undo entry shared with the session,
    /// stamped with its originating device.
    UndoEntryShared {
        entry: UndoEntry,
        before_revision: u32,
        before: Option<SessionDocument>,
    },

    // -- library --------------------------------------------------------
    /// → room, relayed to everyone else. The sender changed ratings, loves
    /// or playlists (and queued the change for the server in its outbox):
    /// absolute values as its mirror holds them now, so receivers overwrite
    /// their mirror and tell their UIs. The server stays the source of
    /// truth; a device that misses this picks the change up on its next
    /// sync. The room fills in `deviceId` with the sender. Peers that do not
    /// know it ignore it.
    LibraryEdited {
        device_id: DeviceId,
        #[serde(default)]
        items: Vec<LibraryItemState>,
        #[serde(default)]
        playlists: Vec<PlaylistEdit>,
    },

    // -- listening history ----------------------------------------------
    /// → room. Plays the sender knows of (its own, and any it learnt from
    /// another room) that this room may not have. The room keeps the new
    /// ones, answers `PlaysPushed` and relays them to every member in a
    /// `PlaysLog`. Peers that do not know it ignore it, so the sender keeps
    /// the plays and offers them again next time.
    PlaysPush {
        batch: u32,
        plays: Vec<PlayRecord>,
    },
    /// → client. Everything in `PlaysPush { batch }` is in the log `logId`.
    PlaysPushed {
        batch: u32,
        log_id: String,
        /// Sequence number immediately before the plays added by this batch;
        /// the pusher only advances its mark to `last_seq` when its current
        /// mark already reaches `prev_seq` (no un-imported gap).
        #[serde(default, skip_serializing_if = "is_zero")]
        prev_seq: u32,
        /// Highest sequence number now in `log_id` after this push, so the
        /// pusher advances its mark without echoing `PlaysLog` back to itself.
        #[serde(default, skip_serializing_if = "is_zero")]
        last_seq: u32,
    },
    /// → room. Send the plays of this room's log the device has not read:
    /// those after the mark for its `logId`, or all of them.
    PlaysRequest {
        #[serde(default)]
        marks: Vec<PlayLogMark>,
    },
    /// → client. Every play of log `logId` with `after < seq <= max seq`
    /// that the log still holds (it forgets the oldest). Answers a
    /// `PlaysRequest` (in pages, in order) and relays new plays.
    PlaysLog {
        log_id: String,
        after: u32,
        plays: Vec<PlayRecord>,
    },

    // -- developer diagnostics -------------------------------------------
    /// → room. Developer diagnostics: collect a bundle from every other
    /// device in the room. The room answers for itself at once (a
    /// [`Msg::DiagnosticsReply`] from [`diagnostics::ROOM`] that names the
    /// devices it asked) and passes the request on to them with `from` set
    /// to the sender. A device answers only while its own developer mode is
    /// on. See [`crate::connect::diagnostics`]. Peers that do not know it
    /// ignore it.
    ///
    /// [`diagnostics::ROOM`]: crate::connect::diagnostics::ROOM
    DiagnosticsRequest {
        request_id: String,
        from: DeviceId,
    },
    /// → room, routed to `to`; or → client from the room (or the hosted
    /// coordinator) itself. One part of an answer: `text` is part `part` of
    /// `parts` (0-based), or `declined` says why there is none. The room
    /// fills in `from` and `fromName` for a device's answer.
    DiagnosticsReply {
        request_id: String,
        /// The answering device, or [`crate::connect::diagnostics::ROOM`] /
        /// [`crate::connect::diagnostics::COORDINATOR`].
        from: String,
        #[serde(default)]
        from_name: String,
        to: DeviceId,
        part: u32,
        parts: u32,
        #[serde(default)]
        text: String,
        #[serde(default)]
        declined: Option<String>,
        /// The room's own answer only: the devices it passed the request to.
        #[serde(default)]
        asked: Vec<DeviceInfo>,
        /// The hosted coordinator's answer only (part 0), and only to an
        /// account named with `--diagnostics-user` on a coordinator that
        /// keeps reports: leave to save reports there. The room strips it
        /// from everything it relays; a client takes it only from
        /// [`crate::connect::diagnostics::COORDINATOR`]. See `docs/reports.md`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_grant: Option<ReportGrant>,
    },

    // -- AutoMix analysis (hosted coordinator only) -----------------------
    /// → coordinator, only when its `Welcome` said `analysis_store`. Asks for
    /// the records it has for these tracks of the room's server (at most
    /// [`ANALYSIS_FETCH_MAX`]). Answered with one or more
    /// [`Msg::AnalysisRecords`] (the answer is split to keep frames small;
    /// one empty one when nothing was found).
    AnalysisFetch {
        wants: Vec<AnalysisWant>,
    },
    /// → client. The usable records the coordinator has among those asked
    /// for; tracks it has nothing for are left out.
    AnalysisRecords {
        records: Vec<AnalysisEntry>,
    },
    /// → coordinator, only when its `Welcome` said `analysis_store`. Records
    /// this device produced (at most [`ANALYSIS_BATCH_MAX`]). Each replaces
    /// the stored one only when preferred. No answer.
    AnalysisUpload {
        records: Vec<AnalysisEntry>,
    },

    /// Anything this build does not know. Ignored.
    #[serde(other)]
    Unknown,
}

impl Msg {
    /// Every tag this build understands (the `type` values [`Msg::name`] returns).
    pub const KNOWN: &'static [&'static str] = &[
        "challenge",
        "proof",
        "hello",
        "welcome",
        "refuse",
        "bye",
        "op",
        "opAck",
        "opReject",
        "opCommitted",
        "document",
        "syncRequest",
        "transportStamp",
        "transportRequest",
        "primeRequest",
        "leaseHeartbeat",
        "leaseClaim",
        "leaseRelease",
        "leaseGranted",
        "leaseFenced",
        "presence",
        "heartbeat",
        "heartbeatAck",
        "clockPing",
        "clockPong",
        "cadence",
        "cadenceAck",
        "handoffPickerOpen",
        "handoffPickerClose",
        "handoffPrepare",
        "handoffReady",
        "handoffTakeover",
        "handoffRequest",
        "handoffRelease",
        "scrobbleSubmitted",
        "scrobbleDedupeQuery",
        "scrobbleDedupeAnswer",
        "savedQueuesSync",
        "settingsSync",
        "stashSync",
        "undoEntryShared",
        "libraryEdited",
        "playsPush",
        "playsPushed",
        "playsRequest",
        "playsLog",
        "diagnosticsRequest",
        "diagnosticsReply",
        "analysisFetch",
        "analysisRecords",
        "analysisUpload",
        "unknown",
    ];

    pub fn is_known(tag: &str) -> bool {
        Self::KNOWN.contains(&tag)
    }

    /// Short name for logs.
    pub fn name(&self) -> &'static str {
        match self {
            Msg::Challenge { .. } => "challenge",
            Msg::Proof { .. } => "proof",
            Msg::Sealed { .. } => "sealed",
            Msg::Hello { .. } => "hello",
            Msg::Welcome { .. } => "welcome",
            Msg::Refuse { .. } => "refuse",
            Msg::Bye { .. } => "bye",
            Msg::Op { .. } => "op",
            Msg::OpAck { .. } => "opAck",
            Msg::OpReject { .. } => "opReject",
            Msg::OpCommitted { .. } => "opCommitted",
            Msg::Document { .. } => "document",
            Msg::SyncRequest => "syncRequest",
            Msg::TransportStamp { .. } => "transportStamp",
            Msg::TransportRequest { .. } => "transportRequest",
            Msg::PrimeRequest { .. } => "primeRequest",
            Msg::LeaseHeartbeat { .. } => "leaseHeartbeat",
            Msg::LeaseClaim { .. } => "leaseClaim",
            Msg::LeaseRelease { .. } => "leaseRelease",
            Msg::LeaseGranted { .. } => "leaseGranted",
            Msg::LeaseFenced { .. } => "leaseFenced",
            Msg::Presence { .. } => "presence",
            Msg::Heartbeat { .. } => "heartbeat",
            Msg::HeartbeatAck { .. } => "heartbeatAck",
            Msg::ClockPing { .. } => "clockPing",
            Msg::ClockPong { .. } => "clockPong",
            Msg::Cadence { .. } => "cadence",
            Msg::CadenceAck { .. } => "cadenceAck",
            Msg::HandoffPickerOpen { .. } => "handoffPickerOpen",
            Msg::HandoffPickerClose { .. } => "handoffPickerClose",
            Msg::HandoffPrepare { .. } => "handoffPrepare",
            Msg::HandoffReady { .. } => "handoffReady",
            Msg::HandoffTakeover { .. } => "handoffTakeover",
            Msg::HandoffRequest { .. } => "handoffRequest",
            Msg::HandoffRelease { .. } => "handoffRelease",
            Msg::ScrobbleSubmitted { .. } => "scrobbleSubmitted",
            Msg::ScrobbleDedupeQuery { .. } => "scrobbleDedupeQuery",
            Msg::ScrobbleDedupeAnswer { .. } => "scrobbleDedupeAnswer",
            Msg::SavedQueuesSync { .. } => "savedQueuesSync",
            Msg::SettingsSync { .. } => "settingsSync",
            Msg::StashSync { .. } => "stashSync",
            Msg::UndoEntryShared { .. } => "undoEntryShared",
            Msg::LibraryEdited { .. } => "libraryEdited",
            Msg::PlaysPush { .. } => "playsPush",
            Msg::PlaysPushed { .. } => "playsPushed",
            Msg::PlaysRequest { .. } => "playsRequest",
            Msg::PlaysLog { .. } => "playsLog",
            Msg::DiagnosticsRequest { .. } => "diagnosticsRequest",
            Msg::DiagnosticsReply { .. } => "diagnosticsReply",
            Msg::AnalysisFetch { .. } => "analysisFetch",
            Msg::AnalysisRecords { .. } => "analysisRecords",
            Msg::AnalysisUpload { .. } => "analysisUpload",
            Msg::Unknown => "unknown",
        }
    }
}

/// A saved-queue set as it syncs: the queues and what was deleted from them.
#[derive(Debug, Clone, Copy)]
pub struct SavedSet<'a> {
    pub queues: &'a [SavedQueue],
    pub deletions: &'a SavedQueueDeletions,
}

impl<'a> SavedSet<'a> {
    pub fn new(queues: &'a [SavedQueue], deletions: &'a SavedQueueDeletions) -> Self {
        Self { queues, deletions }
    }
}

/// Merge two LWW saved-queue sets. Keyed on the saved queue `id`; the newer
/// `updatedAt` wins, ties keep `ours`. Deletions merge as a set (the later clear,
/// the later `deletedAt` per context identity) and bury every queue no newer
/// (see [`crate::session::saved::apply_deletions`]); single deletions expire
/// after [`crate::session::saved::TOMBSTONE_TTL_MS`]. Returns the merged queues
/// and deletions and whether they differ from `ours`.
pub fn merge_saved_sets(
    ours: SavedSet<'_>,
    theirs: SavedSet<'_>,
    now: EpochMs,
) -> (Vec<SavedQueue>, SavedQueueDeletions, bool) {
    use crate::session::saved;
    let mut merged: Vec<SavedQueue> = ours.queues.to_vec();
    for q in theirs.queues {
        match merged.iter_mut().find(|m| m.id == q.id) {
            Some(existing) => {
                if q.updated_at > existing.updated_at {
                    *existing = q.clone();
                }
            }
            None => merged.push(q.clone()),
        }
    }
    let mut deletions = saved::merge_deletions(ours.deletions, theirs.deletions);
    saved::prune_deletions(&mut deletions, now);
    saved::apply_deletions(&mut merged, &deletions);
    let changed = merged != ours.queues || deletions != *ours.deletions;
    (merged, deletions, changed)
}

/// Merge two LWW setting sets keyed on `key`. Newer `updatedAt` wins, ties keep `ours`.
pub fn merge_settings(ours: &[Setting], theirs: &[Setting]) -> (Vec<Setting>, bool) {
    let mut merged: Vec<Setting> = ours.to_vec();
    let mut changed = false;
    for s in theirs {
        match merged.iter_mut().find(|m| m.key == s.key) {
            Some(existing) => {
                if s.updated_at > existing.updated_at {
                    *existing = s.clone();
                    changed = true;
                }
            }
            None => {
                merged.push(s.clone());
                changed = true;
            }
        }
    }
    (merged, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Platform, RepeatMode, SettingScope, TransportState};

    pub(crate) fn device(id: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: format!("Device {id}"),
            platform: Platform::Linux,
            app_version: "0.1".into(),
            playing: false,
            ready: false,
            last_seen: 0.0,
            is_self: false,
        }
    }

    pub(crate) fn doc() -> SessionDocument {
        SessionDocument {
            schema_version: crate::session::SESSION_SCHEMA_VERSION,
            session_id: "s1".into(),
            scope: "srv|user".into(),
            revision: 3,
            updated_at: 10.0,
            context: None,
            history: vec![],
            current: None,
            upcoming: vec![],
            shuffle: false,
            repeat: RepeatMode::Off,
            autoplay: false,
            transport: TransportState::default(),
            saved_queues: vec![],
            saved_queue_deletions: Default::default(),
            extra: HashMap::new(),
        }
    }

    #[test]
    fn envelope_round_trips_and_is_adjacently_tagged() {
        let m = WireMessage::new(Msg::LeaseHeartbeat {
            epoch: 4,
            sent_at: 1.0,
        });
        let text = m.encode().unwrap();
        assert!(text.contains("\"type\":\"leaseHeartbeat\""));
        // Struct-variant fields keep serde's default names, as in `api.rs`.
        assert!(
            text.contains("\"data\":{\"epoch\":4,\"sent_at\":1"),
            "{text}"
        );
        assert!(text.contains(&format!("\"protocolVersion\":{PROTOCOL}")));
        let back = WireMessage::decode(&text).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn unit_variants_encode_without_data() {
        let text = WireMessage::new(Msg::SyncRequest).encode().unwrap();
        assert!(text.contains("{\"type\":\"syncRequest\"}"));
        assert_eq!(WireMessage::decode(&text).unwrap().msg, Msg::SyncRequest);
    }

    /// A build that predates `primeRequest` sees an unknown message and
    /// ignores it (never an error on the connection).
    #[test]
    fn prime_request_is_unknown_to_a_build_without_it() {
        let text = WireMessage::new(Msg::PrimeRequest {
            track_id: "t1".into(),
            from: "a".into(),
        })
        .encode()
        .unwrap();
        assert!(text.contains(r#""type":"primeRequest""#), "{text}");
        let old = text.replace("primeRequest", "somethingNewer");
        assert_eq!(WireMessage::decode(&old).unwrap().msg, Msg::Unknown);
        assert_eq!(
            WireMessage::decode(&text).unwrap().msg,
            Msg::PrimeRequest {
                track_id: "t1".into(),
                from: "a".into(),
            }
        );
    }

    /// `libraryEdited` round-trips, a build without it ignores it, and a
    /// newer sender's extra fields (or a minimal one's missing lists) still decode.
    #[test]
    fn analysis_messages_round_trip_and_welcome_defaults_to_no_store() {
        let record: crate::api::AnalysisRecord = serde_json::from_value(serde_json::json!({
            "version": 1, "analyser": "loudness", "producedBy": "device",
            "source": {"durationMs": 1000, "sizeBytes": null, "suffix": null, "transcoded": false},
            "durationMs": 1000, "integratedLufs": -9.5, "audibleStartMs": 0, "audibleEndMs": 1000,
            "head": {"startMs": 0, "hopMs": 100, "lufs": [-10.0]},
            "tail": {"startMs": 900, "hopMs": 100, "lufs": [-11.0]},
            "bpm": null, "beatsMs": [], "downbeatsMs": [], "beatConfidence": 0.0, "createdAt": 5.0
        }))
        .unwrap();
        let key = AnalysisKey::navidrome("https://nd", "t1", Some(10.0), Some("FLAC"));
        assert_eq!(key.provider, "navidrome:https://nd");
        assert_eq!(key.fingerprint, "t1|10|flac");
        let entry = AnalysisEntry {
            track_id: "t1".into(),
            key: key.clone(),
            record,
        };
        for msg in [
            Msg::AnalysisFetch {
                wants: vec![AnalysisWant {
                    track_id: "t1".into(),
                    key,
                }],
            },
            Msg::AnalysisRecords {
                records: vec![entry.clone()],
            },
            Msg::AnalysisUpload {
                records: vec![entry],
            },
        ] {
            let text = WireMessage::new(msg.clone()).encode().unwrap();
            assert!(
                text.contains(&format!(r#""type":"{}""#, msg.name())),
                "{text}"
            );
            assert_eq!(WireMessage::decode(&text).unwrap().msg, msg);
        }
        // A Welcome from a build without the store field reads as "no store".
        let old = r#"{"protocolVersion":3,"msg":{"type":"welcome","data":{"session_clock_ms":1.0,"accepted_protocol":3,"replica":null,"members":[]}}}"#;
        assert!(matches!(
            WireMessage::decode(old).unwrap().msg,
            Msg::Welcome {
                analysis_store: false,
                ..
            }
        ));
        assert_eq!(
            server_key(" HTTPS://Music.Example/ "),
            "https://music.example"
        );
        assert_eq!(
            scope_key("https://music.example/", "u"),
            "https://music.example|u"
        );
    }

    #[test]
    fn library_edited_round_trips_and_is_unknown_to_older_builds() {
        use crate::api::{LibraryItemKind, LibraryItemState};
        let msg = Msg::LibraryEdited {
            device_id: "a".into(),
            items: vec![LibraryItemState {
                kind: LibraryItemKind::Track,
                id: "t1".into(),
                server_id: "s".into(),
                rating: 4,
                loved: true,
            }],
            playlists: vec![PlaylistEdit {
                playlist_id: "p1".into(),
                playlist: None,
                track_ids: None,
            }],
        };
        let text = WireMessage::new(msg.clone()).encode().unwrap();
        assert!(text.contains(r#""type":"libraryEdited""#), "{text}");
        assert!(text.contains(r#""kind":"track""#), "{text}");
        assert_eq!(WireMessage::decode(&text).unwrap().msg, msg);
        let old = text.replace("libraryEdited", "somethingNewer");
        assert_eq!(WireMessage::decode(&old).unwrap().msg, Msg::Unknown);
        let minimal = r#"{"protocolVersion":2,"msg":{"type":"libraryEdited","data":{"device_id":"b","future":1}}}"#;
        assert_eq!(
            WireMessage::decode(minimal).unwrap().msg,
            Msg::LibraryEdited {
                device_id: "b".into(),
                items: vec![],
                playlists: vec![],
            }
        );
    }

    #[test]
    fn unknown_message_type_decodes_to_unknown() {
        let text = r#"{"protocolVersion":7,"msg":{"type":"teleport","data":{"where":"there"}}}"#;
        let m = WireMessage::decode(text).unwrap();
        assert_eq!(m.msg, Msg::Unknown);
        assert_eq!(m.protocol_version, 7);
    }

    #[test]
    fn known_tags_match_serialised_names() {
        let samples = vec![
            Msg::SyncRequest,
            Msg::Bye { reason: "x".into() },
            Msg::ClockPing { t0: 0.0 },
            Msg::Cadence {
                interval_ms: 45_000.0,
            },
            Msg::CadenceAck {
                interval_ms: 45_000.0,
            },
            Msg::LeaseHeartbeat {
                epoch: 0,
                sent_at: 0.0,
            },
            Msg::HandoffPickerOpen { from: "a".into() },
            Msg::PrimeRequest {
                track_id: "t".into(),
                from: "a".into(),
            },
            Msg::HandoffRequest {
                target: "b".into(),
                from: "b".into(),
            },
            Msg::ScrobbleDedupeAnswer {
                query_id: "q".into(),
                duplicate: false,
            },
            Msg::SavedQueuesSync {
                queues: vec![],
                deletions: Default::default(),
            },
            Msg::SettingsSync { settings: vec![] },
            Msg::StashSync { entries: vec![] },
            Msg::LibraryEdited {
                device_id: "a".into(),
                items: vec![],
                playlists: vec![],
            },
            Msg::Unknown,
        ];
        for m in samples {
            let v = serde_json::to_value(&m).unwrap();
            let tag = v["type"].as_str().unwrap();
            assert_eq!(tag, m.name());
            assert!(Msg::is_known(tag), "{tag}");
        }
        // a malformed known message is still an error
        assert!(WireMessage::decode(
            r#"{"protocolVersion":1,"msg":{"type":"op","data":{"nope":1}}}"#
        )
        .is_err());
    }

    #[test]
    fn unknown_envelope_fields_survive_round_trip() {
        let text = r#"{"protocolVersion":2,"msg":{"type":"syncRequest"},"traceId":"abc","nested":{"a":[1,2]}}"#;
        let m = WireMessage::decode(text).unwrap();
        assert_eq!(m.extra.get("traceId").unwrap(), "abc");
        let out = m.encode().unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["traceId"], "abc");
        assert_eq!(v["nested"]["a"][1], 2);
        assert_eq!(v["msg"]["type"], "syncRequest");
    }

    #[test]
    fn unknown_hello_fields_survive_round_trip() {
        let hello = Msg::Hello {
            device: device("a"),
            protocol_min: 1,
            protocol_max: 1,
            scope: "s".into(),
            session_id: None,
            session_revision: 0,
            held_epoch: None,
            extra: HashMap::new(),
        };
        let mut v: Value = serde_json::to_value(WireMessage::new(hello)).unwrap();
        v["msg"]["data"]["futureField"] = serde_json::json!({"deep": true});
        let text = v.to_string();
        let m = WireMessage::decode(&text).unwrap();
        match &m.msg {
            Msg::Hello { extra, .. } => assert_eq!(extra["futureField"]["deep"], true),
            other => panic!("wrong variant {other:?}"),
        }
        let back: Value = serde_json::from_str(&m.encode().unwrap()).unwrap();
        assert_eq!(back["msg"]["data"]["futureField"]["deep"], true);
    }

    #[test]
    fn unknown_replica_fields_survive_round_trip() {
        let replica = ReplicaState {
            document: doc(),
            saved_queues: vec![],
            saved_queue_deletions: Default::default(),
            settings: vec![],
            stash: vec![],
            devices: vec![],
            transport_lease: TransportLease::default(),
            last_stamp: None,
            scrobbles: vec![],
            play_log: vec![],
            play_log_id: String::new(),
            play_seq: 0,
            updated_at: 1.0,
            extra: HashMap::new(),
        };
        let mut v = serde_json::to_value(&replica).unwrap();
        v["newerThing"] = serde_json::json!([1, 2, 3]);
        let r: ReplicaState = serde_json::from_value(v).unwrap();
        let back = serde_json::to_value(&r).unwrap();
        assert_eq!(back["newerThing"][2], 3);
    }

    #[test]
    fn negotiate_picks_highest_common_and_refuses_below_floor() {
        assert_eq!(negotiate(PROTOCOL_MIN, PROTOCOL_MIN).unwrap(), PROTOCOL_MIN);
        assert_eq!(negotiate(1, 9).unwrap(), PROTOCOL);
        assert!(negotiate(0, 0).is_err());
        // version 1 peers (credential in every Hello) are refused
        assert!(negotiate(1, 1).is_err());
        assert!(negotiate(PROTOCOL + 1, PROTOCOL + 5).is_err());
    }

    #[test]
    fn scope_key_normalises() {
        assert_eq!(
            scope_key("HTTPS://Music.Example/", "bob"),
            "https://music.example|bob"
        );
        // The account id platforms key credentials by derives the same way
        // (desktop `accountIdFor`, Android `AccountIds.forNavidrome`).
        assert_eq!(
            account_id_for_scope(&scope_key("HTTPS://Music.Example/", "bob")),
            "cb1d7475e3b86104"
        );
        assert_eq!(
            scope_key(" https://music.example ", "bob"),
            scope_key("https://music.example/", "bob")
        );
        assert_eq!(
            server_key("HTTPS://Music.Example:4533/Navi/Drome/"),
            "https://music.example:4533/Navi/Drome"
        );
        assert_eq!(server_key("Music.Example/Path"), "music.example/Path");
        assert_eq!(server_key("http://HOST?X=Y"), "http://host?X=Y");
    }

    fn sq(id: &str, at: f64, pinned: bool) -> SavedQueue {
        SavedQueue {
            id: id.into(),
            context: crate::api::QueueContext {
                source: "srv".into(),
                kind: crate::api::ContextKind::Album { id: id.into() },
                label: id.into(),
                sort: Default::default(),
                tracks: vec![],
            },
            label: id.into(),
            history: vec![],
            current: None,
            upcoming: vec![],
            shuffle: false,
            repeat: RepeatMode::Off,
            position_ms: 0,
            pinned,
            created_at: at,
            last_interacted_at: at,
            updated_at: at,
            track_count: 0,
            cover_art: None,
        }
    }

    #[test]
    fn saved_queue_merge_is_lww_and_commutative_in_result() {
        let ours = vec![sq("a", 10.0, false), sq("b", 5.0, true)];
        let theirs = vec![sq("a", 20.0, true), sq("c", 1.0, false)];
        let merge = |a: &[SavedQueue], b: &[SavedQueue]| {
            let none = SavedQueueDeletions::default();
            let (m, _, changed) =
                merge_saved_sets(SavedSet::new(a, &none), SavedSet::new(b, &none), 0.0);
            (m, changed)
        };
        let (m1, changed) = merge(&ours, &theirs);
        assert!(changed);
        let a = m1.iter().find(|q| q.id == "a").unwrap();
        assert!(a.pinned && a.updated_at == 20.0);
        assert!(m1.iter().any(|q| q.id == "c"));
        let (m2, _) = merge(&theirs, &ours);
        let mut s1: Vec<_> = m1
            .iter()
            .map(|q| (q.id.clone(), q.updated_at, q.pinned))
            .collect();
        let mut s2: Vec<_> = m2
            .iter()
            .map(|q| (q.id.clone(), q.updated_at, q.pinned))
            .collect();
        s1.sort_by(|x, y| x.0.cmp(&y.0));
        s2.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(s1, s2);
        let (_, changed) = merge(&m1, &theirs);
        assert!(!changed);
    }

    #[test]
    fn a_deletion_buries_older_copies_and_spreads() {
        use crate::session::saved;
        let none = SavedQueueDeletions::default();
        let deleted_a = |at: f64| {
            let mut d = SavedQueueDeletions::default();
            saved::bury(&mut d, &saved::identity_of(&sq("a", 0.0, false)), at);
            d
        };
        let ours_d = deleted_a(50.0);
        let now = 1_000.0;
        // Theirs still holds "a" from before we deleted it, and "b".
        let ours_q = vec![sq("b", 5.0, false)];
        let theirs_q = vec![sq("a", 10.0, false), sq("b", 5.0, false)];
        let (q, d, changed) = merge_saved_sets(
            SavedSet::new(&ours_q, &ours_d),
            SavedSet::new(&theirs_q, &none),
            now,
        );
        assert!(!changed, "nothing new for us");
        assert_eq!(q.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(d, ours_d);
        // The other way round, they lose "a" and learn the deletion.
        let (q, d, changed) = merge_saved_sets(
            SavedSet::new(&theirs_q, &none),
            SavedSet::new(&ours_q, &ours_d),
            now,
        );
        assert!(changed);
        assert_eq!(q.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(d, ours_d);
        // A copy of the same context saved apart, under another id, is buried too.
        let mut twin = sq("a", 20.0, false);
        twin.id = "a-filed-elsewhere".into();
        let (q, _, _) = merge_saved_sets(
            SavedSet::new(&ours_q, &ours_d),
            SavedSet::new(&[twin], &none),
            now,
        );
        assert_eq!(q.len(), 1);
        // A copy touched after the delete (pinned elsewhere, say) wins.
        let (q, _, _) = merge_saved_sets(
            SavedSet::new(&ours_q, &ours_d),
            SavedSet::new(&[sq("a", 60.0, true)], &none),
            now,
        );
        assert!(q.iter().any(|q| q.id == "a"));
        // Expired deletions are forgotten.
        let later = 50.0 + saved::TOMBSTONE_TTL_MS;
        let (_, d, _) = merge_saved_sets(
            SavedSet::new(&ours_q, &ours_d),
            SavedSet::new(&[], &none),
            later,
        );
        assert!(d.tombstones.is_empty());
    }

    #[test]
    fn a_clear_buries_every_older_unpinned_copy_even_unseen_ones() {
        let mut cleared = SavedQueueDeletions::default();
        crate::session::saved::clear(&mut cleared, 100.0);
        let none = SavedQueueDeletions::default();
        let theirs = vec![
            sq("never-seen", 10.0, false),
            sq("pinned", 10.0, true),
            sq("newer", 150.0, false),
        ];
        let (q, d, changed) = merge_saved_sets(
            SavedSet::new(&[], &cleared),
            SavedSet::new(&theirs, &none),
            1_000.0,
        );
        assert!(changed);
        assert_eq!(
            q.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
            ["pinned", "newer"]
        );
        assert_eq!(d.cleared_at, 100.0);
    }

    #[test]
    fn settings_merge_is_lww() {
        let s = |k: &str, v: &str, at: f64| Setting {
            key: k.into(),
            value: v.into(),
            scope: SettingScope::AccountSynced,
            updated_at: at,
        };
        let (m, changed) = merge_settings(
            &[s("theme", "dark", 5.0)],
            &[s("theme", "light", 3.0), s("x", "1", 1.0)],
        );
        assert!(changed);
        assert_eq!(m.iter().find(|x| x.key == "theme").unwrap().value, "dark");
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn session_op_round_trips_with_document() {
        let op = SessionOp::Replace {
            document: doc(),
            start_position_ms: 0,
        };
        let text = serde_json::to_string(&Msg::Op {
            base_revision: 3,
            op,
            device_id: "d".into(),
            op_id: "o".into(),
            epoch: Some(2),
            at: 1.0,
            position_ms: 0,
        })
        .unwrap();
        assert!(text.contains("\"type\":\"replace\""));
        let back: Msg = serde_json::from_str(&text).unwrap();
        assert!(matches!(
            back,
            Msg::Op {
                base_revision: 3,
                ..
            }
        ));
    }

    #[test]
    fn insert_tracks_round_trips_from_the_command() {
        let cmd = Command::InsertTracks {
            tracks: TrackRef::list("s", ["t1", "t2"]),
            keys: vec!["k".into()],
            after: "a".into(),
            in_group: true,
        };
        // The UI's JSON (variant camelCase, fields as declared), `keys` optional.
        let ui = r#"{"type":"insertTracks","data":{"tracks":[{"source":"s","id":"t1"},{"source":"s","id":"t2"}],"after":"a","in_group":true}}"#;
        let parsed: Command = serde_json::from_str(ui).unwrap();
        assert!(matches!(
            &parsed,
            Command::InsertTracks { keys, in_group: true, .. } if keys.is_empty()
        ));
        let op = SessionOp::from_command(&cmd).unwrap();
        assert_eq!(
            op,
            SessionOp::InsertTracks {
                track_ids: vec![TrackRef::new("s", "t1"), TrackRef::new("s", "t2")],
                keys: vec!["k".into()],
                after: "a".into(),
                in_group: true,
            }
        );
        let msg = WireMessage::new(Msg::Op {
            base_revision: 1,
            op: op.clone(),
            device_id: "d".into(),
            op_id: "o".into(),
            epoch: None,
            at: 1.0,
            position_ms: 0,
        });
        let text = msg.encode().unwrap();
        assert!(text.contains(r#""type":"insertTracks""#), "{text}");
        assert!(text.contains(r#""in_group":true"#), "{text}");
        assert_eq!(WireMessage::decode(&text).unwrap(), msg);
        assert_eq!(op.summary(), "insertTracks (3 tracks) after a in group");
    }

    #[test]
    fn op_track_lists_are_cut_to_the_queue_cap() {
        use crate::session::{HISTORY_CAP, MAX_QUEUE_LEN};
        let n = MAX_QUEUE_LEN + 5000;
        let tracks: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let d = doc();
        let op = SessionOp::PlayTracks {
            outgoing_finished: false,
            track_ids: (tracks.clone())
                .into_iter()
                .map(crate::api::TrackRef::from)
                .collect::<Vec<_>>(),
            start_index: 9000,
            label: "All".into(),
            shuffle: false,
            save_outgoing: true,
            start_position_ms: 0,
        }
        .within_caps(&d);
        let SessionOp::PlayTracks {
            track_ids,
            start_index,
            ..
        } = op
        else {
            panic!()
        };
        assert_eq!(track_ids.len(), MAX_QUEUE_LEN);
        assert_eq!(start_index as usize, HISTORY_CAP);
        assert_eq!(track_ids[start_index as usize], "t9000");
        let op = SessionOp::PlayLater {
            track_ids: (tracks)
                .into_iter()
                .map(crate::api::TrackRef::from)
                .collect::<Vec<_>>(),
            keys: vec![],
        }
        .within_caps(&d);
        assert!(
            matches!(op, SessionOp::PlayLater { track_ids, .. } if track_ids.len() == MAX_QUEUE_LEN)
        );
        // Short lists are untouched.
        let small = SessionOp::PlayTracks {
            outgoing_finished: false,
            track_ids: vec!["a".into(), "b".into()],
            start_index: 1,
            label: "x".into(),
            shuffle: true,
            save_outgoing: true,
            start_position_ms: 0,
        };
        assert_eq!(small.clone().within_caps(&d), small);
    }
}

/// Proptest strategies for "never panics on arbitrary input" tests of the
/// JSON parsers (wire, subsonic, lyrics, settings, NSP). The fuzz targets
/// under `fuzz/` explore far more; these keep a cheap version in `cargo test`.
#[cfg(test)]
pub(crate) mod arbitrary_json {
    use proptest::prelude::*;
    use serde_json::{Map, Value};

    /// Numbers that sit on the edges parsers get wrong.
    const EDGE_INTS: &[i64] = &[
        0,
        1,
        -1,
        2,
        500,
        i32::MAX as i64,
        i32::MIN as i64,
        u32::MAX as i64,
        u32::MAX as i64 + 1,
        i64::MAX,
        i64::MIN,
    ];

    fn leaf(words: &'static [&'static str]) -> impl Strategy<Value = Value> {
        prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            prop::sample::select(EDGE_INTS).prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            any::<u64>().prop_map(Value::from),
            any::<f64>()
                .prop_filter("JSON has no NaN/inf", |f| f.is_finite())
                .prop_map(Value::from),
            "\\PC{0,12}".prop_map(Value::from),
            prop::sample::select(words).prop_map(Value::from),
        ]
    }

    fn key(words: &'static [&'static str]) -> impl Strategy<Value = String> {
        prop_oneof![
            4 => prop::sample::select(words).prop_map(String::from),
            1 => "\\PC{0,6}",
        ]
    }

    /// Arbitrary JSON whose keys and strings are mostly drawn from `words`
    /// (the field names and enum tags the parser knows), so values land in
    /// the parser's real fields instead of being ignored as unknown keys.
    pub(crate) fn json(words: &'static [&'static str]) -> impl Strategy<Value = Value> {
        leaf(words).prop_recursive(6, 96, 8, move |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
                prop::collection::vec((key(words), inner), 0..8)
                    .prop_map(|kv| Value::Object(kv.into_iter().collect::<Map<_, _>>())),
            ]
        })
    }

    /// `a` and `b` serialise to the same JSON, except that floats may differ
    /// in the last couple of bits: serde_json without `float_roundtrip`
    /// (not enabled in this workspace) parses some floats one ulp off, e.g.
    /// `1e42` or `215492859907334.66`.
    pub(crate) fn same_modulo_float_parsing<T: serde::Serialize>(a: &T, b: &T) -> bool {
        close(
            &serde_json::to_value(a).unwrap(),
            &serde_json::to_value(b).unwrap(),
        )
    }

    fn close(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
                _ if x == y => true,
                (Some(p), Some(q)) if x.is_f64() || y.is_f64() => {
                    (p - q).abs() <= p.abs().max(q.abs()) * 4.0 * f64::EPSILON
                }
                _ => false,
            },
            (Value::Array(x), Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(p, q)| close(p, q))
            }
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| close(v, w)))
            }
            _ => a == b,
        }
    }

    /// `seed` with a handful of byte edits (overwrite, insert, delete) and
    /// an optional truncation: mostly-valid documents with a local defect.
    pub(crate) fn mutated(seed: &'static str) -> impl Strategy<Value = String> {
        let len = seed.len().max(1);
        (
            prop::collection::vec((0..len, any::<u8>(), 0u8..3), 0..6),
            prop::option::of(0..len),
        )
            .prop_map(move |(edits, cut)| {
                let mut b = seed.as_bytes().to_vec();
                for (pos, byte, kind) in edits {
                    let pos = pos.min(b.len());
                    match kind {
                        0 if pos < b.len() => b[pos] = byte,
                        1 => b.insert(pos, byte),
                        _ if pos < b.len() => {
                            b.remove(pos);
                        }
                        _ => {}
                    }
                }
                if let Some(c) = cut {
                    b.truncate(c);
                }
                String::from_utf8_lossy(&b).into_owned()
            })
    }
}

#[cfg(test)]
mod decode_never_panics {
    use super::arbitrary_json::{json, mutated, same_modulo_float_parsing};
    use super::*;
    use crate::api::Query;
    use proptest::prelude::*;

    const WORDS: &[&str] = &[
        "protocolVersion",
        "msg",
        "type",
        "data",
        "device",
        "id",
        "name",
        "platform",
        "linux",
        "appVersion",
        "playing",
        "ready",
        "lastSeen",
        "isSelf",
        "protocolMin",
        "protocolMax",
        "scope",
        "credential",
        "sessionId",
        "sessionRevision",
        "heldEpoch",
        "base_revision",
        "op",
        "device_id",
        "op_id",
        "epoch",
        "at",
        "position_ms",
        "document",
        "revision",
        "reason",
        "sent_at",
        "t0",
        "queues",
        "settings",
        "key",
        "value",
        "updatedAt",
        "playTracks",
        "server_id",
        "track_ids",
        "start_index",
        "label",
        "shuffle",
        "save_outgoing",
        "nonce",
        "mac",
        "from",
        "command",
        "play",
        "seekTo",
    ];

    const HELLO: &str = r#"{"protocolVersion":2,"msg":{"type":"hello","data":{"device":{"id":"a","name":"A","platform":"linux","appVersion":"0.1","playing":false,"ready":false,"lastSeen":0.0,"isSelf":false},"protocolMin":2,"protocolMax":2,"scope":"https://nd|me","credential":null,"sessionId":"s1","sessionRevision":3,"heldEpoch":1}}}"#;
    const OP: &str = r#"{"protocolVersion":2,"msg":{"type":"op","data":{"base_revision":3,"op":{"type":"playTracks","data":{"server_id":"srv","track_ids":["t1","t2"],"start_index":1,"label":"x","shuffle":false,"save_outgoing":true}},"device_id":"d","op_id":"o","epoch":2,"at":1.0,"position_ms":0}},"traceId":"abc"}"#;

    /// Decode must not panic; whatever decodes re-encodes and decodes back
    /// to itself (a room relays what it receives).
    fn check(text: &str) {
        if let Ok(m) = WireMessage::decode(text) {
            let again = m.encode().unwrap();
            assert!(
                same_modulo_float_parsing(&WireMessage::decode(&again).unwrap(), &m),
                "{again}"
            );
        }
    }

    fn check_api(bytes: &[u8]) {
        if let Ok(c) = serde_json::from_slice::<Command>(bytes) {
            let s = serde_json::to_string(&c).unwrap();
            assert!(
                same_modulo_float_parsing(&serde_json::from_str::<Command>(&s).unwrap(), &c),
                "{s}"
            );
        }
        if let Ok(q) = serde_json::from_slice::<Query>(bytes) {
            let s = serde_json::to_string(&q).unwrap();
            assert!(
                same_modulo_float_parsing(&serde_json::from_str::<Query>(&s).unwrap(), &q),
                "{s}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

        #[test]
        fn arbitrary_text(s in "\\PC{0,256}") {
            check(&s);
        }

        #[test]
        fn known_tags_with_arbitrary_payloads(
            tag in prop::sample::select(Msg::KNOWN),
            data in json(WORDS),
            extra in json(WORDS),
        ) {
            let mut frame = serde_json::json!({
                "protocolVersion": 2,
                "msg": { "type": tag, "data": data },
            });
            if let Value::Object(m) = extra {
                for (k, v) in m {
                    frame.as_object_mut().unwrap().entry(k).or_insert(v);
                }
            }
            check(&frame.to_string());
        }

        #[test]
        fn mutated_frames(s in prop_oneof![mutated(HELLO), mutated(OP)]) {
            check(&s);
        }

        #[test]
        fn api_json_arbitrary(v in json(WORDS), s in "\\PC{0,64}") {
            check_api(v.to_string().as_bytes());
            check_api(s.as_bytes());
        }
    }

    #[test]
    fn fuzz_regression_huge_number_in_unknown_field() {
        // `wire_decode`: a 42-digit integer in a Hello's round-tripped
        // `extra` map re-encoded as 9.999999999999999e41, not 1e42. serde_json
        // without `float_roundtrip` parses some floats one ulp off (a real
        // `f64` field such as an `EpochMs` can drift the same way); the
        // decode is otherwise lossless.
        let text = r#"{"protocolVersion":2,"msg":{"type":"hello","data":{"device":{"id":"a","name":"a","platform":"linux","appVersion":"","playing":false,"ready":false,"lastSeen":0,"isSelf":false},"protocol_min":2,"protocol_max":2,"scope":"ht","":[999999999999999999999999999999999999999999],"session_revision":1}}}"#;
        let m = WireMessage::decode(text).unwrap();
        assert!(matches!(&m.msg, Msg::Hello { extra, .. } if extra.contains_key("")));
        check(text);
    }

    #[test]
    fn deeply_nested_frame_is_an_error_not_a_stack_overflow() {
        for open in ["[", "{\"a\":"] {
            let deep = format!("{{\"protocolVersion\":2,\"x\":{}", open.repeat(100_000));
            assert!(WireMessage::decode(&deep).is_err());
            assert!(serde_json::from_str::<Command>(&deep).is_err());
        }
        // Nesting inside the round-tripped `extra` map, just under serde's
        // recursion limit, survives.
        let nested = format!(
            "{{\"protocolVersion\":2,\"msg\":{{\"type\":\"syncRequest\"}},\"x\":{}1{}}}",
            "[".repeat(120),
            "]".repeat(120)
        );
        check(&nested);
        assert!(WireMessage::decode(&nested).is_ok());
    }

    #[test]
    fn oversized_frame_decodes_in_bounded_time() {
        // A frame at the transport's cap, mostly one unknown string field.
        let pad = "x".repeat(crate::connect::transport::MAX_FRAME_BYTES);
        let frame = format!(
            "{{\"protocolVersion\":2,\"msg\":{{\"type\":\"bye\",\"data\":{{\"reason\":\"{pad}\"}}}}}}"
        );
        check(&frame);
        let many = format!(
            "{{\"protocolVersion\":2,\"msg\":{{\"type\":\"savedQueuesSync\",\"data\":{{\"queues\":[{}]}}}}}}",
            vec!["{}"; 100_000].join(",")
        );
        assert!(WireMessage::decode(&many).is_err());
    }
}

#[cfg(test)]
mod float_roundtrip_tests {
    /// Connect relays f64 timestamps and LWW stamps; without serde_json's
    /// `float_roundtrip` feature some values come back one ulp off, which can
    /// flip last-writer-wins tie-breaks between devices (found by fuzzing).
    #[test]
    fn f64_values_survive_json_exactly() {
        for x in [
            1e42_f64,
            215_492_859_907_334.66,
            1_790_215_057_538.123,
            0.1 + 0.2,
            f64::MAX,
            f64::MIN_POSITIVE,
        ] {
            let json = serde_json::to_string(&x).unwrap();
            let back: f64 = serde_json::from_str(&json).unwrap();
            assert_eq!(back.to_bits(), x.to_bits(), "{x} → {json} → {back}");
        }
    }

    #[test]
    fn cbor_frame_rejects_non_finite_floats_and_zip_bombs() {
        use super::*;
        use std::io::Write;

        // 1. Round-trip both raw CBOR and deflated CBOR frames.
        let small = WireMessage::new(Msg::Heartbeat {
            epoch: 3,
            t0: 1_700_000_000_123.5,
        });
        let raw = small.encode_frame().unwrap();
        assert_eq!(raw[0], FRAME_CBOR_RAW);
        assert_eq!(WireMessage::decode_frame(&raw).unwrap(), small);

        let large = WireMessage::new(Msg::Bye {
            reason: "repeated reason text ".repeat(40),
        });
        let compressed = large.encode_frame().unwrap();
        assert_eq!(compressed[0], FRAME_CBOR_DEFLATE);
        assert_eq!(WireMessage::decode_frame(&compressed).unwrap(), large);
        // Unadmitted sockets reject compressed frames.
        assert!(WireMessage::decode_frame_checked(&compressed, false).is_err());

        // 2. Non-finite floats (NaN, +Inf, -Inf) are rejected in CBOR.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let m = WireMessage::new(Msg::Heartbeat { epoch: 1, t0: bad });
            let mut cbor = vec![FRAME_CBOR_RAW];
            ciborium::into_writer(&m, &mut cbor).unwrap();
            assert!(
                WireMessage::decode_frame(&cbor).is_err(),
                "non-finite {bad} must be rejected"
            );
        }

        // 3. Zip bomb (high expansion ratio) is rejected before decoding.
        let bomb_payload = vec![0xf6u8; 512 * 1024];
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(&bomb_payload).unwrap();
        let mut bomb = vec![FRAME_CBOR_DEFLATE];
        bomb.extend_from_slice(&enc.finish().unwrap());
        assert!(bomb.len() < 4096);
        assert!(WireMessage::decode_frame(&bomb).is_err());

        // 4. Unknown msg.type inside CBOR maps cleanly to Msg::Unknown.
        let val = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("protocolVersion".into()),
                ciborium::Value::Integer(PROTOCOL.into()),
            ),
            (
                ciborium::Value::Text("msg".into()),
                ciborium::Value::Map(vec![
                    (
                        ciborium::Value::Text("type".into()),
                        ciborium::Value::Text("futureMessageType".into()),
                    ),
                    (
                        ciborium::Value::Text("payload".into()),
                        ciborium::Value::Integer(42.into()),
                    ),
                ]),
            ),
        ]);
        let mut unknown_frame = vec![FRAME_CBOR_RAW];
        ciborium::into_writer(&val, &mut unknown_frame).unwrap();
        let decoded = WireMessage::decode_frame(&unknown_frame).unwrap();
        assert_eq!(decoded.msg, Msg::Unknown);
    }
}
