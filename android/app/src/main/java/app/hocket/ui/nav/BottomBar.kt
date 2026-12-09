package app.hocket.ui.nav

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavBackStackEntry
import androidx.navigation.NavDestination
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.NavGraph
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.NavHostController
import androidx.navigation.toRoute
import app.hocket.HocketApp
import app.hocket.InMemoryNavBarPrefs
import app.hocket.NavBarPrefs
import app.hocket.R
import app.hocket.SyncedNavBarPrefs
import app.hocket.core.Queries
import app.hocket.core.api.QueryResult
import app.hocket.core.client.CoreClient
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.Artwork
import app.hocket.core.ArtworkSizes
import app.hocket.ui.rememberCachedState
import app.hocket.ui.screens.detail.DETAIL_IGNORED
import app.hocket.ui.screens.detail.rememberLibraryGeneration
import app.hocket.ui.screens.detail.touches
import app.hocket.ui.screens.library.PinArt
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.pinShape
import app.hocket.ui.screens.library.rememberResolvedPins
import app.hocket.ui.screens.library.rememberServerId
import app.hocket.ui.icons.HocketIcons
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.launch
import sh.calvin.reorderable.ReorderableColumn

/*
 * The phone's bottom bar: which places it holds (a device-local preference), what is selected, and
 * the editor itself (Settings > Appearance > Bottom bar). Holding the bar does nothing special: a
 * long press is not an editor shortcut.
 */

/** The bar's storage for this composition; AppRoot provides one so every reader shares it. */
val LocalNavBarPrefs = staticCompositionLocalOf<NavBarPrefs?> { null }

/** The provided store (AppRoot's), else an in-memory one. */
@Composable
fun rememberNavBarPrefs(): NavBarPrefs {
    val provided = LocalNavBarPrefs.current
    val fallback = remember { InMemoryNavBarPrefs() }
    return provided ?: fallback
}

/**
 * The bar's store for the shell: a host-provided one (tests), else in the app the synced core
 * setting, adopting the device-local bar saved before it synced; elsewhere in memory.
 */
@Composable
fun rememberShellNavBarPrefs(client: CoreClient): NavBarPrefs {
    val provided = LocalNavBarPrefs.current
    val app = LocalContext.current.applicationContext as? HocketApp
    val prefs = remember(provided, app, client) { provided ?: if (app != null) SyncedNavBarPrefs(client) else InMemoryNavBarPrefs() }
    if (prefs is SyncedNavBarPrefs && app != null) LaunchedEffect(prefs) { prefs.adoptLocal(app.prefs) }
    return prefs
}

/** The user's bar, migrated and bounded ([NavItem.fromIds]). */
@Composable
fun navItems(prefs: NavBarPrefs = rememberNavBarPrefs()): List<NavItem> {
    val ids by prefs.navItems.collectAsStateWithLifecycle(initialValue = null)
    return remember(ids) { NavItem.fromIds(ids ?: emptyList()) }
}

/**
 * What the shell offers the screens inside it: switching to a place (as the bar does) and the
 * account sheet. Null outside the main shell (setup, screens rendered alone).
 */
class ShellNavigator(
    val items: List<NavItem>,
    val goTo: (NavItem) -> Unit,
    val openAccount: () -> Unit,
    /** The "Available offline" list (from the offline indicator). */
    val openAvailableOffline: () -> Unit = {},
)

val LocalShellNavigator = staticCompositionLocalOf<ShellNavigator?> { null }

/**
 * Fires when the user taps the place that is already selected while its own root screen is showing
 * (tapping it from a deeper screen pops back to that root instead). Root screens scroll their main
 * list back to the top: [ScrollToTopOnReselect].
 */
val LocalTabReselected = staticCompositionLocalOf<SharedFlow<Unit>> { MutableSharedFlow() }

/**
 * Scrolls [state] back to the top when the current place's bar item is tapped again. As the page's
 * main list, it also tells a header listening for it whether it's scrolled ([app.hocket.ui.components.LocalHeaderScroll]).
 */
@Composable
fun ScrollToTopOnReselect(state: LazyListState) {
    val events = LocalTabReselected.current
    app.hocket.ui.components.ReportHeaderScroll { state.canScrollBackward }
    LaunchedEffect(events, state) { events.collect { if (state.firstVisibleItemIndex > 12) state.scrollToItem(8); state.animateScrollToItem(0) } }
}

