//! Settings (scope + LWW sync), config backup, audio settings, the action
//! registry customisation and `RunAction`.

use crate::actions::{canonical_id, ActionError};
use crate::api::*;
use crate::connect::engine::Input;
use crate::core::actor::Actor;
use crate::core::handlers::session::DbResolver;
use crate::settings::{keys, ConfigInputs};

impl Actor {
    // -- settings ------------------------------------------------------------------

    pub(crate) fn set_setting_json(&mut self, key: &str, value: &str) {
        let now = self.now();
        match self.settings.set_json(key, value, now) {
            Ok(setting) => self.after_setting_changed(setting, true),
            Err(e) => self.toast_error(setting_error("change", key, &e)),
        }
    }

    pub(crate) fn set_setting_value(&mut self, key: &str, value: serde_json::Value) {
        let now = self.now();
        match self.settings.set_value(key, value, now) {
            Ok(setting) => self.after_setting_changed(setting, true),
            Err(e) => self.toast_error(setting_error("change", key, &e)),
        }
    }

    pub(crate) fn reset_setting(&mut self, key: &str) {
        let now = self.now();
        match self.settings.reset(key, now) {
            Ok(setting) => self.after_setting_changed(setting, true),
            Err(e) => self.toast_error(setting_error("reset", key, &e)),
        }
    }

    /// Logout: synced settings that name the account's albums, playlists,
    /// filters or shelves lose those ids, stamped as never set
    /// ([`crate::settings::Settings::forget_account_ids`]): the next
    /// account's room has its own, and these would be broadcast into it.
    pub(crate) fn forget_account_settings(&mut self) {
        let changed = self.settings.forget_account_ids();
        if changed.is_empty() {
            return;
        }
        self.save_settings();
        for key in changed {
            if let Some(setting) = self.settings.setting(key) {
                self.emit(Event::SettingChanged { setting });
            }
            self.apply_setting_side_effects(key);
        }
    }

    fn after_setting_changed(&mut self, setting: Setting, local: bool) {
        self.save_settings();
        self.emit(Event::SettingChanged {
            setting: setting.clone(),
        });
        self.apply_setting_side_effects(&setting.key);
        if local && setting.scope == SettingScope::AccountSynced && self.settings.sync_enabled() {
            self.engine_input(Input::SettingChanged(setting));
        }
    }

