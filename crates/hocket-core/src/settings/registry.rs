//! The settings registry: every key with its scope, type, default and
//! validation. Adding a setting means adding a row here (and its text in
//! [`super::strings`]); everything else is generic.

use serde_json::{json, Value};

use crate::api::{AutoplaySettings, SettingScope};

/// Value type of a setting, used for validation and for the settings UI.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingKind {
    Bool,
    /// Integer in `[min, max]`.
    Int {
        min: i64,
        max: i64,
    },
    /// Float in `[min, max]`; `null` allowed when `nullable`.
    Float {
        min: f64,
        max: f64,
        nullable: bool,
    },
    /// Free text; `None` allowed when `nullable`.
    Text {
        nullable: bool,
        max_len: usize,
    },
    /// One of a fixed set.
    Enum(&'static [&'static str]),
    /// Opaque JSON validated by `validate`.
    Json,
}

/// Extra validation hook for a setting value.
pub type Validator = fn(&Value) -> Result<(), String>;

/// Registry row.
pub struct SettingDef {
    pub key: &'static str,
    pub scope: SettingScope,
    pub kind: SettingKind,
    /// Default value (JSON).
    pub default: fn() -> Value,
    /// Extra validation for `Json` kinds (and any kind that needs more than
    /// the shape check). Returns a reason on failure.
    pub validate: Option<Validator>,
}

