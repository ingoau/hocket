use std::collections::HashSet;

use super::*;
use crate::api::{ContextKind, PinTarget, RatingTarget, TrackRef};

struct FakeResolver;

impl Resolver for FakeResolver {
    fn track_for_key(&self, key: &QueueKey) -> Option<TrackRef> {
        key.strip_prefix("key-")
            .map(|t| TrackRef::new("srv", format!("track-{t}")))
    }
    fn is_upcoming(&self, key: &QueueKey) -> bool {
        key.starts_with("key-up")
    }
    fn context_tracks(&self, server_id: &str, kind: &ContextKind) -> Vec<TrackRef> {
        let ids = match kind {
            ContextKind::Album { id } => vec![format!("{id}-1"), format!("{id}-2")],
            ContextKind::Playlist { id } => vec![format!("{id}-a")],
            _ => vec![],
        };
        ids.into_iter()
            .map(|id| TrackRef::new(server_id, id))
            .collect()
    }
    fn context_label(&self, _server_id: &str, kind: &ContextKind) -> String {
        NoResolver.context_label("", kind)
    }
}

fn state() -> StateView {
    StateView {
        server_id: Some("srv".into()),
        has_session: true,
        has_current: true,
        current_track_id: Some("cur".into()),
        queue_section: true,
        ..Default::default()
    }
}

fn tracks(ids: &[&str]) -> ActionTarget {
    ActionTarget::Tracks {
        tracks: TrackRef::list("srv", ids.iter().copied()),
    }
}

#[test]
fn registry_is_well_formed() {
    let r = ActionRegistry::new(Platform::Linux);
    let mut ids = HashSet::new();
    for d in r.definitions() {
        assert!(ids.insert(d.id), "duplicate action id {}", d.id);
        assert!(!d.label.is_empty() && !d.icon.is_empty());
        assert!(!d.targets.is_empty(), "{} has no targets", d.id);
        if let Some(c) = d.default_shortcut {
            normalise(c, Platform::Linux).unwrap_or_else(|e| panic!("{}: {e}", d.id));
        }
    }
    for required in [
        "play",
        "playNext",
        "addToQueue",
        "playLater",
        "clearQueueGroup",
        "stashQueueGroup",
        "addToPlaylist",
        "removeFromPlaylist",
        "removeFromQueue",
        "rate0",
        "rate1",
        "rate2",
        "rate3",
        "rate4",
        "rate5",
        "love",
        "unlove",
        "download",
        "unpin",
        "goToAlbum",
        "goToArtist",
        "shuffle",
        "repeat",
        "autoplay",
        "clearQueue",
        "saveQueueAsPlaylist",
        "undo",
        "redo",
        "selectAll",
        "openCommandPalette",
        "toggleQueuePanel",
        "toggleFullscreen",
        "toggleMiniPlayer",
        "sleepTimer",
        "handoff",
        "resumeHere",
        "copyDiagnostics",
    ] {
        assert!(r.get(required).is_some(), "missing {required}");
    }
    // Every default order references real actions, without duplicates.
    for s in Surface::ALL {
        let order = r.default_order(s);
        let set: HashSet<&String> = order.iter().collect();
        assert_eq!(set.len(), order.len(), "{s:?} has duplicates");
        for id in &order {
            assert!(r.get(id).is_some(), "{s:?} lists unknown {id}");
        }
        assert_eq!(Surface::parse(s.as_str()), Some(s));
    }
    assert_eq!(Surface::parse("nope"), None);
    // Default chords never collide.
    let mut chords = HashSet::new();
    for d in r.definitions() {
        if let Some(c) = r.default_shortcut(d.id) {
            assert!(chords.insert(c.clone()), "default chord {c} used twice");
        }
    }
}

#[test]
fn design_keyboard_table() {
    let r = ActionRegistry::new(Platform::Linux);
    let expect = [
        ("Ctrl+K", "openCommandPalette"),
        ("Ctrl+F", "findInList"),
        ("Space", "togglePlay"),
        ("ArrowLeft", "seekBackward"),
        ("ArrowRight", "seekForward"),
        ("Shift+ArrowLeft", "previous"),
        ("Shift+ArrowRight", "next"),
        ("Q", "toggleQueuePanel"),
        ("F", "toggleFullscreen"),
        ("M", "toggleMiniPlayer"),
        ("0", "rate0"),
        ("5", "rate5"),
        ("Ctrl+Z", "undo"),
        ("Ctrl+Shift+Z", "redo"),
        ("Ctrl+Y", "redoAlt"),
        ("Ctrl+A", "selectAll"),
        ("Delete", "remove"),
    ];
    for (chord, id) in expect {
        assert_eq!(r.action_for_chord(chord), Some(id), "{chord}");
    }
    let mac = ActionRegistry::new(Platform::MacOs);
    assert_eq!(mac.action_for_chord("Cmd+K"), Some("openCommandPalette"));
    assert_eq!(mac.action_for_chord("cmd+shift+z"), Some("redo"));
    assert_eq!(mac.shortcut_for("redo").as_deref(), Some("Shift+Cmd+Z"));
    assert_eq!(
        mac.action_for_chord("Ctrl+K"),
        None,
        "Control is not Command on macOS"
    );
    assert_eq!(mac.shortcut_for("undo").as_deref(), Some("Cmd+Z"));
}

