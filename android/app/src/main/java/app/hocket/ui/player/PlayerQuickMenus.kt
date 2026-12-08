package app.hocket.ui.player

import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.MenuScreen
import app.hocket.core.api.OfflineState
import app.hocket.core.api.Playlist
import app.hocket.core.api.QueryResult
import app.hocket.core.api.RepeatMode
import app.hocket.core.api.TrackSummary
import app.hocket.core.ref
import app.hocket.playback.AudioOutputs
import app.hocket.playback.CastDevices
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.CoreMenu
import app.hocket.ui.components.HoldSwipeMenuArt
import app.hocket.ui.components.HoldSwipeMenuItem
import app.hocket.ui.components.HoldSwipeMenuSpec
import app.hocket.ui.components.MenuEntry
import app.hocket.ui.components.MenuKind
import app.hocket.ui.components.MenuPage
import app.hocket.ui.components.PickerEdits
import app.hocket.share.ShareActions
import app.hocket.ui.components.SongMenuExtra
import app.hocket.ui.components.actionIcon
import app.hocket.ui.components.addablePlaylists
import app.hocket.ui.components.itemMenu
import app.hocket.ui.components.sheetLayout
import app.hocket.ui.components.songSubject
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.queue.recentOtherQueues
import app.hocket.ui.rememberPlaylistNamer
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinKind
import kotlinx.coroutines.flow.collectLatest

internal enum class PlayerQuickMenu {
    PlaybackOptions,
    RecentQueues,
    Devices,
    SongActions,
    AddToPlaylist,
}

internal const val RECENT_QUEUE_MENU_LIMIT = 3
internal const val DEVICE_MENU_LIMIT = 5
private const val SONG_ACTIONS_MENU_LIMIT = 6
internal const val PLAYLIST_MENU_LIMIT = 5

/**
 * Recent other saved queues as [HoldSwipeMenuItem]s; shared between the full player's queue split
 * button and the bottom bar's Recent Queues tab.
 */
@Composable
internal fun rememberRecentQueueQuickMenuItems(
    testTagPrefix: String,
    limit: Int = RECENT_QUEUE_MENU_LIMIT,
): List<HoldSwipeMenuItem> {
    val client = LocalCoreClient.current
    val queue by client.queue.collectAsStateWithLifecycle()
    val saved by client.savedQueues.collectAsStateWithLifecycle()
    val recent = recentOtherQueues(saved, queue.savedQueueId, limit = limit)
    return recent.map { sq ->
        val count = sq.trackCount.toInt()
        val tracksLabel = pluralStringResource(R.plurals.saved_tracks, count, count)
        HoldSwipeMenuItem(
            key = sq.id,
            label = sq.label,
            icon = HocketIcons.AutoMirrored.Outlined.QueueMusic,
            subtitle = tracksLabel,
            trailingIcon = if (sq.pinned) HocketIcons.Filled.PushPin else null,
            contentDescription = "${sq.label}, $tracksLabel",
            testTag = "$testTagPrefix.${sq.id}",
            onSelect = { client.dispatch(Commands.restoreSavedQueue(sq.id)) },
        )
    }
}

/**
 * Local audio outputs, online Hocket devices, and Cast receivers as [HoldSwipeMenuItem]s; shared
 * between the full player's device switcher and the bottom bar's Devices tab.
 */