/** [ScrollToTopOnReselect] for grids. */
@Composable
fun ScrollToTopOnReselect(state: LazyGridState) {
    val events = LocalTabReselected.current
    app.hocket.ui.components.ReportHeaderScroll { state.canScrollBackward }
    LaunchedEffect(events, state) { events.collect { if (state.firstVisibleItemIndex > 24) state.scrollToItem(16); state.animateScrollToItem(0) } }
}

/** [ScrollToTopOnReselect] for plain scrolling columns. */
@Composable
fun ScrollToTopOnReselect(state: ScrollState) {
    val events = LocalTabReselected.current
    app.hocket.ui.components.ReportHeaderScroll { state.value > 0 }
    LaunchedEffect(events, state) { events.collect { state.animateScrollTo(0) } }
}

/** What tapping the already-selected place did ([reselectPlace]). */
enum class Reselect { AtRoot, Popped, NotFound }

/**
 * Tapping the already-selected [item]: from a deeper screen, pops back to the place's own screen;
 * on that screen already, reports [Reselect.AtRoot] so the caller can ask it to scroll to the top.
 */
fun NavHostController.reselectPlace(item: NavItem): Reselect {
    val entries = currentBackStack.value.filter { it.destination !is NavGraph }
    val top = entries.lastOrNull() ?: return Reselect.NotFound
    if (item.isScreen(top)) return Reselect.AtRoot
    val root = entries.lastOrNull { item.isScreen(it) } ?: return Reselect.NotFound
    // Back to that entry itself: a pin shares its screen with every page of its kind (an album
    // opened from the pinned one's artist), so popping to the first entry of that screen could
    // stop at another album.
    while (currentBackStackEntry?.id != root.id && popBackStack()) Unit
    return Reselect.Popped
}

/** The item's screen; null for Queues and Devices, which open over the current place. */
fun NavItem.route(): Route? = when (this) {
    NavItem.Home -> Route.Home
    NavItem.Search -> Route.Search
    NavItem.Library -> Route.Library()
    NavItem.Playlists -> Route.Playlists
    NavItem.Artists -> Route.Artists
    NavItem.Albums -> Route.Albums
    NavItem.Songs -> Route.Songs
    NavItem.Genres -> Route.Genres
    NavItem.RecentQueues -> null
    NavItem.Stats -> Route.Stats
    NavItem.Downloads -> Route.Downloads
    NavItem.Filters -> Route.Filters
    NavItem.Devices -> null
    NavItem.Settings -> Route.Settings
    is NavItem.Pinned -> when (kind) {
        PinKind.Album -> Route.Album(target)
        PinKind.Artist -> Route.Artist(target)
        PinKind.Playlist -> Route.Playlist(target)
        PinKind.Genre -> Route.Genre(target)
        // A filter's page: its songs, under the rules that make them.
        PinKind.Filter -> Route.FilterBuilder(target)
        PinKind.Track -> null
    }
}

/** Whether [entry] is this item's own screen (for a pin, its album, artist… and no other). */
fun NavItem.isScreen(entry: NavBackStackEntry): Boolean {
    val destination = entry.destination
    return when (this) {
        NavItem.Home -> destination.hasRoute(Route.Home::class)
        NavItem.Search -> destination.hasRoute(Route.Search::class)
        NavItem.Library -> destination.hasRoute(Route.Library::class)
        NavItem.Playlists -> destination.hasRoute(Route.Playlists::class)
        NavItem.Artists -> destination.hasRoute(Route.Artists::class)
        NavItem.Albums -> destination.hasRoute(Route.Albums::class)
        NavItem.Songs -> destination.hasRoute(Route.Songs::class)
        NavItem.Genres -> destination.hasRoute(Route.Genres::class)
        NavItem.RecentQueues -> false
        NavItem.Stats -> destination.hasRoute(Route.Stats::class)
        NavItem.Downloads -> destination.hasRoute(Route.Downloads::class)
        NavItem.Filters -> destination.hasRoute(Route.Filters::class)
        NavItem.Devices -> false
        NavItem.Settings -> destination.hasRoute(Route.Settings::class)
        is NavItem.Pinned -> runCatching {
            when (kind) {
                PinKind.Album -> destination.hasRoute(Route.Album::class) && entry.toRoute<Route.Album>().id == target
                PinKind.Artist -> destination.hasRoute(Route.Artist::class) && entry.toRoute<Route.Artist>().id == target
                PinKind.Playlist -> destination.hasRoute(Route.Playlist::class) && entry.toRoute<Route.Playlist>().id == target
                PinKind.Genre -> destination.hasRoute(Route.Genre::class) && entry.toRoute<Route.Genre>().name == target
                PinKind.Filter -> destination.hasRoute(Route.FilterBuilder::class) && entry.toRoute<Route.FilterBuilder>().id == target
                PinKind.Track -> false
            }
        }.getOrDefault(false)
    }
}

