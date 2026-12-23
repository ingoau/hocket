//! How this device proves itself to its account's rooms
//! ([`crate::connect::auth`]): the session's scope comes from the account,
//! the LAN key from the Navidrome password (or the join key for YouTube
//! Music), and the hosted coordinator admits the device with its join key
//! or, for Navidrome, a `ping` with its login.

use serde::{Deserialize, Serialize};

use crate::api::*;
use crate::connect::auth::{self, JoinKey, Psk};
use crate::connect::engine::{ConnectAuth, CoordinatorLogin, Input};
use crate::core::actor::Actor;
use crate::db::Db;
use crate::util::Clock;

/// The session's scope while signed out: no room anywhere admits it.
pub const LOCAL_SCOPE: &str = "local";
/// Where the join key is kept (with the coordinator it belongs to). A
/// device state key: it survives a logout.
pub const JOIN_KEY_STATE: &str = "connect.joinKey";
/// What the identity system kept (gone): read once to carry its
/// coordinator over, then deleted.
const OLD_IDENTITY_STATE: &str = "identity";

/// The scope and SHA-256 of the password a LAN key is derived from.
type LanKeyInputs = (String, [u8; 32]);

/// How long a LAN key's derivation waits on Android: past the app's first frames when it is asked
/// for at the core's start (once credentials arrive, with no key kept from before). A sign-in or a
/// new password waits as well; the LAN room comes up that much later.
#[cfg(target_os = "android")]
const LAN_KEY_LAUNCH_DEFER: std::time::Duration = std::time::Duration::from_millis(2000);

/// Runs the calling thread at background priority (nice 10) until dropped, on Android; nothing
/// elsewhere. The blocking pool reuses its threads, so the priority it had is put back.
struct BackgroundPriority {
    #[cfg(target_os = "android")]
    before: libc::c_int,
}

impl BackgroundPriority {
    fn enter() -> Self {
        // SAFETY: getpriority/setpriority/gettid have no memory-safety preconditions;
        // `PRIO_PROCESS` with a thread id reads and changes only that thread on Linux.
        #[cfg(target_os = "android")]
        let before = unsafe {
            let tid = libc::gettid() as libc::id_t;
            let before = libc::getpriority(libc::PRIO_PROCESS, tid);
            libc::setpriority(libc::PRIO_PROCESS, tid, 10);
            before
        };
        BackgroundPriority {
            #[cfg(target_os = "android")]
            before,
        }
    }
}

impl Drop for BackgroundPriority {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        // SAFETY: as in `enter`.
        unsafe {
            libc::setpriority(
                libc::PRIO_PROCESS,
                libc::gettid() as libc::id_t,
                self.before,
            );
        }
    }
}

/// The Navidrome LAN key ([`auth::derive_lan_key`]), derived off the loop
/// once per scope and password: the key of the inputs it was last derived
/// for, and the inputs of the derivation running. A result for inputs that
/// are no longer the account's is dropped, so it never replaces the key of
/// the current ones.
#[derive(Default)]
pub struct LanKeyCache {
    key: Option<(LanKeyInputs, Psk)>,
    pending: Option<LanKeyInputs>,
}

impl LanKeyCache {
    /// The key for `inputs`, if it was derived.
    fn get(&self, inputs: &LanKeyInputs) -> Option<Psk> {
        self.key
            .as_ref()
            .filter(|(i, _)| i == inputs)
            .map(|(_, k)| k.clone())
    }

    /// Whether to start deriving for `inputs` (it isn't running already);
    /// it counts as running from now.
    fn start(&mut self, inputs: &LanKeyInputs) -> bool {
        if self.pending.as_ref() == Some(inputs) {
            return false;
        }
        self.pending = Some(inputs.clone());
        true
    }

    /// A key the platform kept from an earlier run ([`Command::SetLanKey`]):
    /// used as if derived here, but only ever for the inputs it names. One
    /// derived (or given) in this run already stands.
    fn seed(&mut self, inputs: LanKeyInputs, psk: Psk) {
        if self.key.is_none() {
            self.key = Some((inputs, psk));
        }
    }

    /// A derivation for `derived` came back while the account's inputs are
    /// `current`: true when it is kept (they are the same).
    fn finished(
        &mut self,
        derived: LanKeyInputs,
        psk: Psk,
        current: Option<&LanKeyInputs>,
    ) -> bool {
        if self.pending.as_ref() == Some(&derived) {
            self.pending = None;
        }
        if current != Some(&derived) {
            return false;
        }
        self.key = Some((derived, psk));
        true
    }
}