    /// What a changed key means for the running subsystems.
    pub(crate) fn apply_setting_side_effects(&mut self, key: &str) {
        match key {
            keys::QUEUE_SECTION | keys::MENU_OVERRIDES => {
                // "Add to queue" comes and goes with the Queue section; the
                // overrides move or hide menu rows.
                self.emit(Event::ActionsChanged {
                    surface: "contextMenu".into(),
                });
            }
            keys::QUEUE_SAVED_CAP => {
                // Only how many unpinned queues are shown (the document keeps
                // the protocol's own count): show the new number.
                let queues = self.visible_saved_queues();
                self.emit(Event::SavedQueuesChanged { queues });
                // Albums resume from the shown saved queues.
                self.emit_album_resumes();
            }
            keys::AUTOPLAY_SETTINGS => {
                if let (Some(a), Some(s)) = (
                    self.autoplay.as_mut(),
                    self.settings.get_typed::<AutoplaySettings>(key),
                ) {
                    a.set_settings(s);
                }
            }
            keys::AUTOPLAY_CONTEXT_OVERRIDES => {
                let overrides = parse_overrides(&self.settings.get(key));
                if let Some(a) = self.autoplay.as_mut() {
                    a.set_overrides(overrides);
                }
            }
            keys::PLAYBACK_TRANSITIONS => {
                // Off → on may start preloading (gapless off), on → off drops the plan.
                if self.playback.loaded {
                    if self.preloads_next() {
                        self.replan_next();
                    } else {
                        self.refresh_next();
                    }
                }
            }
            keys::AUDIO_SETTINGS => {
                if let Some(a) = self.settings.get_typed::<AudioSettings>(key) {
                    if a != self.audio {
                        let exclusive_changed = a.exclusive != self.audio.exclusive;
                        self.audio = a;
                        self.apply_audio_to_backend();
                        if exclusive_changed {
                            // Exclusive output never mixes.
                            self.replan_next();
                        }
                        self.emit(Event::AudioSettingsChanged {
                            settings: self.audio.clone(),
                        });
                    }
                }
            }
            keys::TRANSCODING_PROFILES => {
                self.apply_transcoding_settings();
                self.mark_prefetch_check();
            }
            keys::LIBRARY_PLAYLIST_FOLDERS => self
                .downloads
                .set_playlist_folders(self.settings.get_bool(key)),
            keys::STORAGE_PREFETCH_ON_MOBILE_DATA => {
                self.apply_storage_settings();
                self.mark_prefetch_check();
            }
            keys::NETWORK_OFFLINE_MODE => self.apply_network(),
            keys::DOWNLOADS_WIFI_ONLY => self.apply_job_holds(),
            keys::NETWORK_DATA_SAVER => {
                // What is loaded ahead depends on it.
                if self.playback.loaded && self.owns_transport() {
                    self.refresh_next();
                }
                self.mark_prefetch_check();
            }
            keys::STORAGE_WARN_THRESHOLD_BYTES | keys::STORAGE_CACHE_MAX_BYTES => {
                self.apply_storage_settings();
                self.mark_prefetch_check();
                // A smaller budget applies now, not at the next cache write
                // (on the housework thread, which reports what it evicted).
                self.downloads.schedule_eviction();
                let storage = self.storage_summary();
                self.emit(Event::StorageChanged { storage });
            }
            keys::CONNECT_COORDINATOR_URL => {
                let url = self.settings.get_string(key);
                self.clear_room_diagnostics();
                self.engine_input(Input::SetCoordinatorUrl(url.clone()));
                self.coordinator_url_changed_for_key(url.as_deref());
            }
            keys::LYRICS_EXTERNAL_ENABLED => {
                let enabled = self.settings.get_bool(key);
                let was = self
                    .external_lyrics_enabled
                    .swap(enabled, std::sync::atomic::Ordering::AcqRel);
                if was == enabled {
                    return;
                }
                if enabled {
                    self.lyrics_failed.clear();
                    if let Some(track_id) = self.lyrics_for.clone() {
                        self.refresh_lyrics(track_id);
                    }
                } else {
                    // Cancel in-flight external-only upgrade tasks immediately;
                    // combined server+external tasks check `external_lyrics_enabled`
                    // before touching LRCLIB.
                    self.lyrics_inflight.retain(|_, f| {
                        if f.external_only {
                            f.task.abort();
                            false
                        } else {
                            true
                        }
                    });
                    if let Err(e) = self.caches.clear_external_lyrics() {
                        self.log("warn", format!("clear external lyrics: {e}"));
                    }
                    if let Some(track_id) = self.lyrics_for.clone() {
                        let lyrics = self.cached_lyrics(&track_id);
                        self.emit(Event::LyricsChanged { track_id, lyrics });
                    }
                }
            }
            keys::DEVELOPER_MODE => {
                if !self.settings.get_bool(key) {
                    self.clear_room_diagnostics();
                }
                crate::devlog::set_detailed(self.settings.get_bool(key));
            }
            keys::CONNECT_LAN_DISCOVERY => {
                let on = self.settings.get_bool(key) && self.cfg.coordinator_listen.is_none();
                self.engine_input(Input::SetLanDiscovery(on));
            }
            keys::SHORTCUTS => {
                let mut c = self.registry.customisation();
                c.shortcuts.clear();
                if let Some(map) = self.settings.get(key).as_object() {
                    for (id, v) in map {
                        c.shortcuts
                            .insert(id.clone(), v.as_str().map(str::to_string));
                    }
                }
                self.registry.apply_customisation(&c);
                let shortcuts = self.registry.shortcuts();
                self.emit(Event::ShortcutsChanged { shortcuts });
            }
            k if k.starts_with("actions.order.") => {
                let surface = k.trim_start_matches("actions.order.").to_string();
                let ids: Vec<String> = self
                    .settings
                    .get(key)
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(s) = crate::actions::Surface::parse(&surface) {
                    if ids.is_empty() {
                        let d = self.registry.default_order(s);
                        self.registry.set_order(s, d);
                    } else {
                        self.registry.set_order(s, ids);
                    }
                }
                self.emit(Event::ActionsChanged { surface });
                self.emit_media_session();
            }
            keys::SYNC_ENABLED => {
                if self.settings.sync_enabled() && self.settings_corrupt.is_none() {
                    let all = self.settings.synced_settings();
                    if !all.is_empty() {
                        self.engine_input(Input::SettingsChanged(all));
                    }
                }
            }
            keys::BATTERY_LEVEL
            | keys::BATTERY_AUTO_LEVEL
            | keys::BATTERY_CUSTOM
            | keys::BATTERY_AUTO_ENGAGE => self.refresh_battery_saver(),
            keys::PLAYBACK_RESUME_ALBUMS => self.emit_album_resumes(),
            keys::LIBRARY_SYNC_INTERVAL_MINUTES | keys::LIBRARY_FULL_RECONCILE_DAYS => {
                self.last_sync_check = 0.0;
            }
            _ => {}
        }
    }

