package app.hocket.ui.nav

import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavHostController
import app.hocket.AppLinks
import app.hocket.R
import app.hocket.RecentSearchPrefs
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.Command
import app.hocket.core.api.Playlist
import app.hocket.core.api.QueryResult
import app.hocket.core.api.StashItem
import app.hocket.core.ref
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.HoldSwipeMenuArt
import app.hocket.ui.components.HoldSwipeMenuItem
import app.hocket.ui.components.HoldSwipeMenuSpec
import app.hocket.ui.components.HoldSwipeMenuState
import app.hocket.ui.components.holdSwipeMenuAnchor
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.player.DEVICE_MENU_LIMIT
import app.hocket.ui.player.PLAYLIST_MENU_LIMIT
import app.hocket.ui.player.rememberDeviceQuickMenuItems
import app.hocket.ui.screens.library.rememberSettledGeneration
import app.hocket.ui.player.rememberRecentQueueQuickMenuItems
import app.hocket.ui.rememberPlaylistNamer
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.PinTap
import app.hocket.ui.screens.library.ResolvedPin
import app.hocket.ui.screens.library.performPin
import app.hocket.ui.screens.library.rememberResolvedPins
import app.hocket.ui.screens.library.rememberServerId

internal sealed interface ShellQuickMenu {
    data class Nav(val item: NavItem) : ShellQuickMenu
    data object Stash : ShellQuickMenu
}

private const val LIBRARY_PINS_MENU_LIMIT = 6
private const val RECENT_SEARCHES_MENU_LIMIT = 6
private const val HOME_JUMPS_MENU_LIMIT = 5
private const val FILTERS_MENU_LIMIT = 5
private const val SHELL_QUEUES_MENU_LIMIT = 4

private val HOME_JUMP_CANDIDATES = listOf(
    NavItem.Downloads,
    NavItem.RecentQueues,
    NavItem.Filters,
    NavItem.Settings,
    NavItem.Stats,
    NavItem.Devices,
)

/**
 * Whether [item] opens a sheet/menu on tap rather than navigating to a screen: menu-opening items
 * only respond to swipe-up and never steal press-and-hold.
 */
internal fun NavItem.opensMenuOnTap(): Boolean = this == NavItem.Devices || this == NavItem.RecentQueues

internal data class ShellQuickMenuData(
    val resolvedPins: List<ResolvedPin>,
    val recentSearches: List<String>,
    val playlists: List<Playlist>,
    val deviceItems: List<HoldSwipeMenuItem>,
    val recentQueueItems: List<HoldSwipeMenuItem>,
)

