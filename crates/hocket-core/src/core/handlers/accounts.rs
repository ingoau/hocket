//! The account (sign-in and its lock, logout, credentials, the capability
//! probe), library sync scheduling, job runners and the outbox flusher.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::api::*;
use crate::connect::engine::Input;
use crate::connect::wire::scope_key;
use crate::core::actor::Actor;
use crate::core::state::AccountState;
use crate::core::{ActorMsg, Internal, PendingAccount, PresetServer};
use crate::db::sync::{LibrarySync, LibrarySyncRunner, SyncCursor, SyncJobPayload};
use crate::downloads::DownloadRunner;
use crate::jobs::{JobSpec, RetryAction};
use crate::outbox::OutboxFlushRunner;
use crate::provider::{NavidromeProvider, Provider};
use crate::subsonic::auth::AuthMode;
use crate::subsonic::{Client, ClientConfig, ReqwestTransport, SubsonicApi};

/// A launch refreshes the library when the last refresh is at least this old.
pub(crate) const LAUNCH_SYNC_AFTER_MS: f64 = 15.0 * 60_000.0;
/// The wait after a failed sync; it doubles per failure in a row, up to the
/// refresh interval.
pub(crate) const SYNC_RETRY_BASE_MS: f64 = 60_000.0;

/// How long to wait before syncing again after `failures` failed syncs in a row.
pub(crate) fn sync_retry_delay_ms(failures: u32, interval_ms: f64) -> f64 {
    let pow = 2f64.powi(failures.saturating_sub(1).min(16) as i32);
    (SYNC_RETRY_BASE_MS * pow).min(interval_ms.max(SYNC_RETRY_BASE_MS))
}

/// Job kinds that need the server (or another host): held while offline.
const NETWORK_JOB_KINDS: [JobKind; 5] = [
    JobKind::LibrarySync,
    JobKind::BulkRating,
    JobKind::BulkLove,
    JobKind::PlaylistImport,
    JobKind::OutboxFlush,
];

/// Deterministic server id from the login (server URL and user) the device authenticated with.
pub fn server_id_for(url: &str, username: &str) -> String {
    crate::connect::wire::account_id_for_scope(&scope_key(url, username))
}

/// A server URL from `SignIn`: `http(s)://` with a host and no embedded
/// credentials. The error is the reason, for the toast.
pub(crate) fn validate_server_url(url: &str) -> Result<url::Url, String> {
    let url = url.trim();
    let base = url::Url::parse(url).map_err(|e| e.to_string())?;
    if base.cannot_be_a_base() {
        return Err("not an http(s) address".into());
    }
    match base.scheme() {
        "http" | "https" => {}
        other => return Err(format!("unsupported scheme {other:?}; use http or https")),
    }
    // The parser folds `http:///rest` into `http://rest/`; the host must be
    // what the user typed, not a path segment promoted to one.
    let authority = url
        .get(base.scheme().len()..)
        .and_then(|rest| rest.strip_prefix("://"))
        .unwrap_or("");
    if authority.is_empty() || authority.starts_with(['/', '\\']) {
        return Err("no host".into());
    }
    if base.host_str().is_none_or(str::is_empty) {
        return Err("no host".into());
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err("credentials belong in the username and password fields, not the URL".into());
    }
    Ok(base)
}

impl Actor {
    /// `Command::SignIn`.
    pub(crate) fn sign_in(&mut self, setup: AccountSetup) {
        match setup {
            AccountSetup::Navidrome {
                url,
                username,
                password,
                name,
            } => self.sign_in_navidrome(url, username, password, name),
            AccountSetup::YoutubeMusic {
                cookies,
                js_host,
                personalise,
            } => {
                // A Google sign-in's account id (its channel) is known once
                // the session is checked: `on_ytm_probed` asks again.
                let id = if cookies.is_some() {
                    None
                } else {
                    Some(crate::ytm::ANON)
                };
                if !self.may_sign_in(AccountKind::YoutubeMusic, id) {
                    if id.is_none() {
                        // Setup waits for a Google sign-in's answer.
                        self.emit(Event::YtmSignInFailed {
                            message: "You're signed in to another account. Log out first.".into(),
                        });
                    }
                    return;
                }
                self.add_youtube_music(cookies, js_host, personalise)
            }
        }
    }

    /// Whether the install may sign in to the account `id` of `kind` (`None`:
    /// a YouTube Music sign-in whose channel isn't known yet): nothing is
    /// signed in, it is the same account (re-authentication), or anonymous
    /// YouTube Music moves to a Google account. Refusing tells the user.
    pub(crate) fn may_sign_in(&mut self, kind: AccountKind, id: Option<&str>) -> bool {
        let Some(current) = &self.account else {
            return true;
        };
        let same = id.is_some_and(|id| id == current.info.id);
        let upgrade = kind == AccountKind::YoutubeMusic
            && current.info.kind == AccountKind::YoutubeMusic
            && current.info.id == crate::ytm::ANON
            && id != Some(crate::ytm::ANON);
        let pending = id.is_none()
            && kind == AccountKind::YoutubeMusic
            && current.info.kind == AccountKind::YoutubeMusic;
        if same || upgrade || pending {
            return true;
        }
        let name = current.info.name.clone();
        let message = format!("You're signed in to {name}. Log out first to use another account.");
        self.toast(message.clone(), None);
        self.emit(Event::Error {
            kind: ErrorKind::Auth,
            message,
            detail: None,
            account_id: id.map(str::to_string),
        });
        false
    }

    fn sign_in_navidrome(
        &mut self,
        url: String,
        username: String,
        password: Secret,
        name: Option<String>,
    ) {
        let base = match validate_server_url(&url) {
            Ok(u) => u,
            Err(e) => {
                self.toast_error(format!("That server address isn't valid: {e}"));
                self.error(ErrorKind::Internal, "Invalid server URL", Some(e));
                return;
            }
        };
        let id = server_id_for(&url, &username);
        if !self.may_sign_in(AccountKind::Navidrome, Some(&id)) {
            return;
        }
        let name = name
            .filter(|n| !n.is_empty())
            .or_else(|| base.host_str().map(str::to_string))
            .unwrap_or_else(|| url.clone());
        let transport = match ReqwestTransport::new(
            &format!("hocket/{}", self.cfg.app_version),
            std::time::Duration::from_secs(30),
        ) {
            Ok(t) => Arc::new(t.with_offline_gate(self.offline_gate.clone())),
            Err(e) => {
                self.error(ErrorKind::Internal, "http client", Some(e.to_string()));
                return;
            }
        };
        let cfg = ClientConfig::new(
            id.clone(),
            base,
            AuthMode::Password {
                username: username.clone(),
                password: crate::subsonic::Credential::new(password.expose()),
            },
        );
        let client = Arc::new(Client::new(cfg, transport));
        // The account this device already authenticated with (persisted
        // row, capabilities known): install it now so downloads play
        // offline, and verify in the background. A failed probe keeps it
        // installed.
        if let Some(mut info) = self.account_with_id(&id).map(|s| s.info.clone()) {
            info.name = name;
            info.reachable = false;
            self.pending_account = None;
            self.install_account(
                info,
                client.clone() as Arc<dyn SubsonicApi>,
                Some(client),
                Some(password),
                false,
            );
            self.probe_account();
            return;
        }
        let info = AccountInfo {
            id: id.clone(),
            kind: AccountKind::Navidrome,
            source: id.clone(),
            url: url.clone(),
            username: username.clone(),
            name,
            ..Default::default()
        };
        // Verify first: a new account is only persisted, announced and synced
        // once the probe accepts the credentials.
        let attempt = self.spawn_probe(id, client.clone());
        self.pending_account = Some(PendingAccount {
            info,
            client,
            password,
            attempt,
        });
    }