    pub(crate) fn apply_storage_settings(&mut self) {
        let warn = self.settings.get_f64(keys::STORAGE_WARN_THRESHOLD_BYTES);
        self.downloads
            .set_warn_threshold(if warn > 0.0 { Some(warn) } else { None });
        self.downloads.set_prefetch_on_mobile_data(
            self.settings
                .get_bool(keys::STORAGE_PREFETCH_ON_MOBILE_DATA),
        );
        self.downloads
            .set_playlist_folders(self.settings.get_bool(keys::LIBRARY_PLAYLIST_FOLDERS));
        self.apply_cache_budget();
    }

    pub(crate) fn apply_transcoding_settings(&mut self) {
        let mut policy = crate::downloads::TranscodingPolicy::default();
        if let Some(map) = self.settings.get(keys::TRANSCODING_PROFILES).as_object() {
            for (k, v) in map {
                let Ok(p) = serde_json::from_value::<TranscodingProfile>(v.clone()) else {
                    continue;
                };
                match k.as_str() {
                    "default" => policy.default = Some(p),
                    "metered" => policy.metered = Some(p),
                    "wifi" => {
                        policy.by_kind.insert(NetworkKind::Wifi, p);
                    }
                    "wired" => {
                        policy.by_kind.insert(NetworkKind::Wired, p);
                    }
                    other => {
                        policy.by_network_id.insert(other.to_string(), p);
                    }
                }
            }
        }
        self.downloads.set_transcoding_policy(policy);
    }

    pub(crate) fn set_transcoding_profile(
        &mut self,
        network_id: Option<String>,
        profile: TranscodingProfile,
    ) {
        let mut map = self
            .settings
            .get(keys::TRANSCODING_PROFILES)
            .as_object()
            .cloned()
            .unwrap_or_default();
        let key = network_id.unwrap_or_else(|| "default".into());
        match serde_json::to_value(&profile) {
            Ok(v) => {
                map.insert(key, v);
            }
            Err(e) => {
                self.error(ErrorKind::Internal, "profile", Some(e.to_string()));
                return;
            }
        }
        self.set_setting_value(keys::TRANSCODING_PROFILES, serde_json::Value::Object(map));
    }

    // -- audio ---------------------------------------------------------------------

    pub(crate) fn set_audio_settings(&mut self, settings: AudioSettings) {
        match serde_json::to_value(&settings) {
            Ok(v) => self.set_setting_value(keys::AUDIO_SETTINGS, v),
            Err(e) => self.error(ErrorKind::Internal, "audio settings", Some(e.to_string())),
        }
    }