/// The form of a LAN key the platform keeps ([`Event::LanKeyDerived`]):
/// `<format>.<sha256(password)>.<key>.<scope>`, both hashes lowercase hex.
/// It carries its inputs so a key kept for an old password or address is
/// never used for the new one, and [`auth::lan_key_format`] so one kept from
/// an older derivation isn't either.
fn encode_lan_key(inputs: &LanKeyInputs, psk: &Psk) -> String {
    format!(
        "{}.{}.{}.{}",
        auth::lan_key_format(),
        hex::encode(inputs.1),
        hex::encode(psk.0),
        inputs.0
    )
}

/// [`encode_lan_key`]'s inverse; `None` for anything else.
fn decode_lan_key(s: &str) -> Option<(LanKeyInputs, Psk)> {
    let mut parts = s.splitn(4, '.');
    if parts.next()? != auth::lan_key_format() {
        return None;
    }
    let decode = |h: &str| {
        (h.len() == 64 && crate::connect::crypto::is_lower_hex(h))
            .then(|| crate::connect::crypto::decode32(h))
            .flatten()
    };
    let password_hash = decode(parts.next()?)?;
    let psk = decode(parts.next()?)?;
    let scope = parts.next()?.to_string();
    (!scope.is_empty()).then_some(((scope, password_hash), Psk(psk)))
}

/// The join key and the coordinator address it was given for.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredJoinKey {
    pub url: String,
    /// 64 hex characters.
    pub key: String,
}

impl std::fmt::Debug for StoredJoinKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredJoinKey")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// The room scope of an account: `scope_key(url, user)` for Navidrome,
/// `ytm|<channelId>` (or `ytm|anon`) for YouTube Music.
pub fn account_scope(info: &AccountInfo) -> String {
    match info.kind {
        AccountKind::Navidrome => crate::connect::wire::scope_key(&info.url, &info.username),
        AccountKind::YoutubeMusic => {
            let channel = info
                .id
                .strip_prefix("ytm:")
                .unwrap_or(info.id.as_str())
                .to_string();
            format!("ytm|{channel}")
        }
    }
}

/// Whether two coordinator addresses name the same coordinator
/// ([`auth::coordinator_url_key`]).
pub fn same_coordinator(a: &str, b: &str) -> bool {
    auth::coordinator_url_key(a) == auth::coordinator_url_key(b)
}

/// The coordinator address the identity system pinned, from its stored
/// state, and the identity's id (what session state was keyed by).
fn old_identity(db: &Db) -> Option<(String, Option<String>)> {
    let raw = db.saved_state_get_raw(OLD_IDENTITY_STATE).ok().flatten()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let id = v.get("id")?.as_str()?.to_string();
    let url = v
        .pointer("/shared/coordinator/value/url")
        .and_then(|u| u.as_str())
        .map(str::to_string);
    Some((id, url))
}

/// A device that kept its state under its identity: move session state
/// keyed by the identity id (`session:<id>`, `stash:<id>`, …) to the
/// account's scope, carry the pinned coordinator over into the coordinator
/// URL setting (returned, when the setting is unset), and drop what the
/// identity kept. Keys the scope already has are left alone.
pub(crate) fn migrate_identity_state(
    db: &Db,
    scope: Option<&str>,
    clock: &dyn Clock,
) -> Option<String> {
    let (id, url) = old_identity(db)?;
    if let Some(scope) = scope.filter(|s| *s != id) {
        let suffix = format!(":{id}");
        let keys: Vec<String> = db
            .saved_state_keys("")
            .unwrap_or_default()
            .into_iter()
            .filter(|k| k.ends_with(&suffix))
            .collect();
        for key in keys {
            let new_key = format!("{}:{scope}", &key[..key.len() - suffix.len()]);
            let Ok(Some(mut json)) = db.saved_state_get_raw(&key) else {
                continue;
            };
            if key.starts_with("session:") {
                // The document names its scope.
                if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&json) {
                    v["scope"] = serde_json::Value::String(scope.to_string());
                    json = v.to_string();
                }
            }
            if !matches!(db.saved_state_get_raw(&new_key), Ok(Some(_))) {
                let _ = db.saved_state_set_raw(&new_key, &json, clock);
            }
            let _ = db.saved_state_delete(&key);
        }
    }
    let _ = db.saved_state_delete(OLD_IDENTITY_STATE);
    url
}