@Composable
internal fun rememberDeviceQuickMenuItems(
    testTagPrefix: String,
    limit: Int = DEVICE_MENU_LIMIT,
    /** True while this menu is open: actively scans for Cast receivers, as the device sheet does. */
    scanning: Boolean = false,
): List<HoldSwipeMenuItem> {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    DisposableEffect(context) { AudioOutputs.start(context); onDispose { } }
    if (scanning) DisposableEffect(Unit) {
        CastDevices.scan(true)
        onDispose { CastDevices.scan(false) }
    }
    val devices by client.devices.collectAsStateWithLifecycle()
    val transport by client.transport.collectAsStateWithLifecycle()
    val outputs by AudioOutputs.outputs.collectAsStateWithLifecycle()
    val cast by CastDevices.state.collectAsStateWithLifecycle()

    val self = devices.firstOrNull { it.isSelf }
    val castingTo = cast.active
    val elsewhere = self != null && !self.playing && devices.any { it.playing && !it.isSelf }
    val heardHere = self != null && self.playing && castingTo == null
    val playingWord = stringResource(R.string.handoff_playing)
    val speakerLabel = stringResource(R.string.handoff_device_speaker)

    val pickLocal: (Int?) -> Unit = { id ->
        if (castingTo != null || cast.connecting != null) CastDevices.stop()
        if (elsewhere && self != null) client.dispatch(Commands.handoffTo(self.id))
        AudioOutputs.select(id)
    }

    val all = ArrayList<HoldSwipeMenuItem>()
    if (self != null) {
        if (outputs.outputs.isEmpty()) {
            all += HoldSwipeMenuItem(
                key = "output.default",
                label = speakerLabel,
                icon = HocketIcons.Outlined.PhoneAndroid,
                active = heardHere,
                subtitle = if (heardHere) playingWord else null,
                trailingIcon = if (heardHere) HocketIcons.Filled.Equalizer else null,
                contentDescription = speakerLabel,
                stateDescription = if (heardHere) playingWord else null,
                testTag = "$testTagPrefix.output.default",
                onSelect = { pickLocal(null) },
            )
        } else {
            for (o in outputs.outputs) {
                val on = heardHere && o.id == outputs.current?.id
                val name = outputName(o)
                val detail = outputDetail(o)
                all += HoldSwipeMenuItem(
                    key = "output.${o.id}",
                    label = name,
                    icon = outputIcon(o),
                    active = on,
                    subtitle = if (on) playingWord else detail,
                    trailingIcon = if (on) HocketIcons.Filled.Equalizer else null,
                    contentDescription = name,
                    stateDescription = if (on) playingWord else null,
                    testTag = "$testTagPrefix.output.${o.id}",
                    onSelect = { pickLocal(o.id) },
                )
            }
        }
    }

    for (d in devices) {
        if (d.isSelf) continue
        val renderer = transport.renderer?.takeIf { d.playing && transport.lease.owner == d.id }
        val state = when {
            renderer != null -> stringResource(R.string.handoff_playing_on, renderer)
            d.playing -> playingWord
            else -> null
        }
        all += HoldSwipeMenuItem(
            key = "device.${d.id}",
            label = d.name,
            icon = deviceRowIcon(d.platform),
            active = d.playing,
            subtitle = state,
            trailingIcon = if (d.playing) HocketIcons.Filled.Equalizer else null,
            contentDescription = d.name,
            stateDescription = state,
            testTag = "$testTagPrefix.device.${d.id}",
            onSelect = { client.dispatch(Commands.handoffTo(d.id)) },
        )
    }

    if (cast.available && self != null) {
        for (d in cast.devices) {
            val on = castingTo?.id == d.id && self.playing
            all += HoldSwipeMenuItem(
                key = "cast.${d.id}",
                label = d.name,
                icon = castIcon(d.kind, filled = false),
                active = on,
                subtitle = if (on) playingWord else d.description,
                trailingIcon = if (on) HocketIcons.Filled.Equalizer else null,
                contentDescription = d.name,
                stateDescription = if (on) playingWord else null,
                testTag = "$testTagPrefix.cast.${d.id}",
                onSelect = {
                    if (on) {
                        CastDevices.stop()
                    } else {
                        val pull = if (elsewhere) ({ client.dispatch(Commands.handoffTo(self.id)) }) else null
                        CastDevices.select(d.id, pull)
                    }
                },
            )
        }
    }

    if (all.size <= limit) return all
    // Keep the currently active device/output visible even when more than `limit` exist.
    val activeIdx = all.indexOfFirst { it.active }
    return if (activeIdx in 0 until limit || activeIdx < 0) {
        all.take(limit)
    } else {
        all.take(limit - 1) + all[activeIdx]
    }
}

private const val PENDING_EDIT_TIMEOUT_MS = 4_000L

/** Preloaded top addable playlists and membership for [track] so swipe-up opens on frame 1. */
internal data class QuickAddPlaylistsState(
    val playlists: List<Playlist>,
    val membership: Map<String, List<Int>>,
    val toggle: (Playlist) -> Unit,
)