/// Well-known keys. Keep in step with [`REGISTRY`] and [`super::strings`].
pub mod keys {
    /// Offer "Add to queue" and the "Next in queue" group; off, Play Next
    /// inserts after the current song without starting a group.
    pub const QUEUE_SECTION: &str = "queue.section";
    pub const QUEUE_SAVED_CAP: &str = "queue.savedCap";
    /// Offer to continue an album that was started from the album and left unfinished.
    pub const PLAYBACK_RESUME_ALBUMS: &str = "playback.resumeAlbums";
    /// AutoMix: how consecutive tracks join ([`crate::api::TransitionSettings`]). Synced, so a
    /// queue sounds the same whichever device plays it.
    pub const PLAYBACK_TRANSITIONS: &str = "playback.transitions";
    pub const AUTOPLAY_SETTINGS: &str = "autoplay.settings";
    pub const AUTOPLAY_CONTEXT_OVERRIDES: &str = "autoplay.contextOverrides";
    pub const AUDIO_SETTINGS: &str = "audio.settings";
    pub const TRANSCODING_PROFILES: &str = "transcoding.profiles";
    pub const LYRICS_EXTERNAL_ENABLED: &str = "lyrics.external.enabled";
    pub const LYRICS_EXTERNAL_PROVIDER: &str = "lyrics.external.provider";
    pub const LYRICS_DEFAULT_OFFSET_MS: &str = "lyrics.defaultOffsetMs";
    /// The phone's full player shows the line being sung, word by word where the lyrics are timed
    /// that way, centred just above the song's title (the artwork moves up to make room). Off by
    /// default. Local: a phone's own look.
    pub const LYRICS_PLAYER_LINE: &str = "lyrics.playerLine";
    pub const RATINGS_LOVE_BRIDGE_ENABLED: &str = "ratings.loveBridge.enabled";
    pub const RATINGS_LOVE_BRIDGE_THRESHOLD: &str = "ratings.loveBridge.threshold";
    pub const BATTERY_AUTO_ENGAGE: &str = "battery.autoEngage";
    /// Whether other apps (media browsers, Android Auto) may browse the library and control
    /// playback. The system's own controls (notification, lock screen, Bluetooth) and apps with
    /// notification access always work.
    pub const MEDIA_EXTERNAL_CONTROL: &str = "media.externalControl";
    /// What goes between the links when several are shared: `newline` or `space`.
    pub const SHARE_SEPARATOR: &str = "share.separator";
    /// Name each shared link (`Title – Artist: link`) when several are shared.
    pub const SHARE_LABELS: &str = "share.labels";
    pub const BATTERY_LYRICS_FPS: &str = "battery.lyricsFps";
    /// The battery saver level chosen on this device ([`crate::api::SaverLevel`]).
    pub const BATTERY_LEVEL: &str = "battery.level";
    /// The level `battery.autoEngage` switches to while the device saves power.
    pub const BATTERY_AUTO_LEVEL: &str = "battery.autoLevel";
    /// What the `custom` level turns off: a list of [`crate::api::SaverFeature`]s.
    pub const BATTERY_CUSTOM: &str = "battery.custom";
    pub const DISPLAY_ANIMATED_BACKGROUND: &str = "display.animatedBackground";
    pub const DISPLAY_LYRICS_FPS: &str = "display.lyricsFps";
    pub const DISPLAY_THEME: &str = "display.theme";
    pub const DISPLAY_ACCENT: &str = "display.accent";
    pub const DISPLAY_DYNAMIC_COLOUR: &str = "display.dynamicColour";
    pub const DISPLAY_QUEUE_PANEL_SPLIT: &str = "display.queuePanelSplit";
    /// The full player's artwork: `automatic` (mirror or extend where the cover suits it, a card
    /// otherwise), `always` (mirror or extend every square cover) or `never` (always a card).
    pub const DISPLAY_IMMERSIVE_ARTWORK: &str = "display.immersiveArtwork";
    /// The star rating in the player (the full player and the desktop's bar): shown, or left to
    /// the song menu and the song's details. Off by default: Love is the song-first rating.
    /// Synced: a preference, not a device's.
    pub const DISPLAY_PLAYER_RATING: &str = "display.playerRating";
    /// An album's tracks name their artist on every row; off names it only where it is not the
    /// album's artist. Synced: a preference, not a device's.
    pub const DISPLAY_ALBUM_TRACK_ARTISTS: &str = "display.albumTrackArtists";
    /// The phone's navigation bar: a compact pill floating over the content (on), or the standard
    /// full-width bar along the bottom edge (off). Local: a phone's own look.
    pub const DISPLAY_FLOATING_NAV_BAR: &str = "display.floatingNavBar";
    /// Item menus: `{ id: "shown" | "more" | "hidden" }` for rows moved from their default
    /// ([`crate::actions::menu`]). Synced: one menu on every device.
    pub const MENU_OVERRIDES: &str = "menu.overrides";
    pub const ACTIONS_ORDER_SIDEBAR: &str = "actions.order.sidebar";
    pub const ACTIONS_ORDER_MEDIA_SESSION: &str = "actions.order.mediaSession";
    /// The phone's bottom bar: ordered place ids (the app's own, not action ids), [] = its default.
    /// Synced between phones; separate from the desktop sidebar's `actions.order.sidebar`.
    pub const NAV_MOBILE_BAR: &str = "nav.mobileBar";
    /// Home's sections: `[{"id", "on", "style"}]` in display order, [] = the platforms' default.
    /// Ids and styles the reader doesn't know are skipped (a newer device may add some).
    pub const HOME_SECTIONS: &str = "home.sections";
    /// What's pinned to the top of the Library (the desktop's sidebar):
    /// `[{"kind", "id", "tap"}]` in display order. `tap` is what a tap does: `open`, `play` or
    /// `shuffle` (the last two only for albums, artists and playlists).
    pub const LIBRARY_PINS: &str = "library.pins";
    /// Playlists whose names hold `/` sit in folders, and are called by their last segment
    /// ([`crate::playlist_folders`]). Off by default. Synced: one library on every device.
    pub const LIBRARY_PLAYLIST_FOLDERS: &str = "library.playlistFolders";
    pub const SWIPE_QUEUE_START_TO_END: &str = "swipe.queue.startToEnd";
    pub const SWIPE_QUEUE_END_TO_START: &str = "swipe.queue.endToStart";
    pub const SWIPE_LIST_START_TO_END: &str = "swipe.list.startToEnd";
    pub const SWIPE_LIST_END_TO_START: &str = "swipe.list.endToStart";
    pub const SWIPE_STASH_START_TO_END: &str = "swipe.stash.startToEnd";
    pub const SWIPE_STASH_END_TO_START: &str = "swipe.stash.endToStart";
    /// Swipe-up action for the Android player and side panel. See [`SWIPE_PLAYER_UP_ACTIONS`].
    pub const SWIPE_PLAYER_UP: &str = "swipe.playerUp";
    /// Quick-action floating menus triggered by swiping up (or holding) on player controls and
    /// bottom navigation items. On by default. Synced: a preference, not a device's.
    pub const SWIPE_QUICK_MENUS: &str = "swipe.quickMenus";
    pub const SHORTCUTS: &str = "shortcuts";
    /// The Pebble watchapp (`docs/pebble.md`). Device-local: the watch belongs to this phone.
    pub const PEBBLE_TOUCH_NAVIGATION: &str = "pebble.touchNavigation";
    pub const PEBBLE_BUTTONS_ONLY: &str = "pebble.buttonsOnly";
    pub const PEBBLE_GESTURE_UP: &str = "pebble.gesture.up";
    pub const PEBBLE_GESTURE_DOWN: &str = "pebble.gesture.down";
    pub const PEBBLE_GESTURE_LEFT: &str = "pebble.gesture.left";
    pub const PEBBLE_GESTURE_RIGHT: &str = "pebble.gesture.right";
    pub const PEBBLE_GESTURE_HOLD: &str = "pebble.gesture.hold";
    /// Ordered ids from [`PEBBLE_MENU_ITEMS`], [] = its default.
    pub const PEBBLE_MENU: &str = "pebble.menu";
    /// Ordered ids from [`PEBBLE_ACTION_ITEMS`], [] = its default.
    pub const PEBBLE_ACTIONS: &str = "pebble.actions";
    /// Ordered ids from [`PEBBLE_LIBRARY_SECTIONS`], [] = its default.
    pub const PEBBLE_LIBRARY: &str = "pebble.library";
    pub const PEBBLE_MENU_TIMEOUT_SECONDS: &str = "pebble.menuTimeoutSeconds";
    /// Minutes paused (or with nothing playing) before the watchapp closes itself; 0 = never.
    pub const PEBBLE_CLOSE_WHEN_PAUSED_MINUTES: &str = "pebble.closeWhenPausedMinutes";
    pub const PEBBLE_SHOW_VOLUME_CONTROLS: &str = "pebble.showVolumeControls";
    pub const PEBBLE_SHOW_PROGRESS_BAR: &str = "pebble.showProgressBar";
    pub const PEBBLE_SHOW_ALBUM_ART: &str = "pebble.showAlbumArt";
    pub const PEBBLE_AUTO_OPEN: &str = "pebble.autoOpen";
    /// Developer mode: detailed (debug) logging into the capture buffer, and the shake or
    /// keybind that opens the developer diagnostics page.
    pub const DEVELOPER_MODE: &str = "developer.mode";
    /// Headphone handoff (on by default): headphones connecting to this device pull
    /// playback from another device that plays or just paused.
    pub const CONNECT_HEADPHONE_HANDOFF: &str = "connect.headphone_handoff";
    pub const SYNC_ENABLED: &str = "sync.enabled";
    pub const CONNECT_COORDINATOR_URL: &str = "connect.coordinatorUrl";
    pub const CONNECT_LAN_DISCOVERY: &str = "connect.lanDiscovery";
    pub const CONNECT_ALLOW_INSECURE_COORDINATOR: &str = "connect.allowInsecureCoordinator";
    pub const STORAGE_WARN_THRESHOLD_BYTES: &str = "storage.warnThresholdBytes";
    pub const STORAGE_CACHE_MAX_BYTES: &str = "storage.cacheMaxBytes";
    pub const STORAGE_PREFETCH_ON_MOBILE_DATA: &str = "storage.prefetchOnMobileData";
    pub const DOWNLOADS_TRANSCODE: &str = "downloads.transcode";
    pub const DOWNLOADS_WIFI_ONLY: &str = "downloads.wifiOnly";
    pub const SCROBBLE_ENABLED: &str = "scrobble.enabled";
    pub const SCROBBLE_NOW_PLAYING: &str = "scrobble.nowPlaying";
    pub const LIBRARY_SYNC_INTERVAL_MINUTES: &str = "library.syncIntervalMinutes";
    pub const LIBRARY_FULL_RECONCILE_DAYS: &str = "library.fullReconcileDays";
    pub const SEARCH_INCLUDE_SERVER: &str = "search.includeServer";
    /// Offline mode: behave as if there were no network (only downloaded
    /// and cached music plays; nothing is sent to the server or the
    /// coordinator until it is turned off).
    pub const NETWORK_OFFLINE_MODE: &str = "network.offlineMode";
    /// Data saver on metered connections: no early load of the next track
    /// unless it is on the device, no full reconciles, no server search,
    /// lyrics only for what plays, and cached covers at a larger size used
    /// instead of fetching.
    pub const NETWORK_DATA_SAVER: &str = "network.dataSaver";