@Composable
internal fun rememberShellQuickMenuData(
    navItems: List<NavItem>,
    enabled: Boolean,
    devicesMenuOpen: Boolean = false,
): ShellQuickMenuData {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    val settings by client.settings.collectAsStateWithLifecycle()
    // The shell is always on screen: reload playlists only when they change, not on every play.
    val playlistsGen = rememberSettledGeneration(tables = setOf("playlists"))
    val namer = rememberPlaylistNamer()

    val needsPins = enabled && navItems.any {
        it == NavItem.Library || it == NavItem.Albums || it == NavItem.Artists || it == NavItem.Genres || it == NavItem.Songs
    }
    val resolvedPins = if (needsPins) rememberResolvedPins().orEmpty() else emptyList()

    val recentPrefs = remember(context) { RecentSearchPrefs(context) }
    val recentSearches by remember(recentPrefs, enabled) { recentPrefs.observe() }
        .collectAsStateWithLifecycle(initialValue = if (enabled) recentPrefs.list() else emptyList())

    val needsPlaylists = enabled && NavItem.Playlists in navItems
    val pinnedPlaylistIds = remember(settings[SettingKeys.LIBRARY_PINS]?.value) {
        LibraryPins.parse(settings[SettingKeys.LIBRARY_PINS]?.value)
            .filter { it.kind == PinKind.Playlist.id }
            .map { it.id }
    }
    var rawPlaylists by remember { mutableStateOf<List<Playlist>>(emptyList()) }
    LaunchedEffect(needsPlaylists, playlistsGen) {
        if (!needsPlaylists) {
            rawPlaylists = emptyList()
            return@LaunchedEffect
        }
        rawPlaylists = (client.query(Queries.playlists("")) as? QueryResult.Playlists)?.data.orEmpty()
    }
    val topPlaylists = remember(rawPlaylists, pinnedPlaylistIds, namer) {
        val byId = rawPlaylists.associateBy { it.id }
        val pinned = pinnedPlaylistIds.distinct().mapNotNull { byId[it] }
        val rest = rawPlaylists.filter { p -> pinned.none { it.id == p.id } }
        val recent = rest.filter { it.changed != null }.sortedByDescending { it.changed }.take(PLAYLIST_MENU_LIMIT)
        val byName = compareBy<Playlist>({ namer.name(it).lowercase() }, { it.id })
        val alpha = rest.filter { p -> recent.none { it.id == p.id } }.sortedWith(byName)
        (pinned + recent + alpha).take(PLAYLIST_MENU_LIMIT)
    }

    val deviceItems = if (enabled && NavItem.Devices in navItems) {
        rememberDeviceQuickMenuItems("navBar.devices.menu", limit = DEVICE_MENU_LIMIT, scanning = devicesMenuOpen)
    } else {
        emptyList()
    }
    val recentQueueItems = if (enabled && NavItem.RecentQueues in navItems) {
        rememberRecentQueueQuickMenuItems("navBar.recentQueues.menu", limit = SHELL_QUEUES_MENU_LIMIT)
    } else {
        emptyList()
    }

    return ShellQuickMenuData(
        resolvedPins = resolvedPins,
        recentSearches = recentSearches,
        playlists = topPlaylists,
        deviceItems = deviceItems,
        recentQueueItems = recentQueueItems,
    )
}

@Composable
internal fun navItemHasQuickMenu(
    item: NavItem,
    navItems: List<NavItem>,
    data: ShellQuickMenuData,
): Boolean {
    val client = LocalCoreClient.current
    val filters by client.filters.collectAsStateWithLifecycle()
    return when (item) {
        NavItem.Library -> data.resolvedPins.isNotEmpty()
        NavItem.Search -> data.recentSearches.isNotEmpty()
        NavItem.Home -> true
        NavItem.RecentQueues -> data.recentQueueItems.isNotEmpty()
        NavItem.Devices -> data.deviceItems.size > 1
        NavItem.Playlists -> data.playlists.isNotEmpty()
        NavItem.Filters -> filters.isNotEmpty()
        NavItem.Downloads -> true
        NavItem.Settings -> true
        NavItem.Albums -> data.resolvedPins.any { it.kind == PinKind.Album }
        NavItem.Artists -> data.resolvedPins.any { it.kind == PinKind.Artist }
        NavItem.Genres -> data.resolvedPins.any { it.kind == PinKind.Genre }
        NavItem.Songs -> data.resolvedPins.any { it.kind == PinKind.Track }
        is NavItem.Pinned -> true
        NavItem.Stats -> false
    }
}

@Composable
internal fun navItemQuickMenuLabel(item: NavItem): String = when (item) {
    NavItem.Library, NavItem.Albums, NavItem.Artists, NavItem.Genres, NavItem.Songs -> stringResource(R.string.nav_quick_pins)
    NavItem.Search -> stringResource(R.string.nav_quick_recent_searches)
    NavItem.Home -> stringResource(R.string.nav_quick_shortcuts)
    NavItem.RecentQueues -> stringResource(R.string.player_recent_queues)
    NavItem.Devices -> stringResource(R.string.player_quick_devices)
    NavItem.Playlists -> stringResource(R.string.nav_quick_playlists)
    NavItem.Filters -> stringResource(R.string.nav_quick_filters)
    NavItem.Downloads -> stringResource(R.string.nav_quick_downloads)
    NavItem.Settings -> stringResource(R.string.nav_quick_settings)
    is NavItem.Pinned -> stringResource(R.string.nav_quick_pin_actions)
    NavItem.Stats -> item.label()
}