@Composable
internal fun rememberQuickAddPlaylists(
    track: TrackSummary?,
    enabled: Boolean,
    limit: Int = PLAYLIST_MENU_LIMIT,
): QuickAddPlaylistsState {
    val client = LocalCoreClient.current
    val settings by client.settings.collectAsStateWithLifecycle()
    val libraryGen = app.hocket.ui.screens.library.rememberSettledGeneration(tables = setOf("playlists"))
    val namer = rememberPlaylistNamer()
    val pinnedIds = remember(settings[SettingKeys.LIBRARY_PINS]?.value) {
        LibraryPins.parse(settings[SettingKeys.LIBRARY_PINS]?.value)
            .filter { it.kind == PinKind.Playlist.id }
            .map { it.id }
    }

    var allAddable by remember { mutableStateOf<List<Playlist>>(emptyList()) }
    // Keyed on the track so a skip never shows (or acts on) the previous song's membership.
    val trackKey = track?.let { "${it.serverId}/${it.id}" }
    var membership by remember(trackKey) { mutableStateOf<Map<String, List<Int>>>(emptyMap()) }
    // Membership is exact (real indices) only once loaded for this track and no edit is in flight:
    // removing by index while an add/remove is still applying could remove a different song.
    var loaded by remember(trackKey) { mutableStateOf(false) }
    var pending by remember(trackKey) { mutableStateOf<Set<String>>(emptySet()) }
    var pendingGen by remember(trackKey) { mutableIntStateOf(-1) }
    var refreshTick by remember { mutableIntStateOf(0) }
    // An edit the core refuses (or drops) never bumps the generation: give up waiting after a
    // while and reload, so the row shows the real state and can be toggled again.
    LaunchedEffect(trackKey, pending.isNotEmpty(), pendingGen) {
        if (pending.isEmpty()) return@LaunchedEffect
        kotlinx.coroutines.delay(PENDING_EDIT_TIMEOUT_MS)
        pending = emptySet()
        refreshTick++
    }

    // The core bumps libraryGeneration once a playlist edit has applied (PlaylistChanged), which
    // re-runs this with the edit visible.
    LaunchedEffect(enabled, trackKey, libraryGen, refreshTick) {
        if (!enabled || track == null) {
            allAddable = emptyList()
            return@LaunchedEffect
        }
        val raw = (client.query(Queries.playlists("")) as? QueryResult.Playlists)?.data.orEmpty()
        // A playlist only takes its own account's songs (the core refuses others with a toast).
        val source = track.ref.source.ifEmpty { track.serverId }
        val addable = addablePlaylists(raw).filter { it.serverId == source }
        val mem = (client.query(Queries.playlistMembership("", listOf(track.ref))) as? QueryResult.Membership)?.data.orEmpty()
        val edits = PickerEdits.of(listOf(track.id), mem)
        val fresh = edits.current.mapValues { (_, byTrack) -> byTrack[track.id].orEmpty() }.filterValues { it.isNotEmpty() }
        allAddable = addable
        if (libraryGen != pendingGen) pending = emptySet()
        // Edits still applying keep their optimistic state rather than flicker back.
        membership = fresh.filterKeys { it !in pending } + membership.filterKeys { it in pending }
        loaded = true
    }

    // Flat top list: pinned first, then most recently changed, then alphabetical (never hidden in folders).
    val ordered = remember(allAddable, pinnedIds, namer, limit) {
        val byId = allAddable.associateBy { it.id }
        val pinned = pinnedIds.distinct().mapNotNull { byId[it] }
        val rest = allAddable.filter { p -> pinned.none { it.id == p.id } }
        val recent = rest.filter { it.changed != null }.sortedByDescending { it.changed }.take(limit)
        val byName = compareBy<Playlist>({ namer.name(it).lowercase() }, { it.id })
        val alpha = rest.filter { p -> recent.none { it.id == p.id } }.sortedWith(byName)
        (pinned + recent + alpha).take(limit)
    }

    val toggle: (Playlist) -> Unit = { playlist ->
        if (track != null && loaded && playlist.id !in pending) {
            val indices = membership[playlist.id].orEmpty()
            if (indices.isNotEmpty()) {
                membership = membership - playlist.id
                client.dispatch(Commands.playlistRemove(playlist.id, indices.sortedDescending()))
            } else {
                // Optimistic placeholder so the row shows as added; it isn't a real index, so the
                // playlist stays pending (not removable) until a refresh returns exact indices.
                membership = membership + (playlist.id to listOf(-1))
                client.dispatch(Commands.playlistAdd(playlist.id, listOf(track.ref)))
            }
            pending = pending + playlist.id
            pendingGen = libraryGen
        }
    }

    return QuickAddPlaylistsState(ordered, membership, toggle)
}