impl Actor {
    /// The scope the session belongs to: the account's, or [`LOCAL_SCOPE`].
    pub(crate) fn session_scope(&self) -> String {
        self.account
            .as_ref()
            .map(|a| account_scope(&a.info))
            .unwrap_or_else(|| LOCAL_SCOPE.to_string())
    }

    /// The join key, when it is for the coordinator in use (the same
    /// address up to case, a default port or a trailing `/`).
    fn current_join_key(&self) -> Option<JoinKey> {
        let stored = self.join_key.as_ref()?;
        let url = self
            .settings
            .get_string(crate::settings::keys::CONNECT_COORDINATOR_URL)?;
        same_coordinator(&stored.url, &url)
            .then(|| JoinKey::parse(&stored.key))
            .flatten()
    }

    /// The keys and login the engine proves itself with.
    pub(crate) fn connect_auth(&mut self) -> ConnectAuth {
        let Some(account) = &self.account else {
            return ConnectAuth::default();
        };
        let scope = account_scope(&account.info);
        let join = self.current_join_key().map(|k| auth::join_psk(&k, &scope));
        match account.info.kind {
            AccountKind::Navidrome => {
                let Some(password) = account.password.clone() else {
                    return ConnectAuth {
                        lan_psk: None,
                        coordinator_psk: join,
                        login: None,
                    };
                };
                let username = account.info.username.clone();
                let lan_psk = self.lan_psk_for(&scope, password.expose());
                ConnectAuth {
                    lan_psk,
                    coordinator_psk: join,
                    login: Some(CoordinatorLogin { username, password }),
                }
            }
            // No password to share: the join key is the room's key on the
            // LAN as well.
            AccountKind::YoutubeMusic => ConnectAuth {
                lan_psk: join.clone(),
                coordinator_psk: join,
                login: None,
            },
        }
    }

    /// The scope and password hash the LAN key is derived from now: a
    /// Navidrome account with its password, else `None`.
    fn lan_key_inputs(&self) -> Option<(String, [u8; 32])> {
        let account = self.account.as_ref()?;
        if account.info.kind != AccountKind::Navidrome {
            return None;
        }
        let password = account.password.as_ref()?;
        Some((
            account_scope(&account.info),
            crate::connect::crypto::sha256(password.expose().as_bytes()),
        ))
    }

    /// [`auth::derive_lan_key`], once per scope and password. It takes a
    /// few hundred milliseconds, so it runs off the loop: until it is done
    /// this is `None` (no LAN room yet; the coordinator is unaffected), and
    /// [`Actor::on_lan_key_derived`] hands the engine the key.
    fn lan_psk_for(&mut self, scope: &str, password: &str) -> Option<Psk> {
        let pw = crate::connect::crypto::sha256(password.as_bytes());
        let inputs = (scope.to_string(), pw);
        if let Some(k) = self.lan_key.get(&inputs) {
            return Some(k);
        }
        if self.lan_key.start(&inputs) {
            let tx = self.tx.clone();
            let scope = scope.to_string();
            let password = password.to_string();
            // A counted task, so `Core::settle` (tests) waits for the key.
            self.spawn(async move {
                // On a phone the first derivation lands in the middle of the app's launch, where
                // its half second of a whole core competes with the first frames: it waits for the
                // launch to settle, then runs at background priority.
                #[cfg(target_os = "android")]
                tokio::time::sleep(LAN_KEY_LAUNCH_DEFER).await;
                let derived = tokio::task::spawn_blocking(move || {
                    let _priority = BackgroundPriority::enter();
                    let psk = auth::derive_lan_key(&scope, &password);
                    (scope, psk)
                });
                if let Ok((scope, psk)) = derived.await {
                    let _ = tx.send(crate::core::ActorMsg::Internal(
                        crate::core::Internal::LanKeyDerived {
                            scope,
                            password_hash: pw,
                            psk,
                        },
                    ));
                }
            });
        }
        None
    }

    /// [`Command::SetLanKey`]: the platform's kept key, for the next
    /// [`Self::lan_psk_for`] to find (it is sent before the login's `SignIn`).
    pub(crate) fn set_lan_key(&mut self, key: Secret) {
        match decode_lan_key(key.expose()) {
            Some((inputs, psk)) => self.lan_key.seed(inputs, psk),
            None => tracing::debug!("SetLanKey: not a LAN key; ignored"),
        }
    }