/**
 * The selected place: the one whose back stack is showing. Switching places pops to the start
 * destination and pushes the place's screen, so the stack is `[start, place, ...deeper]`, and the
 * shell remembers that root entry ([rootEntryId], from [goToPlace]). While it is the entry above
 * the start, its place is selected (an album opened from Albums keeps Albums, from Library keeps
 * Library; Settings pushed from the account button keeps the place it was opened over), or none
 * when that place is not in the bar. Otherwise the stack is the start's own (a screen pushed from
 * Home, or nothing above it), and the start's place is selected.
 */
fun selectedPlace(backStack: List<NavBackStackEntry>, items: List<NavItem>, rootEntryId: String?): NavItem? {
    val entries = backStack.filter { it.destination !is NavGraph }
    val root = entries.getOrNull(1)
    if (root != null && root.id == rootEntryId) return items.firstOrNull { it.isScreen(root) }
    return entries.firstOrNull()?.let { start -> items.firstOrNull { it.isScreen(start) } }
}

/**
 * Switches to [item] the way the bar does: its own back stack, saved and restored. Returns the id
 * of the stack's root entry (the one above the start destination), null for the start's own.
 */
fun NavHostController.goToPlace(item: NavItem): String? {
    val route = item.route() ?: return null
    // Settings is opened over a place, not part of it: switching places closes it (and anything
    // opened from it) instead of saving it into that place's stack, where it would come back on
    // return; for Home, whose stack is restored under the start destination, that meant Home
    // reopened Settings and could never be reached.
    val entries = currentBackStack.value.filter { it.destination !is NavGraph }
    entries.drop(1).firstOrNull { it.destination.isSettings() }?.let { popBackStack(it.destination.id, inclusive = true) }
    navigate(route) {
        popUpTo(graph.findStartDestination().id) { saveState = true }
        // A pin's screen is shared with every other pin (and page) of its kind: the saved stack
        // under it may be another album's, and single-top would reuse another album's page. So a
        // pin always opens its page afresh.
        if (item !is NavItem.Pinned) {
            launchSingleTop = true
            restoreState = true
        }
    }
    // Only the place's own screen roots a stack; Home's restored screens sit on the start's own.
    return currentBackStack.value.filter { it.destination !is NavGraph }.getOrNull(1)?.takeIf { item.isScreen(it) }?.id
}

/** Settings and its sub-screens: opened over a place from the account button, closed when switching places. */
fun NavDestination.isSettings(): Boolean = listOf(
    Route.Settings::class, Route.AudioSettings::class, Route.SettingsData::class, Route.ConnectSettings::class,
    Route.SettingsControls::class, Route.About::class, Route.SettingsAccount::class, Route.SettingsAppearance::class,
    Route.SettingsPlayback::class, Route.SettingsStorage::class, Route.SettingsLyrics::class, Route.SettingsLibrary::class,
    Route.SettingsBattery::class, Route.SettingsBackup::class, Route.SettingsPebble::class,
).any { hasRoute(it) }