/** Preloaded `MenuScreen.NowPlaying` layout for the current song so `player.more` swipes open immediately. */
@Composable
internal fun rememberQuickSongMenu(
    track: TrackSummary?,
    extras: List<SongMenuExtra>,
    enabled: Boolean,
): CoreMenu? {
    val client = LocalCoreClient.current
    var menu by remember { mutableStateOf<CoreMenu?>(null) }
    var revision by remember { mutableIntStateOf(0) }
    val extrasKey = remember(extras) { extras.map { "${it.item}:${it.underMore}:${it.label}" } }

    LaunchedEffect(enabled) {
        if (!enabled) return@LaunchedEffect
        client.actionsChanged.collectLatest { revision++ }
    }

    LaunchedEffect(enabled, track?.id, track?.serverId, track?.loved, extrasKey, revision) {
        if (!enabled || track == null) {
            menu = null
            return@LaunchedEffect
        }
        menu = client.itemMenu(
            target = Commands.tracks(listOf(track.ref)),
            kind = MenuKind.Song,
            screen = MenuScreen.NowPlaying,
            hasInfo = true,
            extras = extras,
        )
    }

    return menu
}

/** Builds the [HoldSwipeMenuItem] list for the player's `⋯` quick menu (always-shown items only). */
@Composable
internal fun buildPlayerSongActionItems(
    track: TrackSummary?,
    coreMenu: CoreMenu?,
    extras: List<SongMenuExtra>,
    onAddTo: () -> Unit,
    onInfo: () -> Unit,
    onOpenAlbum: (String) -> Unit,
    onOpenArtist: (String) -> Unit,
    onOpenSongMenuPage: (MenuPage) -> Unit,
): List<HoldSwipeMenuItem> {
    if (track == null || coreMenu == null) return emptyList()
    val client = LocalCoreClient.current
    val context = LocalContext.current
    val pins by client.pins.collectAsStateWithLifecycle()
    val target = remember(track.id, track.serverId) { Commands.tracks(listOf(track.ref)) }
    val dot = stringResource(R.string.dot_separator)
    val unknown = stringResource(R.string.unknown_artist)
    val subject = remember(track, pins, dot, unknown) { songSubject(track, null, pins, dot, unknown) }
    val artistChoices = subject.artistChoices
    // SongMenuExtra compares by reference and the player rebuilds its extras each recomposition:
    // key on their content so the layout only recomputes when a row actually changes.
    val extrasContent = extras.map { listOf(it.item, it.label, it.supporting, it.highlighted, it.underMore, it.page) }
    val layout = remember(coreMenu, extrasContent, track.albumId != null, artistChoices.isNotEmpty()) {
        sheetLayout(
            menu = coreMenu,
            extras = extras,
            canGoToAlbum = track.albumId != null,
            canGoToArtist = artistChoices.isNotEmpty(),
        )
    }
    val downloaded = subject.downloaded
    val items = ArrayList<HoldSwipeMenuItem>()

    layout.love?.let { toggle ->
        val action = if (track.loved) toggle.unlove ?: toggle.love else toggle.love ?: toggle.unlove
        if (action != null && action.enabled) {
            val label = stringResource(if (track.loved) R.string.action_unlove else R.string.action_love)
            items += HoldSwipeMenuItem(
                key = "love",
                label = label,
                icon = if (track.loved) HocketIcons.Filled.Favorite else HocketIcons.Filled.FavoriteBorder,
                active = track.loved,
                trailingIcon = if (track.loved) HocketIcons.Filled.Check else null,
                contentDescription = label,
                testTag = "player.more.menu.love",
                onSelect = { client.dispatch(Commands.runAction(action.id, target)) },
            )
        }
    }

    for (entry in layout.primary) {
        if (items.size >= SONG_ACTIONS_MENU_LIMIT) break
        when (entry) {
            is MenuEntry.Action -> {
                val a = entry.action
                if (!a.enabled) continue
                val label = when (a.id) {
                    ActionIds.ADD_TO_PLAYLIST -> stringResource(R.string.action_add_to_playlist)
                    ActionIds.STASH -> stringResource(R.string.action_stash)
                    ActionIds.REMOVE_FROM_QUEUE -> stringResource(R.string.action_remove_from_queue)
                    else -> a.label
                }
                val icon = if (a.id == ActionIds.ADD_TO_PLAYLIST) HocketIcons.AutoMirrored.Filled.PlaylistAdd else actionIcon(a.icon)
                items += HoldSwipeMenuItem(
                    key = a.id,
                    label = label,
                    icon = icon,
                    trailingIcon = if (a.id == ActionIds.ADD_TO_PLAYLIST) HocketIcons.Filled.ChevronRight else null,
                    contentDescription = label,
                    testTag = "player.more.menu.${a.id}",
                    onSelect = {
                        if (a.id == ActionIds.ADD_TO_PLAYLIST) onAddTo()
                        else if (a.id !in ActionIds.UI_HANDLED) client.dispatch(Commands.runAction(a.id, target))
                    },
                )
            }
            is MenuEntry.Download -> {
                val action = if (downloaded) entry.remove else entry.download
                if (action == null || !action.enabled) continue
                val label = stringResource(if (downloaded) R.string.menu_downloaded else R.string.action_download)
                items += HoldSwipeMenuItem(
                    key = "download",
                    label = label,
                    icon = if (downloaded) HocketIcons.Filled.DownloadDone else HocketIcons.Filled.Download,
                    active = downloaded,
                    trailingIcon = if (downloaded) HocketIcons.Filled.Check else null,
                    contentDescription = label,
                    testTag = "player.more.menu.download",
                    onSelect = { client.dispatch(Commands.runAction(action.id, target)) },
                )
            }
            is MenuEntry.LibraryPin -> {
                val pinned = entry.unpin?.enabled == true
                val action = if (pinned) entry.unpin else entry.pin
                if (action == null || !action.enabled) continue
                val label = stringResource(if (pinned) R.string.menu_pinned else R.string.library_pin_add)
                items += HoldSwipeMenuItem(
                    key = "pin",
                    label = label,
                    icon = HocketIcons.Filled.PushPin,
                    active = pinned,
                    trailingIcon = if (pinned) HocketIcons.Filled.Check else null,
                    contentDescription = label,
                    testTag = "player.more.menu.pin",
                    onSelect = { client.dispatch(Commands.runAction(action.id, target)) },
                )
            }
            is MenuEntry.GoTo -> {
                if (!entry.action.enabled) continue
                val album = entry.action.id == ActionIds.GO_TO_ALBUM
                val label = stringResource(if (album) R.string.action_go_to_album else R.string.action_go_to_artist)
                val subtitle = if (album) track.album else {
                    if (artistChoices.size > 1) artistChoices.joinToString(", ") { it.second } else track.artist
                }
                items += HoldSwipeMenuItem(
                    key = entry.action.id,
                    label = label,
                    icon = if (album) HocketIcons.Filled.Album else HocketIcons.Filled.Person,
                    subtitle = subtitle?.takeIf { it.isNotBlank() },
                    trailingIcon = if (!album && artistChoices.size > 1) HocketIcons.Filled.ChevronRight else null,
                    contentDescription = label,
                    testTag = "player.more.menu.${entry.action.id}",
                    onSelect = {
                        if (album) {
                            track.albumId?.let(onOpenAlbum)
                        } else if (artistChoices.size > 1) {
                            onOpenSongMenuPage(MenuPage.Artists)
                        } else {
                            artistChoices.firstOrNull()?.first?.let(onOpenArtist)
                        }
                    },
                )
            }
            MenuEntry.Info -> {
                val label = stringResource(R.string.menu_song_info)
                items += HoldSwipeMenuItem(
                    key = "info",
                    label = label,
                    icon = HocketIcons.Filled.Info,
                    contentDescription = label,
                    testTag = "player.more.menu.info",
                    onSelect = onInfo,
                )
            }
            MenuEntry.Share -> {
                val label = stringResource(R.string.action_share)
                items += HoldSwipeMenuItem(
                    key = "share",
                    label = label,
                    icon = HocketIcons.Filled.Share,
                    trailingIcon = HocketIcons.Filled.ChevronRight,
                    contentDescription = label,
                    testTag = "player.more.menu.share",
                    onSelect = { onOpenSongMenuPage(MenuPage.Share) },
                )
            }
            MenuEntry.Genius -> {
                val label = stringResource(R.string.menu_open_genius)
                items += HoldSwipeMenuItem(
                    key = "genius",
                    label = label,
                    icon = HocketIcons.Filled.Lyrics,
                    contentDescription = label,
                    testTag = "player.more.menu.genius",
                    onSelect = { ShareActions.openGenius(context, subject) },
                )
            }
            is MenuEntry.Extra -> {
                val e = entry.extra
                items += HoldSwipeMenuItem(
                    key = e.testTag ?: e.item ?: e.label,
                    label = e.label,
                    icon = e.icon,
                    active = e.highlighted,
                    subtitle = e.supporting,
                    trailingIcon = if (e.page != null) HocketIcons.Filled.ChevronRight else null,
                    contentDescription = e.label,
                    testTag = "player.more.menu.${e.item ?: e.testTag ?: e.label}",
                    onSelect = {
                        if (e.page != null) onOpenSongMenuPage(e.page) else e.onClick?.invoke()
                    },
                )
            }
        }
    }

    return items
}

