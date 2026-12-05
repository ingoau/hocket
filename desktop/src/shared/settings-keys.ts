// Settings keys are the core registry's (crates/hocket-core/src/settings/registry.rs).
// Values are JSON strings in Setting.value. Keys the app needs that the registry
// doesn't define (close-to-tray) live in the app's own device-local preferences.
export const SK = {
  /** Home's sections, [{id, on, style}] in order; [] = the default (renderer/lib/home-sections.ts). Synced. */
  homeSections: "home.sections",
  /** What's pinned to the Library (the sidebar), [{kind, id, tap}] in order. Synced. */
  libraryPins: "library.pins",
  /** Show the "Next in queue" group and Add to queue. Synced; default true. */
  queueSection: "queue.section",
  queueSavedCap: "queue.savedCap",
  /** Continue an album left unfinished. Synced. Off, Play always starts at the beginning. */
  resumeAlbums: "playback.resumeAlbums",
  lyricsExternalEnabled: "lyrics.external.enabled",
  ratingsLoveBridgeEnabled: "ratings.loveBridge.enabled",
  ratingsLoveBridgeThreshold: "ratings.loveBridge.threshold",
  /** "off" | "light" | "medium" | "max" | "custom": the battery saver level chosen. Device-local. */
  batteryLevel: "battery.level",
  batteryAutoEngage: "battery.autoEngage",
  /** "light" | "medium" | "max" | "custom": the level running on battery engages (with battery.autoEngage). Device-local. */
  batteryAutoLevel: "battery.autoLevel",
  batteryLyricsFps: "battery.lyricsFps",
  displayAnimatedBackground: "display.animatedBackground",
  displayLyricsFps: "display.lyricsFps",
  displayTheme: "display.theme",
  displayAccent: "display.accent",
  displayDynamicColour: "display.dynamicColour",
  /** "automatic" | "always" | "never": the fullscreen player's immersive artwork. */
  displayImmersiveArtwork: "display.immersiveArtwork",
  /** Whether the player shows the star rating (bar, sidebar, fullscreen). Synced. */
  displayPlayerRating: "display.playerRating",
  displayAlbumTrackArtists: "display.albumTrackArtists",
  /** "newline" | "space": what goes between links when several are shared. Synced. */
  shareSeparator: "share.separator",
  /** Name each link when several are shared (`Title – Artist: link`). Synced. */
  shareLabels: "share.labels",
  /** Developer mode: detailed logging, and the shortcut that opens developer diagnostics. Device-local. */
  developerMode: "developer.mode",
  headphoneHandoff: "connect.headphone_handoff",
  syncEnabled: "sync.enabled",
  connectCoordinatorUrl: "connect.coordinatorUrl",
  connectLanDiscovery: "connect.lanDiscovery",
  storageWarnThresholdBytes: "storage.warnThresholdBytes",
  /** Unset (or at its default) = automatic budget, min(2 GiB, 10% of the cache volume). */
  storageCacheMaxBytes: "storage.cacheMaxBytes",
  scrobbleEnabled: "scrobble.enabled",
  searchIncludeServer: "search.includeServer",
  /** Group playlists into folders by the slashes in their names (shared/playlist-folders.ts). Synced; default false. */
  libraryPlaylistFolders: "library.playlistFolders",
  /** Minutes between library refreshes (5–1440, default 60). Device-local. */
  librarySyncIntervalMinutes: "library.syncIntervalMinutes",
  /** Days between full reconciles (1–90, default 7). Device-local. */
  libraryFullReconcileDays: "library.fullReconcileDays",
  /** Behave as if there were no network: the core reports it offline. Device-local; default false. */
  networkOfflineMode: "network.offlineMode",
  /** Off / Crossfade / AutoMix and the crossfade length, a TransitionSettings. Synced; read with Query transitions, set with SetTransitionSettings. */
  playbackTransitions: "playback.transitions",
} as const;

export const DEFAULT_ACCENT = "#8f80f5";
