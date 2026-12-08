package app.hocket.core

/**
 * The core's settings registry keys (`crates/hocket-core/src/settings/registry.rs`). Values are JSON
 * strings. Anything the app needs that is not here is an app-local preference, never a core setting
 * (the core refuses unknown keys).
 */
object SettingKeys {
    /** Offer "Add to queue" and the "Next in queue" group (bool, on by default). */
    const val QUEUE_SECTION = "queue.section"
    /** How many unpinned recent queues are shown (the session document keeps up to 50). */
    const val QUEUE_SAVED_CAP = "queue.savedCap"
    /** Offer to continue an album left unfinished. Off, Play always starts at the beginning. */
    const val PLAYBACK_RESUME_ALBUMS = "playback.resumeAlbums"
    const val AUTOPLAY_SETTINGS = "autoplay.settings"
    const val AUDIO_SETTINGS = "audio.settings"
    /** Off / Crossfade / AutoMix and the crossfade length (a `TransitionSettings`, synced). */
    const val PLAYBACK_TRANSITIONS = "playback.transitions"
    const val TRANSCODING_PROFILES = "transcoding.profiles"
    const val LYRICS_EXTERNAL_ENABLED = "lyrics.external.enabled"
    const val LYRICS_EXTERNAL_PROVIDER = "lyrics.external.provider"
    const val LYRICS_DEFAULT_OFFSET_MS = "lyrics.defaultOffsetMs"
    /** Bool, off by default: the line being sung above the song's title in the full player (a phone's own). */
    const val LYRICS_PLAYER_LINE = "lyrics.playerLine"
    /** `"newline"` or `"space"`: what goes between links when several are shared. Synced. */
    const val SHARE_SEPARATOR = "share.separator"
    /** Bool, off by default: name each link (`Title – Artist: link`) when several are shared. Synced. */
    const val SHARE_LABELS = "share.labels"
    const val RATINGS_LOVE_BRIDGE_ENABLED = "ratings.loveBridge.enabled"
    const val RATINGS_LOVE_BRIDGE_THRESHOLD = "ratings.loveBridge.threshold"
    const val BATTERY_AUTO_ENGAGE = "battery.autoEngage"
    /** Apps without notification access (media browsers, Auto) may browse and control playback. Off by default. */
    const val MEDIA_EXTERNAL_CONTROL = "media.externalControl"
    const val BATTERY_LYRICS_FPS = "battery.lyricsFps"
    /** The battery saver level chosen here: `off` | `light` | `medium` | `max` | `custom` (see [Saver]). */
    const val BATTERY_LEVEL = "battery.level"
    /** The level `battery.autoEngage` switches to under the system's power saver. */
    const val BATTERY_AUTO_LEVEL = "battery.autoLevel"
    /** What the `custom` level turns off: a JSON list of saver features. */
    const val BATTERY_CUSTOM = "battery.custom"
    const val DISPLAY_ANIMATED_BACKGROUND = "display.animatedBackground"
    const val DISPLAY_LYRICS_FPS = "display.lyricsFps"
    const val DISPLAY_THEME = "display.theme"
    /** `automatic` | `always` | `never` (the full player's immersive artwork). */
    const val DISPLAY_IMMERSIVE_ARTWORK = "display.immersiveArtwork"
    /** Whether the full player shows the star rating (synced). */
    const val DISPLAY_PLAYER_RATING = "display.playerRating"
    const val DISPLAY_FLOATING_NAV_BAR = "display.floatingNavBar"
    const val DISPLAY_ALBUM_TRACK_ARTISTS = "display.albumTrackArtists"
    const val DISPLAY_ACCENT = "display.accent"
    const val DISPLAY_DYNAMIC_COLOUR = "display.dynamicColour"
    /** Item menus' customisation, `{ id: "shown" | "more" | "hidden" }` (synced); `{}` = the defaults. */
    const val MENU_OVERRIDES = "menu.overrides"
    const val ACTIONS_ORDER_SIDEBAR = "actions.order.sidebar"
    const val ACTIONS_ORDER_MEDIA_SESSION = "actions.order.mediaSession"
    const val NAV_MOBILE_BAR = "nav.mobileBar"
    /** Home's sections, `[{"id", "on", "style"}]` in order; [] = the default (`HomeSections`). */
    const val HOME_SECTIONS = "home.sections"
    /** What's pinned to the top of the Library, `[{"kind", "id", "tap"}]` in order. */
    const val LIBRARY_PINS = "library.pins"
    /** The Pebble watchapp (`docs/pebble.md`); all device-local. */
    const val PEBBLE_TOUCH_NAVIGATION = "pebble.touchNavigation"
    const val PEBBLE_BUTTONS_ONLY = "pebble.buttonsOnly"
    const val PEBBLE_GESTURE_UP = "pebble.gesture.up"
    const val PEBBLE_GESTURE_DOWN = "pebble.gesture.down"
    const val PEBBLE_GESTURE_LEFT = "pebble.gesture.left"
    const val PEBBLE_GESTURE_RIGHT = "pebble.gesture.right"
    const val PEBBLE_GESTURE_HOLD = "pebble.gesture.hold"
    const val PEBBLE_MENU = "pebble.menu"
    const val PEBBLE_ACTIONS = "pebble.actions"
    const val PEBBLE_LIBRARY = "pebble.library"
    const val PEBBLE_MENU_TIMEOUT_SECONDS = "pebble.menuTimeoutSeconds"
    const val PEBBLE_CLOSE_WHEN_PAUSED_MINUTES = "pebble.closeWhenPausedMinutes"
    const val PEBBLE_SHOW_VOLUME_CONTROLS = "pebble.showVolumeControls"
    const val PEBBLE_SHOW_PROGRESS_BAR = "pebble.showProgressBar"
    const val PEBBLE_SHOW_ALBUM_ART = "pebble.showAlbumArt"
    const val PEBBLE_AUTO_OPEN = "pebble.autoOpen"
    /** Developer mode: detailed logging, and shaking the phone opens developer diagnostics. */
    const val DEVELOPER_MODE = "developer.mode"
    const val CONNECT_HEADPHONE_HANDOFF = "connect.headphone_handoff"
    const val SYNC_ENABLED = "sync.enabled"
    const val CONNECT_COORDINATOR_URL = "connect.coordinatorUrl"
    const val CONNECT_LAN_DISCOVERY = "connect.lanDiscovery"
    /** Let a join link (or the engine) use `ws://` to a private-network coordinator (bool, off by default). */
    const val CONNECT_ALLOW_INSECURE_COORDINATOR = "connect.allowInsecureCoordinator"
    const val STORAGE_WARN_THRESHOLD_BYTES = "storage.warnThresholdBytes"
    /** Unset (or at its default) = automatic: min(2 GiB, 10% of the cache volume). */
    const val STORAGE_CACHE_MAX_BYTES = "storage.cacheMaxBytes"
    /** Prefetch the next queue items on metered connections too (mobile data, hotspots, metered Wi-Fi). */
    const val STORAGE_PREFETCH_ON_MOBILE_DATA = "storage.prefetchOnMobileData"
    const val DOWNLOADS_TRANSCODE = "downloads.transcode"
    /** Downloads wait (`Job.waiting = Metered`) while the connection is metered. */
    const val DOWNLOADS_WIFI_ONLY = "downloads.wifiOnly"
    /**
     * Offline mode (device-local, off by default): the core treats the network as offline whatever
     * the platform reports, so `NetworkChanged` says offline and only downloads and cache play.
     */
    const val NETWORK_OFFLINE_MODE = "network.offlineMode"
    /** On metered connections, skip what the core can do without (device-local, on by default). */
    const val NETWORK_DATA_SAVER = "network.dataSaver"
    const val SCROBBLE_ENABLED = "scrobble.enabled"
    const val SCROBBLE_NOW_PLAYING = "scrobble.nowPlaying"
    const val LIBRARY_SYNC_INTERVAL_MINUTES = "library.syncIntervalMinutes"
    const val LIBRARY_FULL_RECONCILE_DAYS = "library.fullReconcileDays"
    const val SEARCH_INCLUDE_SERVER = "search.includeServer"
    /** Playlists grouped into folders by the slashes in their names (synced, off by default; [PlaylistFolders]). */
    const val LIBRARY_PLAYLIST_FOLDERS = "library.playlistFolders"
    /** Swipe actions on song rows: an [ActionIds] id or [SwipeOptions.NONE] (see [SwipeOptions]). */
    const val SWIPE_QUEUE_START_TO_END = "swipe.queue.startToEnd"
    const val SWIPE_QUEUE_END_TO_START = "swipe.queue.endToStart"
    const val SWIPE_LIST_START_TO_END = "swipe.list.startToEnd"
    const val SWIPE_LIST_END_TO_START = "swipe.list.endToStart"
    const val SWIPE_STASH_START_TO_END = "swipe.stash.startToEnd"
    const val SWIPE_STASH_END_TO_START = "swipe.stash.endToStart"
    /** What swiping up on the full player opens: one of [SwipeOptions.PLAYER_UP]. */
    const val SWIPE_PLAYER_UP = "swipe.playerUp"
    /** Swipe-up / hold quick-action menus on player controls and bottom bar items (synced, on by default). */
    const val SWIPE_QUICK_MENUS = "swipe.quickMenus"