fun NavItem.icon(selected: Boolean): ImageVector = when (this) {
    NavItem.Home -> if (selected) HocketIcons.Filled.Home else HocketIcons.Outlined.Home
    NavItem.Search -> if (selected) HocketIcons.Filled.Search else HocketIcons.Outlined.Search
    NavItem.Library -> if (selected) HocketIcons.Filled.LibraryMusic else HocketIcons.Outlined.LibraryMusic
    NavItem.Playlists -> if (selected) HocketIcons.AutoMirrored.Filled.QueueMusic else HocketIcons.AutoMirrored.Outlined.QueueMusic
    NavItem.Artists -> if (selected) HocketIcons.Filled.Person else HocketIcons.Outlined.Person
    NavItem.Albums -> if (selected) HocketIcons.Filled.Album else HocketIcons.Outlined.Album
    NavItem.Songs -> if (selected) HocketIcons.Filled.MusicNote else HocketIcons.Outlined.MusicNote
    NavItem.Genres -> if (selected) HocketIcons.Filled.Category else HocketIcons.Outlined.Category
    NavItem.RecentQueues -> if (selected) HocketIcons.Filled.History else HocketIcons.Outlined.History
    NavItem.Stats -> if (selected) HocketIcons.Filled.BarChart else HocketIcons.Outlined.BarChart
    NavItem.Downloads -> if (selected) HocketIcons.Filled.Download else HocketIcons.Outlined.Download
    NavItem.Filters -> if (selected) HocketIcons.Filled.FilterAlt else HocketIcons.Outlined.FilterAlt
    NavItem.Devices -> if (selected) HocketIcons.Filled.Devices else HocketIcons.Outlined.Devices
    NavItem.Settings -> if (selected) HocketIcons.Filled.Settings else HocketIcons.Outlined.Settings
    // (A pin draws its artwork: [NavItemIcon]. This is its stand-in.)
    is NavItem.Pinned -> when (kind) {
        PinKind.Album -> if (selected) HocketIcons.Filled.Album else HocketIcons.Outlined.Album
        PinKind.Artist -> if (selected) HocketIcons.Filled.Person else HocketIcons.Outlined.Person
        PinKind.Playlist -> if (selected) HocketIcons.AutoMirrored.Filled.QueueMusic else HocketIcons.AutoMirrored.Outlined.QueueMusic
        PinKind.Genre -> if (selected) HocketIcons.Filled.Category else HocketIcons.Outlined.Category
        PinKind.Filter, PinKind.Track -> if (selected) HocketIcons.Filled.FilterAlt else HocketIcons.Outlined.FilterAlt
    }
}

/**
 * The item's icon in the bar, the rail and the editor: a place's symbol, a pin's artwork in its
 * kind's shape (genres and filters, which have none, their symbol). [tint] colours the symbols.
 */
@Composable
fun NavItemIcon(item: NavItem, selected: Boolean, modifier: Modifier = Modifier, tint: Color = LocalContentColor.current) {
    val cover = (item as? NavItem.Pinned)?.let { rememberBarPin(it)?.coverArt }
    if (item is NavItem.Pinned && cover != null) {
        Artwork(cover, ArtworkSizes.THUMB, null, modifier.size(24.dp), pinShape(item.kind))
    } else {
        Icon(item.icon(selected), null, modifier, tint = tint)
    }
}

/** A pin as the bar shows it: its title and cover. */
@Immutable
data class BarPin(val title: String, val coverArt: String?)

/** The bar's pins, resolved once for the whole shell ([rememberBarPins]); null outside it. */
val LocalBarPins = compositionLocalOf<Map<NavItem.Pinned, BarPin>?> { null }

/**
 * [pin]'s title and cover: the shell's ([LocalBarPins]), else looked up for this pin alone. Null
 * until known, or when its album, artist, playlist or filter is gone; a genre's title is its name.
 */
@Composable
fun rememberBarPin(pin: NavItem.Pinned): BarPin? {
    if (pin.kind == PinKind.Genre) return BarPin(pin.target, null)
    val shared = LocalBarPins.current
    return if (shared != null) shared[pin] else rememberBarPins(remember(pin) { listOf(pin) })[pin]
}

/**
 * [pins]' titles and covers from the library, those that are gone left out. Looked up again when
 * the pins, the filters or the server change, or the library changes in a way that can rename or
 * re-cover them (not on a play or a cache fill). Kept in the shell's cache, so the bar has them
 * on its first frame after a rotation or a return.
 */