    fn spawn_probe(&mut self, account_id: AccountId, client: Arc<Client>) -> u64 {
        self.probe_attempts += 1;
        let attempt = self.probe_attempts;
        let tx = self.tx.clone();
        self.spawn(async move {
            let result = client.probe().await.map_err(|e| (e.kind(), e.to_string()));
            let _ = tx.send(ActorMsg::Internal(Internal::Probed {
                account_id,
                attempt: Some(attempt),
                result,
            }));
        });
        attempt
    }

    /// A server supplied at construction (tests): already authenticated.
    pub(crate) fn attach_preset_server(&mut self, preset: PresetServer) {
        let id = preset.api.server_id().to_string();
        let username = preset
            .api
            .username()
            .unwrap_or_else(|| preset.username.clone());
        let info = AccountInfo {
            id: id.clone(),
            kind: AccountKind::Navidrome,
            source: id,
            url: preset.url.clone(),
            username: username.clone(),
            name: "Test server".into(),
            capabilities: preset.api.capabilities(),
            reachable: true,
            ..Default::default()
        };
        let password = Secret(preset.password.clone());
        self.install_account(info, preset.api, None, Some(password), true);
    }

    /// Close the session (the engine, and everything keyed on its scope).
    fn close_session(&mut self, flush: bool) {
        if flush {
            self.flush_persistence(true);
            self.save_position();
        } else {
            self.unload();
        }
        // Its connect attempt goes with it; a report already sent names an
        // id the next engine never hands out.
        if let Some(task) = self.connect_task.take() {
            task.abort();
        }
        if let Some(e) = &self.engine {
            self.connect_ids_used = self.connect_ids_used.max(e.connect_seq());
        }
        self.clear_room_diagnostics();
        self.engine = None;
        // The next engine starts without the coordinator's store until a
        // Welcome says otherwise; a fetch in flight is never answered.
        self.on_analysis_store(false);
        self.scope = None;
        self.drop_stash();
        self.emit(crate::api::Event::AlbumResumesChanged { points: vec![] });
        self.last_doc = None;
    }

    /// The session belongs to the account: when it changed (signed in,
    /// anonymous YouTube Music moving to a Google account), close the old
    /// session and open the new one's. Anonymous YouTube Music's session
    /// (the queue, position, stash) moves to
    /// the Google account's: playback carries on.
    pub(crate) fn rescope_session(&mut self) {
        let want = self.session_scope();
        let open = self.scope.clone().filter(|_| self.engine.is_some());
        if let Some(open) = open.filter(|o| *o != want) {
            self.close_session(true);
            // `account_scope` of the anonymous account.
            if open == "ytm|anon" && want.starts_with("ytm|") {
                let now = self.now();
                if let Err(e) = self.db.move_session_state(&open, &want, now) {
                    self.log("warn", format!("moving the session to the account: {e}"));
                }
            }
        }
        if self.engine.is_none() && self.started {
            self.open_session();
        }
    }

    fn install_account(
        &mut self,
        info: AccountInfo,
        api: Arc<dyn SubsonicApi>,
        client: Option<Arc<Client>>,
        password: Option<Secret>,
        reachable: bool,
    ) {
        let provider: Arc<dyn Provider> = Arc::new(NavidromeProvider::new(api.clone()));
        let tx = self.tx.clone();
        let sync = LibrarySync::new(
            // Its writes stop at a logout (`Db::account_scoped`).
            self.db.account_scoped(),
            api.clone(),
            self.clock.clone(),
            Arc::new(move |p: SyncProgress| {
                let _ = tx.send(ActorMsg::Internal(Internal::SyncProgress(p)));
            }),
        );
        self.install_provider(info, provider, Some(sync), client, password, reachable);
    }

    /// Install the account (signed in, re-authenticated, or anonymous
    /// YouTube Music moving to a Google account, whose `ytm` data stays).
    pub(crate) fn install_provider(
        &mut self,
        mut info: AccountInfo,
        provider: Arc<dyn Provider>,
        sync: Option<LibrarySync>,
        client: Option<Arc<Client>>,
        password: Option<Secret>,
        reachable: bool,
    ) {
        info.features = provider.capabilities();
        if let Err(e) = self
            .db
            .upsert_account(&info, self.now())
            .and_then(|()| self.db.keep_only_account(&info.id))
        {
            self.error(ErrorKind::Storage, "save account", Some(e.to_string()));
        }
        let mut state = match self.account.take() {
            Some(s) if s.info.id == info.id => s,
            Some(old) => {
                // The anonymous account's sync (it has none) and probe go.
                if let Some(job) = old.sync_job {
                    let _ = self.jobs.cancel(&job);
                }
                AccountState::new(info.clone())
            }
            None => AccountState::new(info.clone()),
        };
        state.info = info;
        state.info.reachable = reachable;
        state.provider = Some(provider);
        state.client = client;
        // Any in-flight probe belongs to an earlier client/password: drop it so a fresh re-auth
        // probe can start at once and the old probe's answer is ignored.
        state.probing = false;
        self.probe_attempts += 1;
        state.probe_attempt = self.probe_attempts;
        let password_checked = password.is_some();
        if password_checked {
            state.password = password;
        }
        state.sync = sync.map(Arc::new);
        state.ready_tables = self
            .db
            .saved_state_get::<SyncCursor>(&SyncCursor::key(&state.info.id))
            .ok()
            .flatten()
            .map(|c| {
                if c.has_completed_once() {
                    vec![
                        "artists".into(),
                        "albums".into(),
                        "tracks".into(),
                        "playlists".into(),
                        "genres".into(),
                    ]
                } else {
                    c.ready_tables
                }
            })
            .unwrap_or_default();
        self.account = Some(state);
        self.providers_changed();
        self.connect_auth_changed();
        if password_checked {
            self.login_accepted();
        }
        self.emit_account();
        if self.started {
            self.register_job_runners();
            if reachable {
                // Just signed in (or verified): its library now, and the
                // downloads that failed while it wasn't (YouTube Music is
                // installed reachable, with no probe to answer).
                self.maybe_start_sync(false, true);
                self.retry_all_failed_downloads();
            } else {
                // Reinstalled from its saved row (every launch replays the
                // credentials): a launch refresh, unless it is recent.
                self.start_sync_if_due(false, false, Some(LAUNCH_SYNC_AFTER_MS));
            }
            self.schedule_flush();
            if !self.playback.loaded && self.playback.want_playing {
                self.ensure_current_loaded();
            }
            // An account without a library sync of its own (anonymous
            // YouTube Music) lists its saved songs from the local list.
            if !self.local_saved_sources().is_empty() {
                self.apply_local_saved();
            }
        }
    }