    fun actionOrder(surface: String) = "actions.order.$surface"
}

/**
 * Canonical action ids served by the core's registry (`crates/hocket-core/src/actions/defs.rs`).
 * Descriptors from `Query.Actions` always carry these; aliases are only accepted on input.
 * Ids marked "ui-handled" produce no core command: the platform performs them.
 */
object ActionIds {
    const val PLAY = "play"
    const val PLAY_SHUFFLED = "playShuffled"
    const val TOGGLE_PLAY = "togglePlay"
    const val NEXT = "next"
    const val PREVIOUS = "previous"
    const val PLAY_NEXT = "playNext"
    const val ADD_TO_QUEUE = "addToQueue" // hidden with the Queue section setting off
    const val PLAY_LATER = "playLater"
    const val CLEAR_QUEUE_GROUP = "clearQueueGroup"
    const val STASH_QUEUE_GROUP = "stashQueueGroup"
    const val PREVIEW = "preview"
    const val REMOVE_FROM_QUEUE = "removeFromQueue"
    const val SHUFFLE = "shuffle"
    const val REPEAT = "repeat"
    const val AUTOPLAY = "autoplay"
    const val SAVE_QUEUE_AS_PLAYLIST = "saveQueueAsPlaylist"
    const val RESTORE_SAVED_QUEUE = "restoreSavedQueue"
    const val PIN_SAVED_QUEUE = "pinSavedQueue"
    const val UNPIN_SAVED_QUEUE = "unpinSavedQueue"
    const val DELETE_SAVED_QUEUE = "deleteSavedQueue"
    const val ADD_TO_PLAYLIST = "addToPlaylist" // ui-handled
    const val REMOVE_FROM_PLAYLIST = "removeFromPlaylist"
    const val RATE = "rate" // ui-handled
    const val LOVE = "love"
    const val UNLOVE = "unlove"
    const val DOWNLOAD = "download"
    const val UNPIN = "unpin"
    const val GO_TO_ALBUM = "goToAlbum" // ui-handled
    const val GO_TO_ARTIST = "goToArtist" // ui-handled
    const val PIN_TO_LIBRARY = "pinToLibrary"
    const val UNPIN_FROM_LIBRARY = "unpinFromLibrary"
    const val DELETE_PLAYLIST = "deletePlaylist"
    const val NEW_PLAYLIST = "newPlaylist" // ui-handled
    const val EDIT_PLAYLIST = "editPlaylist" // ui-handled
    const val CHANGE_PLAYLIST_COVER = "changePlaylistCover" // ui-handled
    const val MOVE_TO_FOLDER = "moveToFolder" // ui-handled
    const val SORT_PLAYLIST = "sortPlaylist" // ui-handled
    const val REMOVE_PLAYLIST_DUPLICATES = "removePlaylistDuplicates"
    const val DUPLICATE_PLAYLIST = "duplicatePlaylist"
    const val SLEEP_TIMER = "sleepTimer" // ui-handled
    const val HANDOFF = "handoff"
    const val TOGGLE_LYRICS = "toggleLyrics" // ui-handled
    const val COPY_DIAGNOSTICS = "copyDiagnostics" // ui-handled
    const val STASH = "stash"
    const val OPEN_STASH = "openStash" // ui-handled
    const val REMOVE_FROM_STASH = "removeFromStash"
    const val CLEAR_STASH = "clearStash"
    const val ADD_TO_LIBRARY = "addToLibrary"
    const val REMOVE_FROM_LIBRARY = "removeFromLibrary"

