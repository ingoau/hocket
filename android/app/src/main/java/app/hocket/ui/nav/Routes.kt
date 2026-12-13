package app.hocket.ui.nav

import app.hocket.ui.screens.library.PinKind
import kotlinx.serialization.Serializable

/** Type-safe navigation routes. */
sealed interface Route {
    @Serializable data object Home : Route
    @Serializable data class Library(val tab: Int = 0) : Route
    @Serializable data object Search : Route
    @Serializable data object Settings : Route
    @Serializable data object Downloads : Route
    /** The library's lists on their own (bottom-bar places). */
    @Serializable data object Albums : Route
    @Serializable data object Artists : Route
    @Serializable data object Playlists : Route
    /** A playlist folder ([app.hocket.core.PlaylistFolders]): its path, [app.hocket.core.PlaylistFolders.encodePath]d. */
    @Serializable data class PlaylistFolder(val path: String) : Route
    @Serializable data object Songs : Route
    @Serializable data object Genres : Route
    @Serializable data object AvailableOffline : Route
    @Serializable data object Filters : Route
    @Serializable data class FilterBuilder(val id: String? = null) : Route
    @Serializable data object Stats : Route
    @Serializable data object Shares : Route
    @Serializable data class Album(val id: String) : Route
    @Serializable data class Artist(val id: String) : Route
    @Serializable data class Playlist(val id: String) : Route
    @Serializable data class Genre(val name: String) : Route
    @Serializable data object AudioSettings : Route
    @Serializable data object SettingsData : Route
    @Serializable data object ConnectSettings : Route
    @Serializable data object SettingsControls : Route
    @Serializable data object About : Route
    @Serializable data object SettingsAccount : Route
    @Serializable data object SettingsAppearance : Route
    @Serializable data object SettingsPlayback : Route
    @Serializable data object SettingsStorage : Route
    @Serializable data object SettingsLyrics : Route
    @Serializable data object SettingsLibrary : Route
    @Serializable data object SettingsBattery : Route
    @Serializable data object SettingsBackup : Route
    @Serializable data object SettingsPebble : Route
    @Serializable data object SettingsAdvanced : Route
    /** One of the settings' own sub-pages (see SettingsPageScreen): an editor too long for its category's screen. */
    @Serializable data class SettingsPage(val page: String) : Route
    @Serializable data object DeveloperDiagnostics : Route
}

/**
 * What the phone's bottom bar can hold, chosen and ordered by the user (the synced `nav.mobileBar`
 * setting, [app.hocket.SyncedNavBarPrefs]): the app's places, and [Pinned] albums, artists,
 * playlists, genres and filters the user added themselves. The bar is the phone's own: it does not
 * touch the desktop sidebar order (the core's `sidebar` surface).
 */
sealed class NavItem(val id: String) {
    data object Home : NavItem("home")
    data object Search : NavItem("search")
    data object Library : NavItem("library")
    data object Playlists : NavItem("playlists")
    data object Artists : NavItem("artists")
    data object Albums : NavItem("albums")
    data object Songs : NavItem("songs")
    data object Genres : NavItem("genres")
    data object RecentQueues : NavItem("recentQueues")
    data object Stats : NavItem("stats")
    data object Downloads : NavItem("downloads")
    data object Filters : NavItem("filters")
    /** The devices sheet (playing on another device); it opens over the current place. */
    data object Devices : NavItem("devices")
    data object Settings : NavItem("settings")

    /**
     * One album, artist, playlist, genre or filter: tapping it opens its page. Stored as
     * `kind:id` (a genre's id is its name, which may hold colons: only the first one splits).
     */
    data class Pinned(val kind: PinKind, val target: String) : NavItem("${kind.id}:$target")

    companion object {
        /** Every place, in the editor's order. (Lazy: the objects need the class set up first.) */
        val PLACES: List<NavItem> by lazy {
            listOf(Home, Search, Library, Playlists, Artists, Albums, Songs, Genres, RecentQueues, Stats, Downloads, Filters, Devices, Settings)
        }

        val DEFAULT: List<NavItem> by lazy { listOf(Home, Search, Library) }

        /** What a pin can be: everything with its own page (a song has none). */
        val PIN_KINDS = listOf(PinKind.Album, PinKind.Artist, PinKind.Playlist, PinKind.Genre, PinKind.Filter)

        /** Material's navigation bar holds at most five destinations; one is pointless. */
        const val MIN = 2
        const val MAX = 5

        /** The item a stored id names: a place, or a pin of a kind that has a page; null for anything else. */
        fun of(id: String): NavItem? {
            PLACES.firstOrNull { it.id == id }?.let { return it }
            val kind = PinKind.of(id.substringBefore(':', "")) ?: return null
            val target = id.substringAfter(':', "")
            return if (kind in PIN_KINDS && target.isNotEmpty()) Pinned(kind, target) else null
        }

        /**
         * The bar from stored ids: unknown ids are dropped, duplicates collapse, the rest keep
         * their order and are capped at [MAX]; fewer than [MIN] left (or nothing stored) is the
         * default bar.
         */
        fun fromIds(ids: List<String>): List<NavItem> {
            val known = ids.mapNotNull(::of).distinct().take(MAX)
            return if (known.size < MIN) DEFAULT else known
        }
    }
}