    /// `actions.order.<surface>` for a customisable surface.
    pub fn action_order(surface: &str) -> String {
        format!("actions.order.{surface}")
    }
}

use keys::*;
use SettingScope::{AccountSynced as Synced, DeviceLocal as Local};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

const fn def(
    key: &'static str,
    scope: SettingScope,
    kind: SettingKind,
    default: fn() -> Value,
) -> SettingDef {
    SettingDef {
        key,
        scope,
        kind,
        default,
        validate: None,
    }
}

const fn json_def(
    key: &'static str,
    scope: SettingScope,
    default: fn() -> Value,
    validate: Validator,
) -> SettingDef {
    SettingDef {
        key,
        scope,
        kind: SettingKind::Json,
        default,
        validate: Some(validate),
    }
}

fn battery_custom_default() -> Value {
    serde_json::to_value(crate::saver::preset(crate::api::SaverLevel::Medium))
        .unwrap_or(Value::Null)
}

fn battery_custom_valid(v: &Value) -> Result<(), String> {
    serde_json::from_value::<Vec<crate::api::SaverFeature>>(v.clone())
        .map(|_| ())
        .map_err(|e| format!("not a list of battery saver features: {e}"))
}

fn autoplay_default() -> Value {
    serde_json::to_value(crate::autoplay::default_settings()).unwrap_or(Value::Null)
}