    /// The provider changed: hand it to the background readers.
    fn providers_changed(&mut self) {
        if let Some(p) = &self.stream_reader {
            p.set_provider(self.provider());
        }
        self.mark_prefetch_check();
    }

    fn ensure_current_loaded(&mut self) {
        if self.owns_transport() {
            if let Some(item) = self.doc().and_then(|d| d.current.clone()) {
                tracing::debug!(target: "hocket::player", key = %item.key, "a server is reachable again: loading the current item");
                let play = self.playback.want_playing;
                let pos = self.playback.position_ms;
                self.load_item(&item, pos, play, None);
            }
        }
    }

    /// `Command::SignOut`: everything account-scoped goes; device settings
    /// stay. The session closes and opens again, empty.
    pub(crate) fn sign_out(&mut self) {
        self.pending_account = None;
        self.pending_ytm_sign_in = None;
        // Work still running off the loop (a sync, artwork fetches, a pin
        // reconcile, the local saved list) writes nothing from here on.
        self.db.bump_account_epoch();
        // Reads into the stream cache, and lyrics fetches, would cache the
        // account's audio and lyrics: they stop before anything is wiped.
        self.cancel_prefetch();
        self.cancel_prime();
        for (_, f) in self.lyrics_inflight.drain() {
            f.task.abort();
        }
        // Nothing of the account's keeps working: its jobs (syncs,
        // downloads, the outbox flush) stop and go, with their problems.
        if let Err(e) = self.jobs.forget_all() {
            self.log("warn", format!("forget jobs: {e}"));
        }
        self.close_session(false);
        self.account = None;
        self.providers_changed();
        // Files first (the stream cache's rows say which are in use), then
        // every row.
        if let Err(e) = self.downloads.remove_all_files() {
            self.log("warn", format!("remove downloads: {e}"));
        }
        self.caches.remove_all_images();
        self.sweep_trash();
        if let Err(e) = self.db.wipe_account_data() {
            self.error(ErrorKind::Storage, "log out", Some(e.to_string()));
        }
        self.forget_account_memory();
        self.forget_account_settings();
        if self.started {
            self.open_session();
        }
        self.emit_everything(false);
        self.emit(Event::AccountChanged { account: None });
        let storage = self.storage_summary();
        self.emit(Event::StorageChanged { storage });
    }

    /// Delete what a logout moved into the trash folders, off the loop.
    pub(crate) fn sweep_trash(&mut self) {
        let downloads = self.downloads.clone();
        self.spawn(async move {
            let swept = tokio::task::spawn_blocking(move || downloads.sweep_trash()).await;
            if let Ok(Err(e)) = swept {
                tracing::warn!(error = %e, "deleting a logout's files");
            }
        });
    }

    /// What the actor remembers of the account's data, gone with it.
    fn forget_account_memory(&mut self) {
        self.undo.clear();
        self.live_home = Default::default();
        self.sync_progress = None;
        self.resume_offer = None;
        self.media_art = None;
        self.media_art_pending = None;
        self.outbox_entries.clear();
        self.pending_submits.clear();
        self.pending_cas.clear();
        self.resume_undo = None;
        self.finished_downloads.clear();
        self.download_progress.clear();
        self.lyrics_failed.clear();
        self.last_saved_queues.clear();
        self.last_saved_deletions = Default::default();
        self.top_songs_refreshing.clear();
    }

    /// `Query::SignOutPreview`.
    pub(crate) fn sign_out_preview(&self) -> SignOutPreview {
        let unsent_changes = self.outbox.pending_count().unwrap_or(0);
        let downloaded_tracks = self
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM (SELECT DISTINCT server_id, track_id FROM pin_tracks WHERE state = 'done')",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .unwrap_or(0) as u32;
        let downloaded_bytes = self.storage_summary().downloads_bytes;
        SignOutPreview {
            unsent_changes,
            downloaded_tracks,
            downloaded_bytes,
        }
    }

    pub(crate) fn probe_account(&mut self) {
        let Some(s) = self.account.as_mut() else {
            return;
        };
        if s.probing {
            return;
        }
        let Some(client) = s.client.clone() else {
            return;
        };
        if self
            .network
            .as_ref()
            .is_some_and(|n| n.kind == NetworkKind::Offline)
        {
            // Probed again when the network (or offline mode) lets it.
            return;
        }
        let Some(s) = self.account.as_mut() else {
            return;
        };
        s.probing = true;
        let id = s.info.id.clone();
        let attempt = self.spawn_probe(id, client);
        if let Some(s) = self.account.as_mut() {
            s.probe_attempt = attempt;
        }
    }