    pub(crate) fn apply_audio_to_backend(&mut self) {
        // DSP chain (ReplayGain, EQ, normalisation) plus gapless and
        // exclusive go as one update, so a backend that can retune
        // mid-stream applies them to the playing track right away; one
        // that can't still takes the pieces it supports, and the DSP
        // settings apply with the next load.
        // Device first: exclusive then opens the device it applies to.
        if let Err(e) = self
            .backend
            .set_output_device(self.audio.output_device.clone())
        {
            self.log("debug", format!("set_output_device: {e}"));
        }
        if let Err(e) = self.backend.set_audio_settings(&self.audio) {
            self.log("debug", format!("set_audio_settings: {e}"));
        }
        // ReplayGain/preamp/normalisation reach the backend through the
        // per-item gain, so the loaded items are refreshed.
        if self.playback.loaded && self.owns_transport() {
            self.playback.next = None;
            self.refresh_next();
        }
    }

    // -- config backup -----------------------------------------------------------------

    pub(crate) fn config_document(&self, include_secrets: bool) -> String {
        let inputs = ConfigInputs {
            settings: self.settings.to_api(),
            filters: self
                .filters()
                .into_iter()
                .filter(|f| !crate::filters::is_builtin(&f.id))
                .collect(),
            shortcuts: self.registry.shortcuts(),
            servers: self.account_info().into_iter().collect(),
            audio: Some(self.audio.clone()),
            autoplay: self.settings.get_typed(keys::AUTOPLAY_SETTINGS),
        };
        let doc = crate::settings::build_document(inputs, include_secrets, self.now());
        crate::settings::to_json(&doc).unwrap_or_default()
    }