fn autoplay_valid(v: &Value) -> Result<(), String> {
    serde_json::from_value::<AutoplaySettings>(v.clone())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn transitions_default() -> Value {
    serde_json::to_value(crate::api::TransitionSettings::default()).unwrap_or(Value::Null)
}

fn transitions_valid(v: &Value) -> Result<(), String> {
    let t = serde_json::from_value::<crate::api::TransitionSettings>(v.clone())
        .map_err(|e| e.to_string())?;
    let range = crate::automix::CROSSFADE_MIN_SECONDS..=crate::automix::CROSSFADE_MAX_SECONDS;
    if !range.contains(&t.crossfade_seconds) {
        return Err(format!(
            "crossfadeSeconds must be within {}..={}",
            range.start(),
            range.end()
        ));
    }
    Ok(())
}

fn audio_default() -> Value {
    serde_json::to_value(crate::core::default_audio_settings()).unwrap_or(Value::Null)
}

fn audio_valid(v: &Value) -> Result<(), String> {
    serde_json::from_value::<crate::api::AudioSettings>(v.clone())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn overrides_valid(v: &Value) -> Result<(), String> {
    // {"album": ["similarSongs", ...], "artist": [...]}
    let obj = v.as_object().ok_or("expected an object")?;
    for (k, chain) in obj {
        if !matches!(
            k.as_str(),
            "album" | "artist" | "playlist" | "genre" | "filter" | "adHoc" | "autoplay"
        ) {
            return Err(format!("unknown context '{k}'"));
        }
        serde_json::from_value::<Vec<crate::api::AutoplayProvider>>(chain.clone())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn profiles_valid(v: &Value) -> Result<(), String> {
    // {"<networkId>|default|metered|wifi|wired": TranscodingProfile}
    let obj = v.as_object().ok_or("expected an object")?;
    for (k, p) in obj {
        if k.is_empty() {
            return Err("empty network id".into());
        }
        serde_json::from_value::<crate::api::TranscodingProfile>(p.clone())
            .map_err(|e| format!("{k}: {e}"))?;
    }
    Ok(())
}

fn string_list_valid(v: &Value) -> Result<(), String> {
    let arr = v.as_array().ok_or("expected a list")?;
    if arr.iter().all(Value::is_string) {
        Ok(())
    } else {
        Err("expected a list of strings".into())
    }
}

/// Most sections Home can list; generous, so a newer device's additions still fit.
const HOME_SECTIONS_MAX: usize = 64;

fn home_sections_valid(v: &Value) -> Result<(), String> {
    let arr = v.as_array().ok_or("expected a list")?;
    if arr.len() > HOME_SECTIONS_MAX {
        return Err(format!("at most {HOME_SECTIONS_MAX} sections"));
    }
    for s in arr {
        let o = s.as_object().ok_or("expected a list of sections")?;
        match o.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() && id.len() <= 64 => {}
            _ => return Err("a section needs an id".into()),
        }
        if !o.get("on").is_some_and(Value::is_boolean) {
            return Err("a section needs on: true or false".into());
        }
        if o.get("style").is_some_and(|s| !s.is_string()) {
            return Err("a section's style is text".into());
        }
    }
    Ok(())
}

/// Most pins the Library keeps.
pub const LIBRARY_PINS_MAX: usize = 200;

fn library_pins_valid(v: &Value) -> Result<(), String> {
    let arr = v.as_array().ok_or("expected a list")?;
    if arr.len() > LIBRARY_PINS_MAX {
        return Err(format!("at most {LIBRARY_PINS_MAX} pins"));
    }
    let mut seen = std::collections::HashSet::new();
    for p in arr {
        let o = p.as_object().ok_or("expected a list of pins")?;
        // Kinds and taps are checked for shape only: a newer device may add one, and older ones
        // keep it (not shown) rather than dropping the whole list (see design.md, syncing).
        let kind = match o.get("kind").and_then(Value::as_str) {
            Some(kind) if !kind.is_empty() => kind,
            _ => return Err("a pin needs a kind".into()),
        };
        let id = match o.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() => id,
            _ => return Err("a pin needs an id".into()),
        };
        if let Some(tap) = o.get("tap") {
            if !tap.as_str().is_some_and(|t| !t.is_empty()) {
                return Err("a pin's tap is text".into());
            }
        }
        if !seen.insert((kind, id)) {
            return Err(format!("{kind} {id} is pinned twice"));
        }
    }
    Ok(())
}

fn shortcuts_valid(v: &Value) -> Result<(), String> {
    // {"<actionId>": "<chord>" | null}
    let obj = v.as_object().ok_or("expected an object")?;
    for (k, c) in obj {
        if k.is_empty() {
            return Err("empty action id".into());
        }
        if !(c.is_null() || c.is_string()) {
            return Err(format!("{k}: expected a chord string or null"));
        }
    }
    Ok(())
}

fn accent_valid(v: &Value) -> Result<(), String> {
    match v {
        Value::Null => Ok(()),
        Value::String(s) if s.is_empty() => Ok(()),
        Value::String(s) => {
            let hex = s.strip_prefix('#').unwrap_or(s);
            if (hex.len() == 6 || hex.len() == 8) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                Ok(())
            } else {
                Err("expected #RRGGBB".into())
            }
        }
        _ => Err("expected a colour string".into()),
    }
}

/// `connect.coordinatorUrl`: `wss://` anywhere, `ws://` only to a
/// loopback or private host (and the engine sends the credential over
/// `ws://` to a private host only when `connect.allowInsecureCoordinator`
/// is on: see `connect::auth::coordinator_url_check`).
fn url_valid(v: &Value) -> Result<(), String> {
    match v {
        Value::Null => Ok(()),
        Value::String(s) if s.is_empty() => Ok(()),
        Value::String(s) => crate::connect::auth::coordinator_url_check(s, true),
        _ => Err("expected a URL".into()),
    }
}

/// What a swipe on a queue row can do: an action registry id, or `none`.
/// Kept to actions that make sense for one queue item without a dialog
/// (`addToPlaylist` opens the platform's picker).
pub const SWIPE_QUEUE_ACTIONS: &[&str] = &[
    "none",
    "removeFromQueue",
    "playNext",
    "love",
    "addToPlaylist",
    "download",
    "preview",
];

/// What a touch gesture on the Pebble's Now Playing opens.
pub const PEBBLE_GESTURES: &[&str] = &["none", "queue", "library", "actions", "back", "lyrics"];

/// Rows the Pebble's buttons-only menu can carry: screens, track actions and library shortcuts.
pub const PEBBLE_MENU_ITEMS: &[&str] = &[
    "nowPlaying",
    "queue",
    "library",
    "love",
    "rating",
    "shuffle",
    "repeat",
    "goAlbum",
    "goArtist",
    "playOn",
    "playlists",
    "albums",
    "artists",
    "downloads",
    "search",
    "lyrics",
    "stash",
];

/// Rows of the Pebble's actions menu. Stash is on by default (see the watch's
/// `DEFAULT_ACTIONS`); lyrics stays off until chosen.
pub const PEBBLE_ACTION_ITEMS: &[&str] = &[
    "rating", "love", "stash", "shuffle", "repeat", "goAlbum", "goArtist", "playOn", "lyrics",
];

/// Sections of the Pebble's library browser.
pub const PEBBLE_LIBRARY_SECTIONS: &[&str] = &[
    "playlists",
    "albums",
    "artists",
    "recent",
    "downloads",
    "search",
];

fn ids_valid(v: &Value, allowed: &[&str]) -> Result<(), String> {
    string_list_valid(v)?;
    match v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|id| !allowed.contains(id))
    {
        Some(id) => Err(format!("unknown id {id}")),
        None => Ok(()),
    }
}