    /// `Internal::LanKeyDerived`: kept, and given to the engine, only if it
    /// is for the account's scope and password now (they may have changed
    /// since, or the account gone).
    pub(crate) fn on_lan_key_derived(&mut self, scope: String, password_hash: [u8; 32], psk: Psk) {
        let current = self.lan_key_inputs();
        let inputs = (scope, password_hash);
        let key = encode_lan_key(&inputs, &psk);
        if !self.lan_key.finished(inputs, psk, current.as_ref()) {
            return;
        }
        if let Some(account) = &self.account {
            self.emit(Event::LanKeyDerived {
                account_id: account.info.id.clone(),
                key: Secret(key),
            });
        }
        if self.engine.is_some() {
            let auth = self.connect_auth();
            self.engine_input(Input::SetAuth(auth));
        }
    }

    /// The coordinator's Navidrome check said the account's password is
    /// wrong ([`crate::connect::engine::Output::LoginRejected`]): told as a
    /// wrong password is everywhere, so the platform drops the stored login
    /// and asks to sign in again. The engine sends that login no more until
    /// it changes or the server takes it again ([`Actor::login_accepted`]).
    pub(crate) fn on_coordinator_login_rejected(&mut self, message: String) {
        let Some(id) = self
            .account
            .as_ref()
            .filter(|a| a.info.kind == AccountKind::Navidrome)
            .map(|a| a.info.id.clone())
        else {
            return;
        };
        self.log("warn", format!("coordinator rejected the login: {message}"));
        self.probe_failed(
            &id,
            ErrorKind::Auth,
            format!("the coordinator's check: {message}"),
        );
    }

    /// The server just accepted the account's password (a sign-in): a login
    /// the coordinator rejected is tried again.
    pub(crate) fn login_accepted(&mut self) {
        if self.engine.is_some() {
            self.engine_input(Input::RetryLogin);
        }
    }

    /// The account, its password or the join key changed: the session
    /// moves to the account's scope, and the engine gets the new keys.
    pub(crate) fn connect_auth_changed(&mut self) {
        self.rescope_session();
        if self.engine.is_some() {
            let auth = self.connect_auth();
            self.engine_input(Input::SetAuth(auth));
        }
    }

    /// The join key from the database (at start).
    pub(crate) fn load_join_key(&mut self) {
        self.join_key = self
            .db
            .saved_state_get::<StoredJoinKey>(JOIN_KEY_STATE)
            .ok()
            .flatten();
    }

    fn store_join_key(&mut self, key: Option<StoredJoinKey>) {
        let result = match &key {
            Some(k) => self
                .db
                .saved_state_set(JOIN_KEY_STATE, k, self.clock.as_ref()),
            None => self.db.saved_state_delete(JOIN_KEY_STATE).map(|_| ()),
        };
        if let Err(e) = result {
            self.error(ErrorKind::Storage, "save join key", Some(e.to_string()));
        }
        self.join_key = key;
    }

    /// `Command::SetCoordinatorJoin`: a join link's coordinator and key.
    pub(crate) fn set_coordinator_join(&mut self, url: String, join_key: Option<Secret>) {
        let url = url.trim().to_string();
        let allow = self
            .settings
            .get_bool(crate::settings::keys::CONNECT_ALLOW_INSECURE_COORDINATOR);
        if let Err(e) = auth::coordinator_url_check(&url, allow) {
            self.toast_error(format!("That coordinator address can't be used: {e}"));
            return;
        }
        let key = match join_key {
            Some(k) => match JoinKey::parse(k.expose()) {
                Some(k) => Some(StoredJoinKey {
                    url: url.clone(),
                    key: k.to_hex(),
                }),
                None => {
                    self.toast_error("That join link's key isn't valid.");
                    return;
                }
            },
            None => None,
        };
        // The key first: the address changing must not forget it.
        self.store_join_key(key);
        self.set_setting_value(
            crate::settings::keys::CONNECT_COORDINATOR_URL,
            serde_json::Value::String(url),
        );
        self.connect_auth_changed();
        self.emit_connection_state();
    }

    /// The coordinator address changed: a key for another one goes.
    pub(crate) fn coordinator_url_changed_for_key(&mut self, url: Option<&str>) {
        if self
            .join_key
            .as_ref()
            .is_some_and(|k| !url.is_some_and(|u| same_coordinator(&k.url, u)))
        {
            self.store_join_key(None);
        }
        self.connect_auth_changed();
    }