    /// Apply the settings a setup link carried ([`Command::ApplySetupSettings`]):
    /// account-synced keys only, each stamped now, then announced like an
    /// import. Quiet: the new device is being set up, so no toast.
    pub(crate) fn apply_setup_settings(&mut self, settings: &str) {
        let map = match serde_json::from_str::<serde_json::Value>(settings) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => {
                self.log("warn", "setup settings: not a JSON object".to_string());
                return;
            }
        };
        let now = self.now();
        let incoming: Vec<Setting> = map
            .into_iter()
            .filter(|(k, _)| {
                crate::settings::lookup(k).is_some_and(|d| d.scope == SettingScope::AccountSynced)
            })
            .map(|(key, value)| Setting {
                key,
                value: value.to_string(),
                scope: SettingScope::AccountSynced,
                updated_at: now,
            })
            .collect();
        let out = self.settings.import_settings(&incoming, now, false);
        self.save_settings();
        self.announce_imported_settings(&out);
    }

    /// After an import: every setting goes to the UI; changed synced keys go
    /// through the local-edit path, which also feeds the engine (otherwise the
    /// next merge from a peer would revert them).
    fn announce_imported_settings(&mut self, out: &crate::settings::ImportOutcome) {
        let changed_synced: std::collections::HashSet<&str> =
            out.changed_synced.iter().map(String::as_str).collect();
        let all = self.settings.to_api();
        for s in &all {
            if !changed_synced.contains(s.key.as_str()) {
                self.emit(Event::SettingChanged { setting: s.clone() });
            }
        }
        for key in &out.applied {
            if !changed_synced.contains(key.as_str()) {
                self.apply_setting_side_effects(key);
            }
        }
        for s in all {
            if changed_synced.contains(s.key.as_str()) {
                self.after_setting_changed(s, true);
            }
        }
    }

    /// Import a config document. Synced keys the document changes are
    /// broadcast like a local edit (otherwise the next merge from a peer
    /// would revert the import); device-local keys, including the `audio`
    /// block, are only taken with `include_device_local`.
    pub(crate) fn import_config(&mut self, document: &str, include_device_local: bool) {
        let doc = match crate::settings::parse_document(document) {
            Ok(d) => d,
            Err(e) => {
                self.toast_error(format!("Couldn't import: {e}"));
                return;
            }
        };
        let now = self.now();
        let mut out = self
            .settings
            .import_settings(&doc.settings, now, include_device_local);
        for f in &doc.filters {
            self.save_filter(f.clone());
        }
        for s in &doc.shortcuts {
            let _ = self
                .registry
                .set_shortcut(&s.action_id, s.shortcut.as_deref());
        }
        self.persist_registry();
        if include_device_local {
            if let Ok(v) = serde_json::to_value(&doc.audio) {
                if self
                    .settings
                    .set_value(keys::AUDIO_SETTINGS, v, now)
                    .is_ok()
                {
                    out.applied.push(keys::AUDIO_SETTINGS.into());
                }
            }
        } else {
            out.skipped_device_local.push(keys::AUDIO_SETTINGS.into());
        }
        if let Ok(v) = serde_json::to_value(&doc.autoplay) {
            let before = self.settings.get(keys::AUTOPLAY_SETTINGS);
            if self
                .settings
                .set_value(keys::AUTOPLAY_SETTINGS, v, now)
                .is_ok()
            {
                out.applied.push(keys::AUTOPLAY_SETTINGS.into());
                if self.settings.get(keys::AUTOPLAY_SETTINGS) != before {
                    out.changed_synced.push(keys::AUTOPLAY_SETTINGS.into());
                }
            }
        }
        self.save_settings();
        self.announce_imported_settings(&out);
        let shortcuts = self.registry.shortcuts();
        self.emit(Event::ShortcutsChanged { shortcuts });
        let mut notes = Vec::new();
        if !out.skipped.is_empty() {
            notes.push(format!("{} setting(s) were skipped", out.skipped.len()));
        }
        if !include_device_local && !out.skipped_device_local.is_empty() {
            notes.push(format!(
                "{} device setting(s) left alone",
                out.skipped_device_local.len()
            ));
        }
        if notes.is_empty() {
            self.toast("Configuration imported", None);
        } else {
            self.toast(format!("Imported; {}", notes.join(", ")), None);
        }
    }

    // -- actions -----------------------------------------------------------------------

    fn persist_registry(&mut self) {
        let now = self.now();
        let c = self.registry.customisation();
        let shortcuts: serde_json::Map<String, serde_json::Value> = c
            .shortcuts
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.clone()
                        .map(serde_json::Value::String)
                        .unwrap_or(serde_json::Value::Null),
                )
            })
            .collect();
        let _ = self
            .settings
            .set_value(keys::SHORTCUTS, serde_json::Value::Object(shortcuts), now);
        for surface in crate::actions::Surface::ALL {
            let key = keys::action_order(surface.as_str());
            let ids = c.orders.get(surface.as_str()).cloned().unwrap_or_default();
            if crate::settings::lookup(&key).is_some() {
                let _ = self.settings.set_value(&key, serde_json::json!(ids), now);
            }
        }
        self.save_settings();
    }

    pub(crate) fn set_shortcut(&mut self, action_id: &str, shortcut: Option<&str>) {
        match self.registry.set_shortcut(action_id, shortcut) {
            Ok(()) => {
                self.persist_registry();
                let shortcuts = self.registry.shortcuts();
                self.emit(Event::ShortcutsChanged { shortcuts });
            }
            // Taken already, or not a chord: turned down, not failed.
            Err(e @ (ActionError::Conflict { .. } | ActionError::Chord(_))) => {
                self.toast(format!("Couldn't set that shortcut: {e}"), None)
            }
            Err(e) => self.toast_error(format!("Couldn't set that shortcut: {e}")),
        }
    }

    pub(crate) fn set_menu_item(&mut self, id: &str, tier: crate::api::MenuTier) {
        let current = self.settings.get(keys::MENU_OVERRIDES);
        match crate::actions::menu::with_override(&current, id, tier) {
            Ok(next) => self.set_setting_value(keys::MENU_OVERRIDES, next),
            Err(e) => self.toast_error(format!("Couldn't change the menu: {e}")),
        }
    }

    pub(crate) fn set_action_order(&mut self, surface: &str, action_ids: Vec<String>) {
        // Stash starts after shuffle, repeat and love, past the two custom
        // buttons Android shows. Move it up only for this edit. A reload or a
        // synced copy must keep a drag the user already made.
        let action_ids = if surface == "mediaSession" {
            let previous = self.registry.order(crate::actions::Surface::MediaSession);
            crate::actions::show_new_stash(&previous, action_ids)
        } else {
            action_ids
        };
        match self.registry.set_order_str(surface, action_ids) {
            Ok(()) => {
                self.persist_registry();
                self.emit(Event::ActionsChanged {
                    surface: surface.into(),
                });
                if surface == "mediaSession" {
                    self.emit_media_session();
                }
                let key = keys::action_order(surface);
                if let Some(s) = self.settings.setting(&key) {
                    self.emit(Event::SettingChanged { setting: s.clone() });
                    if self.settings.sync_enabled() {
                        self.engine_input(Input::SettingChanged(s));
                    }
                }
            }
            Err(e) => self.toast_error(format!("Couldn't reorder those actions: {e}")),
        }
    }

    pub(crate) fn run_action(&mut self, action_id: &str, target: ActionTarget) {
        let id = canonical_id(action_id).to_string();
        // List rows named by query act on the whole list, not what the UI has loaded. The
        // selection keeps the query (it is what the UI selected).
        let resolved = self.resolve_target(target.clone());
        let state = self.state_view_for(&resolved);
        let commands = {
            let resolver = DbResolver { actor: self };
            self.registry.commands(&id, &resolved, &state, &resolver)
        };
        match commands {
            Ok(cmds) => {
                if !matches!(target, ActionTarget::None) {
                    self.selection = target;
                }
                for c in cmds {
                    self.handle_command(c);
                }
            }
            // A shortcut pressed when its action can't run (Space with nothing loaded): turned down.
            Err(e @ (ActionError::Disabled(_) | ActionError::NotApplicable(_))) => {
                self.toast(format!("Couldn't do that: {e}"), None)
            }
            Err(e) => self.toast_error(format!("Couldn't do that: {e}")),
        }
    }
}

