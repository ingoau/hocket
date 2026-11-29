//! `Command` → handler dispatch. One arm per variant; nothing is dropped.

use crate::api::*;
use crate::connect::engine::Input;
use crate::connect::wire::TransportCommand;
use crate::core::actor::Actor;

impl Actor {
    pub(crate) fn handle_command(&mut self, cmd: Command) {
        // Only the variant name: payloads carry passwords and stream URLs.
        if tracing::enabled!(target: "hocket_core", tracing::Level::TRACE) {
            tracing::trace!(target: "hocket_core", kind = %cmd.kind(), "command");
        }
        // A transport command takes the output back, but does not restart
        // main playback first: the command itself is what the user asked
        // for. Restoring and then toggling would pause a track the user
        // had just heard as paused.
        // Playing the song being previewed carries it on from the preview.
        if super::preview::command_ends_preview(&cmd)
            && !(super::preview::command_plays_from_preview(&cmd) && self.begin_preview_handoff())
        {
            // Play and seeks expect the song a handover was loading to be heard.
            let resume = matches!(
                cmd,
                Command::Play
                    | Command::SeekTo { .. }
                    | Command::SeekBy { .. }
                    | Command::ResumeHere
            );
            self.end_preview(false, resume);
        }
        match cmd {
            // -- lifecycle --
            Command::Start => self.start(),
            Command::Shutdown => {}
            Command::RequestSnapshot => self.emit_everything(false),
            Command::SetNetworkState { state } => self.set_network_state(state),
            Command::RetryFailedFetches => self.net_fetches.clear_failures(),
            Command::SetVisibility { visible, focused } => self.set_visibility(visible, focused),
            Command::SetPowerSave { enabled } => self.set_power_save(enabled),

            // -- accounts --
            Command::AddAccount { setup } => self.add_account(setup),
            Command::RemoveAccount { account_id } => self.remove_account(account_id),
            Command::ReorderAccounts { account_ids } => self.reorder_accounts(account_ids),
            Command::ProbeAccount { account_id } => self.probe_account(&account_id),
            Command::CreatePairingInvite => self.create_pairing_invite(),
            Command::PairWithInvite { link } => self.pair_with_invite(link),
            Command::RemoveDevice { device_id } => self.remove_device(device_id),
            Command::SetCredentialSync { on } => self.set_credential_sync(on),
            Command::ResetIdentity => self.reset_identity(),
            Command::ClaimCoordinator { url, code } => self.join_coordinator(url, code, true),
            Command::RedeemCoordinatorInvite { url, code } => {
                self.join_coordinator(url, code, false)
            }
            Command::CreateCoordinatorInvite => {
                self.coordinator_request(crate::connect::wire::Msg::CoordInviteCreate)
            }
            Command::RevokeCoordinatorInvite { code } => {
                self.coordinator_request(crate::connect::wire::Msg::CoordInviteRevoke { code })
            }
            Command::ListCoordinatorInvites => {
                self.coordinator_request(crate::connect::wire::Msg::CoordInviteList)
            }
            Command::SignCoordinatorInToYoutubeMusic { cookies } => {
                self.sign_coordinator_in_to_ytm(cookies)
            }
            Command::CoordinatorYtmStatus => {
                self.coordinator_request(crate::connect::wire::Msg::CoordYtmQuery)
            }
            Command::SyncLibrary { account_id, full } => {
                self.maybe_start_sync_for(&account_id, full, true);
            }
            Command::SetTranscodingProfile {
                network_id,
                profile,
            } => self.set_transcoding_profile(network_id, profile),

            // -- transport --
            Command::Play => self.transport_command(TransportCommand::Play),
            Command::Pause => self.transport_command(TransportCommand::Pause),
            Command::TogglePlay => self.transport_command(TransportCommand::TogglePlay),
            Command::Stop => self.transport_command(TransportCommand::Stop),
            Command::Next => self.queue_command(Command::Next),
            Command::Previous => self.previous(),
            Command::PreviousTrack => self.queue_command(Command::PreviousTrack),
            Command::SeekTo { position_ms } => {
                self.transport_command(TransportCommand::SeekTo { position_ms })
            }
            Command::SeekBy { delta_ms } => {
                self.transport_command(TransportCommand::SeekBy { delta_ms })
            }
            Command::SetVolume { volume } => self.volume_command(Some(volume), false),
            Command::SetMuted { muted } => self.volume_command(None, muted),

            // -- preview --
            Command::PreviewStart { track, clip } => self.preview_start(track, clip),
            Command::PreviewToggle => self.preview_toggle(),
            Command::PreviewSeek { position_ms } => self.preview_seek(position_ms),
            Command::PreviewStop => self.stop_preview(true),

            // -- stash --
            c @ (Command::StashAdd { .. }
            | Command::StashRemove { .. }
            | Command::StashMove { .. }
            | Command::StashClear
            | Command::StashRestore { .. }) => self.stash_command(c),
            Command::StashQueueGroup => self.stash_queue_group(),
            Command::ResumeAlbum { album_id } => self.resume_album(album_id),
            Command::ClearAlbumResume { album_id } => self.clear_album_resume(&album_id, true),

            c @ (Command::Snooze { .. }
            | Command::SnoozeUntil { .. }
            | Command::Unsnooze { .. }) => self.snooze_command(c),

            // -- queue --
            Command::PlayContext { args } => self.play_context(args),
            c @ (Command::PlayTracks { .. }
            | Command::PlayNext { .. }
            | Command::AddToQueue { .. }
            | Command::PlayLater { .. }
            | Command::JumpToQueueItem { .. }
            | Command::RemoveQueueItems { .. }
            | Command::MoveQueueItem { .. }
            | Command::InsertTracks { .. }
            | Command::ClearQueue
            | Command::ClearQueueGroup
            | Command::SetShuffle { .. }
            | Command::SetRepeat { .. }
            | Command::SetAutoplay { .. }
            | Command::SkipUnavailable { .. }
            | Command::PinSavedQueue { .. }
            | Command::DeleteSavedQueue { .. }
            | Command::PinCurrentQueue { .. }
            | Command::ClearSavedQueues
            | Command::RenameQueue { .. }) => self.queue_command(c),

            // -- saved queues --
            Command::RestoreSavedQueue { id } => self.restore_saved_queue(id),
            Command::SaveQueueAsPlaylist {
                saved_queue_id,
                name,
            } => self.save_queue_as_playlist(saved_queue_id, name),
            Command::SetSavedQueueCap { cap } => {
                self.set_setting_value(
                    crate::settings::keys::QUEUE_SAVED_CAP,
                    serde_json::json!(cap.min(50)),
                );
            }

            // -- undo --
            Command::Undo => self.undo(),
            Command::Redo => self.redo(),
            Command::UndoEntry { id } => self.undo_to(id),
            Command::RestoreSelection => self.restore_selection(),

            // -- library mutations --
            Command::SetRating { targets, rating } => self.set_rating(targets, rating),
            Command::SetLoved { targets, loved } => self.set_loved(targets, loved),
            Command::SetArtistLoved { artist_id, loved } => self.set_artist_loved(artist_id, loved),
            Command::CreatePlaylist {
                account_id,
                name,
                tracks,
            } => self.create_playlist(account_id, name, tracks),
            Command::DeletePlaylist { playlist_id } => self.delete_playlist(playlist_id),
            Command::RenamePlaylist {
                playlist_id,
                name,
                comment,
                public,
            } => self.rename_playlist(playlist_id, name, comment, public),
            Command::PlaylistAdd {
                playlist_id,
                tracks,
                at_index,
            } => self.playlist_add(playlist_id, tracks, at_index),
            Command::ConvertPlaylistToMixed { playlist_id, add } => {
                self.convert_playlist_to_mixed(playlist_id, add)
            }
            Command::LinkTracks { track, to } => self.link_tracks(track, to),
            Command::UnlinkTrack { track } => self.unlink_track(track),
            Command::SetInLibrary { tracks, added } => self.set_in_library(tracks, added),
            Command::YtmJsAnswer {
                request_id,
                answer,
                error,
            } => self.on_ytm_js_answer(request_id, answer, error),
            Command::PlaylistRemove {
                playlist_id,
                indices,
            } => self.playlist_remove(playlist_id, indices),
            Command::PlaylistMove {
                playlist_id,
                from_index,
                to_index,
            } => self.playlist_move(playlist_id, from_index, to_index),
            // Only the core's own scrobbler decides what is submitted: an
            // arbitrary caller must not bypass the threshold, dedupe and the
            // scrobble setting. The variant is honoured under `sim` for tests.
            #[cfg(feature = "sim")]
            Command::Scrobble {
                track,
                played_at,
                submission,
            } => self.scrobble_command(track, played_at, submission),
            #[cfg(not(feature = "sim"))]
            Command::Scrobble { .. } => {
                self.log(
                    "warn",
                    "Scrobble command ignored: not available outside tests",
                );
            }

            // -- downloads --
            Command::Pin { target, transcode } => self.pin(target, transcode),
            Command::Unpin { target } => self.unpin(target),
            Command::ClearStreamCache => self.clear_stream_cache(),
            Command::PrimeAlbum { album_id } => self.prime_album(album_id),
            Command::PrimeTrack { track } => self.request_prime(track),
            Command::SetBackendCapabilities { core_stream } => {
                let native = self.cfg.audio == AudioMode::Native;
                self.core_stream = (core_stream || native) && self.stream_reader.is_some();
            }
            Command::SetRenderer { renderer } => self.set_renderer(renderer),
            Command::RendererFailed { track_id } => self.renderer_failed(&track_id),
            Command::SetStorageWarnThreshold { bytes } => {
                let v = match bytes {
                    Some(b) => serde_json::json!(b.max(0.0)),
                    None => serde_json::json!(0.0),
                };
                self.set_setting_value(crate::settings::keys::STORAGE_WARN_THRESHOLD_BYTES, v);
            }

            // -- jobs and problems --
            Command::CancelJob { id } => self.job_op("cancel", &id),
            Command::RetryJob { id } => self.job_op("retry", &id),
            Command::PauseJob { id } => self.job_op("pause", &id),
            Command::ResumeJob { id } => self.job_op("resume", &id),
            Command::RetryProblem { id } => self.retry_problem(&id),
            Command::DismissProblem { id } => {
                if let Err(e) = self.jobs.dismiss_problem(&id) {
                    self.error(ErrorKind::Storage, "dismiss problem", Some(e.to_string()));
                }
            }
            Command::DismissAllProblems => {
                if let Err(e) = self.jobs.dismiss_all_problems() {
                    self.error(ErrorKind::Storage, "dismiss problems", Some(e.to_string()));
                }
            }

            // -- filters and autoplay --
            Command::SaveFilter { filter } => self.save_filter(filter),
            Command::DeleteFilter { id } => self.delete_filter(id),
            Command::CreateSmartPlaylist {
                server_id,
                filter,
                name,
            } => self.create_smart_playlist(server_id, filter, name),
            Command::CreateStaticPlaylistFromFilter {
                server_id,
                filter,
                name,
            } => self.create_static_playlist(server_id, filter, name),
            Command::ExportNsp { filter, path } => self.export_nsp(filter, path),
            Command::SetAutoplaySettings { settings } => match serde_json::to_value(&settings) {
                Ok(v) => self.set_setting_value(crate::settings::keys::AUTOPLAY_SETTINGS, v),
                Err(e) => self.error(
                    ErrorKind::Internal,
                    "autoplay settings",
                    Some(e.to_string()),
                ),
            },

            // -- lyrics --
            Command::SetLyricsOffset {
                track_id,
                offset_ms,
            } => self.set_lyrics_offset(track_id, offset_ms),
            Command::SetExternalLyricsEnabled { enabled } => {
                self.set_setting_value(
                    crate::settings::keys::LYRICS_EXTERNAL_ENABLED,
                    serde_json::json!(enabled),
                );
            }
            Command::FetchLyrics { track_id } => self.fetch_lyrics(track_id, true),

            // -- settings --
            Command::SetSetting { key, value } => self.set_setting_json(&key, &value),
            Command::ResetSetting { key } => self.reset_setting(&key),
            Command::SetSettingsSync { enabled } => {
                self.set_setting_value(
                    crate::settings::keys::SYNC_ENABLED,
                    serde_json::json!(enabled),
                );
            }
            Command::ExportConfig { include_secrets } => {
                let document = self.config_document(include_secrets);
                self.emit(Event::ConfigExported { document });
            }
            Command::ImportConfig {
                document,
                include_device_local,
            } => self.import_config(&document, include_device_local),
            Command::ApplySetupSettings { settings } => self.apply_setup_settings(&settings),
            Command::AnswerDiagnosticsRequest { request_id, text } => {
                self.answer_diagnostics_request(request_id, text)
            }
            Command::StartReportUpload {
                note,
                bundle,
                attachments,
            } => self.start_report_upload(note, bundle, attachments),
            Command::RetryReportUpload => self.retry_report_upload(),
            Command::DismissReportUpload => self.dismiss_report_upload(),

            // -- audio --
            Command::SetAudioSettings { settings } => self.set_audio_settings(settings),
            Command::SetOutputDevice { id } => {
                let mut a = self.audio.clone();
                a.output_device = id;
                self.set_audio_settings(a);
            }
            Command::RefreshOutputDevices => {
                self.output_devices = self.backend.output_devices();
                self.emit(Event::OutputDevicesChanged {
                    devices: self.output_devices.clone(),
                });
            }

            // -- connect --
            Command::SetCoordinatorUrl { url } => {
                let v = match url {
                    Some(u) if !u.is_empty() => serde_json::json!(u),
                    _ => serde_json::Value::Null,
                };
                self.set_setting_value(crate::settings::keys::CONNECT_COORDINATOR_URL, v);
            }
            Command::ConnectCoordinator => self.engine_input(Input::ConnectCoordinator),
            Command::DisconnectCoordinator => self.engine_input(Input::DisconnectCoordinator),
            Command::SetLanDiscovery { enabled } => {
                self.set_setting_value(
                    crate::settings::keys::CONNECT_LAN_DISCOVERY,
                    serde_json::json!(enabled),
                );
            }
            Command::OpenHandoffPicker => self.engine_input(Input::OpenPicker),
            Command::CloseHandoffPicker => self.engine_input(Input::ClosePicker),
            Command::HandoffTo { device_id } => self.engine_input(Input::HandoffTo { device_id }),
            Command::HeadphonesConnected { name } => {
                if self
                    .settings
                    .get_bool(crate::settings::keys::CONNECT_HEADPHONE_HANDOFF)
                {
                    self.engine_input(Input::HeadphonesConnected { name });
                }
            }
            Command::ResumeHere => {
                self.playback.want_playing = true;
                self.engine_input(Input::ResumeHere);
            }
            Command::DismissResumeOffer => self.engine_input(Input::DismissResume),

            // -- sleep timer --
            Command::SetSleepTimer { timer } => self.set_sleep_timer(timer),
            Command::SetTransitionSettings { settings } => self.set_transition_settings(settings),
            Command::StoreAnalysisRecord { track_id, record } => {
                // A platform's own record (Android's loudness-only one): share it too.
                let track = self.track_ref_of(&track_id);
                if self.store_analysis_record(track.clone(), (*record).clone(), "platform") {
                    self.share_analysis_record(&track.source, &track.id, &record);
                }
            }

            // -- from the platform --
            // Filtered and acted on in one step: a `Load` issued in between
            // would otherwise find the report already let through.
            Command::BackendReport { report } => {
                if self.external.as_ref().is_none_or(|ext| ext.admit(&report)) {
                    self.on_backend_report(report);
                }
            }
            Command::MediaSessionCommand { action, value } => {
                self.media_session_command(action, value)
            }
            Command::RunAction { action_id, target } => self.run_action(&action_id, target),
            Command::SetShortcut {
                action_id,
                shortcut,
            } => self.set_shortcut(&action_id, shortcut.as_deref()),
            Command::SetActionOrder {
                surface,
                action_ids,
            } => self.set_action_order(&surface, action_ids),
            Command::SetMenuItem { id, tier } => self.set_menu_item(&id, tier),
            Command::SetSelection { target } => self.selection = target,
            Command::Touch { target } => self.touch(target),
        }
    }
}
