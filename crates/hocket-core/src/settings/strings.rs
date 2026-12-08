//! User-facing text for settings, keyed by setting id. Platform layers look
//! these up by id from their own resources; the English here is the
//! fallback (and the source the translators start from).

/// English label and description for a setting key.
pub struct SettingText {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

pub const TEXTS: &[SettingText] = &[
    t("queue.section", "Queue section", "Show the \"Next in queue\" group and the Add to queue action. Off, Play next puts songs straight after the current one."),
    t("queue.savedCap", "Saved queues to keep", "How many unpinned recent queues are shown. Zero shows only pinned queues."),
    t("playback.resumeAlbums", "Resume albums", "Offer to continue an album you didn't finish where you left it, from its saved queue. Off, Play always starts at the beginning. Deleting the album's saved queue forgets its place."),
    t("playback.transitions", "Transitions", "How one song joins the next: Off (gapless where the files allow it), Crossfade (a fade of the length you choose) or AutoMix (DJ-style transitions planned from each song's beats and loudness). Albums played in order, classical, live and spoken-word recordings are never mixed."),
    t("autoplay.settings", "Autoplay", "Provider order, seed window, sonic similarity threshold, exclusion window and optional saved filter."),
    t("autoplay.contextOverrides", "Autoplay per-context order", "Provider order overrides for album and artist contexts."),
    t("audio.settings", "Audio", "ReplayGain, equaliser, normalisation, gapless playback, output device and exclusive mode for this device."),
    t("transcoding.profiles", "Transcoding profiles", "Format and bitrate per network, plus formats this device can't decode natively."),
    t("lyrics.external.enabled", "Fetch lyrics online", "Look lyrics up on an external service when the server has none. Off by default because it reveals what you're listening to."),
    t("lyrics.external.provider", "Lyrics provider", "Which external service to use when online lyrics are enabled."),
    t("lyrics.playerLine", "Lyrics in the player", "Show the line being sung above the song's title in the full player, word by word where the lyrics are timed that way."),
    t("lyrics.defaultOffsetMs", "Lyrics timing offset", "Global timing adjustment in milliseconds applied to every track. Positive shows lyrics later."),
    t("ratings.loveBridge.enabled", "Love highly rated tracks", "When you rate a track at or above the threshold, also mark it loved. One-way; lowering a rating never unloves."),
    t("ratings.loveBridge.threshold", "Love threshold", "Star rating at or above which a track is marked loved."),
    t("share.separator", "Shared links on", "When you share several items, put each link on its own line, or keep them on one line separated by spaces."),
    t("share.labels", "Name shared links", "When you share several items, put each one's name before its link."),
    t("media.externalControl", "Allow control by other apps", "Let other apps such as media browsers and Android Auto browse your library, see the queue and control playback. The system's own media controls and apps you've given notification access always work."),
    t("battery.autoEngage", "Battery saver on battery", "Engage battery saver automatically while the device saves power or runs on battery."),
    t("battery.lyricsFps", "Battery saver lyrics frame rate", "Frame rate cap for lyric animations while battery saver is engaged."),
    t("battery.level", "Battery saver", "How much battery saver turns off: off, light, medium, max, or a custom set."),
    t("battery.autoLevel", "Battery saver level on power save", "The level battery saver engages at while the device saves power."),
    t("battery.custom", "Custom battery saver", "What the custom battery saver level turns off."),
    t("display.animatedBackground", "Animated background", "Fluid artwork background in the fullscreen player. Independent of battery saver."),
    t("display.lyricsFps", "Lyrics frame rate", "Frame rate cap for lyric animations."),
    t("display.theme", "Theme", "Follow the system, or force light or dark."),
    t("display.accent", "Accent colour", "Accent colour as a hex value, or empty for the default."),
    t("display.dynamicColour", "Dynamic colour", "Derive the accent from the current artwork."),
    t("display.playerRating", "Rating in the player", "Show the star rating under the song in the player. Off leaves it to the song's details, and the song's menu when its rating row is on."),
    t("display.albumTrackArtists", "Artists on album tracks", "Name the artist on every track of an album. Off names it only where it isn't the album's artist."),
    t("display.floatingNavBar", "Floating navigation bar", "Show the navigation bar as a compact pill floating over the page. Off uses the standard bar along the bottom of the screen."),
    t("display.immersiveArtwork", "Immersive artwork", "Run the artwork edge to edge, carried on below it by a reflection or by its own colours, except close-up photos of people and busy covers, which sit as a card on their own colours."),
    t("display.queuePanelSplit", "Queue / lyrics split", "Position of the divider between the queue and lyrics panels."),
    t("menu.overrides", "Item menus", "Which rows the song, album and playlist menus show, and which go under More."),
    t("actions.order.sidebar", "Sidebar items", "Which sections appear in the sidebar, and in what order."),
    t("actions.order.mediaSession", "Media session buttons", "Which actions appear as OS media controls, and in what order."),
    t("nav.mobileBar", "Bottom bar", "Which places and pinned items appear in the phone's bottom bar, and in what order."),
    t("home.sections", "Home", "Which sections Home shows, in what order and how."),
    t("library.playlistFolders", "Playlist folders", "Group playlists into folders by the slashes in their names: \"Rock/90s\" is the playlist 90s in the folder Rock. Write \\/ for a slash that's part of a name."),
    t("library.pins", "Pinned", "What's pinned to the top of the Library, and what tapping each one does."),
    t("pebble.touchNavigation", "Touch navigation", "Taps on the watch select things: action-bar icons, list rows. Off, touch only does the swipe and press-and-hold gestures."),
    t("pebble.buttonsOnly", "Buttons only", "Use the buttons-only layout on a touchscreen watch: Now Playing first, back opens the menu."),
    t("pebble.gesture.up", "Swipe up", "What swiping up on Now Playing opens."),
    t("pebble.gesture.down", "Swipe down", "What swiping down on Now Playing opens."),
    t("pebble.gesture.left", "Swipe left", "What swiping left on Now Playing opens."),
    t("pebble.gesture.right", "Swipe right", "What swiping right on Now Playing opens."),
    t("pebble.gesture.hold", "Press and hold", "What pressing and holding on Now Playing opens."),
    t("pebble.menu", "Watch menu", "Which rows the buttons-only menu shows, and in what order."),
    t("pebble.actions", "Watch actions", "Which actions the watch's actions menu shows, and in what order."),
    t("pebble.library", "Watch library", "Which sections the watch's library shows, and in what order."),
    t("pebble.menuTimeoutSeconds", "Menu timeout", "Seconds without a button press before the buttons-only menu returns to Now Playing. 0 turns it off."),
    t("pebble.closeWhenPausedMinutes", "Close when paused", "Minutes with the music paused before the watchapp closes itself. 0 keeps it open."),
    t("pebble.showVolumeControls", "Volume controls", "Select opens volume controls while playing, and holding up or down changes the volume, as in the watch's own music app."),
    t("pebble.showProgressBar", "Progress bar", "Always show the track's progress. Off, flick your wrist to see it."),
    t("pebble.showAlbumArt", "Album art", "Show the cover behind Now Playing on colour watches that can."),
    t("pebble.autoOpen", "Open on watch when playback starts", "Open the Hocket watchapp when this phone starts playing."),
    t("swipe.queue.startToEnd", "Queue: swipe right", "What swiping a queue item towards the end of the line does (right in left-to-right languages)."),
    t("swipe.queue.endToStart", "Queue: swipe left", "What swiping a queue item towards the start of the line does (left in left-to-right languages)."),
    t("swipe.list.startToEnd", "Song lists: swipe right", "What swiping a song in an album, playlist, search results or the library does, towards the end of the line."),
    t("swipe.list.endToStart", "Song lists: swipe left", "What swiping a song in an album, playlist, search results or the library does, towards the start of the line."),
    t("swipe.stash.startToEnd", "Stash: swipe right", "What swiping a song in the stash does, towards the end of the line (right in left-to-right languages)."),
    t("swipe.stash.endToStart", "Stash: swipe left", "What swiping a song in the stash does, towards the start of the line (left in left-to-right languages)."),
    t("swipe.playerUp", "Player: swipe up", "What swiping up on the player's artwork opens: the queue, the lyrics, the devices to play on or the song's menu."),
    t("swipe.quickMenus", "Quick menus", "Swipe up or hold on player controls and bottom bar items for quick-action menus."),
    t("shortcuts", "Keyboard shortcuts", "Custom key bindings for this device."),
    t(
        "connect.headphone_handoff",
        "Headphone handoff",
        "When headphones connect to this device while another device is playing, or paused in the last few seconds, move the music here.",
    ),
    t("developer.mode", "Developer mode", "Keep detailed logs, and open developer diagnostics when you shake the phone or press Ctrl+Shift+D."),
    t("sync.enabled", "Sync settings between devices", "Send account-level settings through the coordinator and accept them from other devices."),
    t("connect.coordinatorUrl", "Coordinator URL", "Address of the coordinator for remote sessions (wss://). Devices on the same network find each other without one."),
    t("connect.allowInsecureCoordinator", "Allow unencrypted coordinator", "Let this device send its server credential to a ws:// coordinator on the local network. Only for a coordinator you run yourself; the credential travels in the clear."),
    t("connect.lanDiscovery", "Find devices on this network", "Announce and discover other Hocket devices on the local network."),
    t("storage.warnThresholdBytes", "Storage warning", "Warn when downloads and cache exceed this size."),
    t("storage.cacheMaxBytes", "Stream cache size", "Maximum size of the evictable stream cache."),
    t("storage.prefetchOnMobileData", "Prefetch on metered connections", "Also cache the next two queue items in the background on metered connections, such as mobile data or a hotspot."),
    t("downloads.transcode", "Transcode downloads", "Download using the transcoding profile instead of the original file."),
    t("downloads.wifiOnly", "Download on Wi-Fi only", "Downloads wait while the connection is metered, such as mobile data or a hotspot, and continue on their own once it isn't."),
    t("scrobble.enabled", "Scrobble plays", "Report plays to the server (which forwards to Last.fm or ListenBrainz if configured)."),
    t("scrobble.nowPlaying", "Send now playing", "Report the track as it starts, not only when it counts as played."),
    t("library.syncIntervalMinutes", "Library refresh interval", "How often to check the server for changes."),
    t("library.fullReconcileDays", "Full reconcile interval", "How often to run a full library reconcile that catches deletions."),
    t("search.includeServer", "Search the server too", "Query the server when local results are thin."),
    t("network.offlineMode", "Offline mode", "Play only downloaded and cached music, and send nothing to your server or the coordinator. Plays and changes are sent once you turn it off."),
    t("network.dataSaver", "Data saver on metered connections", "On mobile data or a hotspot: don't load the next track early unless it's on this device, skip full library reconciles and server search, and reuse covers already on this device."),
];

const fn t(key: &'static str, label: &'static str, description: &'static str) -> SettingText {
    SettingText {
        key,
        label,
        description,
    }
}

/// Text for a key, if it has any.
pub fn text_for(key: &str) -> Option<&'static SettingText> {
    TEXTS.iter().find(|t| t.key == key)
}

pub fn label(key: &str) -> &'static str {
    text_for(key).map(|t| t.label).unwrap_or("")
}

pub fn description(key: &str) -> &'static str {
    text_for(key).map(|t| t.description).unwrap_or("")
}