fn parse_overrides(v: &serde_json::Value) -> Vec<crate::autoplay::ContextOverride> {
    use crate::autoplay::ContextClass;
    let Some(obj) = v.as_object() else {
        return crate::autoplay::default_overrides();
    };
    obj.iter()
        .filter_map(|(k, chain)| {
            let context = match k.as_str() {
                "album" => ContextClass::Album,
                "artist" => ContextClass::Artist,
                "playlist" => ContextClass::Playlist,
                "genre" => ContextClass::Genre,
                "filter" => ContextClass::Filter,
                "adHoc" => ContextClass::AdHoc,
                "autoplay" => ContextClass::Autoplay,
                _ => return None,
            };
            let chain: Vec<AutoplayProvider> = serde_json::from_value(chain.clone()).ok()?;
            Some(crate::autoplay::ContextOverride { context, chain })
        })
        .collect()
}

/// For a setting that couldn't be changed: `Couldn't change “Coordinator URL”: …`, the setting by its name and the reason in words.
fn setting_error(verb: &str, key: &str, e: &crate::settings::SettingsError) -> String {
    use crate::settings::SettingsError as E;
    let label = crate::settings::strings::label(key);
    let name = if label.is_empty() {
        "that setting".to_string()
    } else {
        format!("\u{201c}{label}\u{201d}")
    };
    match e {
        E::Invalid { reason, .. } => format!("Couldn't {verb} {name}: {reason}"),
        // No name to give it: its key is all there is.
        E::UnknownKey(_) => format!("Couldn't {verb} {key}: there's no such setting"),
        E::Json(_) => format!("Couldn't {verb} {name}: that isn't a valid value"),
        E::Store(_) => format!("Couldn't {verb} {name}: it couldn't be saved"),
    }
}

#[cfg(test)]
mod tests {
    use super::setting_error;
    use crate::settings::SettingsError;

    #[test]
    fn a_setting_error_names_the_setting_not_its_key() {
        let e = SettingsError::Invalid {
            key: "connect.coordinatorUrl".into(),
            reason: "expected a wss:// URL".into(),
        };
        assert_eq!(
            setting_error("change", "connect.coordinatorUrl", &e),
            "Couldn't change \u{201c}Coordinator URL\u{201d}: expected a wss:// URL"
        );
        let unknown = SettingsError::UnknownKey("nope".into());
        assert_eq!(
            setting_error("reset", "nope", &unknown),
            "Couldn't reset nope: there's no such setting"
        );
    }
}