@Composable
fun rememberBarPins(pins: List<NavItem.Pinned>): Map<NavItem.Pinned, BarPin> {
    val client = LocalCoreClient.current
    val filters by client.filters.collectAsStateWithLifecycle()
    val serverId = rememberServerId()
    val libraryGen = rememberLibraryGeneration(pins) { change -> touches(change, DETAIL_IGNORED) { false } }
    val namer = app.hocket.ui.rememberPlaylistNamer()
    var resolved by rememberCachedState(listOf("barPins", serverId)) { emptyMap<NavItem.Pinned, BarPin>() }
    LaunchedEffect(pins, filters, libraryGen, serverId, namer) {
        resolved = pins.mapNotNull { pin ->
            when (pin.kind) {
                PinKind.Album -> (client.query(Queries.album(pin.target)) as? QueryResult.AlbumDetail)?.data?.let { BarPin(it.name, it.coverArt) }
                PinKind.Artist -> (client.query(Queries.artist(pin.target)) as? QueryResult.ArtistDetail)?.data?.let { BarPin(it.name, it.coverArt) }
                PinKind.Playlist -> (client.query(Queries.playlist(pin.target)) as? QueryResult.PlaylistDetail)?.data?.let { BarPin(namer.name(it), it.coverArt) }
                PinKind.Filter -> filters.firstOrNull { it.id == pin.target }?.let { BarPin(it.name, null) }
                PinKind.Genre -> BarPin(pin.target, null)
                PinKind.Track -> null
            }?.let { pin to it }
        }.toMap()
    }
    return resolved
}

@Composable
fun NavItem.label(): String = if (this is NavItem.Pinned) rememberBarPin(this)?.title ?: stringResource(kind.label) else stringResource(
    when (this) {
        NavItem.Home -> R.string.nav_home
        NavItem.Search -> R.string.nav_search
        NavItem.Library -> R.string.nav_library
        NavItem.Playlists -> R.string.nav_playlists
        NavItem.Artists -> R.string.nav_artists
        NavItem.Albums -> R.string.nav_albums
        NavItem.Songs -> R.string.nav_songs
        NavItem.Genres -> R.string.nav_genres
        NavItem.RecentQueues -> R.string.nav_recent_queues
        NavItem.Stats -> R.string.nav_stats
        NavItem.Downloads -> R.string.nav_downloads
        NavItem.Filters -> R.string.nav_filters
        NavItem.Devices -> R.string.nav_devices
        NavItem.Settings -> R.string.nav_settings
        is NavItem.Pinned -> kind.label
    },
)

/** The bar's label (under each icon on the standard bar, beside the selected one on the floating bar): [label], shortened where the full one is long. */
@Composable
fun NavItem.barLabel(): String = if (this == NavItem.RecentQueues) stringResource(R.string.nav_recent_queues_short) else label()

/** Saves the bar (device-local; the desktop sidebar order is separate). */
@Composable
fun rememberBarSaver(prefs: NavBarPrefs = rememberNavBarPrefs()): (List<NavItem>) -> Unit {
    val scope = rememberCoroutineScope()
    return remember(prefs, scope) {
        { next ->
            val ids = if (next == NavItem.DEFAULT) emptyList() else next.map { it.id }
            scope.launch { prefs.setNavItems(ids) }
        }
    }
}

/** What adding or removing one item did ([toggledBar]). */
sealed interface BarToggle {
    data class Saved(val bar: List<NavItem>) : BarToggle
    /** Not added: the bar already holds [NavItem.MAX]. */
    data object Full : BarToggle
    /** Not removed: the bar would be left with fewer than [NavItem.MIN]. */
    data object Minimum : BarToggle
}

/** [bar] with [item] added at the end, or taken out when it is there already. */
fun toggledBar(bar: List<NavItem>, item: NavItem): BarToggle = when {
    item in bar -> if (bar.size <= NavItem.MIN) BarToggle.Minimum else BarToggle.Saved(bar - item)
    bar.size >= NavItem.MAX -> BarToggle.Full
    else -> BarToggle.Saved(bar + item)
}

/**
 * The bottom-bar editor: the bar's items in order (drag handle, or the row's Move up / Move down
 * actions for TalkBack; a remove button), "Add item" with the places not in the bar and the
 * Library's pins, and "Reset to default". Two to five items: trying to go past either end says
 * why instead of doing it.
 */
