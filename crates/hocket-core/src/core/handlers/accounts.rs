//! Accounts (the registry, credentials, the capability probe, priority
//! order), library sync scheduling, job runners and the outbox flusher.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// `saved_state` key prefix of an account purge not yet finished.
const PURGE_KEY_PREFIX: &str = "purge:";

fn purge_key(server_id: &str) -> String {
    format!("{PURGE_KEY_PREFIX}{server_id}")
}

/// Removed accounts whose data is being purged in the background, by server
/// id: the purge's generation and its stop flag.
#[derive(Default)]
pub(crate) struct Purges {
    running: HashMap<String, (u64, Arc<AtomicBool>)>,
    next: u64,
}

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
const NETWORK_JOB_KINDS: [JobKind; 7] = [
    JobKind::LibrarySync,
    JobKind::BulkRating,
    JobKind::BulkLove,
    JobKind::PlaylistImport,
    JobKind::OutboxFlush,
    JobKind::ArtworkPrefetch,
    JobKind::LyricsPrefetch,
];

/// Deterministic server id from the identity the device authenticated with.
pub fn server_id_for(url: &str, username: &str) -> String {
    crate::connect::wire::account_id_for_scope(&scope_key(url, username))
}

/// A server URL from `AddAccount`: `http(s)://` with a host and no embedded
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
    pub(crate) fn add_account(&mut self, setup: AccountSetup) {
        match setup {
            AccountSetup::Navidrome {
                url,
                username,
                password,
                name,
            } => self.add_navidrome(url, username, password, name),
            AccountSetup::YoutubeMusic { cookies, js_host } => {
                self.add_youtube_music(cookies, js_host)
            }
        }
    }

    fn add_navidrome(
        &mut self,
        url: String,
        username: String,
        password: Secret,
        name: Option<String>,
    ) {
        let base = match validate_server_url(&url) {
            Ok(u) => u,
            Err(e) => {
                self.toast(format!("Invalid server URL: {e}"), None);
                return;
            }
        };
        let id = server_id_for(&url, &username);
        let name = name
            .filter(|n| !n.is_empty())
            .or_else(|| base.host_str().map(str::to_string))
            .unwrap_or_else(|| url.clone());
        let transport = match ReqwestTransport::new(
            &format!("hocket/{}", self.cfg.app_version),
            std::time::Duration::from_secs(30),
        ) {
            Ok(t) => Arc::new(t),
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
        // An account this device already authenticated with (persisted row,
        // capabilities known): install it now so downloads play offline, and
        // verify in the background. A failed probe keeps it installed.
        let persisted = match self.accounts.get(&id) {
            Some(s) => Some(s.info.clone()),
            None => self
                .db
                .accounts()
                .ok()
                .and_then(|list| list.into_iter().find(|s| s.id == id)),
        };
        if let Some(mut info) = persisted {
            info.name = name;
            info.reachable = false;
            self.pending_accounts.remove(&id);
            self.install_account(
                info,
                client.clone() as Arc<dyn SubsonicApi>,
                Some(client),
                Some(password),
                false,
            );
            self.probe_account(&id);
            return;
        }
        let info = AccountInfo {
            id: id.clone(),
            kind: AccountKind::Navidrome,
            priority: self.accounts.next_priority(),
            source: id.clone(),
            url: url.clone(),
            username: username.clone(),
            name,
            ..Default::default()
        };
        // Verify first: a new account is only persisted, announced and synced
        // once the probe accepts the credentials.
        self.pending_accounts.insert(
            id.clone(),
            PendingAccount {
                info,
                client: client.clone(),
                password,
            },
        );
        self.spawn_probe(id, client);
    }

    fn spawn_probe(&mut self, account_id: AccountId, client: Arc<Client>) {
        let tx = self.tx.clone();
        self.spawn(async move {
            let result = client.probe().await.map_err(|e| (e.kind(), e.to_string()));
            let _ = tx.send(ActorMsg::Internal(Internal::Probed { account_id, result }));
        });
    }

    /// A server supplied at construction (tests): already authenticated.
    pub(crate) fn attach_preset_server(&mut self, preset: PresetServer) {
        let id = preset.api.server_id().to_string();
        let username = preset
            .api
            .username()
            .unwrap_or_else(|| preset.username.clone());
        let priority = self
            .accounts
            .get(&id)
            .map(|a| a.info.priority)
            .unwrap_or_else(|| self.accounts.next_priority());
        let info = AccountInfo {
            id: id.clone(),
            kind: AccountKind::Navidrome,
            priority,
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
        self.engine = None;
        // The next engine starts without the coordinator's store until a
        // Welcome says otherwise; a fetch in flight is never answered.
        self.on_analysis_store(false);
        self.scope = None;
        self.drop_stash();
        self.drop_snoozes();
        self.drop_album_resumes();
        self.last_doc = None;
    }

    /// The session belongs to the identity: when the identity changed (a
    /// pairing joined another, or a reset made a new one), close the old
    /// session and open the new one's.
    pub(crate) fn rescope_session(&mut self) {
        let want = Some(self.identity.lock().id.clone());
        let open = self.scope.clone().filter(|_| self.engine.is_some());
        if open.is_some() && open != want {
            self.close_session(true);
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
            self.db.clone(),
            api.clone(),
            self.clock.clone(),
            Arc::new(move |p: SyncProgress| {
                let _ = tx.send(ActorMsg::Internal(Internal::SyncProgress(p)));
            }),
        );
        self.install_provider(info, provider, Some(sync), client, password, reachable);
    }

    pub(crate) fn install_provider(
        &mut self,
        mut info: AccountInfo,
        provider: Arc<dyn Provider>,
        sync: Option<LibrarySync>,
        client: Option<Arc<Client>>,
        password: Option<Secret>,
        reachable: bool,
    ) {
        // Back before its old data finished going: that goes first.
        self.finish_purge(&info.id);
        self.finish_purge(&info.source);
        info.features = provider.capabilities();
        if let Err(e) = self.db.upsert_account(&info, self.now()) {
            self.error(ErrorKind::Storage, "save account", Some(e.to_string()));
        }
        let mut state = self
            .accounts
            .take(&info.id)
            .unwrap_or_else(|| AccountState::new(info.clone()));
        let account_id = info.id.clone();
        state.info = info;
        state.info.reachable = reachable;
        state.provider = Some(provider);
        state.client = client;
        if password.is_some() {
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
        self.accounts.insert(state);
        self.providers_changed();
        self.credentials_changed();
        let accounts = self.account_infos();
        self.emit(Event::AccountsChanged { accounts });
        if self.started {
            self.register_job_runners();
            if reachable {
                // Just signed in (or verified): its library now, and the
                // downloads that failed while it wasn't (YouTube Music is
                // installed reachable, with no probe to answer).
                self.maybe_start_sync_for(&account_id, false, true);
                self.retry_failed_downloads(&account_id);
            } else {
                // Reinstalled from its saved row (every launch replays the
                // credentials): a launch refresh, unless it is recent.
                self.start_sync_if_due(&account_id, false, false, Some(LAUNCH_SYNC_AFTER_MS));
            }
            self.schedule_flush();
            if !self.playback.loaded && self.playback.want_playing {
                self.ensure_current_loaded();
            }
        }
    }

    /// The set of providers changed: hand it to the background readers.
    fn providers_changed(&mut self) {
        if let Some(p) = &self.stream_reader {
            p.set_providers(self.accounts.providers());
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

    pub(crate) fn remove_account(&mut self, account_id: AccountId) {
        let Some(removed) = self.accounts.take(&account_id) else {
            return;
        };
        // What plays came from the account going away (a track names its
        // source; unless another account still provides that source).
        let source = removed.info.source.clone();
        let source_gone = self.accounts.for_source(&source).is_none();
        if self
            .playback
            .track
            .as_ref()
            .is_some_and(|t| t.server_id == account_id || (source_gone && t.server_id == source))
        {
            self.unload();
        }
        // Its syncs (and their problems) must not read as another account's.
        if let Some(job) = removed.sync_job.clone() {
            let _ = self.jobs.cancel(&job);
        }
        if self.accounts.is_empty() {
            if let Err(e) = self.jobs.forget_kind(JobKind::LibrarySync) {
                self.log("warn", format!("forget sync jobs: {e}"));
            }
        }
        self.providers_changed();
        self.prefetch_tick(self.now());
        self.forget_account_data(&account_id);
        // The last account of a shared source (YouTube Music's `ytm`) takes
        // the source's mirror, pins and outbox with it.
        let source = removed.info.source.clone();
        if source != account_id && self.accounts.for_source(&source).is_none() {
            self.forget_account_data(&source);
        }
        self.persist_priorities();
        self.credentials_changed();
        if self.started {
            self.register_job_runners();
        }
        // The groups are redone now, without the account's priority (a
        // song it was the representative of shows another copy at once),
        // and again once its rows are gone (`on_account_purged`).
        self.relink();
        self.redo_records_after_next_sync();
        self.emit_everything(false);
    }

    /// The Mixed playlists and Hocket library stars are redone over the mirror when a sync
    /// finishes having changed it; after a change of accounts, the next one redoes them anyway.
    fn redo_records_after_next_sync(&self) {
        for s in self.accounts.iter() {
            if let Some(sync) = &s.sync {
                sync.mark_changed();
            }
        }
    }

    /// Drop what a removed account (or source) kept: its download jobs and
    /// its row, pins and outbox now; its downloaded and cached files, then
    /// its mirror and history, in the background ([`Actor::purge_later`]).
    fn forget_account_data(&mut self, server_id: &str) {
        for job in self.downloads.account_jobs(server_id).unwrap_or_default() {
            let _ = self.jobs.cancel(&job);
        }
        if let Err(e) = self.db.forget_account(server_id) {
            self.error(ErrorKind::Storage, "remove account", Some(e.to_string()));
        }
        // Its files leave its folders now: the purge deletes only them, so
        // the account installed again before it ends keeps its new files.
        if let Err(e) = self.downloads.trash_account_files(server_id) {
            self.log("warn", format!("remove account files: {e}"));
        }
        self.purge_later(server_id.to_string());
    }

    /// Remove a removed account's files and rows off the loop, in chunks
    /// (a big library's rows take long to delete). Recorded under
    /// [`purge_key`] until done, so a purge cut short by the app closing
    /// resumes at the next start ([`Actor::resume_purges`]).
    pub(crate) fn purge_later(&mut self, server_id: String) {
        if let Err(e) =
            self.db
                .saved_state_set_raw(&purge_key(&server_id), "true", self.clock.as_ref())
        {
            self.log("warn", format!("record account purge: {e}"));
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.purges.next += 1;
        let generation = self.purges.next;
        if let Some((_, old)) = self
            .purges
            .running
            .insert(server_id.clone(), (generation, stop.clone()))
        {
            old.store(true, Ordering::SeqCst);
        }
        let db = self.db.clone();
        let downloads = self.downloads.clone();
        let tx = self.tx.clone();
        self.spawn(async move {
            let id = server_id.clone();
            let done = tokio::task::spawn_blocking(move || {
                // What its removal moved aside (`trash_account_files`). A
                // failure leaves the purge recorded, for the next start.
                let trash = downloads
                    .empty_account_trash(&id, &stop)
                    .map_err(|e| format!("remove account files: {e}"));
                if stop.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                let rows = db
                    .purge_account_rows(&id, &stop)
                    .map_err(|e| format!("remove account rows: {e}"))?;
                trash.map(|()| rows)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(ActorMsg::Internal(Internal::AccountPurged {
                server_id,
                generation,
                done,
            }));
        });
    }

    /// `Internal::AccountPurged`.
    pub(crate) fn on_account_purged(
        &mut self,
        server_id: String,
        generation: u64,
        done: Result<bool, String>,
    ) {
        if self
            .purges
            .running
            .get(&server_id)
            .is_some_and(|(g, _)| *g == generation)
        {
            self.purges.running.remove(&server_id);
        }
        match done {
            // Stopped: the account came back, and `finish_purge` did the rest.
            Ok(false) => {}
            Ok(true) => {
                if !self.purges.running.contains_key(&server_id) {
                    let _ = self.db.saved_state_delete(&purge_key(&server_id));
                }
                self.relink();
                self.emit(Event::LibraryChanged {
                    server_id: String::new(),
                    tables: vec![],
                    ids: vec![],
                });
                let storage = self.storage_summary();
                self.emit(Event::StorageChanged { storage });
            }
            // Left recorded: the next start tries again. The groups are
            // redone anyway, without the account.
            Err(e) => {
                self.error(ErrorKind::Storage, "remove account", Some(e));
                self.relink();
            }
        }
    }

    /// An account (or source) is installed while its old data is still
    /// being purged, or a purge was left unfinished: stop the background
    /// one and finish here, before anything of the new account is written.
    fn finish_purge(&mut self, server_id: &str) {
        let running = self.purges.running.remove(server_id);
        if let Some((_, stop)) = &running {
            stop.store(true, Ordering::SeqCst);
        }
        let key = purge_key(server_id);
        if running.is_none() && !matches!(self.db.saved_state_get_raw(&key), Ok(Some(_))) {
            return;
        }
        if let Err(e) = self.downloads.remove_account_files(server_id) {
            self.log("warn", format!("remove account files: {e}"));
        }
        // Waits for the writer, so the background purge's chunk in flight
        // lands first; its next one sees `stop`.
        match self
            .db
            .purge_account_rows(server_id, &AtomicBool::new(false))
        {
            Ok(_) => {
                let _ = self.db.saved_state_delete(&key);
            }
            Err(e) => self.error(ErrorKind::Storage, "remove account", Some(e.to_string())),
        }
    }

    /// At start: purges the app closed in the middle of carry on, and the
    /// trash no recorded purge will empty is deleted (off the loop).
    pub(crate) fn resume_purges(&mut self) {
        let recorded: HashSet<String> = self
            .db
            .saved_state_keys(PURGE_KEY_PREFIX)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|k| k.strip_prefix(PURGE_KEY_PREFIX).map(str::to_string))
            .collect();
        let downloads = self.downloads.clone();
        let purging = recorded.clone();
        self.spawn(async move {
            let swept = tokio::task::spawn_blocking(move || downloads.sweep_trash(&purging)).await;
            if let Ok(Err(e)) = swept {
                tracing::warn!(error = %e, "deleting removed accounts' leftover files");
            }
        });
        for id in recorded {
            if !self.accounts.contains(&id) {
                self.purge_later(id);
            }
        }
    }

    pub(crate) fn reorder_accounts(&mut self, ids: Vec<AccountId>) {
        self.accounts.reorder(&ids);
        self.persist_priorities();
        self.relink();
        self.redo_records_after_next_sync();
        self.providers_changed();
        if self.started {
            self.register_job_runners();
        }
        let accounts = self.account_infos();
        self.emit(Event::AccountsChanged { accounts });
    }

    fn persist_priorities(&mut self) {
        let order = self.accounts.ids();
        if let Err(e) = self.db.set_account_priorities(&order) {
            self.error(
                ErrorKind::Storage,
                "save account order",
                Some(e.to_string()),
            );
        }
    }

    pub(crate) fn probe_account(&mut self, account_id: &str) {
        let Some(s) = self.accounts.get_mut(account_id) else {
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
        let Some(s) = self.accounts.get_mut(account_id) else {
            return;
        };
        s.probing = true;
        self.spawn_probe(account_id.to_string(), client);
    }

    pub(crate) fn on_probed(
        &mut self,
        account_id: AccountId,
        result: Result<ServerCapabilities, (ErrorKind, String)>,
    ) {
        if let Some(pending) = self.pending_accounts.remove(&account_id) {
            match result {
                Ok(caps) => {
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
        let Some(s) = self.accounts.get_mut(&account_id) else {
            return;
        };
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
        let accounts = self.account_infos();
        self.emit(Event::AccountsChanged { accounts });
        if self
            .accounts
            .get(&account_id)
            .is_some_and(|s| s.info.reachable)
        {
            // Art answered from the cache while the server was away is
            // asked for again now.
            self.media_art = None;
            self.emit_media_session();
            self.keep_download_covers();
            if !was_reachable {
                // Downloads that failed while it was away are fetched now.
                self.retry_failed_downloads(&account_id);
                // Pages answered without the server while it was away
                // (notes, top songs) ask again; what failed is tried again.
                self.net_fetches.clear_failures();
                let source = self
                    .accounts
                    .get(&account_id)
                    .map(|s| s.info.source.clone())
                    .unwrap_or_else(|| account_id.clone());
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

    fn probe_failed(&mut self, account_id: &str, kind: ErrorKind, detail: String) {
        let message = match kind {
            ErrorKind::Auth => "Wrong username or password",
            ErrorKind::Network => "Couldn't reach the server",
            _ => "The server refused the request",
        };
        self.toast(format!("{message}: {detail}"), None);
        self.emit(Event::Error {
            kind,
            message: message.into(),
            detail: Some(detail),
            account_id: Some(account_id.to_string()),
        });
    }

    pub(crate) fn account_infos(&self) -> Vec<AccountInfo> {
        self.accounts
            .iter()
            .map(|s| {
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
            .collect()
    }

    // -- jobs -----------------------------------------------------------------------

    pub(crate) fn register_job_runners(&mut self) {
        let providers = self.accounts.providers();
        if providers.is_empty() {
            return;
        }
        let syncs: HashMap<AccountId, Arc<LibrarySync>> = self
            .accounts
            .iter()
            .filter_map(|a| a.sync.clone().map(|s| (a.info.id.clone(), s)))
            .collect();
        self.jobs.register(
            JobKind::LibrarySync,
            1,
            Arc::new(LibrarySyncRunner::new(syncs)),
        );
        self.jobs.register(
            JobKind::OutboxFlush,
            1,
            Arc::new(OutboxFlushRunner::new(
                self.outbox.clone(),
                providers.clone(),
            )),
        );
        self.jobs.register(
            JobKind::Download,
            2,
            Arc::new(
                DownloadRunner::new(self.downloads.clone(), providers).with_covers(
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
        // A finished sync frees its account for the next; a finished
        // download updates the pins.
        let mut sync_finished = false;
        let now = self.now();
        let interval_ms = self.sync_interval_ms();
        for s in self.accounts.iter_mut() {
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
                        s.sync_job = None;
                        sync_finished = true;
                    }
                }
            }
        }
        if sync_finished {
            // Accounts waiting behind it (syncs run one at a time).
            self.maybe_start_sync(false, false);
        }
        let progressed = self.downloads_progressed(jobs);
        if self.downloads_newly_finished(jobs) {
            let pins = self.pins();
            self.emit(Event::PinsChanged { pins });
            let storage = self.storage_summary();
            self.emit(Event::StorageChanged { storage });
            for sid in self.accounts.ids() {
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

    // -- library sync ----------------------------------------------------------------

    /// Start a sync for every account that is due (or all, when forced) and
    /// has none running. Syncs run one at a time; the rest queue.
    pub(crate) fn maybe_start_sync(&mut self, full: bool, force: bool) {
        for id in self.accounts.ids() {
            self.maybe_start_sync_for(&id, full, force);
        }
    }

    /// On launch: refresh the library unless it was refreshed in the last
    /// [`LAUNCH_SYNC_AFTER_MS`] (or the refresh interval, if shorter).
    pub(crate) fn maybe_start_sync_on_launch(&mut self) {
        for id in self.accounts.ids() {
            self.start_sync_if_due(&id, false, false, Some(LAUNCH_SYNC_AFTER_MS));
        }
    }

    /// `force`: asked for by the user (or a new account), so it runs now
    /// whatever the timers say.
    pub(crate) fn maybe_start_sync_for(&mut self, account_id: &str, full: bool, force: bool) {
        self.start_sync_if_due(account_id, full, force, None);
    }

    pub(crate) fn sync_interval_ms(&self) -> f64 {
        self.settings
            .get_i64(crate::settings::keys::LIBRARY_SYNC_INTERVAL_MINUTES) as f64
            * 60_000.0
    }

    fn start_sync_if_due(
        &mut self,
        account_id: &str,
        full: bool,
        force: bool,
        interval_cap_ms: Option<f64>,
    ) {
        let Some(s) = self.accounts.get(account_id) else {
            return;
        };
        if s.provider.is_none() || s.sync.is_none() || s.sync_job.is_some() {
            return;
        }
        // A sync recovered from before a restart (no account holds it) runs
        // first.
        let tracked = self.accounts.iter().any(|a| a.sync_job.is_some());
        if !tracked && self.jobs.has_active(JobKind::LibrarySync).unwrap_or(false) {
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
        let full = full || full_due;
        let payload = serde_json::to_string(&SyncJobPayload {
            full,
            account_id: Some(account_id.to_string()),
        })
        .unwrap_or_default();
        let label = match (full, self.accounts.len() > 1) {
            (true, false) => "Full library sync".to_string(),
            (false, false) => "Library sync".to_string(),
            (true, true) => format!("Full library sync: {}", s.info.name),
            (false, true) => format!("Library sync: {}", s.info.name),
        };
        match self
            .jobs
            .submit(JobSpec::new(JobKind::LibrarySync, label).payload(payload))
        {
            Ok(id) => {
                if let Some(s) = self.accounts.get_mut(account_id) {
                    s.sync_job = Some(id);
                }
            }
            Err(e) => self.error(ErrorKind::Storage, "start sync", Some(e.to_string())),
        }
    }

    pub(crate) fn on_sync_progress(&mut self, p: SyncProgress) {
        let newly_ready: Vec<String> = match self.accounts.get(&p.server_id) {
            Some(s) => p
                .ready_tables
                .iter()
                .filter(|t| !s.ready_tables.contains(t))
                .cloned()
                .collect(),
            None => vec![],
        };
        if let Some(s) = self.accounts.get_mut(&p.server_id) {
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
            if let Some(s) = self.accounts.get_mut(&p.server_id) {
                s.info.last_sync = Some(now);
                let _ = self.db.set_account_last_sync(&s.info.id, now);
            }
            // A sync that changed nothing (the usual periodic one) leaves every screen as
            // it is. Without the account's sync to ask, assume it did.
            let changed = self
                .accounts
                .get(&p.server_id)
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
            let accounts = self.account_infos();
            self.emit(Event::AccountsChanged { accounts });
            // New songs may have copies elsewhere; the Hocket library's
            // stars and the Mixed playlists' rows are redone over the mirror
            // (as they were, when it is unchanged).
            if changed {
                self.apply_library_records();
            }
            self.reconcile_playlist_pins();
            // Pins and the mirror are keyed by the account's source (YouTube
            // Music's is "ytm", not the account id).
            let source = self
                .accounts
                .get(&p.server_id)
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
        let downloads = self.downloads.clone();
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
                done,
            }));
        });
    }

    /// `Internal::PinsReconciled`: submit the fetches, show what changed.
    pub(crate) fn on_pins_reconciled(
        &mut self,
        source: String,
        done: Result<(Vec<crate::jobs::JobSpec>, bool), String>,
    ) {
        let again = self.pin_reconciles.remove(&source).unwrap_or(false);
        // Removed while it ran off the loop: its pins and jobs are gone, and
        // nothing it planned may be fetched.
        if !self.accounts.sources().contains(&source) {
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
        // A Mixed playlist that gained a song from another source: pin it
        // there too.
        let mut pinned_mixed: Vec<(PinTarget, bool)> = vec![];
        for sid in self.accounts.sources() {
            for pin in self.downloads.pins(&sid).unwrap_or_default() {
                if matches!(&pin.target, PinTarget::Playlist { id } if self.is_mixed_playlist(id))
                    && !pinned_mixed.iter().any(|(t, _)| *t == pin.target)
                {
                    pinned_mixed.push((pin.target.clone(), pin.transcoded));
                }
            }
        }
        for (target, transcode) in pinned_mixed {
            for sid in self.pin_sources(&target) {
                if let Ok(Some(spec)) = self.downloads.pin(&sid, &target, transcode) {
                    changed = true;
                    if let Err(e) = self.jobs.submit(spec) {
                        self.error(ErrorKind::Storage, "download job", Some(e.to_string()));
                    }
                }
            }
        }
        for sid in self.accounts.sources() {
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
    /// retried from the tick. Each account's entries go to its provider; an
    /// account that is offline keeps its entries for a later flush.
    pub(crate) fn schedule_flush(&mut self) {
        if self.flush_in_flight {
            return;
        }
        let providers = self.accounts.providers();
        if providers.is_empty() {
            return;
        }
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
        let outbox = self.outbox.clone();
        let tx = self.tx.clone();
        self.spawn(async move {
            let mut total: Option<crate::outbox::FlushReport> = None;
            // One provider per source: a source's rows go to its highest-priority account.
            let mut seen = std::collections::HashSet::new();
            for p in providers
                .iter()
                .filter(|p| seen.insert(p.source().to_string()))
            {
                if let Ok(r) = outbox.flush(p.as_ref(), 100).await {
                    total.get_or_insert_with(Default::default).absorb(r);
                }
            }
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
                .pending_count_for(&self.accounts.providers().accounts())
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
        for s in self.accounts.iter_mut() {
            s.sync_retry_at = 0.0;
        }
        self.maybe_start_sync(false, false);
        // A server installed offline (or whose last probe failed) is
        // verified again now that there is a network.
        let stale: Vec<AccountId> = self
            .accounts
            .iter()
            .filter(|s| !s.info.reachable && !s.probing && s.client.is_some())
            .map(|s| s.info.id.clone())
            .collect();
        for id in stale {
            self.probe_account(&id);
        }
        // Downloads that failed on the old network (or while the server
        // was down without its probe noticing) are fetched again for the
        // accounts not known to be unreachable; the others when their probe
        // answers. The per-track failure cap bounds the churn.
        self.retry_all_failed_downloads();
        // So are lyrics.
        self.lyrics_failed.clear();
        // Downloads whose covers were never kept (or failed) get them now.
        self.keep_download_covers();
        self.clear_offline_skips();
    }

    /// [`retry_failed_downloads`](Self::retry_failed_downloads) for every
    /// account signed in and not known to be unreachable.
    pub(crate) fn retry_all_failed_downloads(&mut self) {
        let ids: Vec<AccountId> = self
            .accounts
            .iter()
            .filter(|s| s.provider.is_some() && s.info.reachable)
            .map(|s| s.info.id.clone())
            .collect();
        for id in ids {
            self.retry_failed_downloads(&id);
        }
    }

    /// Plan the failed tracks of the account's pins (its source's) again: a
    /// network to use, the account reachable again, or just signed in. Not
    /// for an account that isn't signed in (no provider) or isn't
    /// reachable; only failures a retry may fix.
    pub(crate) fn retry_failed_downloads(&mut self, account_id: &str) {
        let Some(sid) = self
            .accounts
            .get(account_id)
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