@Composable
internal fun playerQuickMenuSpec(
    menu: PlayerQuickMenu,
    queueShown: Boolean,
    deviceItems: List<HoldSwipeMenuItem>,
    deviceElsewhere: Boolean,
    songActionItems: List<HoldSwipeMenuItem>,
    addPlaylists: QuickAddPlaylistsState,
): HoldSwipeMenuSpec? {
    val client = LocalCoreClient.current
    val queue by client.queue.collectAsStateWithLifecycle()
    return when (menu) {
        PlayerQuickMenu.PlaybackOptions -> {
            val shuffleLabel = stringResource(R.string.action_shuffle)
            val shuffleState = stringResource(if (queue.shuffle) R.string.player_shuffle_on else R.string.player_shuffle_off)
            val repeatDesc = stringResource(R.string.action_label_repeat)
            val repeatLabel = stringResource(
                when (queue.repeat) {
                    RepeatMode.Off -> R.string.action_label_repeat
                    RepeatMode.All -> R.string.player_repeat_all
                    RepeatMode.One -> R.string.player_repeat_one
                },
            )
            val repeatState = stringResource(
                when (queue.repeat) {
                    RepeatMode.Off -> R.string.player_repeat_off
                    RepeatMode.All -> R.string.player_repeat_all
                    RepeatMode.One -> R.string.player_repeat_one
                },
            )
            val nextRepeat = when (queue.repeat) {
                RepeatMode.Off -> RepeatMode.All
                RepeatMode.All -> RepeatMode.One
                RepeatMode.One -> RepeatMode.Off
            }
            HoldSwipeMenuSpec(
                items = listOf(
                    HoldSwipeMenuItem(
                        key = "shuffle",
                        label = shuffleLabel,
                        icon = HocketIcons.Filled.Shuffle,
                        active = queue.shuffle,
                        trailingIcon = if (queue.shuffle) HocketIcons.Filled.Check else null,
                        contentDescription = shuffleLabel,
                        stateDescription = shuffleState,
                        testTag = "player.playPause.menu.shuffle",
                        onSelect = { client.dispatch(Commands.setShuffle(!queue.shuffle)) },
                    ),
                    HoldSwipeMenuItem(
                        key = "repeat",
                        label = repeatLabel,
                        icon = if (queue.repeat == RepeatMode.One) HocketIcons.Filled.RepeatOne else HocketIcons.Filled.Repeat,
                        active = queue.repeat != RepeatMode.Off,
                        trailingIcon = if (queue.repeat != RepeatMode.Off) HocketIcons.Filled.Check else null,
                        contentDescription = repeatDesc,
                        stateDescription = repeatState,
                        testTag = "player.playPause.menu.repeat",
                        onSelect = { client.dispatch(Commands.setRepeat(nextRepeat)) },
                    ),
                ),
                containerColor = MaterialTheme.colorScheme.primary,
                contentColor = MaterialTheme.colorScheme.onPrimary,
                paneTitle = stringResource(R.string.player_playback_options),
                closeOnTap = false,
                minWidth = 196.dp,
                maxWidth = 236.dp,
                testTag = "player.playPause.menu",
            )
        }
        PlayerQuickMenu.RecentQueues -> {
            val items = rememberRecentQueueQuickMenuItems("player.queue.menu")
            if (items.isEmpty()) return null
            val container = if (queueShown) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.secondaryContainer
            val content = if (queueShown) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSecondaryContainer
            HoldSwipeMenuSpec(
                items = items,
                containerColor = container,
                contentColor = content,
                paneTitle = stringResource(R.string.player_recent_queues),
                closeOnTap = true,
                minWidth = 220.dp,
                maxWidth = 280.dp,
                testTag = "player.queue.menu",
            )
        }
        PlayerQuickMenu.Devices -> {
            if (deviceItems.size <= 1) return null
            val container = if (deviceElsewhere) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.secondaryContainer
            val content = if (deviceElsewhere) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSecondaryContainer
            HoldSwipeMenuSpec(
                items = deviceItems,
                containerColor = container,
                contentColor = content,
                paneTitle = stringResource(R.string.player_quick_devices),
                closeOnTap = true,
                minWidth = 220.dp,
                maxWidth = 280.dp,
                testTag = "player.connect.menu",
            )
        }
        PlayerQuickMenu.SongActions -> {
            if (songActionItems.isEmpty()) return null
            HoldSwipeMenuSpec(
                items = songActionItems,
                containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = MaterialTheme.colorScheme.onSurface,
                paneTitle = stringResource(R.string.player_quick_actions),
                closeOnTap = true,
                minWidth = 216.dp,
                maxWidth = 280.dp,
                testTag = "player.more.menu",
            )
        }
        PlayerQuickMenu.AddToPlaylist -> {
            if (addPlaylists.playlists.isEmpty()) return null
            val namer = rememberPlaylistNamer()
            val inState = stringResource(R.string.player_quick_playlist_in)
            val notInState = stringResource(R.string.player_quick_playlist_not_in)
            val items = addPlaylists.playlists.map { playlist ->
                val inPlaylist = addPlaylists.membership[playlist.id]?.isNotEmpty() == true
                val displayName = namer.name(playlist)
                val count = playlist.songCount.toInt()
                val tracksLabel = pluralStringResource(R.plurals.menu_songs, count, count)
                HoldSwipeMenuItem(
                    key = playlist.id,
                    label = displayName,
                    active = inPlaylist,
                    subtitle = tracksLabel,
                    leading = {
                        HoldSwipeMenuArt(
                            coverArt = playlist.coverArt,
                            fallbackIcon = HocketIcons.AutoMirrored.Filled.QueueMusic,
                        )
                    },
                    trailing = {
                        Icon(
                            imageVector = if (inPlaylist) HocketIcons.Filled.Check else HocketIcons.Filled.Add,
                            contentDescription = null,
                            tint = if (inPlaylist) LocalContentColor.current else LocalContentColor.current.copy(alpha = 0.6f),
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    contentDescription = displayName,
                    stateDescription = if (inPlaylist) inState else notInState,
                    testTag = "player.addToPlaylist.menu.${playlist.id}",
                    onSelect = { addPlaylists.toggle(playlist) },
                )
            }
            HoldSwipeMenuSpec(
                items = items,
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                paneTitle = stringResource(R.string.player_quick_playlists),
                closeOnTap = true,
                minWidth = 228.dp,
                maxWidth = 284.dp,
                testTag = "player.addToPlaylist.menu",
            )
        }
    }
}