    fun rate(stars: Int) = "rate$stars"

    /** Ids the platform performs itself (`ActionDef::ui_handled`). */
    val UI_HANDLED = setOf(ADD_TO_PLAYLIST, RATE, GO_TO_ALBUM, GO_TO_ARTIST, SLEEP_TIMER, TOGGLE_LYRICS, COPY_DIAGNOSTICS, OPEN_STASH,
        NEW_PLAYLIST, EDIT_PLAYLIST, CHANGE_PLAYLIST_COVER, MOVE_TO_FOLDER, SORT_PLAYLIST,
        "navigateHome", "navigateLibrary", "navigateTracks", "navigateAlbums", "navigateArtists", "navigatePlaylists", "navigateGenres",
        "navigateRecent", "navigateFilters", "navigateDownloads", "navigateStats", "navigateSettings")

    /** Default media-session buttons. Stash is a choice, not part of this set. */
    val MEDIA_SESSION = listOf(PREVIOUS, TOGGLE_PLAY, NEXT, SHUFFLE, REPEAT, LOVE)

    /**
     * Everything the notification-button editor can turn on. Stash is last, and off until chosen.
     * Play/pause isn't a choice: the notification always has it.
     */
    val MEDIA_SESSION_CHOICES = MEDIA_SESSION.filter { it != TOGGLE_PLAY } + STASH

