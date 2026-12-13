//! Reference JSON for the Kotlin side.
//!
//! `cargo test -p hocket-android write_json_fixtures` serialises a representative set of
//! commands, queries, results and events exactly as the core produces them and writes
//! `android/core/src/test/resources/json-fixtures.json`. The Kotlin unit test
//! `JsonRoundTripTest` decodes each with the generated kotlinx types, re-encodes it and
//! compares structurally, so a drift between serde and kotlinx surfaces as a failing JVM test
//! rather than a silent runtime error.

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use hocket_core::api::*;
    use serde_json::{json, Value};

    fn summary(id: &str) -> TrackSummary {
        TrackSummary {
            id: id.into(),
            server_id: "srv".into(),
            title: "Title".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            album_id: Some("al1".into()),
            artist_id: None,
            duration_ms: 213_000,
            cover_art: Some("al1".into()),
            rating: 3,
            loved: true,
            offline: OfflineState::Cached,
            artists: vec![ArtistRef {
                id: Some("ar1".into()),
                name: "Artist".into(),
            }],
        }
    }

    fn entry(key: &str, source: QueueSource) -> QueueEntry {
        QueueEntry {
            item: QueueItem {
                settled: false,
                key: key.into(),
                track: TrackRef::new("srv", format!("t-{key}")),
                source,
                unavailable: false,
                added: false,
                queued: false,
                ordinal: 0,
            },
            track: summary(&format!("t-{key}")),
            in_group: false,
            autoplay: source_is_autoplay(key),
        }
    }

    fn source_is_autoplay(key: &str) -> bool {
        key.starts_with('a')
    }

    fn queued(mut e: QueueEntry) -> QueueEntry {
        e.item.added = true;
        e.item.queued = true;
        e
    }

    fn fixtures() -> Vec<(&'static str, Value)> {
        let mut v: Vec<(&str, Value)> = Vec::new();
        let mut push = |name: &'static str, value: Value| v.push((name, value));

        // -- commands ------------------------------------------------------
        push("command.play", json!(Command::Play));
        push("command.start", json!(Command::Start));
        push(
            "command.seekTo",
            json!(Command::SeekTo {
                position_ms: 12_345
            }),
        );
        push(
            "command.seekBy",
            json!(Command::SeekBy { delta_ms: -10_000 }),
        );
        push(
            "command.playNext",
            json!(Command::PlayNext {
                tracks: TrackRef::list("srv", ["a", "b"]),
                keys: vec![]
            }),
        );
        push(
            "command.playTracks",
            json!(Command::PlayTracks {
                tracks: TrackRef::list("srv", ["a"]),
                start_index: 0,
                label: "Search: hello".into(),
                shuffle: false,
                start_position_ms: 0,
            }),
        );
        push(
            "command.playContext",
            json!(Command::PlayContext {
                args: PlayContextArgs {
                    context: QueueContext {
                        source: "srv".into(),
                        kind: ContextKind::Album { id: "al1".into() },
                        label: "Album".into(),
                        sort: SortOrder::Default,
                        tracks: vec![],
                    },
                    start_index: Some(2),
                    shuffle: true,
                    save_outgoing: true,
                    start_position_ms: None,
                }
            }),
        );
        push(
            "command.setRating",
            json!(Command::SetRating {
                targets: vec![
                    RatingTarget::Track {
                        id: "t1".into(),
                        source: "srv".into(),
                    },
                    RatingTarget::Album { id: "al1".into() }
                ],
                rating: 4
            }),
        );
        push(
            "command.setRepeat",
            json!(Command::SetRepeat {
                mode: RepeatMode::One
            }),
        );
        push(
            "command.setNetworkState",
            json!(Command::SetNetworkState {
                state: NetworkState {
                    kind: NetworkKind::Wifi,
                    metered: false,
                    network_id: Some("abc".into())
                }
            }),
        );
        push(
            "command.backendReport.loadApplied",
            json!(Command::BackendReport {
                report: BackendReport::LoadApplied { load_id: 7 }
            }),
        );
        push(
            "command.backendReport.position",
            json!(Command::BackendReport {
                report: BackendReport::Position {
                    key: "k1".into(),
                    position_ms: 5000
                }
            }),
        );
        push(
            "command.backendReport.error",
            json!(Command::BackendReport {
                report: BackendReport::Error {
                    key: "k1".into(),
                    message: "boom".into(),
                    fatal: false
                }
            }),
        );
        push(
            "command.backendReport.focus",
            json!(Command::BackendReport {
                report: BackendReport::AudioFocusLost { transient: true }
            }),
        );
        push(
            "command.backendReport.systemVolume",
            json!(Command::BackendReport {
                report: BackendReport::SystemVolume {
                    volume: 0.4,
                    muted: true
                }
            }),
        );
        push("command.setMuted", json!(Command::SetMuted { muted: true }));
        push(
            "command.mediaSessionCommand",
            json!(Command::MediaSessionCommand {
                action: MediaSessionAction::Seek,
                value: Some(1500.0)
            }),
        );
        push(
            "command.runAction",
            json!(Command::RunAction {
                action_id: "track.love".into(),
                target: ActionTarget::Tracks {
                    tracks: TrackRef::list("srv", ["t1"])
                }
            }),
        );
        push(
            "command.setSelection.none",
            json!(Command::SetSelection {
                target: ActionTarget::None
            }),
        );
        push(
            "command.pin",
            json!(Command::Pin {
                target: PinTarget::Album { id: "al1".into() },
                transcode: false
            }),
        );
        push(
            "command.setSleepTimer",
            json!(Command::SetSleepTimer {
                timer: Some(SleepTimer {
                    ends_at: Some(1_700_000_000_000.0),
                    stop_at_end_of_track: false
                })
            }),
        );
        push(
            "command.setSleepTimer.none",
            json!(Command::SetSleepTimer { timer: None }),
        );
        push(
            "command.saveFilter",
            json!(Command::SaveFilter {
                filter: Filter {
                    id: "f1".into(),
                    name: "Loved 2020s".into(),
                    root: FilterNode::All(vec![
                        FilterNode::Rule(FilterRule {
                            field: FilterField::Loved,
                            op: FilterOp::IsTrue,
                            value: FilterValue::Bool(true)
                        }),
                        FilterNode::Any(vec![FilterNode::Rule(FilterRule {
                            field: FilterField::Year,
                            op: FilterOp::InTheRange,
                            value: FilterValue::Range {
                                low: 2020.0,
                                high: 2029.0
                            }
                        })]),
                    ]),
                    sort: SortOrder::DateAdded,
                    descending: true,
                    limit: Some(500),
                }
            }),
        );
        push(
            "command.setAudioSettings",
            json!(Command::SetAudioSettings {
                settings: AudioSettings {
                    replay_gain: ReplayGainMode::Album,
                    replay_gain_preamp_db: -3.0,
                    normalisation: true,
                    eq: EqSettings {
                        enabled: true,
                        preamp_db: -2.0,
                        bands: vec![EqBand {
                            frequency_hz: 60.0,
                            gain_db: 3.0,
                            q: 1.0
                        }],
                        preset: Some("Bass".into()),
                    },
                    gapless: true,
                    output_device: None,
                    exclusive: false,
                }
            }),
        );

        // -- queries -------------------------------------------------------
        push("query.snapshot", json!(Query::Snapshot));
        push(
            "query.tracks",
            json!(Query::Tracks {
                server_id: "srv".into(),
                filter: None,
                sort: SortOrder::Title,
                descending: false,
                page: Page {
                    offset: 40,
                    limit: 40
                }
            }),
        );
        push(
            "query.albums",
            json!(Query::Albums {
                server_id: "srv".into(),
                artist_id: Some("ar1".into()),
                genre: None,
                sort: SortOrder::Year,
                descending: true,
                page: Page {
                    offset: 0,
                    limit: 60
                },
                exclude: vec![]
            }),
        );
        push(
            "query.artwork",
            json!(Query::Artwork {
                id: "al1".into(),
                size: 160,
                display: false,
            }),
        );
        push(
            "query.search",
            json!(Query::Search {
                server_id: "srv".into(),
                query: "hello".into(),
                limit: 20,
                include_server: true,
                request_id: "r1".into()
            }),
        );
        push(
            "query.actions",
            json!(Query::Actions {
                surface: "contextMenu".into(),
                target: ActionTarget::QueueItems {
                    keys: vec!["k1".into()]
                }
            }),
        );

        push(
            "query.menu",
            json!(Query::Menu {
                target: ActionTarget::Albums {
                    ids: vec!["al1".into()]
                },
                screen: MenuScreen::NowPlaying,
                app_items: vec!["share".into()],
                extras: 1,
            }),
        );
        push(
            "command.setMenuItem",
            json!(Command::SetMenuItem {
                id: "genius".into(),
                tier: MenuTier::Shown,
            }),
        );

        // -- results -------------------------------------------------------
        push("result.count", json!(QueryResult::Count(42)));
        push(
            "result.menu",
            json!(QueryResult::Menu(MenuLayout {
                items: vec![MenuItem {
                    id: "love".into(),
                    section: MenuSection::Rate,
                    folded: false,
                    actions: vec![ActionDescriptor {
                        id: "love".into(),
                        label: "Love".into(),
                        icon: "favorite".into(),
                        category: "library".into(),
                        enabled: true,
                        default_shortcut: None,
                        undoable: true,
                        destructive: false,
                    }],
                }],
            })),
        );
        push(
            "result.menuItems",
            json!(QueryResult::MenuItems(vec![MenuItemInfo {
                id: "genius".into(),
                section: MenuSection::About,
                default_tier: MenuTier::More,
                tier: MenuTier::Hidden,
                choices: vec![MenuTier::Shown, MenuTier::More, MenuTier::Hidden],
                app_handled: true,
            }])),
        );
        push("result.path.none", json!(QueryResult::Path(None)));
        push(
            "result.path.some",
            json!(QueryResult::Path(Some("/data/x.jpg".into()))),
        );
        push(
            "result.trackDetail.none",
            json!(QueryResult::TrackDetail(None)),
        );
        push(
            "result.tracks",
            json!(QueryResult::Tracks(TrackPage {
                items: vec![Track {
                    id: "t1".into(),
                    server_id: "srv".into(),
                    title: "Song".into(),
                    duration_ms: 1000,
                    rating: 0,
                    loved: false,
                    play_count: 3,
                    offline: OfflineState::None,
                    explicit: false,
                    ..Default::default()
                }],
                offset: 0,
                total: 1
            })),
        );
        push(
            "result.queue",
            json!(QueryResult::Queue(QueueView {
                context_label: Some("Album".into()),
                saved_queue_id: None,
                entries: vec![
                    entry("h1", QueueSource::Context { index: 0 }),
                    entry("c", QueueSource::Context { index: 1 }),
                    QueueEntry {
                        in_group: true,
                        ..queued(entry("n1", QueueSource::Inserted))
                    },
                    entry("u1", QueueSource::Context { index: 2 }),
                    entry(
                        "a1",
                        QueueSource::Autoplay {
                            provider: AutoplayProvider::SonicSimilarity,
                            reason: "Similar to X".into(),
                            score: Some(0.91)
                        }
                    ),
                ],
                window_start: 0,
                total: 5,
                history_count: 1,
                current_index: Some(1),
                group_count: 1,
                total_upcoming: 3,
                current: Some(entry("c", QueueSource::Context { index: 1 })),
                shuffle: false,
                repeat: RepeatMode::All,
                autoplay: true,
                wrap_next: None,
                previous: Some(entry("h1", QueueSource::Context { index: 0 })),
            })),
        );
        push(
            "result.lyrics",
            json!(QueryResult::LyricsResult(Some(Lyrics {
                track_id: "t1".into(),
                tier: LyricsTier::Syllable,
                lang: Some("en".into()),
                display_artist: None,
                display_title: None,
                agents: vec![
                    LyricsAgent {
                        id: "v1".into(),
                        name: None,
                        side: 0
                    },
                    LyricsAgent {
                        id: "v2".into(),
                        name: Some("B".into()),
                        side: 1
                    }
                ],
                lines: vec![LyricLine {
                    start_ms: Some(1000),
                    end_ms: Some(3000),
                    text: "Hel lo".into(),
                    syllables: vec![
                        LyricSyllable {
                            text: "Hel".into(),
                            start_ms: 1000,
                            end_ms: 1500,
                            joined: true
                        },
                        LyricSyllable {
                            text: "lo".into(),
                            start_ms: 1500,
                            end_ms: 3000,
                            joined: false
                        },
                    ],
                    agent: Some("v1".into()),
                    background: false,
                    translation: None,
                }],
                source: LyricsSource::Server,
                offset_ms: -250,
            }))),
        );

        // -- events --------------------------------------------------------
        push(
            "event.backend.load",
            json!(Event::Backend {
                command: BackendCommand::Load {
                    source: MediaSource {
                        key: "k1".into(),
                        track: summary("t1"),
                        url: "https://nd.example/rest/stream?id=t1".into(),
                        headers: HashMap::from([("X-Test".to_string(), "1".to_string())]),
                        mime_type: Some("audio/flac".into()),
                        gain_db: -6.5,
                        transcoded: false,
                        local: false,
                        artwork_url: None,
                        mix_in: None,
                        mix_out_ms: None,
                    },
                    next: None,
                    position_ms: 0,
                    play: true,
                    load_id: 7,
                }
            }),
        );
        push(
            "event.backend.setSystemVolume",
            json!(Event::Backend {
                command: BackendCommand::SetSystemVolume {
                    volume: 0.5,
                    muted: false
                }
            }),
        );
        push(
            "event.transportChanged",
            json!(Event::TransportChanged {
                transport: TransportState {
                    volume: 0.7,
                    muted: true,
                    volume_device: Some("pixel".into()),
                    ..Default::default()
                }
            }),
        );
        push(
            "event.backend.play",
            json!(Event::Backend {
                command: BackendCommand::Play
            }),
        );
        push(
            "event.mediaSession",
            json!(Event::MediaSession {
                state: MediaSessionState {
                    metadata: Some(MediaSessionMetadata {
                        title: "Song".into(),
                        artist: Some("Artist".into()),
                        album: None,
                        duration_ms: 213_000,
                        artwork_path: Some("/cache/al1-640.jpg".into()),
                        track_id: Some("t1".into()),
                        source: Some("srv".into()),
                        loved: false,
                        rating: 0,
                        stashed: false,
                    }),
                    is_playing: true,
                    position: PositionStamp {
                        position_ms: 1000,
                        taken_at: 1_700_000_000_000.0,
                        rate: 1.0,
                        is_playing: true
                    },
                    shuffle: false,
                    repeat: RepeatMode::Off,
                    volume: 1.0,
                    muted: false,
                    actions: vec![
                        MediaSessionAction::Play,
                        MediaSessionAction::Love,
                        MediaSessionAction::Rate
                    ],
                    owns_transport: true,
                }
            }),
        );
        push(
            "event.toast",
            json!(Event::Toast {
                toast: Toast {
                    id: "toast1".into(),
                    message: "Removed 3 tracks".into(),
                    action_label: Some("Undo".into()),
                    action_command: Some(serde_json::to_string(&Command::Undo).unwrap()),
                    duration_ms: 5000,
                    undo_entry_id: None,
                    kind: ToastKind::Info,
                }
            }),
        );
        push(
            "event.playerNotice.none",
            json!(Event::PlayerNotice {
                message: None,
                code: None,
                detail: None
            }),
        );
        push(
            "event.playerNotice.offline",
            json!(Event::PlayerNotice {
                message: Some("Offline: skipping tracks that aren't downloaded or cached".into()),
                code: Some(PlayerNoticeCode::OfflineSkipping),
                detail: None
            }),
        );
        push(
            "event.playerNotice.skipped",
            json!(Event::PlayerNotice {
                message: Some("Couldn't play Title, skipped".into()),
                code: Some(PlayerNoticeCode::CouldNotPlaySkipped),
                detail: Some("Title".into())
            }),
        );
        push(
            "event.networkChanged",
            json!(Event::NetworkChanged {
                network: Some(NetworkState {
                    kind: NetworkKind::Cellular,
                    metered: true,
                    network_id: None
                })
            }),
        );
        push(
            "event.networkChanged.none",
            json!(Event::NetworkChanged { network: None }),
        );
        push(
            "event.batterySaverChanged",
            json!(Event::BatterySaverChanged {
                saver: hocket_core::saver::resolve(
                    SaverLevel::Off,
                    SaverLevel::Medium,
                    true,
                    true,
                    &[],
                ),
            }),
        );
        push(
            "event.libraryChanged",
            json!(Event::LibraryChanged {
                server_id: "srv".into(),
                tables: vec!["tracks".into()],
                ids: vec![]
            }),
        );
        push(
            "event.nowPlaying.none",
            json!(Event::NowPlayingChanged { entry: None }),
        );
        push(
            "event.handoffPicker",
            json!(Event::HandoffPickerChanged {
                open: true,
                targets: vec![DeviceInfo {
                    id: "d2".into(),
                    name: "Laptop".into(),
                    platform: Platform::Linux,
                    app_version: "0.1.0".into(),
                    playing: false,
                    ready: true,
                    last_seen: 1_700_000_000_000.0,
                    is_self: false,
                }]
            }),
        );
        push(
            "event.error",
            json!(Event::Error {
                kind: ErrorKind::Auth,
                message: "bad password".into(),
                detail: None,
                account_id: Some("srv".into()),
            }),
        );
        push(
            "event.sessionChanged",
            json!(Event::SessionChanged {
                document: SessionDocument {
                    schema_version: 1,
                    session_id: "s1".into(),
                    scope: "srv:me".into(),
                    revision: 7,
                    updated_at: 1_700_000_000_000.0,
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
            }),
        );
        push(
            "config",
            json!(CoreConfig {
                data_dir: "/data".into(),
                cache_dir: "/cache".into(),
                device_id: "dev1".into(),
                device_name: "Pixel".into(),
                platform: Platform::Android,
                app_version: "0.1.0".into(),
                audio: AudioMode::External,
                coordinator_listen: None,
            }),
        );
        v
    }

    /// Writes the fixtures next to the Kotlin tests. Run explicitly; skipped when the
    /// android tree isn't present (e.g. a packaged crate).
    #[test]
    fn write_json_fixtures() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../android/core/src/test/resources");
        if !root.parent().map(|p| p.exists()).unwrap_or(false) {
            eprintln!("android tree not present, skipping fixture write");
            return;
        }
        std::fs::create_dir_all(&root).expect("create fixtures dir");
        let map: serde_json::Map<String, Value> = fixtures()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let text = serde_json::to_string_pretty(&Value::Object(map)).expect("serialise fixtures");
        std::fs::write(root.join("json-fixtures.json"), text + "\n").expect("write fixtures");
    }

    /// Navidrome's real `enhanced=true` answer for "Tally" run through the core's adapter, for the
    /// Kotlin parity test: the fake core's port of the adapter (`EnhancedLyrics`) must turn the same
    /// raw document into exactly this `Lyrics`.
    #[test]
    fn write_enhanced_lyrics_fixture() {
        const RAW: &str =
            include_str!("../../hocket-core/src/subsonic/fixtures/lyrics_enhanced.json");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../android/core/src/test/resources");
        if !root.parent().map(|p| p.exists()).unwrap_or(false) {
            eprintln!("android tree not present, skipping fixture write");
            return;
        }
        let response = hocket_core::lyrics::raw::LyricsListResponse::parse(RAW).expect("fixture");
        let lyrics = hocket_core::lyrics::adapt_response("tally", &response).expect("lyrics");
        assert_eq!(lyrics.tier, LyricsTier::Syllable);
        std::fs::create_dir_all(&root).expect("create fixtures dir");
        let text = serde_json::to_string(&json!(lyrics)).expect("serialise lyrics");
        std::fs::write(root.join("lyrics-enhanced-adapted.json"), text + "\n")
            .expect("write fixture");
    }

    /// The Kotlin side depends on these three wire conventions.
    #[test]
    fn wire_conventions() {
        assert_eq!(json!(Command::Play), json!({"type": "play"}));
        assert_eq!(
            json!(Command::PlayNext {
                tracks: vec![],
                keys: vec![]
            }),
            json!({"type": "playNext", "data": {"tracks": [], "keys": []}})
        );
        assert_eq!(
            json!(QueryResult::Count(1)),
            json!({"type": "count", "data": 1})
        );
        // Named structs are camelCase; anonymous variant payloads keep snake_case.
        assert_eq!(
            json!(Page {
                offset: 1,
                limit: 2
            }),
            json!({"offset": 1, "limit": 2})
        );
        assert_eq!(
            json!(Query::Artwork {
                id: "x".into(),
                size: 64,
                display: false,
            }),
            json!({"type": "artwork", "data": {"id": "x", "size": 64}})
        );
    }
}