    pub(crate) fn on_probed(
        &mut self,
        account_id: AccountId,
        attempt: Option<u64>,
        result: Result<ServerCapabilities, (ErrorKind, String)>,
    ) {
        if let Some(p) = &self.pending_account {
            if p.info.id == account_id {
                if attempt.is_some_and(|a| p.attempt != a) {
                    return;
                }
                let pending = self.pending_account.take().expect("pending account");
                match result {
                    Ok(caps) => {
                        // Signed in to another account meanwhile.
                        if !self.may_sign_in(AccountKind::Navidrome, Some(&account_id)) {
                            return;
                        }
                        let mut info = pending.info;
                        info.capabilities = caps;
                        info.reachable = true;
                        if !info.capabilities.meets_floor {
                            self.log(
                                "warn",
                                format!(
                                    "server version {:?} is below the Navidrome 0.63 floor",
                                    info.capabilities.server_version
                                ),
                            );
                        }
                        let client = pending.client;
                        self.install_account(
                            info,
                            client.clone() as Arc<dyn SubsonicApi>,
                            Some(client),
                            Some(pending.password),
                            true,
                        );
                    }
                    Err((kind, e)) => self.probe_failed(&account_id, kind, e),
                }
                return;
            }
        }
        let Some(s) = self.account_with_id_mut(&account_id) else {
            return;
        };
        if attempt.is_some_and(|a| s.probe_attempt != a) {
            return;
        }
        s.probing = false;
        let was_reachable = s.info.reachable;
        match result {
            Ok(caps) => {
                s.info.capabilities = caps;
                s.info.reachable = true;
                if let Some(p) = &s.provider {
                    s.info.features = p.capabilities();
                }
                let info = s.info.clone();
                if let Err(e) = self.db.upsert_account(&info, self.now()) {
                    self.error(ErrorKind::Storage, "save account", Some(e.to_string()));
                }
                if !info.capabilities.meets_floor {
                    self.log(
                        "warn",
                        format!(
                            "server version {:?} is below the Navidrome 0.63 floor",
                            info.capabilities.server_version
                        ),
                    );
                }
            }
            Err((kind, e)) => {
                s.info.reachable = false;
                self.probe_failed(&account_id, kind, e);
            }
        }
        self.emit_account();
        if self.account.as_ref().is_some_and(|s| s.info.reachable) {
            // Art answered from the cache while the server was away is
            // asked for again now.
            self.media_art = None;
            self.emit_media_session();
            self.keep_download_covers();
            if !was_reachable {
                // Downloads that failed while it was away are fetched now.
                self.retry_all_failed_downloads();
                // Pages answered without the server while it was away
                // (notes, top songs) ask again; what failed is tried again.
                self.net_fetches.clear_failures();
                if let Some(source) = self.account_source() {
                    self.emit(Event::LibraryChanged {
                        server_id: source,
                        tables: vec![
                            crate::core::queries::EXTERNAL_INFO_TABLE.into(),
                            crate::core::queries::TOP_SONGS_TABLE.into(),
                        ],
                        ids: vec![],
                    });
                }
            }
        }
    }

    pub(crate) fn probe_failed(&mut self, account_id: &str, kind: ErrorKind, detail: String) {
        let message = match kind {
            ErrorKind::Auth => "Wrong username or password",
            ErrorKind::Network => "Couldn't reach the server",
            _ => "The server refused the request",
        };
        self.toast_error(format!("{message}: {detail}"));
        self.emit(Event::Error {
            kind,
            message: message.into(),
            detail: Some(detail),
            account_id: Some(account_id.to_string()),
        });
    }

    /// The account as the platforms show it.
    pub(crate) fn account_info(&self) -> Option<AccountInfo> {
        self.account.as_ref().map(|s| {
            let mut info = s.info.clone();
            info.reachable = s.provider.is_some() && s.info.reachable;
            if let Ok(Some(c)) = self
                .db
                .saved_state_get::<SyncCursor>(&SyncCursor::key(&info.id))
            {
                info.last_sync_tracks = c.last_track_count;
            }
            info
        })
    }

    pub(crate) fn emit_account(&mut self) {
        let account = self.account_info();
        self.emit(Event::AccountChanged { account });
    }

    // -- jobs -----------------------------------------------------------------------

    pub(crate) fn register_job_runners(&mut self) {
        let Some(provider) = self.provider() else {
            return;
        };
        let sync = self.account.as_ref().and_then(|a| a.sync.clone());
        self.jobs.register(
            JobKind::LibrarySync,
            1,
            Arc::new(LibrarySyncRunner::new(sync)),
        );
        self.jobs.register(
            JobKind::OutboxFlush,
            1,
            Arc::new(OutboxFlushRunner::new(
                self.outbox.clone(),
                Some(provider.clone()),
            )),
        );
        let refresh = Arc::new(crate::cache::RefreshRunner(
            self.caches.clone(),
            provider.clone(),
        ));
        self.jobs
            .register(JobKind::ArtworkPrefetch, 1, refresh.clone());
        self.jobs.register(JobKind::LyricsPrefetch, 1, refresh);
        self.jobs.register(
            JobKind::Download,
            2,
            Arc::new(
                DownloadRunner::new(self.downloads.clone(), Some(provider)).with_covers(
                    self.caches.clone(),
                    crate::cache::download_cover_sizes(self.cfg.platform),
                ),
            ),
        );
        self.keep_download_covers();
    }

    pub(crate) fn job_op(&mut self, op: &str, id: &str) {
        let r = match op {
            "cancel" => self.jobs.cancel(id),
            "pause" => self.jobs.pause(id),
            "resume" => self.jobs.resume(id),
            _ => {
                self.reset_download_failures(id);
                self.jobs.retry(id)
            }
        };
        match r {
            Ok(false) => self.toast("That job is no longer running", None),
            Ok(true) => {}
            Err(e) => self.error(ErrorKind::Storage, "job", Some(e.to_string())),
        }
    }

    pub(crate) fn retry_problem(&mut self, id: &str) {
        match self.jobs.retry_problem(id) {
            Ok(Some(job)) => self.reset_download_failures(&job),
            Ok(None) => self.toast("Nothing to retry", None),
            Err(e) => self.error(ErrorKind::Storage, "retry", Some(e.to_string())),
        }
    }

    /// The user retries a job: when it downloads a pin, its tracks' failure
    /// counts start over (see `Downloads::reset_failures`).
    fn reset_download_failures(&mut self, job_id: &str) {
        let Ok(Some(job)) = self.jobs.job(job_id) else {
            return;
        };
        if job.kind != JobKind::Download {
            return;
        }
        let r = match self.jobs.payload(job_id) {
            Ok(Some(payload)) => self.downloads.reset_job_failures(&payload),
            Ok(None) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            self.log("warn", format!("resetting download failures: {e}"));
        }
    }

    /// Whether a download job reached Done/Failed since the last call. The
    /// queue keeps finished jobs for a day and every progress tick re-sends
    /// them, so "any finished" would refresh pins and storage on each tick.
    fn downloads_newly_finished(&mut self, jobs: &[Job]) -> bool {
        let finished: HashSet<JobId> = jobs
            .iter()
            .filter(|j| {
                j.kind == JobKind::Download && matches!(j.state, JobState::Done | JobState::Failed)
            })
            .map(|j| j.id.clone())
            .collect();
        let new = finished
            .iter()
            .any(|id| !self.finished_downloads.contains(id));
        // Forget jobs that left the list or were retried, so a retried job
        // that finishes again counts again.
        self.finished_downloads = finished;
        new
    }