fn pebble_menu_valid(v: &Value) -> Result<(), String> {
    ids_valid(v, PEBBLE_MENU_ITEMS)
}

fn pebble_actions_valid(v: &Value) -> Result<(), String> {
    ids_valid(v, PEBBLE_ACTION_ITEMS)
}

fn pebble_library_valid(v: &Value) -> Result<(), String> {
    ids_valid(v, PEBBLE_LIBRARY_SECTIONS)
}

/// What a swipe on a song row in any other list can do (album, playlist,
/// search results, library songs): an action registry id, or `none`.
/// `addToQueue` runs as `playLater` while the queue section is off.
pub const SWIPE_LIST_ACTIONS: &[&str] = &[
    "none",
    "playNext",
    "addToQueue",
    "playLater",
    "love",
    "addToPlaylist",
    "download",
    "stash",
    "preview",
];

/// What a swipe on a stashed song can do: an action registry id, or `none`.
/// `addToQueue` runs as `playLater` while the queue section is off.
pub const SWIPE_STASH_ACTIONS: &[&str] = &[
    "none",
    "removeFromStash",
    "playNext",
    "addToQueue",
    "playLater",
    "love",
    "addToPlaylist",
    "download",
    "preview",
];

/// Swiping up on Android's player artwork opens the queue or lyrics in place
/// of the artwork or beside the side panel. The device picker ("Play on") and
/// song menu open as sheets that follow the finger.
pub const SWIPE_PLAYER_UP_ACTIONS: &[&str] = &["queue", "lyrics", "connect", "menu"];