    private val MEDIA_SESSION_TRANSPORT = setOf(PREVIOUS, TOGGLE_PLAY, "play", "pause", NEXT)

    /**
     * A stash that was just turned on moves to sit after play and skip. Android shows about two
     * extra buttons, and the editor otherwise leaves Stash after shuffle, repeat and love.
     * A stash the user already had stays where they dragged it. Mirrors `show_new_stash` in the core.
     */
    fun withNewlyEnabledStash(previous: List<String>, ids: List<String>): List<String> {
        if (STASH !in ids || STASH in previous) return ids
        val rest = ids.filter { it != STASH }
        val at = rest.indexOfLast { it in MEDIA_SESSION_TRANSPORT }.let { if (it < 0) 0 else it + 1 }
        return rest.toMutableList().apply { add(at, STASH) }
    }
}

/**
 * Item menu rows (`Query.Menu`'s `MenuItem.id`) that aren't one action id: the star row, and the
 * rows the app performs itself (listed in the query's `app_items` where the app can offer them).
 */
object MenuItemIds {
    const val RATING = "rating"
    const val SHARE = "share"
    const val INFO = "info"
    const val GENIUS = "genius"
    const val LYRICS_TIMING = "lyricsTiming"
}

/**
 * The choices of the swipe settings (`SWIPE_QUEUE_ACTIONS` / `SWIPE_LIST_ACTIONS` / `SWIPE_STASH_ACTIONS` in the core's
 * settings registry) and their defaults. "love" toggles: the row runs love or unlove by its state.
 */
object SwipeOptions {
    const val NONE = "none"
    val QUEUE = listOf(NONE, ActionIds.REMOVE_FROM_QUEUE, ActionIds.PLAY_NEXT, ActionIds.LOVE, ActionIds.ADD_TO_PLAYLIST, ActionIds.DOWNLOAD, ActionIds.PREVIEW)
    val LIST = listOf(NONE, ActionIds.PLAY_NEXT, ActionIds.ADD_TO_QUEUE, ActionIds.PLAY_LATER, ActionIds.LOVE, ActionIds.ADD_TO_PLAYLIST, ActionIds.DOWNLOAD, ActionIds.STASH, ActionIds.PREVIEW)
    val STASH = listOf(NONE, ActionIds.REMOVE_FROM_STASH, ActionIds.PLAY_NEXT, ActionIds.ADD_TO_QUEUE, ActionIds.PLAY_LATER, ActionIds.LOVE, ActionIds.ADD_TO_PLAYLIST, ActionIds.DOWNLOAD, ActionIds.PREVIEW)
    val DEFAULTS = mapOf(
        SettingKeys.SWIPE_QUEUE_START_TO_END to ActionIds.REMOVE_FROM_QUEUE,
        SettingKeys.SWIPE_QUEUE_END_TO_START to ActionIds.REMOVE_FROM_QUEUE,
        SettingKeys.SWIPE_LIST_START_TO_END to ActionIds.PLAY_NEXT,
        SettingKeys.SWIPE_LIST_END_TO_START to ActionIds.PLAY_LATER,
        SettingKeys.SWIPE_STASH_START_TO_END to ActionIds.REMOVE_FROM_STASH,
        SettingKeys.SWIPE_STASH_END_TO_START to ActionIds.REMOVE_FROM_STASH,
    )

    /** What swiping up on the full player can open (`SWIPE_PLAYER_UP_ACTIONS`); the first is the default. */
    const val PLAYER_UP_QUEUE = "queue"
    const val PLAYER_UP_LYRICS = "lyrics"
    const val PLAYER_UP_CONNECT = "connect"
    const val PLAYER_UP_MENU = "menu"
    val PLAYER_UP = listOf(PLAYER_UP_QUEUE, PLAYER_UP_LYRICS, PLAYER_UP_CONNECT, PLAYER_UP_MENU)
}