@Composable
fun BottomBarEditor(modifier: Modifier = Modifier) {
    val prefs = rememberNavBarPrefs()
    val items = navItems(prefs)
    val save = rememberBarSaver(prefs)
    val haptics = LocalHapticFeedback.current
    var message by remember { mutableStateOf<String?>(null) }
    var adding by remember { mutableStateOf(false) }
    val moveUp = stringResource(R.string.a11y_move_up)
    val moveDown = stringResource(R.string.a11y_move_down)
    val fullMessage = stringResource(R.string.bottom_bar_full)
    val minimumMessage = stringResource(R.string.bottom_bar_minimum)
    fun update(next: List<NavItem>) { message = null; save(next) }
    // The Library's pins that can go in the bar, each with the item it would be.
    val libraryPins = rememberResolvedPins().orEmpty().filter { it.kind in NavItem.PIN_KINDS }.map { it to NavItem.Pinned(it.kind, it.entry.id) }
    Column(modifier.testTag("bottomBar.editor"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(stringResource(R.string.bottom_bar_hint), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 8.dp))
        ReorderableColumn(
            list = items,
            onSettle = { from, to -> update(items.toMutableList().apply { add(to, removeAt(from)) }) },
            onMove = { haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick) },
            verticalArrangement = Arrangement.spacedBy(androidx.compose.material3.ListItemDefaults.SegmentedGap),
            modifier = Modifier.fillMaxWidth(),
        ) { index, item, _ ->
            key(item.id) {
                ReorderableItem {
                    val label = item.label()
                    val position = stringResource(R.string.bottom_bar_position, index + 1, items.size)
                    app.hocket.ui.components.Segment(index, items.size) {
                        Row(
                            Modifier.fillMaxWidth()
                                .semantics(mergeDescendants = true) {
                                    stateDescription = position
                                    customActions = buildList {
                                        if (index > 0) add(CustomAccessibilityAction(moveUp) { update(items.toMutableList().apply { add(index - 1, removeAt(index)) }); true })
                                        if (index < items.lastIndex) add(CustomAccessibilityAction(moveDown) { update(items.toMutableList().apply { add(index + 1, removeAt(index)) }); true })
                                    }
                                }
                                .testTag("bottomBar.item.${item.id}")
                                .heightIn(min = 56.dp)
                                .padding(start = 16.dp, end = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            NavItemIcon(item, false, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            Spacer(Modifier.width(16.dp))
                            Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                            IconButton(
                                onClick = { if (items.size <= NavItem.MIN) message = minimumMessage else update(items - item) },
                                modifier = Modifier.testTag("bottomBar.remove.${item.id}"),
                            ) { Icon(HocketIcons.Filled.RemoveCircleOutline, stringResource(R.string.bottom_bar_remove, label)) }
                            Box(Modifier.padding(12.dp).draggableHandle(onDragStarted = { haptics.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate) })) {
                                Icon(HocketIcons.Filled.DragHandle, null)
                            }
                        }
                    }
                }
            }
        }
        message?.let {
            Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.padding(horizontal = 8.dp).semantics { liveRegion = LiveRegionMode.Polite }.testTag("bottomBar.message"))
        }
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            Box {
                OutlinedButton(onClick = { if (items.size >= NavItem.MAX) message = fullMessage else { message = null; adding = true } }, modifier = Modifier.testTag("bottomBar.add")) {
                    Icon(HocketIcons.Filled.Add, null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.bottom_bar_add))
                }
                DropdownMenu(expanded = adding, onDismissRequest = { adding = false }) {
                    NavItem.PLACES.filter { it !in items }.forEach { item ->
                        DropdownMenuItem(
                            text = { Text(item.label()) },
                            leadingIcon = { Icon(item.icon(false), null) },
                            onClick = { adding = false; update(items + item) },
                            modifier = Modifier.testTag("bottomBar.addItem.${item.id}"),
                        )
                    }
                    // What the Library has pinned, ready to add (an album, artist or playlist can
                    // also be added from its own menu).
                    val pins = libraryPins.filter { (_, item) -> item !in items }
                    if (pins.isNotEmpty()) {
                        HorizontalDivider()
                        Text(stringResource(R.string.bottom_bar_from_library), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp).semantics { heading() })
                        pins.forEach { (pin, item) ->
                            DropdownMenuItem(
                                text = { Text(pin.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                leadingIcon = { PinArt(pin, Modifier.size(24.dp), iconSize = 16.dp) },
                                onClick = { adding = false; update(items + item) },
                                modifier = Modifier.testTag("bottomBar.addItem.${item.id}"),
                            )
                        }
                    }
                }
            }
            TextButton(onClick = { update(NavItem.DEFAULT) }, enabled = items != NavItem.DEFAULT, modifier = Modifier.testTag("bottomBar.reset")) {
                Text(stringResource(R.string.bottom_bar_reset))
            }
        }
    }
}