    fn emit_connection_state(&mut self) {
        let state = self.connection_state();
        self.emit(Event::ConnectionChanged { state });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_key_survives_a_trivially_different_address() {
        assert!(same_coordinator(
            "wss://c.example/ws",
            "wss://c.example/ws/"
        ));
        assert!(same_coordinator(
            "wss://C.example:443/ws",
            "wss://c.example/ws"
        ));
        assert!(!same_coordinator(
            "wss://c.example/ws",
            "wss://d.example/ws"
        ));
        assert!(!same_coordinator("wss://c.example/ws", "ws://c.example/ws"));
    }

    #[test]
    fn a_late_lan_key_never_replaces_the_current_one() {
        let a = ("https://m|ann".to_string(), [1u8; 32]);
        let b = ("https://m|ann".to_string(), [2u8; 32]);
        let mut c = LanKeyCache::default();
        // Password A, then B before A's key is done: both derive.
        assert!(c.start(&a));
        assert!(!c.start(&a), "already running");
        assert!(c.start(&b));
        // B's key comes first and is kept.
        assert!(c.finished(b.clone(), Psk::test("b"), Some(&b)));
        assert_eq!(c.get(&b), Some(Psk::test("b")));
        // A's comes late: dropped, B's stays.
        assert!(!c.finished(a.clone(), Psk::test("a"), Some(&b)));
        assert_eq!(c.get(&b), Some(Psk::test("b")));
        assert_eq!(c.get(&a), None);
        // Signed out meanwhile: nothing is kept either.
        let mut c = LanKeyCache::default();
        assert!(c.start(&a));
        assert!(!c.finished(a.clone(), Psk::test("a"), None));
        assert_eq!(c.get(&a), None);
        // Asked again for A later, it derives again.
        assert!(c.start(&a));
    }

    #[test]
    fn a_kept_lan_key_round_trips_and_nothing_else_parses() {
        let inputs = ("https://m.example/|ann".to_string(), [7u8; 32]);
        let kept = encode_lan_key(&inputs, &Psk::test("k"));
        assert_eq!(
            decode_lan_key(&kept),
            Some((inputs.clone(), Psk::test("k")))
        );
        // A scope with dots in it survives (it is the last part).
        let dotted = ("a.b|c.d".to_string(), [1u8; 32]);
        assert_eq!(
            decode_lan_key(&encode_lan_key(&dotted, &Psk::test("d"))).map(|(i, _)| i),
            Some(dotted)
        );
        let bad: Vec<String> = vec![
            String::new(),
            "v1".into(),
            kept.replacen(&auth::lan_key_format(), "hocket-lan-v1r600000", 1),
            kept.to_ascii_uppercase(),
            kept[..kept.len() - inputs.0.len()].to_string(),
            format!(
                "{}.{}.{}",
                auth::lan_key_format(),
                hex::encode([7u8; 32]),
                hex::encode(Psk::test("k").0)
            ),
            format!("{}.zz.zz.scope", auth::lan_key_format()),
        ];
        for bad in &bad {
            assert_eq!(decode_lan_key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_kept_lan_key_counts_only_for_its_inputs_and_never_replaces_one_derived() {
        let a = ("https://m|ann".to_string(), [1u8; 32]);
        let b = ("https://m|ann".to_string(), [2u8; 32]);
        // Kept for A: A needs no derivation, B (a new password) still does.
        let mut c = LanKeyCache::default();
        c.seed(a.clone(), Psk::test("a"));
        assert_eq!(c.get(&a), Some(Psk::test("a")));
        assert_eq!(c.get(&b), None);
        assert!(c.start(&b));
        assert!(c.finished(b.clone(), Psk::test("b"), Some(&b)));
        assert_eq!(c.get(&b), Some(Psk::test("b")));
        // A key given after one was derived changes nothing.
        c.seed(a.clone(), Psk::test("a"));
        assert_eq!(c.get(&b), Some(Psk::test("b")));
        assert_eq!(c.get(&a), None);
    }

    #[test]
    fn scopes_come_from_the_account() {
        let nd = AccountInfo {
            kind: AccountKind::Navidrome,
            url: "https://Music.example/".into(),
            username: "ann".into(),
            ..Default::default()
        };
        assert_eq!(account_scope(&nd), "https://music.example|ann");
        let ytm = AccountInfo {
            kind: AccountKind::YoutubeMusic,
            id: "UCabc".into(),
            ..Default::default()
        };
        assert_eq!(account_scope(&ytm), "ytm|UCabc");
        let anon = AccountInfo {
            kind: AccountKind::YoutubeMusic,
            id: crate::ytm::ANON.into(),
            ..Default::default()
        };
        assert_eq!(account_scope(&anon), "ytm|anon");
    }
}