    /// Whether a running download job finished another track since the last
    /// call: the pins' downloaded counts come from the DB, so they need a
    /// fresh `PinsChanged` to move.
    fn downloads_progressed(&mut self, jobs: &[Job]) -> bool {
        let running: HashMap<JobId, u32> = jobs
            .iter()
            .filter(|j| j.kind == JobKind::Download && j.state == JobState::Running)
            .map(|j| (j.id.clone(), j.done))
            .collect();
        let moved = running
            .iter()
            .any(|(id, done)| self.download_progress.get(id).is_some_and(|d| d != done));
        self.download_progress = running;
        moved
    }

    pub(crate) fn on_jobs_changed(&mut self, jobs: &[Job]) {
        // A finished sync lets the next start; a finished download updates
        // the pins.
        let mut sync_finished = false;
        let now = self.now();
        let interval_ms = self.sync_interval_ms();
        if let Some(s) = self.account.as_mut() {
            if let Some(id) = s.sync_job.clone() {
                if let Some(j) = jobs.iter().find(|j| j.id == id) {
                    match j.state {
                        JobState::Done => {
                            s.sync_failures = 0;
                            s.sync_retry_at = 0.0;
                        }
                        JobState::Failed => {
                            // The server is down or unreachable from here:
                            // wait before trying again, longer each time, so
                            // a sync that cannot succeed is not retried back
                            // to back.
                            s.sync_failures += 1;
                            s.sync_retry_at =
                                now + sync_retry_delay_ms(s.sync_failures, interval_ms);
                        }
                        _ => {}
                    }
                    if matches!(
                        j.state,
                        JobState::Done | JobState::Failed | JobState::Cancelled
                    ) {
                        s.sync_job = jobs
                            .iter()
                            .find(|job| {
                                job.kind == JobKind::LibrarySync
                                    && matches!(
                                        job.state,
                                        JobState::Queued | JobState::Running | JobState::Paused
                                    )
                            })
                            .map(|j| j.id.clone());
                        sync_finished = true;
                    }
                }
            }
        }
        if sync_finished {
            // One asked for while it ran.
            self.maybe_start_sync(false, false);
        }
        self.notify_refreshes(jobs);
        let progressed = self.downloads_progressed(jobs);
        if self.downloads_newly_finished(jobs) {
            let pins = self.pins();
            self.emit(Event::PinsChanged { pins });
            let storage = self.storage_summary();
            self.emit(Event::StorageChanged { storage });
            if let Some(sid) = self.account_id() {
                self.emit(Event::LibraryChanged {
                    server_id: sid,
                    tables: vec!["tracks".into()],
                    ids: vec![],
                });
            }
        } else if progressed {
            let pins = self.pins();
            self.emit(Event::PinsChanged { pins });
        }
    }

    fn finished_refreshes(jobs: &[Job]) -> impl Iterator<Item = &Job> {
        jobs.iter().filter(|j| {
            matches!(j.kind, JobKind::ArtworkPrefetch | JobKind::LyricsPrefetch)
                && matches!(
                    j.state,
                    JobState::Done | JobState::Failed | JobState::Cancelled
                )
        })
    }

    // Populate the history before the scheduler can publish a change.
    pub(crate) fn remember_finished_refreshes(&mut self) {
        if let Ok(jobs) = self.jobs.jobs() {
            self.cache.finished_refreshes = Self::finished_refreshes(&jobs)
                .map(|j| j.id.clone())
                .collect();
        }
    }

    fn notify_refreshes(&mut self, jobs: &[Job]) {
        let mut finished = HashSet::new();
        for job in Self::finished_refreshes(jobs) {
            finished.insert(job.id.clone());
            if self.cache.finished_refreshes.contains(&job.id) {
                continue;
            }
            match job.kind {
                JobKind::ArtworkPrefetch => {
                    self.media_art = None;
                    self.emit_media_session();
                    if let Some(server_id) = self.account_id() {
                        self.emit(Event::LibraryChanged {
                            server_id,
                            tables: vec!["artwork".into()],
                            ids: vec![],
                        });
                    }
                    let retired = self.caches.take_retired_images();
                    self.rt.spawn_blocking(move || {
                        for path in retired {
                            let _ = std::fs::remove_file(path);
                        }
                    });
                }
                JobKind::LyricsPrefetch => {
                    self.emit(Event::LyricsCacheCleared);
                    if let Some(id) = self.lyrics_for.clone() {
                        self.fetch_lyrics(id, false);
                    }
                }
                _ => unreachable!(),
            }
        }
        self.cache.finished_refreshes = finished;
    }