#[test]
fn shortcut_rebinding_and_conflicts() {
    let mut r = ActionRegistry::new(Platform::Windows);
    assert_eq!(
        r.set_shortcut("nope", Some("Ctrl+J")),
        Err(ActionError::UnknownAction("nope".into()))
    );
    assert!(matches!(
        r.set_shortcut("shuffle", Some("ctrl+shift")),
        Err(ActionError::Chord(ChordError::KeyCount))
    ));
    assert_eq!(
        r.set_shortcut("shuffle", Some("ctrl+k")),
        Err(ActionError::Conflict {
            chord: "Ctrl+K".into(),
            other_action_id: "openCommandPalette".into()
        })
    );
    r.set_shortcut("shuffle", Some("ctrl+shift+u")).unwrap();
    assert_eq!(r.shortcut_for("shuffle").as_deref(), Some("Ctrl+Shift+U"));
    assert_eq!(r.action_for_chord("Ctrl+Shift+U"), Some("shuffle"));
    // Rebinding an action to its own chord is fine; unbinding frees the chord.
    r.set_shortcut("shuffle", Some("Ctrl+Shift+U")).unwrap();
    r.set_shortcut("openCommandPalette", None).unwrap();
    assert_eq!(r.action_for_chord("Ctrl+K"), None);
    r.set_shortcut("shuffle", Some("Ctrl+K")).unwrap();
    assert_eq!(r.action_for_chord("Ctrl+K"), Some("shuffle"));
    // Setting the default explicitly clears the override.
    r.set_shortcut("shuffle", None).unwrap();
    r.set_shortcut("openCommandPalette", Some("Ctrl+K"))
        .unwrap();
    assert!(!r
        .customisation()
        .shortcuts
        .contains_key("openCommandPalette"));
    r.reset_shortcut("shuffle");
    assert_eq!(r.shortcut_for("shuffle"), None);

    let list = r.shortcuts();
    let undo = list.iter().find(|s| s.action_id == "undo").unwrap();
    assert_eq!(undo.shortcut.as_deref(), Some("Ctrl+Z"));
    assert_eq!(undo.default_shortcut.as_deref(), Some("Ctrl+Z"));
    assert!(
        !list.iter().any(|s| s.action_id == "shuffle"),
        "unbound actions without a default are not listed"
    );
}