@Composable
internal fun Modifier.navItemQuickMenuAnchor(
    state: HoldSwipeMenuState,
    item: NavItem,
    navItems: List<NavItem>,
    data: ShellQuickMenuData,
    enabled: Boolean,
): Modifier {
    return navItemQuickMenuAnchor(state, item, enabled && navItemHasQuickMenu(item, navItems, data), parentHandlesGesture = false)
}

@Composable
internal fun Modifier.navItemQuickMenuAnchor(
    state: HoldSwipeMenuState,
    item: NavItem,
    hasMenu: Boolean,
    parentHandlesGesture: Boolean,
): Modifier {
    val allowLongPress = !item.opensMenuOnTap()
    val menuId = ShellQuickMenu.Nav(item)
    val label = navItemQuickMenuLabel(item)
    return this
        .holdSwipeMenuAnchor(state, menuId, enabled = hasMenu, allowLongPress = allowLongPress, parentHandlesGesture = parentHandlesGesture)
        .semantics {
            if (hasMenu && allowLongPress) {
                onLongClick(label) { state.openForTap(menuId); true }
            }
        }
}

@Composable
internal fun shellQuickMenuSpec(
    menu: ShellQuickMenu,
    nav: NavHostController,
    navItems: List<NavItem>,
    data: ShellQuickMenuData,
    stash: List<StashItem>,
    onTapNav: (NavItem) -> Unit,
    onOpenAvailableOffline: () -> Unit,
    onStashPlayNext: (Int) -> Unit,
    onStashAddToPlaylist: () -> Unit,
): HoldSwipeMenuSpec? {
    val client = LocalCoreClient.current
    val serverId = rememberServerId().orEmpty()
    val container = MaterialTheme.colorScheme.surfaceContainerHigh
    val content = MaterialTheme.colorScheme.onSurface
    return when (menu) {
        is ShellQuickMenu.Stash -> {
            if (stash.isEmpty()) return null
            val refs = stash.map { it.track.ref }
            val stashTitle = stringResource(R.string.stash_title)
            val playLabel = stringResource(R.string.stash_quick_play)
            val playNextLabel = stringResource(R.string.stash_quick_play_next)
            val addPlaylistLabel = stringResource(R.string.stash_quick_add_to_playlist)
            val clearLabel = stringResource(R.string.stash_quick_clear)
            HoldSwipeMenuSpec(
                items = listOf(
                    HoldSwipeMenuItem(
                        key = "play",
                        label = playLabel,
                        icon = HocketIcons.Filled.PlayArrow,
                        contentDescription = playLabel,
                        testTag = "stash.chip.menu.play",
                        onSelect = { client.dispatch(Commands.playTracks(refs, 0, stashTitle, shuffle = false)) },
                    ),
                    HoldSwipeMenuItem(
                        key = "playNext",
                        label = playNextLabel,
                        icon = HocketIcons.AutoMirrored.Filled.PlaylistPlay,
                        contentDescription = playNextLabel,
                        testTag = "stash.chip.menu.playNext",
                        onSelect = {
                            client.dispatch(Commands.playNext(refs))
                            onStashPlayNext(refs.size)
                        },
                    ),
                    HoldSwipeMenuItem(
                        key = "addToPlaylist",
                        label = addPlaylistLabel,
                        icon = HocketIcons.AutoMirrored.Filled.PlaylistAdd,
                        trailingIcon = HocketIcons.Filled.ChevronRight,
                        contentDescription = addPlaylistLabel,
                        testTag = "stash.chip.menu.addToPlaylist",
                        onSelect = onStashAddToPlaylist,
                    ),
                    HoldSwipeMenuItem(
                        key = "clear",
                        label = clearLabel,
                        icon = HocketIcons.Filled.ClearAll,
                        contentDescription = clearLabel,
                        testTag = "stash.chip.menu.clear",
                        onSelect = { client.dispatch(Command.StashClear) },
                    ),
                ),
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                paneTitle = stringResource(R.string.nav_quick_stash),
                closeOnTap = true,
                minWidth = 212.dp,
                maxWidth = 264.dp,
                testTag = "stash.chip.menu",
            )
        }
        is ShellQuickMenu.Nav -> when (val item = menu.item) {
            NavItem.Library -> pinListMenuSpec(
                pins = data.resolvedPins.take(LIBRARY_PINS_MENU_LIMIT),
                nav = nav,
                serverId = serverId,
                container = container,
                content = content,
                testTagPrefix = "navBar.library.menu",
            )
            NavItem.Albums -> pinListMenuSpec(
                pins = data.resolvedPins.filter { it.kind == PinKind.Album }.take(LIBRARY_PINS_MENU_LIMIT),
                nav = nav,
                serverId = serverId,
                container = container,
                content = content,
                testTagPrefix = "navBar.albums.menu",
            )
            NavItem.Artists -> pinListMenuSpec(
                pins = data.resolvedPins.filter { it.kind == PinKind.Artist }.take(LIBRARY_PINS_MENU_LIMIT),
                nav = nav,
                serverId = serverId,
                container = container,
                content = content,
                testTagPrefix = "navBar.artists.menu",
            )
            NavItem.Genres -> pinListMenuSpec(
                pins = data.resolvedPins.filter { it.kind == PinKind.Genre }.take(LIBRARY_PINS_MENU_LIMIT),
                nav = nav,
                serverId = serverId,
                container = container,
                content = content,
                testTagPrefix = "navBar.genres.menu",
            )
            NavItem.Songs -> pinListMenuSpec(
                pins = data.resolvedPins.filter { it.kind == PinKind.Track }.take(LIBRARY_PINS_MENU_LIMIT),
                nav = nav,
                serverId = serverId,
                container = container,
                content = content,
                testTagPrefix = "navBar.songs.menu",
            )
            NavItem.Search -> {
                val recent = data.recentSearches.take(RECENT_SEARCHES_MENU_LIMIT)
                if (recent.isEmpty()) return null
                HoldSwipeMenuSpec(
                    items = recent.mapIndexed { idx, query ->
                        HoldSwipeMenuItem(
                            key = "recent.$idx.$query",
                            label = query,
                            icon = HocketIcons.Filled.History,
                            contentDescription = query,
                            testTag = "navBar.search.menu.$idx",
                            onSelect = { AppLinks.openSearch(query) },
                        )
                    },
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_recent_searches),
                    closeOnTap = true,
                    minWidth = 208.dp,
                    maxWidth = 276.dp,
                    testTag = "navBar.search.menu",
                )
            }
            NavItem.Home -> {
                val jumps = HOME_JUMP_CANDIDATES.filter { it !in navItems }.take(HOME_JUMPS_MENU_LIMIT)
                val history by client.undo.collectAsStateWithLifecycle()
                val undo = stringResource(R.string.action_undo)
                val redo = stringResource(R.string.action_redo)
                HoldSwipeMenuSpec(
                    items = listOf(
                        HoldSwipeMenuItem(
                            key = "undo",
                            label = undo,
                            icon = HocketIcons.AutoMirrored.Filled.Undo,
                            subtitle = history.undoLabel,
                            stateDescription = history.undoLabel,
                            enabled = history.canUndo,
                            keepOpen = true,
                            testTag = "navBar.home.menu.undo",
                            onSelect = { client.dispatch(Command.Undo) },
                        ),
                        HoldSwipeMenuItem(
                            key = "redo",
                            label = redo,
                            icon = HocketIcons.AutoMirrored.Filled.Redo,
                            subtitle = history.redoLabel,
                            stateDescription = history.redoLabel,
                            enabled = history.canRedo,
                            keepOpen = true,
                            testTag = "navBar.home.menu.redo",
                            onSelect = { client.dispatch(Command.Redo) },
                        ),
                    ) + jumps.map { place ->
                        val label = place.label()
                        HoldSwipeMenuItem(
                            key = place.id,
                            label = label,
                            icon = place.icon(selected = false),
                            contentDescription = label,
                            testTag = "navBar.home.menu.${place.id}",
                            onSelect = { onTapNav(place) },
                        )
                    },
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_shortcuts),
                    closeOnTap = true,
                    minWidth = 204.dp,
                    maxWidth = 264.dp,
                    testTag = "navBar.home.menu",
                )
            }
            NavItem.RecentQueues -> {
                if (data.recentQueueItems.isEmpty()) return null
                HoldSwipeMenuSpec(
                    items = data.recentQueueItems,
                    containerColor = MaterialTheme.colorScheme.secondaryContainer,
                    contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                    paneTitle = stringResource(R.string.player_recent_queues),
                    closeOnTap = true,
                    minWidth = 220.dp,
                    maxWidth = 280.dp,
                    testTag = "navBar.recentQueues.menu",
                )
            }
            NavItem.Devices -> {
                if (data.deviceItems.size <= 1) return null
                HoldSwipeMenuSpec(
                    items = data.deviceItems,
                    containerColor = MaterialTheme.colorScheme.secondaryContainer,
                    contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                    paneTitle = stringResource(R.string.player_quick_devices),
                    closeOnTap = true,
                    minWidth = 220.dp,
                    maxWidth = 280.dp,
                    testTag = "navBar.devices.menu",
                )
            }
            NavItem.Playlists -> {
                if (data.playlists.isEmpty()) return null
                val namer = rememberPlaylistNamer()
                HoldSwipeMenuSpec(
                    items = data.playlists.map { playlist ->
                        val displayName = namer.name(playlist)
                        val count = playlist.songCount.toInt()
                        val tracksLabel = pluralStringResource(R.plurals.menu_songs, count, count)
                        HoldSwipeMenuItem(
                            key = playlist.id,
                            label = displayName,
                            subtitle = tracksLabel,
                            leading = {
                                HoldSwipeMenuArt(
                                    coverArt = playlist.coverArt,
                                    fallbackIcon = HocketIcons.AutoMirrored.Filled.QueueMusic,
                                )
                            },
                            trailing = {
                                Icon(
                                    imageVector = HocketIcons.Filled.ChevronRight,
                                    contentDescription = null,
                                    tint = LocalContentColor.current.copy(alpha = 0.7f),
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            contentDescription = displayName,
                            testTag = "navBar.playlists.menu.${playlist.id}",
                            onSelect = { nav.navigate(Route.Playlist(playlist.id)) },
                        )
                    },
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_playlists),
                    closeOnTap = true,
                    minWidth = 224.dp,
                    maxWidth = 280.dp,
                    testTag = "navBar.playlists.menu",
                )
            }
            NavItem.Filters -> {
                val filters by client.filters.collectAsStateWithLifecycle()
                val shown = filters.take(FILTERS_MENU_LIMIT)
                if (shown.isEmpty()) return null
                HoldSwipeMenuSpec(
                    items = shown.map { filter ->
                        HoldSwipeMenuItem(
                            key = filter.id,
                            label = filter.name,
                            icon = HocketIcons.Filled.FilterAlt,
                            contentDescription = filter.name,
                            testTag = "navBar.filters.menu.${filter.id}",
                            onSelect = { nav.navigate(Route.FilterBuilder(filter.id)) },
                        )
                    },
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_filters),
                    closeOnTap = true,
                    minWidth = 204.dp,
                    maxWidth = 264.dp,
                    testTag = "navBar.filters.menu",
                )
            }
            NavItem.Downloads -> {
                val settings by client.settings.collectAsStateWithLifecycle()
                val offlineMode = settings[SettingKeys.NETWORK_OFFLINE_MODE]?.value?.trim() == "true"
                val offlineLabel = stringResource(R.string.settings_offline_mode)
                val availableLabel = stringResource(R.string.available_offline)
                HoldSwipeMenuSpec(
                    items = listOf(
                        HoldSwipeMenuItem(
                            key = "availableOffline",
                            label = availableLabel,
                            icon = HocketIcons.Filled.DownloadDone,
                            trailingIcon = HocketIcons.Filled.ChevronRight,
                            contentDescription = availableLabel,
                            testTag = "navBar.downloads.menu.availableOffline",
                            onSelect = onOpenAvailableOffline,
                        ),
                        HoldSwipeMenuItem(
                            key = "offlineMode",
                            label = offlineLabel,
                            icon = HocketIcons.Outlined.CloudOff,
                            active = offlineMode,
                            trailingIcon = if (offlineMode) HocketIcons.Filled.Check else null,
                            contentDescription = offlineLabel,
                            testTag = "navBar.downloads.menu.offlineMode",
                            onSelect = { client.dispatch(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, (!offlineMode).toString())) },
                        ),
                    ),
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_downloads),
                    closeOnTap = true,
                    minWidth = 216.dp,
                    maxWidth = 268.dp,
                    testTag = "navBar.downloads.menu",
                )
            }
            NavItem.Settings -> {
                val quickCategories = listOf(
                    Triple("appearance", stringResource(R.string.settings_section_appearance), HocketIcons.Filled.Palette to Route.SettingsAppearance),
                    Triple("controls", stringResource(R.string.settings_category_controls), HocketIcons.Filled.Tune to Route.SettingsControls),
                    Triple("playback", stringResource(R.string.settings_category_playback), HocketIcons.AutoMirrored.Filled.QueueMusic to Route.SettingsPlayback),
                    Triple("audio", stringResource(R.string.settings_section_audio), HocketIcons.Filled.Equalizer to Route.AudioSettings),
                    Triple("connect", stringResource(R.string.settings_category_connect), HocketIcons.Outlined.Devices to Route.ConnectSettings),
                )
                HoldSwipeMenuSpec(
                    items = quickCategories.map { (key, label, iconAndRoute) ->
                        HoldSwipeMenuItem(
                            key = key,
                            label = label,
                            icon = iconAndRoute.first,
                            trailingIcon = HocketIcons.Filled.ChevronRight,
                            contentDescription = label,
                            testTag = "navBar.settings.menu.$key",
                            onSelect = { nav.navigate(iconAndRoute.second) { launchSingleTop = true } },
                        )
                    },
                    containerColor = container,
                    contentColor = content,
                    paneTitle = stringResource(R.string.nav_quick_settings),
                    closeOnTap = true,
                    minWidth = 216.dp,
                    maxWidth = 268.dp,
                    testTag = "navBar.settings.menu",
                )
            }
            is NavItem.Pinned -> {
                val barPins = LocalBarPins.current
                val label = barPins?.get(item)?.title ?: item.target
                val resolved = ResolvedPin(
                    entry = PinEntry(item.kind.id, item.target, PinTap.Open.id),
                    kind = item.kind,
                    title = label,
                    coverArt = barPins?.get(item)?.coverArt,
                    target = null,
                )
                val openLabel = stringResource(R.string.library_pin_tap_open)
                val playLabel = stringResource(R.string.library_pin_tap_play)
                val shuffleLabel = stringResource(R.string.library_pin_tap_shuffle)
                HoldSwipeMenuSpec(
                    items = listOf(
                        HoldSwipeMenuItem(
                            key = "open",
                            label = openLabel,
                            icon = item.icon(selected = false),
                            trailingIcon = HocketIcons.Filled.ChevronRight,
                            contentDescription = "$openLabel $label",
                            testTag = "navBar.${item.id}.menu.open",
                            // Same as tapping the bar item: switch to its own tab rather than push its page here.
                            onSelect = { onTapNav(item) },
                        ),
                        HoldSwipeMenuItem(
                            key = "play",
                            label = playLabel,
                            icon = HocketIcons.Filled.PlayArrow,
                            contentDescription = "$playLabel $label",
                            testTag = "navBar.${item.id}.menu.play",
                            onSelect = { performPin(client, nav, serverId, resolved, tap = PinTap.Play) },
                        ),
                        HoldSwipeMenuItem(
                            key = "shuffle",
                            label = shuffleLabel,
                            icon = HocketIcons.Filled.Shuffle,
                            contentDescription = "$shuffleLabel $label",
                            testTag = "navBar.${item.id}.menu.shuffle",
                            onSelect = { performPin(client, nav, serverId, resolved, tap = PinTap.Shuffle) },
                        ),
                    ),
                    containerColor = container,
                    contentColor = content,
                    paneTitle = label,
                    closeOnTap = true,
                    minWidth = 200.dp,
                    maxWidth = 256.dp,
                    testTag = "navBar.${item.id}.menu",
                )
            }
            NavItem.Stats -> null
        }
    }
}