    pub(crate) fn refresh_from_server(&mut self, options: RefreshOptions) {
        let Some(source) = self.account_source() else {
            self.toast("Sign in to refresh from the server", None);
            return;
        };
        let result = (|| -> crate::db::DbResult<()> {
            if options.library {
                // Queue once behind a quick sync, even while offline.
                if let Some(a) = self.account.as_ref().filter(|a| a.sync.is_some()) {
                    let account_id = a.info.id.clone();
                    let full_pending = self.jobs.jobs()?.iter().any(|j| {
                        j.kind == JobKind::LibrarySync
                            && matches!(
                                j.state,
                                JobState::Running | JobState::Queued | JobState::Paused
                            )
                            && self
                                .jobs
                                .payload(&j.id)
                                .ok()
                                .flatten()
                                .and_then(|v| serde_json::from_str::<SyncJobPayload>(&v).ok())
                                .is_some_and(|p| p.full)
                    });
                    if !full_pending {
                        self.submit_sync(&account_id, true)?;
                    }
                }
            }
            if options.artist_info {
                self.caches.expire_artist_info(&source)?;
                if let Some(server_id) = self.account_id() {
                    self.emit(Event::LibraryChanged {
                        server_id,
                        tables: vec!["externalInfo".into(), "artistTopSongs".into()],
                        ids: vec![],
                    });
                }
            }
            if options.artwork && !self.jobs.has_active(JobKind::ArtworkPrefetch)? {
                let sizes = crate::cache::download_cover_sizes(self.cfg.platform);
                self.jobs
                    .submit(self.caches.artwork_refresh(&source, sizes)?)?;
            }
            if options.lyrics && !self.jobs.has_active(JobKind::LyricsPrefetch)? {
                self.lyrics_failed.clear();
                self.jobs.submit(self.caches.lyrics_refresh(&source)?)?;
            }
            if options.audio {
                for spec in self.downloads.refresh_audio(&source)? {
                    self.jobs.submit(spec)?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                let message = if options.artwork || options.lyrics || options.audio {
                    match self.jobs.hold(JobKind::Download) {
                        Some(JobWait::Metered) => {
                            "Refresh requested. Downloads will wait for Wi-Fi."
                        }
                        Some(JobWait::Offline) => {
                            "Refresh requested. Downloads will wait for a connection."
                        }
                        _ => "Refresh requested",
                    }
                } else {
                    "Refresh requested"
                };
                self.toast(message, None);
            }
            Err(e) => self.error(
                ErrorKind::Storage,
                "refresh from server",
                Some(e.to_string()),
            ),
        }
    }

    // -- library sync ----------------------------------------------------------------

    /// Start a sync when one is due (or now, when forced) and none is
    /// running. `force`: asked for by the user (or just signed in), so it
    /// runs now whatever the timers say.
    pub(crate) fn maybe_start_sync(&mut self, full: bool, force: bool) {
        self.start_sync_if_due(full, force, None);
    }

    /// On launch: refresh the library unless it was refreshed in the last
    /// [`LAUNCH_SYNC_AFTER_MS`] (or the refresh interval, if shorter).
    pub(crate) fn maybe_start_sync_on_launch(&mut self) {
        self.start_sync_if_due(false, false, Some(LAUNCH_SYNC_AFTER_MS));
    }

    pub(crate) fn sync_interval_ms(&self) -> f64 {
        self.settings
            .get_i64(crate::settings::keys::LIBRARY_SYNC_INTERVAL_MINUTES) as f64
            * 60_000.0
    }

    fn start_sync_if_due(&mut self, full: bool, force: bool, interval_cap_ms: Option<f64>) {
        let Some(s) = self.account.as_ref() else {
            return;
        };
        if s.provider.is_none() || s.sync.is_none() || s.sync_job.is_some() {
            return;
        }
        let account_id = s.info.id.clone();
        let account_id = account_id.as_str();
        // A sync recovered from before a restart (the account doesn't hold
        // it) runs first.
        if self.jobs.has_active(JobKind::LibrarySync).unwrap_or(false) {
            return;
        }
        let now = self.now();
        if !force && now < s.sync_retry_at {
            return;
        }
        let cursor: SyncCursor = self
            .db
            .saved_state_get(&SyncCursor::key(account_id))
            .ok()
            .flatten()
            .unwrap_or_default();
        let mut interval_ms = self.sync_interval_ms();
        if let Some(cap) = interval_cap_ms {
            interval_ms = interval_ms.min(cap);
        }
        let reconcile_ms =
            self.settings
                .get_i64(crate::settings::keys::LIBRARY_FULL_RECONCILE_DAYS) as f64
                * 86_400_000.0;
        let last = cursor
            .last_incremental_at
            .or(cursor.last_full_at)
            .unwrap_or(0.0);
        // A reconcile re-reads the whole library: with data saver on a
        // metered connection, a due one waits for an unmetered connection
        // (the first sync, which has no mirror yet, does not wait).
        let full_due = match cursor.last_full_at {
            None => true,
            Some(t) => now - t >= reconcile_ms && !self.data_saver_active(),
        };
        let due = force || cursor.in_progress() || now - last >= interval_ms || full_due;
        if !due {
            return;
        }
        if self
            .network
            .as_ref()
            .is_some_and(|n| n.kind == NetworkKind::Offline)
        {
            return;
        }
        if let Err(e) = self.submit_sync(account_id, full || full_due) {
            self.error(ErrorKind::Storage, "start sync", Some(e.to_string()));
        }
    }

    fn submit_sync(&mut self, account_id: &str, full: bool) -> crate::db::DbResult<()> {
        let payload = serde_json::to_string(&SyncJobPayload {
            full,
            account_id: Some(account_id.to_string()),
        })
        .unwrap_or_default();
        let label = if full {
            "Full sync".to_string()
        } else {
            "Quick sync".to_string()
        };
        let id = self
            .jobs
            .submit(JobSpec::new(JobKind::LibrarySync, label).payload(payload))?;
        if let Some(s) = self.account.as_mut() {
            s.sync_job.get_or_insert(id);
        }
        Ok(())
    }

    pub(crate) fn on_sync_progress(&mut self, p: SyncProgress) {
        let newly_ready: Vec<String> = match self.account_with_id(&p.server_id) {
            Some(s) => p
                .ready_tables
                .iter()
                .filter(|t| !s.ready_tables.contains(t))
                .cloned()
                .collect(),
            None => vec![],
        };
        if let Some(s) = self.account_with_id_mut(&p.server_id) {
            for t in &newly_ready {
                s.ready_tables.push(t.clone());
            }
        }
        if !newly_ready.is_empty() {
            self.emit(Event::LibraryChanged {
                server_id: p.server_id.clone(),
                tables: newly_ready,
                ids: vec![],
            });
        }
        if p.finished {
            let now = self.now();
            let db = self.db.clone();
            if let Some(s) = self.account_with_id_mut(&p.server_id) {
                s.info.last_sync = Some(now);
                let _ = db.set_account_last_sync(&s.info.id, now);
            }
            // A sync that changed nothing (the usual periodic one) leaves every screen as
            // it is. Without the account's sync to ask, assume it did.
            let changed = self
                .account_with_id(&p.server_id)
                .and_then(|s| s.sync.as_ref())
                .is_none_or(|s| s.take_changed());
            if changed {
                self.emit(Event::LibraryChanged {
                    server_id: p.server_id.clone(),
                    tables: vec![],
                    ids: vec![],
                });
            }
            // The last sync time.
            self.emit_account();
            // The local saved list's stars and snapshot rows are redone
            // over the changed mirror.
            if changed && !self.local_saved_sources().is_empty() {
                self.apply_local_saved();
            }
            self.reconcile_playlist_pins();
            // Pins and the mirror are keyed by the account's source (YouTube
            // Music's is "ytm", not the account id).
            let source = self
                .account_with_id(&p.server_id)
                .map(|s| s.info.source.clone())
                .unwrap_or_else(|| p.server_id.clone());
            self.reconcile_synced_pins(&source);
            // Pins restored from a version-10 backup come without their
            // jobs: plan their wanted tracks after the account's first
            // sync, once (a job the user cancelled or that failed since is
            // theirs to retry).
            let replan = crate::db::restore_v10::replan_key(&p.server_id);
            if matches!(self.db.saved_state_get_raw(&replan), Ok(Some(_))) {
                match self.downloads.replan_wanted(&source) {
                    Ok(specs) => {
                        for spec in specs {
                            if let Err(e) = self.jobs.submit(spec) {
                                self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                            }
                        }
                        let _ = self.db.saved_state_delete(&replan);
                    }
                    Err(e) => self.log("warn", format!("planning restored downloads: {e}")),
                }
            }
            // Cached audio of tracks whose file changed on the server is stale.
            match self.downloads.invalidate_changed_sources() {
                Ok(changed) if !changed.is_empty() => self.on_stream_cache_changed(changed),
                Ok(_) => {}
                Err(e) => self.log("warn", format!("stream cache invalidation: {e}")),
            }
            // The queue view may have been rendered from bare summaries.
            self.emit_queue();
        }
        self.sync_progress = Some(p.clone());
        self.emit(Event::SyncProgress { progress: p });
    }

    /// After a source's sync: album pins take the albums' changes, and
    /// pinned tracks gone from the server or changed there are dropped or
    /// fetched again ([`crate::downloads::Downloads::reconcile_after_sync`]),
    /// on the blocking pool (it reads every album pin's songs). Asked again
    /// while one runs for the source, it runs once more after it.
    fn reconcile_synced_pins(&mut self, source: &str) {
        if let Some(again) = self.pin_reconciles.get_mut(source) {
            *again = true;
            return;
        }
        self.pin_reconciles.insert(source.to_string(), false);
        // Its writes stop at a logout; so does what it planned.
        let epoch = self.db.account_epoch();
        let downloads = self.downloads.in_account_epoch(epoch);
        let tx = self.tx.clone();
        let source = source.to_string();
        self.spawn(async move {
            let s = source.clone();
            let done = tokio::task::spawn_blocking(move || {
                downloads
                    .reconcile_after_sync(&s)
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(ActorMsg::Internal(Internal::PinsReconciled {
                source,
                epoch,
                done,
            }));
        });
    }

    /// `Internal::PinsReconciled`: submit the fetches, show what changed.
    pub(crate) fn on_pins_reconciled(
        &mut self,
        source: String,
        epoch: u64,
        done: Result<(Vec<crate::jobs::JobSpec>, bool), String>,
    ) {
        let again = self.pin_reconciles.remove(&source).unwrap_or(false);
        let current = self.account_source().as_deref() == Some(source.as_str());
        // Logged out while it ran off the loop (the next account may have
        // the same source: YouTube Music's is always `ytm`): its pins and
        // jobs are gone, and nothing it planned may be fetched. One the
        // next account asked for meanwhile still runs.
        if epoch != self.db.account_epoch() || !current {
            if again && current {
                self.reconcile_synced_pins(&source);
            }
            return;
        }
        match done {
            Ok((specs, changed)) => {
                for spec in specs {
                    if let Err(e) = self.jobs.submit(spec) {
                        self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                    }
                }
                if changed {
                    let pins = self.pins();
                    self.emit(Event::PinsChanged { pins });
                    let storage = self.storage_summary();
                    self.emit(Event::StorageChanged { storage });
                }
            }
            Err(e) => self.log("warn", format!("reconcile pins after sync: {e}")),
        }
        if again {
            self.reconcile_synced_pins(&source);
        }
    }

    pub(crate) fn reconcile_playlist_pins(&mut self) {
        let mut changed = false;
        if let Some(sid) = self.account_source() {
            let pins = self.downloads.pins(&sid).unwrap_or_default();
            for pin in pins {
                if let PinTarget::Playlist { id } = &pin.target {
                    match self.downloads.reconcile_playlist(&sid, id) {
                        Ok(Some(spec)) => {
                            changed = true;
                            if let Err(e) = self.jobs.submit(spec) {
                                self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => self.log("warn", format!("reconcile playlist pin: {e}")),
                    }
                }
            }
        }
        if changed {
            let pins = self.pins();
            self.emit(Event::PinsChanged { pins });
        }
    }

    // -- outbox -----------------------------------------------------------------------

    /// Flush the outbox now (bounded to one in flight); pending entries are
    /// retried from the tick. Entries go to the account's provider; while it
    /// is offline they wait for a later flush.
    pub(crate) fn schedule_flush(&mut self) {
        if self.flush_in_flight {
            return;
        }
        let Some(provider) = self.provider() else {
            return;
        };
        if self
            .network
            .as_ref()
            .is_some_and(|n| n.kind == NetworkKind::Offline)
        {
            return;
        }
        if self.outbox.pending_count().unwrap_or(0) == 0 {
            return;
        }
        self.flush_in_flight = true;
        let outbox = self.outbox.account_scoped();
        let tx = self.tx.clone();
        self.spawn(async move {
            let total = outbox.flush(provider.as_ref(), 100).await.ok();
            let _ = tx.send(ActorMsg::Internal(Internal::OutboxFlushed {
                report: total,
            }));
        });
    }

    pub(crate) fn on_outbox_flushed(&mut self, report: Option<crate::outbox::FlushReport>) {
        self.flush_in_flight = false;
        let Some(report) = report else { return };
        if !report.failed.is_empty() {
            for (entry, error) in &report.failed {
                let _ = self.jobs.add_problem(
                    None,
                    "A change could not be saved to the server",
                    Some(&format!("{error} (outbox entry {entry})")),
                    Some(RetryAction::Resubmit {
                        kind: JobKind::OutboxFlush,
                        label: "Retry pending changes".into(),
                        payload: r#"{"retryFailed":true}"#.into(),
                        items: vec![],
                    }),
                );
            }
        }
        if report.applied > 0
            || !report.conflicts.is_empty()
            || !report.created_playlists.is_empty()
        {
            let mut tables = vec!["tracks".into(), "albums".into()];
            if !report.created_playlists.is_empty() {
                tables.push("playlists".into());
            }
            for sid in &report.servers {
                self.emit(Event::LibraryChanged {
                    server_id: sid.clone(),
                    tables: tables.clone(),
                    ids: vec![],
                });
            }
        }
        if !report.playlists.is_empty() {
            // The server's answer (its order after a rebase, a created
            // playlist's id) is the truth: show it and share it.
            self.announce_playlists(&report.playlists, true);
        }
        if report.deferred == 0
            && self
                .outbox
                .pending_count_for(self.provider().map(|p| p.source().to_string()).as_slice())
                .unwrap_or(0)
                > 0
        {
            // More was queued while flushing.
            self.schedule_flush();
        }
    }

    /// The platform reports the device's network.
    pub(crate) fn set_network_state(&mut self, state: NetworkState) {
        self.device_network = Some(state);
        self.apply_network();
    }

    /// The network the core acts on: the device's, or none at all while
    /// offline mode is on.
    pub(crate) fn effective_network(&self) -> Option<NetworkState> {
        if self
            .settings
            .get_bool(crate::settings::keys::NETWORK_OFFLINE_MODE)
        {
            return Some(NetworkState {
                kind: NetworkKind::Offline,
                metered: false,
                network_id: None,
            });
        }
        self.device_network.clone()
    }

    /// Data saver is in force: the connection is metered and
    /// `network.dataSaver` is on.
    pub(crate) fn data_saver_active(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(|n| n.metered && n.kind != NetworkKind::Offline)
            && self
                .settings
                .get_bool(crate::settings::keys::NETWORK_DATA_SAVER)
    }

    /// Hold back the jobs the network does not allow now: everything that
    /// needs the server while offline, and downloads on a metered connection
    /// with `downloads.wifiOnly`. They wait queued and start by themselves
    /// once allowed.
    pub(crate) fn apply_job_holds(&mut self) {
        let offline = self.is_offline().then_some(JobWait::Offline);
        for kind in NETWORK_JOB_KINDS {
            self.jobs.set_hold(kind, offline);
        }
        let metered = self.network.as_ref().is_some_and(|n| n.metered)
            && self
                .settings
                .get_bool(crate::settings::keys::DOWNLOADS_WIFI_ONLY);
        let was_held = self.jobs.hold(JobKind::Download);
        self.jobs.set_hold(
            JobKind::Download,
            offline.or(metered.then_some(JobWait::Metered)),
        );
        let held = self.jobs.hold(JobKind::Download);
        self.jobs.set_hold(JobKind::ArtworkPrefetch, held);
        self.jobs.set_hold(JobKind::LyricsPrefetch, held);
        if was_held.is_some() && held.is_none() {
            // Covers wait with the downloads they belong to.
            self.keep_download_covers();
        }
        if was_held != held && self.started {
            // Pins show whether they wait, and why.
            let pins = self.pins();
            if pins.iter().any(|p| p.state != PinState::Done) {
                self.emit(Event::PinsChanged { pins });
            }
        }
    }

    /// Act on a change of [`Self::effective_network`]: the device's network
    /// moved, or offline mode was switched. Nothing happens when it is the
    /// same as before (a platform may report the same state again).
    pub(crate) fn apply_network(&mut self) {
        // Offline mode cuts the server off at the network edge, so nothing
        // (a call site without its own check, a fetch in flight) gets out.
        self.offline_gate.set_offline(
            self.settings
                .get_bool(crate::settings::keys::NETWORK_OFFLINE_MODE),
        );
        let next = self.effective_network();
        if self.network == next {
            self.apply_job_holds();
            return;
        }
        let Some(state) = next else {
            // Offline mode off before the platform reported any network:
            // back to "unknown", which the core treats as online.
            self.network = None;
            self.downloads.set_network(None);
            self.emit(Event::NetworkChanged { network: None });
            self.engine_input(Input::SetLanAvailable(true));
            self.engine_input(Input::SetNetwork { online: true });
            self.apply_job_holds();
            self.on_network_usable();
            self.refresh_next_for_network();
            return;
        };
        let from = self.network.as_ref().map(|n| format!("{:?}", n.kind));
        self.log(
            "info",
            format!(
                "network: {} -> {:?}{}{}",
                from.as_deref().unwrap_or("unknown"),
                state.kind,
                if state.metered { " (metered)" } else { "" },
                if self
                    .device_network
                    .as_ref()
                    .is_some_and(|d| d.kind != state.kind)
                {
                    " (offline mode)"
                } else {
                    ""
                }
            ),
        );
        self.downloads.set_network(Some(state.clone()));
        if self.network.as_ref().map(|n| n.kind) != Some(state.kind) {
            // What failed on the old network may work on this one.
            self.net_fetches.clear_failures();
            // A cover answered from the cache offline is asked for again.
            self.media_art = None;
        }
        self.network = Some(state.clone());
        self.emit(Event::NetworkChanged {
            network: self.network.clone(),
        });
        let online = state.kind != NetworkKind::Offline;
        // Cellular has no local LAN/mDNS; keep LAN enabled on Wi-Fi/Ethernet
        // and Offline (local LAN without internet / offline mode still peers).
        let lan_available = !matches!(
            self.device_network.as_ref().map(|n| n.kind),
            Some(NetworkKind::Cellular)
        );
        self.engine_input(Input::SetLanAvailable(lan_available));
        self.engine_input(Input::SetNetwork { online });
        self.apply_job_holds();
        if online {
            self.on_network_usable();
        } else {
            self.mark_prefetch_check();
        }
        self.refresh_next_for_network();
    }

    /// A network to use (another one, or back from offline): what failed
    /// or waited for one runs now.
    fn on_network_usable(&mut self) {
        self.mark_prefetch_check();
        // Prefetches that failed on the old network are due now.
        self.prefetch_retry_now();
        self.last_outbox_retry = self.now();
        self.schedule_flush();
        // A sync that failed on the old network may work on this one.
        if let Some(s) = self.account.as_mut() {
            s.sync_retry_at = 0.0;
        }
        self.maybe_start_sync(false, false);
        // A server installed offline (or whose last probe failed) is
        // verified again now that there is a network.
        if self
            .account
            .as_ref()
            .is_some_and(|s| !s.info.reachable && !s.probing && s.client.is_some())
        {
            self.probe_account();
        }
        // Downloads that failed on the old network (or while the server
        // was down without its probe noticing) are fetched again for the
        // account unless it is known to be unreachable; else when its probe
        // answers. The per-track failure cap bounds the churn.
        self.retry_all_failed_downloads();
        // So are lyrics.
        self.lyrics_failed.clear();
        // Downloads whose covers were never kept (or failed) get them now.
        self.keep_download_covers();
        self.clear_offline_skips();
    }

    /// Plan the failed tracks of the account's pins (its source's) again: a
    /// network to use, the account reachable again, or just signed in. Not
    /// while signed out (no provider) or unreachable; only failures a retry
    /// may fix.
    pub(crate) fn retry_all_failed_downloads(&mut self) {
        let Some(sid) = self
            .account
            .as_ref()
            .filter(|s| s.provider.is_some() && s.info.reachable)
            .map(|s| s.info.source.clone())
        else {
            return;
        };
        match self.downloads.replan_failed(&sid) {
            Ok(specs) => {
                for spec in specs {
                    if let Err(e) = self.jobs.submit(spec) {
                        self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                    }
                }
            }
            Err(e) => self.log("warn", format!("retrying failed downloads: {e}")),
        }
    }

    /// The stream URL may change with the network's transcoding profile,
    /// and offline or data saver change what is loaded ahead.
    fn refresh_next_for_network(&mut self) {
        if self.playback.loaded && self.owns_transport() {
            self.refresh_next();
        }
    }
}

#[cfg(test)]
mod url_tests {
    use super::validate_server_url;

    #[test]
    fn only_plain_http_urls_with_a_host_are_accepted() {
        assert!(validate_server_url("https://music.example/").is_ok());
        assert!(validate_server_url("http://192.168.1.10:4533").is_ok());
        assert!(validate_server_url("https://music.example/navidrome/").is_ok());
        for bad in [
            "mailto:x@y",
            "data:text/plain,x",
            "javascript:alert(1)",
            "ftp://music.example/",
            "ws://music.example/",
            "http://alice:pw@music.example/",
            "http://alice@music.example/",
            "http:///rest",
            "music.example",
            "",
        ] {
            assert!(validate_server_url(bad).is_err(), "{bad}");
        }
    }
}