#[test]
fn customisation_round_trips_across_platforms() {
    let mut linux = ActionRegistry::new(Platform::Linux);
    linux.set_shortcut("shuffle", Some("Mod+U")).unwrap();
    linux.set_shortcut("undo", None).unwrap();
    linux.set_order(
        Surface::MediaSession,
        vec![
            "togglePlay".into(),
            "next".into(),
            "bogus".into(),
            "next".into(),
        ],
    );
    linux.set_order(Surface::Sidebar, linux.default_order(Surface::Sidebar));
    let json = linux.to_json();
    let c: ActionCustomisation = serde_json::from_str(&json).unwrap();
    assert_eq!(c.shortcuts["shuffle"].as_deref(), Some("Mod+U"));
    assert_eq!(c.shortcuts["undo"], None);
    assert_eq!(c.orders["mediaSession"], vec!["togglePlay", "next"]);
    assert!(
        !c.orders.contains_key("sidebar"),
        "the default order is not stored"
    );

    let mut mac = ActionRegistry::new(Platform::MacOs);
    mac.from_json(&json).unwrap();
    assert_eq!(mac.shortcut_for("shuffle").as_deref(), Some("Cmd+U"));
    assert_eq!(mac.shortcut_for("undo"), None);
    assert_eq!(mac.order(Surface::MediaSession), vec!["togglePlay", "next"]);
    assert_eq!(mac.to_json(), json);
    // A conflicting stored chord is dropped, not fatal.
    let mut broken = ActionRegistry::new(Platform::Linux);
    broken
        .from_json(r#"{"shortcuts":{"shuffle":"Mod+K","repeat":"garbage+"}}"#)
        .unwrap();
    assert_eq!(broken.shortcut_for("shuffle"), None);
    assert!(broken.from_json("not json").is_err());
}

/// An order saved before the Library hub gains the Library in the sidebar and Pin / Unpin to
/// Library in the context menu, once; a current save is left as the user made it.
#[test]
fn version_one_orders_gain_the_library() {
    let mut r = ActionRegistry::new(Platform::Linux);
    r.from_json(
        r#"{"orders":{"sidebar":["navigateHome","navigateAlbums","navigatePlaylists"],"contextMenu":["playNext","goToArtist","addToPlaylist"]}}"#,
    )
    .unwrap();
    assert_eq!(
        r.order(Surface::Sidebar),
        vec![
            "navigateHome",
            "navigateLibrary",
            "navigateAlbums",
            "navigatePlaylists"
        ]
    );
    // A saved context-menu order is dropped: item menus are laid out by `menu`.
    assert_eq!(
        r.order(Surface::ContextMenu),
        r.default_order(Surface::ContextMenu)
    );
    // Written back as the current version: removing the Library again sticks.
    r.set_order(
        Surface::Sidebar,
        vec!["navigateHome".into(), "navigateAlbums".into()],
    );
    let mut again = ActionRegistry::new(Platform::Linux);
    again.from_json(&r.to_json()).unwrap();
    assert_eq!(
        again.order(Surface::Sidebar),
        vec!["navigateHome", "navigateAlbums"]
    );
}

#[test]
fn one_song_is_not_offered_shuffle() {
    let r = ActionRegistry::new(Platform::Linux);
    let s = state();
    let offered = |t: &ActionTarget| {
        r.actions_for(Surface::ContextMenu, t, &s)
            .iter()
            .any(|d| d.id == "playShuffled")
    };
    assert!(!offered(&tracks(&["a"])));
    assert!(offered(&tracks(&["a", "b"])));
    assert!(offered(&ActionTarget::Albums {
        ids: vec!["x".into()]
    }));
}

#[test]
fn surfaces_filter_and_order() {
    let mut r = ActionRegistry::new(Platform::Linux);
    let s = state();
    let menu = r.actions_for(Surface::ContextMenu, &tracks(&["a", "b"]), &s);
    let ids: Vec<&str> = menu.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        &ids[..5],
        &[
            "play",
            "playShuffled",
            "playNext",
            "addToQueue",
            "playLater"
        ]
    );
    // With the Queue section off, "Add to queue" leaves the menu.
    let off = StateView {
        queue_section: false,
        ..s.clone()
    };
    let menu = r.actions_for(Surface::ContextMenu, &tracks(&["a", "b"]), &off);
    assert!(!menu.iter().any(|d| d.id == "addToQueue"));
    assert!(ids.contains(&"rate3") && ids.contains(&"download") && ids.contains(&"addToPlaylist"));
    assert!(!ids.contains(&"removeFromQueue"), "not for tracks");
    assert!(
        !ids.contains(&"undo"),
        "global actions stay out of a track's context menu"
    );
    let rfp = menu.iter().find(|d| d.id == "removeFromPlaylist").unwrap();
    assert!(!rfp.enabled, "not viewing a playlist");
    let go = menu.iter().find(|d| d.id == "goToAlbum").unwrap();
    assert!(!go.enabled, "two tracks selected");
    assert!(menu.iter().all(|d| d.enabled
        || matches!(
            d.id.as_str(),
            "removeFromPlaylist"
                | "goToAlbum"
                | "goToArtist"
                | "pinToLibrary"
                | "unpinFromLibrary"
                | "preview"
        )));

    let queue_menu = r.actions_for(
        Surface::ContextMenu,
        &ActionTarget::QueueItems {
            keys: vec!["key-1".into()],
        },
        &s,
    );
    assert!(queue_menu
        .iter()
        .any(|d| d.id == "removeFromQueue" && d.enabled));

    let saved_menu = r.actions_for(
        Surface::ContextMenu,
        &ActionTarget::SavedQueue { id: "q".into() },
        &s,
    );
    let saved_ids: Vec<&str> = saved_menu.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        saved_ids,
        vec![
            "play",
            "playShuffled",
            "restoreSavedQueue",
            "pinSavedQueue",
            "unpinSavedQueue",
            "saveQueueAsPlaylist",
            "deleteSavedQueue"
        ]
    );
    assert!(
        saved_menu
            .iter()
            .find(|d| d.id == "deleteSavedQueue")
            .unwrap()
            .destructive
    );

    // The palette shows global actions alongside a selection, with state-driven enablement.
    let palette = r.actions_for(Surface::Palette, &tracks(&["a"]), &s);
    let undo = palette.iter().find(|d| d.id == "undo").unwrap();
    assert!(!undo.enabled);
    assert_eq!(undo.default_shortcut.as_deref(), Some("Ctrl+Z"));
    let s2 = StateView {
        can_undo: true,
        text_field_focused: true,
        ..state()
    };
    assert!(
        !r.descriptor("undo", &ActionTarget::None, &s2)
            .unwrap()
            .enabled,
        "Ctrl+Z belongs to the field"
    );
    let s3 = StateView {
        can_undo: true,
        ..state()
    };
    assert!(
        r.descriptor("undo", &ActionTarget::None, &s3)
            .unwrap()
            .enabled
    );
    assert!(r.all_for(&ActionTarget::None, &s).len() >= 40);

    // Choose-and-order: not for item menus (`menu.overrides` customises them).
    r.set_order(
        Surface::ContextMenu,
        vec!["playLater".into(), "play".into()],
    );
    assert!(r.customisation().orders.is_empty());
    assert!(r.set_order_str("contextMenu", vec![]).is_err());
    assert!(r.set_order_str("bogus", vec![]).is_err());
    r.set_order_str("sidebar", vec!["navigateAlbums".into()])
        .unwrap();
    assert_eq!(r.order(Surface::Sidebar), vec!["navigateAlbums"]);
    r.set_order_str("sidebar", r.default_order(Surface::Sidebar))
        .unwrap();
    assert!(r.customisation().orders.is_empty());
    assert!(r.actions_for_str("nope", &ActionTarget::None, &s).is_err());
}