@Composable
private fun pinListMenuSpec(
    pins: List<ResolvedPin>,
    nav: NavHostController,
    serverId: String,
    container: androidx.compose.ui.graphics.Color,
    content: androidx.compose.ui.graphics.Color,
    testTagPrefix: String,
): HoldSwipeMenuSpec? {
    if (pins.isEmpty()) return null
    val client = LocalCoreClient.current
    return HoldSwipeMenuSpec(
        items = pins.map { pin ->
            val tap = if (pin.kind == PinKind.Track) PinTap.Play else pin.entry.pinTap
            val tapIcon = pinTapIcon(tap)
            HoldSwipeMenuItem(
                key = "${pin.entry.kind}:${pin.entry.id}",
                label = pin.title,
                subtitle = pinTapSubtitle(tap),
                leading = {
                    HoldSwipeMenuArt(
                        coverArt = pin.coverArt,
                        fallbackIcon = pinKindFallbackIcon(pin.kind),
                        circle = pin.kind == PinKind.Artist,
                    )
                },
                trailing = {
                    Icon(
                        imageVector = tapIcon,
                        contentDescription = null,
                        tint = LocalContentColor.current.copy(alpha = 0.78f),
                        modifier = Modifier.size(18.dp),
                    )
                },
                contentDescription = pin.title,
                testTag = "$testTagPrefix.${pin.entry.kind}.${pin.entry.id}",
                onSelect = { performPin(client, nav, serverId, pin) },
            )
        },
        containerColor = container,
        contentColor = content,
        paneTitle = stringResource(R.string.nav_quick_pins),
        closeOnTap = true,
        minWidth = 224.dp,
        maxWidth = 284.dp,
        testTag = testTagPrefix,
    )
}

private fun pinKindFallbackIcon(kind: PinKind): ImageVector = when (kind) {
    PinKind.Album -> HocketIcons.Filled.Album
    PinKind.Artist -> HocketIcons.Filled.Person
    PinKind.Playlist -> HocketIcons.AutoMirrored.Filled.QueueMusic
    PinKind.Track -> HocketIcons.Filled.MusicNote
    PinKind.Genre -> HocketIcons.Filled.Category
    PinKind.Filter -> HocketIcons.Filled.FilterAlt
}

private fun pinTapIcon(tap: PinTap): ImageVector = when (tap) {
    PinTap.Play -> HocketIcons.Filled.PlayArrow
    PinTap.Shuffle -> HocketIcons.Filled.Shuffle
    PinTap.Open -> HocketIcons.Filled.ChevronRight
}

@Composable
private fun pinTapSubtitle(tap: PinTap): String = when (tap) {
    PinTap.Play -> stringResource(R.string.library_pin_tap_play)
    PinTap.Shuffle -> stringResource(R.string.library_pin_tap_shuffle)
    PinTap.Open -> stringResource(R.string.library_pin_tap_open)
}