/// Every setting. Order is the settings screen's order.
pub static REGISTRY: &[SettingDef] = &[
    def(QUEUE_SECTION, Synced, SettingKind::Bool, || json!(true)),
    def(
        QUEUE_SAVED_CAP,
        Synced,
        SettingKind::Int { min: 0, max: 50 },
        || json!(10),
    ),
    def(PLAYBACK_RESUME_ALBUMS, Synced, SettingKind::Bool, || {
        json!(true)
    }),
    json_def(
        PLAYBACK_TRANSITIONS,
        Synced,
        transitions_default,
        transitions_valid,
    ),
    json_def(AUTOPLAY_SETTINGS, Synced, autoplay_default, autoplay_valid),
    json_def(
        AUTOPLAY_CONTEXT_OVERRIDES,
        Synced,
        || json!({ "album": ["similarSongs", "sonicSimilarity", "topSongs", "random", "savedFilter"], "artist": ["topSongs", "similarSongs", "sonicSimilarity", "random", "savedFilter"] }),
        overrides_valid,
    ),
    json_def(AUDIO_SETTINGS, Local, audio_default, audio_valid),
    json_def(
        TRANSCODING_PROFILES,
        Local,
        || json!({ "default": { "format": null, "maxBitRate": null, "cannotDecode": [] }, "metered": { "format": "opus", "maxBitRate": 128, "cannotDecode": [] } }),
        profiles_valid,
    ),
    // Device-local on purpose: fetching external lyrics reveals what you
    // are listening to, so enabling it on one device must not silently
    // enable it on a shared one (the provider choice stays synced).
    def(LYRICS_EXTERNAL_ENABLED, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(
        LYRICS_EXTERNAL_PROVIDER,
        Synced,
        SettingKind::Enum(&["lrclib"]),
        || json!("lrclib"),
    ),
    def(
        LYRICS_DEFAULT_OFFSET_MS,
        Local,
        SettingKind::Int {
            min: -10_000,
            max: 10_000,
        },
        || json!(0),
    ),
    def(LYRICS_PLAYER_LINE, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(
        RATINGS_LOVE_BRIDGE_ENABLED,
        Synced,
        SettingKind::Bool,
        || json!(false),
    ),
    def(
        RATINGS_LOVE_BRIDGE_THRESHOLD,
        Synced,
        SettingKind::Int { min: 1, max: 5 },
        || json!(4),
    ),
    def(BATTERY_AUTO_ENGAGE, Local, SettingKind::Bool, || {
        json!(true)
    }),
    // Device-local: letting other apps in is a decision about this device, never synced.
    def(MEDIA_EXTERNAL_CONTROL, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(
        SHARE_SEPARATOR,
        Synced,
        SettingKind::Enum(&["newline", "space"]),
        || json!("newline"),
    ),
    def(SHARE_LABELS, Synced, SettingKind::Bool, || json!(false)),
    def(
        BATTERY_LYRICS_FPS,
        Local,
        SettingKind::Int { min: 10, max: 60 },
        || json!(30),
    ),
    def(
        BATTERY_LEVEL,
        Local,
        SettingKind::Enum(&["off", "light", "medium", "max", "custom"]),
        || json!("off"),
    ),
    def(
        BATTERY_AUTO_LEVEL,
        Local,
        SettingKind::Enum(&["light", "medium", "max", "custom"]),
        || json!("medium"),
    ),
    json_def(
        BATTERY_CUSTOM,
        Local,
        battery_custom_default,
        battery_custom_valid,
    ),
    def(
        DISPLAY_ANIMATED_BACKGROUND,
        Local,
        SettingKind::Bool,
        || json!(true),
    ),
    def(
        DISPLAY_LYRICS_FPS,
        Local,
        SettingKind::Int { min: 24, max: 144 },
        || json!(30),
    ),
    def(
        DISPLAY_THEME,
        Local,
        SettingKind::Enum(&["system", "light", "dark"]),
        || json!("system"),
    ),
    json_def(DISPLAY_ACCENT, Local, || Value::Null, accent_valid),
    def(DISPLAY_DYNAMIC_COLOUR, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(
        DISPLAY_QUEUE_PANEL_SPLIT,
        Local,
        SettingKind::Float {
            min: 0.0,
            max: 1.0,
            nullable: false,
        },
        || json!(0.5),
    ),
    def(
        DISPLAY_IMMERSIVE_ARTWORK,
        Local,
        SettingKind::Enum(&["automatic", "always", "never"]),
        || json!("automatic"),
    ),
    def(DISPLAY_PLAYER_RATING, Synced, SettingKind::Bool, || {
        json!(false)
    }),
    def(
        DISPLAY_ALBUM_TRACK_ARTISTS,
        Synced,
        SettingKind::Bool,
        || json!(false),
    ),
    def(DISPLAY_FLOATING_NAV_BAR, Local, SettingKind::Bool, || {
        json!(true)
    }),
    json_def(
        MENU_OVERRIDES,
        Synced,
        || json!({}),
        crate::actions::menu::overrides_valid,
    ),
    json_def(
        ACTIONS_ORDER_SIDEBAR,
        Synced,
        || json!([]),
        string_list_valid,
    ),
    json_def(
        ACTIONS_ORDER_MEDIA_SESSION,
        Synced,
        || json!([]),
        string_list_valid,
    ),
    json_def(NAV_MOBILE_BAR, Synced, || json!([]), string_list_valid),
    json_def(HOME_SECTIONS, Synced, || json!([]), home_sections_valid),
    json_def(LIBRARY_PINS, Synced, || json!([]), library_pins_valid),
    def(LIBRARY_PLAYLIST_FOLDERS, Synced, SettingKind::Bool, || {
        json!(false)
    }),
    // Swipe actions on song rows. `love` toggles (love / unlove by the row's
    // state); the platform runs the chosen id through `RunAction`.
    def(
        SWIPE_QUEUE_START_TO_END,
        Synced,
        SettingKind::Enum(SWIPE_QUEUE_ACTIONS),
        || json!("removeFromQueue"),
    ),
    def(
        SWIPE_QUEUE_END_TO_START,
        Synced,
        SettingKind::Enum(SWIPE_QUEUE_ACTIONS),
        || json!("removeFromQueue"),
    ),
    def(
        SWIPE_LIST_START_TO_END,
        Synced,
        SettingKind::Enum(SWIPE_LIST_ACTIONS),
        || json!("playNext"),
    ),
    def(
        SWIPE_LIST_END_TO_START,
        Synced,
        SettingKind::Enum(SWIPE_LIST_ACTIONS),
        || json!("playLater"),
    ),
    def(
        SWIPE_STASH_START_TO_END,
        Synced,
        SettingKind::Enum(SWIPE_STASH_ACTIONS),
        || json!("removeFromStash"),
    ),
    def(
        SWIPE_STASH_END_TO_START,
        Synced,
        SettingKind::Enum(SWIPE_STASH_ACTIONS),
        || json!("removeFromStash"),
    ),
    def(
        SWIPE_PLAYER_UP,
        Synced,
        SettingKind::Enum(SWIPE_PLAYER_UP_ACTIONS),
        || json!("queue"),
    ),
    def(SWIPE_QUICK_MENUS, Synced, SettingKind::Bool, || json!(true)),
    json_def(SHORTCUTS, Local, || json!({}), shortcuts_valid),
    def(PEBBLE_TOUCH_NAVIGATION, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(PEBBLE_BUTTONS_ONLY, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(
        PEBBLE_GESTURE_UP,
        Local,
        SettingKind::Enum(PEBBLE_GESTURES),
        || json!("queue"),
    ),
    def(
        PEBBLE_GESTURE_DOWN,
        Local,
        SettingKind::Enum(PEBBLE_GESTURES),
        || json!("none"),
    ),
    def(
        PEBBLE_GESTURE_LEFT,
        Local,
        SettingKind::Enum(PEBBLE_GESTURES),
        || json!("library"),
    ),
    def(
        PEBBLE_GESTURE_RIGHT,
        Local,
        SettingKind::Enum(PEBBLE_GESTURES),
        || json!("back"),
    ),
    def(
        PEBBLE_GESTURE_HOLD,
        Local,
        SettingKind::Enum(PEBBLE_GESTURES),
        || json!("actions"),
    ),
    json_def(PEBBLE_MENU, Local, || json!([]), pebble_menu_valid),
    json_def(PEBBLE_ACTIONS, Local, || json!([]), pebble_actions_valid),
    json_def(PEBBLE_LIBRARY, Local, || json!([]), pebble_library_valid),
    def(
        PEBBLE_MENU_TIMEOUT_SECONDS,
        Local,
        SettingKind::Int { min: 0, max: 30 },
        || json!(5),
    ),
    def(
        PEBBLE_CLOSE_WHEN_PAUSED_MINUTES,
        Local,
        SettingKind::Int { min: 0, max: 120 },
        || json!(0),
    ),
    def(
        PEBBLE_SHOW_VOLUME_CONTROLS,
        Local,
        SettingKind::Bool,
        || json!(true),
    ),
    def(PEBBLE_SHOW_PROGRESS_BAR, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(PEBBLE_SHOW_ALBUM_ART, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(PEBBLE_AUTO_OPEN, Local, SettingKind::Bool, || json!(false)),
    def(DEVELOPER_MODE, Local, SettingKind::Bool, || json!(false)),
    def(CONNECT_HEADPHONE_HANDOFF, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(SYNC_ENABLED, Local, SettingKind::Bool, || json!(true)),
    json_def(CONNECT_COORDINATOR_URL, Local, || Value::Null, url_valid),
    def(
        CONNECT_ALLOW_INSECURE_COORDINATOR,
        Local,
        SettingKind::Bool,
        || json!(false),
    ),
    def(CONNECT_LAN_DISCOVERY, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(
        STORAGE_WARN_THRESHOLD_BYTES,
        Local,
        SettingKind::Float {
            min: 0.0,
            max: 1.0e15,
            nullable: false,
        },
        || json!(4.0 * GIB),
    ),
    // `null` (the default) is automatic: sized from the cache volume's free
    // space. Any number, 2 GiB included, is the user's own budget.
    def(
        STORAGE_CACHE_MAX_BYTES,
        Local,
        SettingKind::Float {
            min: 64.0 * 1024.0 * 1024.0,
            max: 1.0e15,
            nullable: true,
        },
        || Value::Null,
    ),
    def(
        STORAGE_PREFETCH_ON_MOBILE_DATA,
        Local,
        SettingKind::Bool,
        || json!(false),
    ),
    def(DOWNLOADS_TRANSCODE, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(DOWNLOADS_WIFI_ONLY, Local, SettingKind::Bool, || {
        json!(true)
    }),
    def(SCROBBLE_ENABLED, Synced, SettingKind::Bool, || json!(true)),
    def(SCROBBLE_NOW_PLAYING, Synced, SettingKind::Bool, || {
        json!(true)
    }),
    def(
        LIBRARY_SYNC_INTERVAL_MINUTES,
        Local,
        SettingKind::Int { min: 5, max: 1440 },
        || json!(60),
    ),
    def(
        LIBRARY_FULL_RECONCILE_DAYS,
        Local,
        SettingKind::Int { min: 1, max: 90 },
        || json!(7),
    ),
    def(SEARCH_INCLUDE_SERVER, Synced, SettingKind::Bool, || {
        json!(true)
    }),
    def(NETWORK_OFFLINE_MODE, Local, SettingKind::Bool, || {
        json!(false)
    }),
    def(NETWORK_DATA_SAVER, Local, SettingKind::Bool, || json!(true)),
];

/// Registry row for a key.
pub fn lookup(key: &str) -> Option<&'static SettingDef> {
    REGISTRY.iter().find(|d| d.key == key)
}

/// Validates a value against a definition.
pub fn validate(def: &SettingDef, value: &Value) -> Result<(), String> {
    match &def.kind {
        SettingKind::Bool => {
            if !value.is_boolean() {
                return Err("expected true or false".into());
            }
        }
        SettingKind::Int { min, max } => {
            let n = value
                .as_i64()
                .or_else(|| {
                    value
                        .as_f64()
                        .filter(|f| f.fract() == 0.0)
                        .map(|f| f as i64)
                })
                .ok_or("expected an integer")?;
            if n < *min || n > *max {
                return Err(format!("must be between {min} and {max}"));
            }
        }
        SettingKind::Float { nullable, .. } if value.is_null() && *nullable => {}
        SettingKind::Float { min, max, .. } => {
            let n = value.as_f64().ok_or("expected a number")?;
            if !n.is_finite() || n < *min || n > *max {
                return Err(format!("must be between {min} and {max}"));
            }
        }
        SettingKind::Text { nullable, max_len } => match value {
            Value::Null if *nullable => {}
            Value::String(s) if s.len() <= *max_len => {}
            Value::String(_) => return Err(format!("longer than {max_len} characters")),
            _ => return Err("expected text".into()),
        },
        SettingKind::Enum(options) => {
            let s = value.as_str().ok_or("expected one of the options")?;
            if !options.contains(&s) {
                return Err(format!("must be one of {}", options.join(", ")));
            }
        }
        SettingKind::Json => {}
    }
    if let Some(v) = def.validate {
        v(value)?;
    }
    Ok(())
}