#[test]
fn handlers_map_to_commands() {
    let r = ActionRegistry::new(Platform::Linux);
    let s = state();
    let res = FakeResolver;
    let c = r.commands("play", &tracks(&["a", "b"]), &s, &res).unwrap();
    assert_eq!(
        c,
        vec![Command::PlayTracks {
            tracks: TrackRef::list("srv", ["a", "b"]),
            start_index: 0,
            label: "Selection".into(),
            shuffle: false,
            start_position_ms: 0,
        }]
    );
    let c = r
        .commands(
            "playShuffled",
            &ActionTarget::Albums {
                ids: vec!["al".into()],
            },
            &s,
            &res,
        )
        .unwrap();
    match &c[0] {
        Command::PlayContext { args } => {
            assert_eq!(args.context.kind, ContextKind::Album { id: "al".into() });
            assert_eq!(args.context.tracks, vec!["al-1", "al-2"]);
            assert!(args.shuffle);
            assert_eq!(args.start_index, None);
        }
        other => panic!("{other:?}"),
    }
    let c = r
        .commands(
            "play",
            &ActionTarget::Albums {
                ids: vec!["x".into(), "y".into()],
            },
            &s,
            &res,
        )
        .unwrap();
    assert!(matches!(&c[0], Command::PlayTracks { tracks, .. } if tracks.len() == 4));
    for (action, shuffle) in [("play", false), ("playShuffled", true)] {
        let c = r
            .commands(
                action,
                &ActionTarget::Playlists {
                    ids: vec!["late".into()],
                },
                &s,
                &res,
            )
            .unwrap();
        match &c[0] {
            Command::PlayContext { args } => {
                assert_eq!(args.shuffle, shuffle, "{action}");
                assert_eq!(
                    args.start_index, None,
                    "{action} starts at the top, not at a song the listener picked"
                );
            }
            other => panic!("{action}: {other:?}"),
        }
    }
    assert_eq!(
        r.commands(
            "play",
            &ActionTarget::QueueItems {
                keys: vec!["key-9".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::JumpToQueueItem {
            key: "key-9".into()
        }]
    );
    assert_eq!(
        r.commands(
            "play",
            &ActionTarget::SavedQueue { id: "sq".into() },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::RestoreSavedQueue { id: "sq".into() }]
    );
    assert_eq!(
        r.commands("play", &ActionTarget::None, &s, &res).unwrap(),
        vec![Command::Play]
    );

    assert_eq!(
        r.commands(
            "playNext",
            &ActionTarget::QueueItems {
                keys: vec!["key-1".into(), "key-2".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::PlayNext {
            tracks: vec![],
            keys: vec!["key-1".into(), "key-2".into()]
        }]
    );
    // Queue rows travel by key: the reducer moves the ones still to play and
    // copies the ones already played.
    assert_eq!(
        r.commands(
            "addToQueue",
            &ActionTarget::QueueItems {
                keys: vec!["key-up1".into(), "key-1".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::AddToQueue {
            tracks: vec![],
            keys: vec!["key-up1".into(), "key-1".into()]
        }]
    );
    assert_eq!(
        r.commands(
            "addToQueue",
            &ActionTarget::Tracks {
                tracks: TrackRef::list("srv", ["t9"])
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::AddToQueue {
            tracks: TrackRef::list("srv", ["t9"]),
            keys: vec![]
        }]
    );
    // "Add to queue" is offered only with the Queue section setting on.
    let off = StateView {
        queue_section: false,
        ..s.clone()
    };
    assert!(r
        .commands(
            "addToQueue",
            &ActionTarget::Tracks {
                tracks: TrackRef::list("srv", ["t9"])
            },
            &off,
            &res
        )
        .is_err());
    // The group's actions need a group.
    assert!(r
        .commands("clearQueueGroup", &ActionTarget::None, &s, &res)
        .is_err());
    let grouped = StateView {
        queue_group_count: 2,
        ..s.clone()
    };
    assert_eq!(
        r.commands("clearQueueGroup", &ActionTarget::None, &grouped, &res)
            .unwrap(),
        vec![Command::ClearQueueGroup]
    );
    assert_eq!(
        r.commands("stashQueueGroup", &ActionTarget::None, &grouped, &res)
            .unwrap(),
        vec![Command::StashQueueGroup]
    );
    assert_eq!(
        r.commands(
            "playLater",
            &ActionTarget::Playlists {
                ids: vec!["pl".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::PlayLater {
            tracks: TrackRef::list("srv", ["pl-a"]),
            keys: vec![]
        }]
    );
    assert_eq!(
        r.commands("rate4", &ActionTarget::None, &s, &res).unwrap(),
        vec![Command::SetRating {
            targets: vec![RatingTarget::Track {
                id: "cur".into(),
                source: "srv".into()
            }],
            rating: 4
        }]
    );
    assert_eq!(
        r.commands(
            "rate0",
            &ActionTarget::Albums {
                ids: vec!["al".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::SetRating {
            targets: vec![RatingTarget::Album { id: "al".into() }],
            rating: 0
        }]
    );
    assert_eq!(
        r.commands(
            "love",
            &ActionTarget::Artists {
                ids: vec!["ar".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::SetArtistLoved {
            artist_id: "ar".into(),
            loved: true
        }]
    );
    assert_eq!(
        r.commands("unlove", &tracks(&["t"]), &s, &res).unwrap(),
        vec![Command::SetLoved {
            targets: vec![RatingTarget::Track {
                id: "t".into(),
                source: "srv".into()
            }],
            loved: false
        }]
    );
    assert_eq!(
        r.commands(
            "download",
            &ActionTarget::Playlists {
                ids: vec!["pl".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::Pin {
            target: PinTarget::Playlist { id: "pl".into() },
            transcode: false
        }]
    );
    assert_eq!(
        r.commands("unpin", &tracks(&["t"]), &s, &res).unwrap(),
        vec![Command::Unpin {
            target: PinTarget::Track { id: "t".into() }
        }]
    );
    assert_eq!(
        r.commands(
            "removeFromQueue",
            &ActionTarget::QueueItems {
                keys: vec!["k".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::RemoveQueueItems {
            keys: vec!["k".into()]
        }]
    );
    assert_eq!(
        r.commands(
            "remove",
            &ActionTarget::QueueItems {
                keys: vec!["k".into()]
            },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::RemoveQueueItems {
            keys: vec!["k".into()]
        }]
    );
    let in_pl = StateView {
        viewing_playlist: Some("pl".into()),
        selection_indices: vec![3, 7],
        ..state()
    };
    assert_eq!(
        r.commands("remove", &tracks(&["t", "u"]), &in_pl, &res)
            .unwrap(),
        vec![Command::PlaylistRemove {
            playlist_id: "pl".into(),
            indices: vec![3, 7]
        }]
    );
    let smart = StateView {
        viewing_playlist_is_smart: true,
        ..in_pl.clone()
    };
    assert_eq!(
        r.commands("removeFromPlaylist", &tracks(&["t"]), &smart, &res),
        Err(ActionError::Disabled("removeFromPlaylist".into()))
    );

    assert_eq!(
        r.commands("shuffle", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![Command::SetShuffle { enabled: true }]
    );
    let on = StateView {
        shuffle: true,
        repeat: RepeatMode::All,
        autoplay: true,
        ..state()
    };
    assert_eq!(
        r.commands("shuffle", &ActionTarget::None, &on, &res)
            .unwrap(),
        vec![Command::SetShuffle { enabled: false }]
    );
    assert_eq!(
        r.commands("repeat", &ActionTarget::None, &on, &res)
            .unwrap(),
        vec![Command::SetRepeat {
            mode: RepeatMode::One
        }]
    );
    assert_eq!(
        r.commands("autoplay", &ActionTarget::None, &on, &res)
            .unwrap(),
        vec![Command::SetAutoplay { enabled: false }]
    );
    assert_eq!(
        r.commands("reshuffle", &ActionTarget::None, &on, &res)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        r.commands("clearQueue", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![Command::ClearQueue]
    );
    assert_eq!(
        r.commands("seekForward", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![Command::SeekBy {
            delta_ms: SEEK_STEP_MS
        }]
    );
    assert_eq!(
        r.commands("seekBackward", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![Command::SeekBy {
            delta_ms: -SEEK_STEP_MS
        }]
    );
    assert_eq!(
        r.commands("next", &ActionTarget::None, &s, &res).unwrap(),
        vec![Command::Next]
    );
    assert_eq!(
        r.commands("togglePlay", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![Command::TogglePlay]
    );
    assert_eq!(
        r.commands("stopAtEndOfTrack", &ActionTarget::None, &s, &res)
            .unwrap()
            .len(),
        1
    );
    let timer = StateView {
        sleep_timer_active: true,
        ..state()
    };
    assert_eq!(
        r.commands("cancelSleepTimer", &ActionTarget::None, &timer, &res)
            .unwrap(),
        vec![Command::SetSleepTimer { timer: None }]
    );
    assert_eq!(
        r.commands("cancelSleepTimer", &ActionTarget::None, &s, &res),
        Err(ActionError::Disabled("cancelSleepTimer".into()))
    );
    let peers = StateView {
        peer_count: 2,
        has_resume_offer: true,
        ..state()
    };
    assert_eq!(
        r.commands("handoff", &ActionTarget::None, &peers, &res)
            .unwrap(),
        vec![Command::OpenHandoffPicker]
    );
    assert_eq!(
        r.commands("resumeHere", &ActionTarget::None, &peers, &res)
            .unwrap(),
        vec![Command::ResumeHere]
    );
    assert_eq!(
        r.commands("handoff", &ActionTarget::None, &s, &res),
        Err(ActionError::Disabled("handoff".into()))
    );
    let undoable = StateView {
        can_undo: true,
        can_redo: true,
        has_cleared_selection: true,
        ..state()
    };
    assert_eq!(
        r.commands("undo", &ActionTarget::None, &undoable, &res)
            .unwrap(),
        vec![Command::Undo]
    );
    assert_eq!(
        r.commands("redo", &ActionTarget::None, &undoable, &res)
            .unwrap(),
        vec![Command::Redo]
    );
    assert_eq!(
        r.commands("restoreSelection", &ActionTarget::None, &undoable, &res)
            .unwrap(),
        vec![Command::RestoreSelection]
    );
    assert_eq!(
        r.commands(
            "deletePlaylist",
            &ActionTarget::Playlists {
                ids: vec!["p".into()]
            },
            &StateView {
                playlists_mine: true,
                ..s.clone()
            },
            &res
        )
        .unwrap(),
        vec![Command::DeletePlaylist {
            playlist_id: "p".into()
        }]
    );
    assert_eq!(
        r.commands(
            "pinSavedQueue",
            &ActionTarget::SavedQueue { id: "q".into() },
            &s,
            &res
        )
        .unwrap(),
        vec![Command::PinSavedQueue {
            id: "q".into(),
            pinned: true
        }]
    );
    // UI-handled actions validate but return nothing.
    assert_eq!(
        r.commands("goToAlbum", &tracks(&["t"]), &s, &res).unwrap(),
        vec![]
    );
    assert!(r.get("goToAlbum").unwrap().ui_handled);
    assert_eq!(
        r.commands("copyDiagnostics", &ActionTarget::None, &s, &res)
            .unwrap(),
        vec![]
    );
    // Errors.
    assert_eq!(
        r.commands("nope", &ActionTarget::None, &s, &res),
        Err(ActionError::UnknownAction("nope".into()))
    );
    assert_eq!(
        r.commands("removeFromQueue", &tracks(&["t"]), &s, &res),
        Err(ActionError::NotApplicable("removeFromQueue".into()))
    );
    assert_eq!(
        r.commands("play", &tracks(&[]), &s, &res),
        Err(ActionError::Disabled("play".into()))
    );
    assert_eq!(r.label("clearQueue"), Some("Clear queue"));
}

/// Removing from the stash finds the entry listing each song; songs not in the stash leave it off.
#[test]
fn remove_from_stash_names_the_listed_entries() {
    let r = ActionRegistry::new(Platform::Linux);
    let res = NoResolver;
    let s = StateView {
        stash_entries: vec![
            (TrackRef::new("srv", "a"), "e-a".into()),
            (TrackRef::new("srv", "b"), "e-b".into()),
        ],
        ..state()
    };
    assert_eq!(
        r.commands("removeFromStash", &tracks(&["b", "x"]), &s, &res)
            .unwrap(),
        vec![Command::StashRemove {
            entry_ids: vec!["e-b".into()]
        }]
    );
    assert_eq!(
        r.commands("removeFromStash", &tracks(&["x"]), &s, &res),
        Err(ActionError::Disabled("removeFromStash".into()))
    );
    // Another account's song of the same id isn't the stashed one.
    let other = ActionTarget::Tracks {
        tracks: vec![TrackRef::new("other", "a")],
    };
    assert_eq!(
        r.commands("removeFromStash", &other, &s, &res),
        Err(ActionError::Disabled("removeFromStash".into()))
    );
}

#[test]
fn media_session_buttons_follow_customisation() {
    let mut r = ActionRegistry::new(Platform::Android);
    let s = state();
    assert_eq!(
        r.media_session_actions(&s),
        vec![
            MediaSessionAction::Previous,
            MediaSessionAction::Play,
            MediaSessionAction::Next,
            MediaSessionAction::Shuffle,
            MediaSessionAction::Repeat,
            MediaSessionAction::Love,
            MediaSessionAction::Seek,
            MediaSessionAction::Stop,
        ]
    );
    let playing = StateView {
        is_playing: true,
        current_loved: true,
        ..state()
    };
    let a = r.media_session_actions(&playing);
    assert_eq!(a[1], MediaSessionAction::Pause);
    assert!(
        !a.contains(&MediaSessionAction::Love),
        "already loved: the love button is not offered"
    );
    r.set_order(
        Surface::MediaSession,
        vec!["next".into(), "togglePlay".into(), "rate".into()],
    );
    assert_eq!(
        &r.media_session_actions(&s)[..3],
        &[
            MediaSessionAction::Next,
            MediaSessionAction::Play,
            MediaSessionAction::Rate
        ]
    );
    assert_eq!(r.media_session_actions(&StateView::default()), vec![]);
}

/// Stash is a media-session button only after the user turns it on. It stays
/// offered once the track is already stashed: the tap is a no-op, not an unstash.
#[test]
fn stash_is_off_the_media_session_until_chosen() {
    let mut r = ActionRegistry::new(Platform::Android);
    let s = state();
    assert!(!r
        .media_session_actions(&s)
        .contains(&MediaSessionAction::Stash));
    r.set_order(
        Surface::MediaSession,
        vec!["togglePlay".into(), "stash".into()],
    );
    let a = r.media_session_actions(&s);
    assert!(a.contains(&MediaSessionAction::Stash));
    assert_eq!(a[0], MediaSessionAction::Play);
}

/// Android shows about two custom buttons. Stash starts after shuffle, repeat
/// and love, so the user-edit path moves it up. Saving that order and loading
/// it again does not: a reload has no "previous" order and must not treat the
/// saved place as a fresh opt-in.
#[test]
fn turning_stash_on_puts_it_among_the_buttons_android_shows() {
    let media = [
        "previous",
        "togglePlay",
        "next",
        "shuffle",
        "repeat",
        "love",
    ]
    .map(str::to_string)
    .to_vec();
    let with_stash_last = {
        let mut ids = media.clone();
        ids.push("stash".into());
        ids
    };
    let shown = show_new_stash(&media, with_stash_last.clone());
    assert_eq!(
        shown,
        [
            "previous",
            "togglePlay",
            "next",
            "stash",
            "shuffle",
            "repeat",
            "love"
        ]
        .map(str::to_string)
        .to_vec()
    );

    let mut r = ActionRegistry::new(Platform::Android);
    r.set_order(Surface::MediaSession, with_stash_last.clone());
    assert_eq!(r.order(Surface::MediaSession), with_stash_last);
    let saved = r.to_json();
    let mut loaded = ActionRegistry::new(Platform::Android);
    loaded.from_json(&saved).unwrap();
    assert_eq!(loaded.order(Surface::MediaSession), with_stash_last);
}

/// The Library place has its own action (it used to borrow `navigateAlbums`); the desktop's
/// default sidebar is Home and the Library, with the pins under them.
#[test]
fn navigate_library_is_a_navigation_action() {
    let mut r = ActionRegistry::new(Platform::Android);
    let d = r.get("navigateLibrary").expect("navigateLibrary");
    assert_eq!((d.label, d.icon), ("Library", "library_music"));
    assert!(d.ui_handled);
    assert_eq!(d.category, defs::Category::Navigation);
    assert_eq!(
        r.default_order(Surface::Sidebar),
        vec!["navigateHome".to_string(), "navigateLibrary".to_string()]
    );
    let palette = r.actions_for(Surface::Palette, &ActionTarget::None, &state());
    assert!(palette
        .iter()
        .any(|a| a.id == "navigateLibrary" && a.enabled));

    let bar = ["navigateHome", "findInList", "navigateLibrary"].map(String::from);
    r.set_order(Surface::Sidebar, bar.to_vec());
    assert_eq!(r.order(Surface::Sidebar), bar);
    let sidebar = r.actions_for(Surface::Sidebar, &ActionTarget::None, &state());
    let ids: Vec<&str> = sidebar.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["navigateHome", "findInList", "navigateLibrary"]);
}

fn pinned(pins: &[(&str, &str)]) -> StateView {
    StateView {
        library_pins: pins
            .iter()
            .map(|(k, id)| super::LibraryPin {
                kind: k.to_string(),
                id: id.to_string(),
                tap: "open".into(),
                ..Default::default()
            })
            .collect(),
        ..state()
    }
}

fn pins_written(cmds: &[Command]) -> Vec<super::LibraryPin> {
    match cmds {
        [Command::SetSetting { key, value }] => {
            assert_eq!(key, "library.pins");
            serde_json::from_str(value).unwrap()
        }
        other => panic!("expected one SetSetting, got {other:?}"),
    }
}

/// Pin to Library offers itself for one album, artist, playlist or song that isn't
/// pinned yet, and appends it; Unpin from Library offers itself only for a pinned one and takes
/// out just that pin, keeping the others' order and tap choices.
#[test]
fn library_pins_toggle_through_the_setting() {
    let r = ActionRegistry::new(Platform::Linux);
    let album = ActionTarget::Albums {
        ids: vec!["al1".into()],
    };
    let s = pinned(&[("playlist", "pl1")]);
    let menu = r.actions_for(Surface::ContextMenu, &album, &s);
    assert!(menu.iter().any(|d| d.id == "pinToLibrary" && d.enabled));
    assert!(menu
        .iter()
        .any(|d| d.id == "unpinFromLibrary" && !d.enabled));
    let pins = pins_written(&r.commands("pinToLibrary", &album, &s, &NoResolver).unwrap());
    assert_eq!(
        pins.iter()
            .map(|p| (p.kind.as_str(), p.id.as_str(), p.tap.as_str()))
            .collect::<Vec<_>>(),
        vec![("playlist", "pl1", "open"), ("album", "al1", "open")]
    );

    // A song plays when tapped.
    let song = pins_written(
        &r.commands("pinToLibrary", &tracks(&["t1"]), &s, &NoResolver)
            .unwrap(),
    );
    assert_eq!(song[1].tap, "play");

    // Two albums at once: neither.
    let two = ActionTarget::Albums {
        ids: vec!["a".into(), "b".into()],
    };
    assert!(r.commands("pinToLibrary", &two, &s, &NoResolver).is_err());

    let mut s2 = pinned(&[("playlist", "pl1"), ("album", "al1"), ("genre", "Folk")]);
    s2.library_pins[2].tap = "shuffle".into();
    assert!(r
        .commands("pinToLibrary", &album, &s2, &NoResolver)
        .is_err());
    let left = pins_written(
        &r.commands("unpinFromLibrary", &album, &s2, &NoResolver)
            .unwrap(),
    );
    assert_eq!(
        left.iter()
            .map(|p| (p.kind.as_str(), p.tap.as_str()))
            .collect::<Vec<_>>(),
        vec![("playlist", "open"), ("genre", "shuffle")]
    );

    // A newer device's pin (unknown kind, extra field) survives pinning something else.
    let newer = StateView {
        library_pins: super::LibraryPin::list_from(&serde_json::json!([
            {"kind": "station", "id": "st1", "tap": "playNext", "serverId": "srv"}
        ])),
        ..state()
    };
    let kept = &r
        .commands("pinToLibrary", &album, &newer, &NoResolver)
        .unwrap();
    let Command::SetSetting { value, .. } = &kept[0] else {
        panic!("expected a setting write");
    };
    let written: serde_json::Value = serde_json::from_str(value).unwrap();
    assert_eq!(
        written[0],
        serde_json::json!({"kind": "station", "id": "st1", "tap": "playNext", "serverId": "srv"})
    );

    // Saved queues have their own "Pin queue" (kept from trimming); no second pin there.
    let saved = ActionTarget::SavedQueue { id: "q1".into() };
    assert!(!r
        .actions_for(Surface::ContextMenu, &saved, &s)
        .iter()
        .any(|d| d.id == "pinToLibrary"));
}

/// A version-2 now-playing order gains Stash after Add to playlist (or at the end without one),
/// once; a saved context-menu order is dropped.
#[test]
fn version_two_orders_gain_the_stash() {
    let mut r = ActionRegistry::new(Platform::Linux);
    r.from_json(
        r#"{"version":2,"orders":{"contextMenu":["playNext","addToPlaylist","love"],"nowPlaying":["love"]}}"#,
    )
    .unwrap();
    assert_eq!(
        r.order(Surface::ContextMenu),
        r.default_order(Surface::ContextMenu)
    );
    assert_eq!(r.order(Surface::NowPlaying), vec!["love", "stash"]);
    let mut again = ActionRegistry::new(Platform::Linux);
    again.from_json(&r.to_json()).unwrap();
    assert_eq!(again.order(Surface::NowPlaying), vec!["love", "stash"]);
    assert!(!again.to_json().contains("contextMenu"));
}

/// A chord the user had bound before the stash took it by default stays theirs; the stash action
/// starts unbound, and that sticks once saved.
#[test]
fn user_chords_win_over_the_stash_defaults() {
    let mut r = ActionRegistry::new(Platform::Linux);
    r.from_json(r#"{"version":2,"shortcuts":{"shuffle":"Mod+S"}}"#)
        .unwrap();
    assert_eq!(r.action_for_chord("Ctrl+S"), Some("shuffle"));
    assert_eq!(r.shortcut_for("stash"), None);
    assert_eq!(r.action_for_chord("Ctrl+Shift+S"), Some("openStash"));
    let mut again = ActionRegistry::new(Platform::Linux);
    again.from_json(&r.to_json()).unwrap();
    assert_eq!(again.action_for_chord("Ctrl+S"), Some("shuffle"));
    assert_eq!(again.shortcut_for("stash"), None);
    // Without an older save, the defaults hold.
    let fresh = ActionRegistry::new(Platform::Linux);
    assert_eq!(fresh.action_for_chord("Ctrl+S"), Some("stash"));
}
