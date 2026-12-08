package app.hocket.ui.components

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.combinedClickable
import app.hocket.ui.theme.pressScale
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.material3.ripple
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.platform.testTag
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.core.ActionIds
import app.hocket.core.ref
import app.hocket.core.ArtworkSizes
import app.hocket.core.Commands
import app.hocket.core.SwipeOptions
import app.hocket.core.api.ActionTarget
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.LocalDetailNavigator
import app.hocket.ui.rememberPlaylistNamer
import app.hocket.ui.nav.ArtworkShare
import app.hocket.ui.nav.rememberArtworkShareSource
import app.hocket.core.api.Album
import app.hocket.core.api.Artist
import app.hocket.core.api.Genre
import app.hocket.core.api.NetworkKind
import app.hocket.core.api.OfflineState
import app.hocket.core.api.Playlist
import app.hocket.core.api.TrackSummary
import app.hocket.ui.icons.HocketIcons

/**
 * Long-press enters selection mode; tap toggles while selection is active (design: lists).
 *
 * Accessibility: the row is one item. [label] is its whole description (children's text is merged
 * but the description wins, so nothing is read twice; icons inside rows carry no description of
 * their own, their meaning is in [label] or [state]). [state] is read after the label ("playing");
 * [actions] are the row menu as custom actions, so a screen-reader user never needs the long-press,
 * the swipe or the drag handle. The click has a label ("Play", "Select", "Deselect").
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SelectableRow(
    selected: Boolean,
    selectionActive: Boolean,
    onClick: () -> Unit,
    onToggleSelect: () -> Unit,
    label: String,
    modifier: Modifier = Modifier,
    state: String? = null,
    actions: List<CustomAccessibilityAction> = emptyList(),
    clickLabel: String? = null,
    /** Shared with a child that draws the press ripple itself (grid cells ripple on the artwork only). */
    interactionSource: MutableInteractionSource? = null,
    /** False when a child draws the press indication from [interactionSource]. */
    rowIndication: Boolean = true,
    /** A segment of a group ([segmentedShape]) instead of a flat row on the screen. */
    shape: androidx.compose.ui.graphics.Shape = androidx.compose.ui.graphics.RectangleShape,
    /** The row's colour when not selected (the screen's surface for a flat row). */
    color: Color = MaterialTheme.colorScheme.surface,
    /** What a long press does when it isn't selecting (a folder's menu); null: Select / Deselect. */
    longClickLabel: String? = null,
    content: @Composable () -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    val dragSelectHost = LocalDragSelectHost.current
    val targetColor = if (selected) MaterialTheme.colorScheme.secondaryContainer else color
    // Avoid allocating an animateColorAsState animation per list row when selection mode is inactive.
    val container = if (selectionActive || selected) {
        animateColorAsState(targetColor, label = "rowSelected").value
    } else {
        targetColor
    }
    val selectLabel = stringResource(R.string.a11y_select)
    val deselectLabel = stringResource(R.string.a11y_deselect)
    val openLabel = clickLabel ?: stringResource(R.string.a11y_open)
    val resolvedLongClickLabel = longClickLabel ?: if (selected) deselectLabel else selectLabel
    Surface(
        color = container,
        shape = shape,
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .combinedClickable(
                interactionSource = interactionSource,
                indication = if (rowIndication) ripple() else null,
                onClick = {
                    if (selectionActive) {
                        haptics.performHapticFeedback(if (selected) HapticFeedbackType.ToggleOff else HapticFeedbackType.ToggleOn)
                        onToggleSelect()
                    } else onClick()
                },
                onClickLabel = if (!selectionActive) openLabel else if (selected) deselectLabel else selectLabel,
                onLongClick = if (dragSelectHost == null) ({ haptics.performHapticFeedback(HapticFeedbackType.LongPress); onToggleSelect() }) else null,
                onLongClickLabel = if (dragSelectHost == null) resolvedLongClickLabel else null,
            )
            .semantics(mergeDescendants = true) {
                contentDescription = label
                if (selectionActive) this.selected = selected
                if (state != null) stateDescription = state
                if (dragSelectHost != null) {
                    onLongClick(resolvedLongClickLabel) {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onToggleSelect()
                        true
                    }
                }
                if (actions.isNotEmpty()) customActions = actions
            },
    ) { content() }
}

/** The spoken description of a track row: "Tally, twenty one pilots, 3:32, loved". */
@Composable
fun trackLabel(track: TrackSummary): String {
    val artist = track.artist ?: stringResource(R.string.unknown_artist)
    return listOfNotNull(
        stringResource(R.string.row_track_a11y, track.title, artist, formatClock(track.durationMs)),
        if (track.loved) stringResource(R.string.row_state_loved) else null,
    ).joinToString(", ")
}

/**
 * The spoken offline state of a row ("downloaded" / "cached, available offline"), read as part of
 * the row's state after its label; null when the item needs the network (a partial cache entry
 * counts as not cached).
 */
@Composable
fun offlineStateText(state: OfflineState): String? = when (state) {
    OfflineState.Downloaded -> stringResource(R.string.row_state_downloaded)
    OfflineState.Cached -> stringResource(R.string.row_state_cached)
    else -> null
}

/**
 * Whether an item in [state] plays without the network: anything but [OfflineState.None]. A
 * download still in progress counts, since the core reports a fully cached song whose download is
 * pending as downloading and plays it offline all the same.
 */
fun playsOffline(state: OfflineState): Boolean = state != OfflineState.None

/**
 * Hoisted shell-level row environment so every [TrackRow] in a list does not register its own
 * `network` + `settings` Flow collectors. Null outside [app.hocket.ui.nav.AppRoot] (tests fall
 * back to direct collection).
 */
@androidx.compose.runtime.Immutable
data class RowEnv(
    val offline: Boolean,
    val queueSectionOn: Boolean,
    val queueSwipe: Pair<String, String>,
    val listSwipe: Pair<String, String>,
    val stashSwipe: Pair<String, String>,
)

val LocalRowEnv = androidx.compose.runtime.compositionLocalOf<RowEnv?> { null }

/**
 * Offline as the core reports it (no network, or offline mode): rows that need the network are
 * dimmed then, and say so instead of playing.
 */
@Composable
fun effectivelyOffline(): Boolean = LocalRowEnv.current?.offline
    ?: (LocalCoreClient.current.network.collectAsStateWithLifecycle().value?.kind == NetworkKind.Offline)

/**
 * Whether a tap that plays [state] is refused here: offline, the song needs the network, and the
 * tap would play on this device. While another device plays (this one is a remote control) the
 * core forwards the tap over the LAN to a device that may well have it, so nothing is refused;
 * with the owner unknown (nobody playing, devices not loaded yet) the tap plays here.
 */
@Composable
fun unavailableOffline(state: OfflineState): Boolean {
    if (!effectivelyOffline() || playsOffline(state)) return false
    val client = LocalCoreClient.current
    val owner = client.transport.collectAsStateWithLifecycle().value.lease.owner
    val self = client.devices.collectAsStateWithLifecycle().value.firstOrNull { it.isSelf }?.id.orEmpty()
    return !(owner != null && self.isNotEmpty() && owner != self)
}

/**
 * The row menu as accessibility actions: play next, add to queue (with the Queue section setting
 * on, as the registry offers it), play later, go to album / artist (when a
 * [LocalDetailNavigator] is present), download or remove the download, rate (a dialog), and the full
 * menu. [target] is what the row menu acts on (queue rows pass their queue item).
 */
@Composable
fun trackRowActions(track: TrackSummary, target: ActionTarget, onRate: () -> Unit, onMore: (() -> Unit)?, extra: List<CustomAccessibilityAction> = emptyList()): List<CustomAccessibilityAction> {
    val client = LocalCoreClient.current
    val nav = LocalDetailNavigator.current
    val playNext = stringResource(R.string.action_play_next)
    val addToQueue = stringResource(R.string.a11y_add_to_queue)
    val playLater = stringResource(R.string.queue_play_later)
    val section = queueSectionOn()
    val goAlbum = stringResource(R.string.action_go_to_album)
    val goArtist = stringResource(R.string.action_go_to_artist)
    val download = stringResource(R.string.action_download)
    val removeDownload = stringResource(R.string.action_remove_download)
    val rate = stringResource(R.string.action_rate)
    val more = stringResource(R.string.action_more)
    return remember(track, target, nav, onMore, extra, playNext, section) {
        buildList {
            add(CustomAccessibilityAction(playNext) { client.dispatch(Commands.runAction(ActionIds.PLAY_NEXT, target)); true })
            if (section) add(CustomAccessibilityAction(addToQueue) { client.dispatch(Commands.runAction(ActionIds.ADD_TO_QUEUE, target)); true })
            add(CustomAccessibilityAction(playLater) { client.dispatch(Commands.runAction(ActionIds.PLAY_LATER, target)); true })
            addAll(extra)
            if (nav != null) {
                track.albumId?.let { id -> add(CustomAccessibilityAction(goAlbum) { nav.openAlbum(id); true }) }
                track.artistId?.let { id -> add(CustomAccessibilityAction(goArtist) { nav.openArtist(id); true }) }
            }
            if (track.offline == OfflineState.Downloaded) add(CustomAccessibilityAction(removeDownload) { client.dispatch(Commands.runAction(ActionIds.UNPIN, target)); true })
            else add(CustomAccessibilityAction(download) { client.dispatch(Commands.runAction(ActionIds.DOWNLOAD, target)); true })
            add(CustomAccessibilityAction(rate) { onRate(); true })
            if (onMore != null) add(CustomAccessibilityAction(more) { onMore(); true })
        }
    }
}

@Composable
fun TrackRow(
    track: TrackSummary,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    trailing: (@Composable () -> Unit)? = null,
    onMore: (() -> Unit)? = null,
    selected: Boolean = false,
    selectionActive: Boolean = false,
    onToggleSelect: () -> Unit = {},
    nowPlaying: Boolean = false,
    showArtwork: Boolean = true,
    leading: (@Composable () -> Unit)? = null,
    /** What the row's accessibility actions act on (default: this track). */
    actionTarget: ActionTarget? = null,
    /** Row-specific accessibility actions (the queue's move and remove), added to the row menu's. */
    extraActions: List<CustomAccessibilityAction> = emptyList(),
    /** Whose swipe settings the row follows; rows with a menu swipe like song lists, read-only rows not at all. */
    swipe: SwipeSurface? = if (onMore != null) SwipeSurface.List else null,
    /** Swipes still act while [selectionActive]: rows that are always picking (the stash). */
    swipeWhileSelecting: Boolean = false,
    /** This row's place in a segmented group (index to count); null for a flat row. */
    segment: Pair<Int, Int>? = null,
    /** The trailing time; off where the subtitle already carries it. */
    showDuration: Boolean = true,
    /** Under the title instead of the artist (an album's name and length on an artist's top songs). */
    subtitle: String? = null,
    /** False for a one-line row (an album's tracks, whose artist is the page's). */
    showSubtitle: Boolean = true,
    /** The playing bars before the title; off where [leading] marks the playing row itself. */
    nowPlayingMark: Boolean = true,
    /** A rank drawn over the artwork (an artist's top songs). */
    rank: Int? = null,
    /**
     * The tap plays the song, so offline a song that needs the network is dimmed and its tap refused
     * ([unavailableOffline]). False for rows whose tap does something else (opens the album, nothing).
     */
    offlineGate: Boolean = true,
) {
    val artist = track.artist ?: stringResource(R.string.unknown_artist)
    val label = trackLabel(track)
    var rating by remember { mutableStateOf(false) }
    var playlistPicker by remember { mutableStateOf(false) }
    val target = actionTarget ?: Commands.tracks(listOf(track.ref))
    // Offline, a song that isn't downloaded or cached can't play here: dimmed, and a tap says why
    // rather than starting a queue that skips it. Only for rows whose tap plays ([offlineGate]).
    val unavailable = offlineGate && unavailableOffline(track.offline)
    val snackbar = LocalAppSnackbar.current
    val unavailableText = stringResource(R.string.row_unavailable_offline)
    val click: () -> Unit = if (unavailable) ({ snackbar?.showOnce(unavailableText) }) else onClick
    // Rows with a menu offer it as actions; read-only rows (stats, filter previews) offer none.
    val actions = if (onMore != null) trackRowActions(track, target, onRate = { rating = true }, onMore = onMore, extra = extraActions) else extraActions
    val (startId, endId) = if (swipe != null) swipeActionIds(swipe) else SwipeOptions.NONE to SwipeOptions.NONE
    val shape = segment?.let { (i, n) -> segmentedShape(i, n) } ?: androidx.compose.ui.graphics.RectangleShape
    // The playing row of a group is lifted to the secondary container, as the boards show it.
    val color = when { segment == null -> MaterialTheme.colorScheme.surface; nowPlaying -> MaterialTheme.colorScheme.secondaryContainer; else -> segmentColor() }
    // The row (and the caller's modifier) stays the one merged accessibility item; only its content
    // slides under the swipe.
    SelectableRow(
        selected, selectionActive, click, onToggleSelect, label,
        modifier = modifier,
        // "playing, downloaded": the row's state, merged with its label into one item.
        state = listOfNotNull(
            if (nowPlaying) stringResource(R.string.row_state_playing) else null,
            offlineStateText(track.offline),
            if (unavailable) stringResource(R.string.row_state_unavailable_offline) else null,
        ).joinToString(", ").ifEmpty { null },
        actions = actions,
        clickLabel = stringResource(R.string.action_play),
        shape = shape,
        color = color,
    ) {
        SwipeActionBox(
            startToEnd = trackSwipeAction(startId, track, target, onAddToPlaylist = { playlistPicker = true }),
            endToStart = trackSwipeAction(endId, track, target, onAddToPlaylist = { playlistPicker = true }),
            // Not while selecting: rows toggle then, and a stray swipe must not act on one of them.
            enabled = swipe != null && (!selectionActive || swipeWhileSelecting),
            // The sliding content carries the row's own colour and shape, so the action's background
            // never shows through it.
            swipeSurface = color,
            swipeShape = shape,
        ) {
            Row(Modifier.alpha(if (unavailable) 0.45f else 1f).heightIn(min = if (showSubtitle) 64.dp else 56.dp).padding(start = if (segment == null) 16.dp else 8.dp, end = if (segment == null) 16.dp else 4.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                leading?.invoke()
                if (showArtwork) {
                    Box(Modifier.size(48.dp)) {
                        Artwork(track.coverArt, ArtworkSizes.THUMB, null, Modifier.size(48.dp), RoundedCornerShape(if (segment != null) 12.dp else ListArtCorner))
                        if (rank != null && !selected) Text(rank.toString(), style = MaterialTheme.typography.titleMedium.copy(shadow = androidx.compose.ui.graphics.Shadow(Color.Black.copy(alpha = 0.45f), blurRadius = 6f)),
                            fontWeight = FontWeight.Bold, color = Color.White, modifier = Modifier.align(Alignment.Center))
                        if (selected) Box(Modifier.size(48.dp).clip(RoundedCornerShape(ListArtCorner)), contentAlignment = Alignment.Center) {
                            Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primary) { Icon(HocketIcons.Filled.Check, null, Modifier.padding(4.dp), tint = MaterialTheme.colorScheme.onPrimary) }
                        }
                    }
                    Spacer(Modifier.width(14.dp))
                }
                Column(Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        if (nowPlaying && nowPlayingMark) {
                            Icon(HocketIcons.Filled.GraphicEq, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                        }
                        Text(track.title, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            fontWeight = if (nowPlaying && segment != null) FontWeight.SemiBold else null,
                            color = if (nowPlaying) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
                    }
                    if (showSubtitle) Row(verticalAlignment = Alignment.CenterVertically) {
                        OfflineBadge(track.offline, describe = false)
                        Text(subtitle ?: artist, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                // A gap so a long, ellipsised title never runs straight into the badge or duration.
                Spacer(Modifier.width(12.dp))
                if (!showSubtitle) OfflineBadge(track.offline, describe = false)
                if (track.loved) {
                    Icon(HocketIcons.Filled.Favorite, null, tint = if (segment != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.tertiary, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(8.dp))
                }
                if (showDuration) Text(formatClock(track.durationMs), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                trailing?.invoke()
                if (onMore != null) {
                    IconButton(onClick = onMore, modifier = Modifier.dragSelectIgnored()) { Icon(HocketIcons.Filled.MoreVert, stringResource(R.string.action_more_for, track.title)) }
                }
            }
        }
    }
    if (playlistPicker) PlaylistPicker(target = target, onDismiss = { playlistPicker = false })
    if (rating) {
        val client = LocalCoreClient.current
        RatingDialog(current = track.rating.toInt(), onRate = { stars -> client.dispatch(Commands.runAction(ActionIds.rate(stars), target)); rating = false }, onDismiss = { rating = false })
    }
}

/**
 * Downloaded / cached marker: a filled "download for offline" disc for a pinned download, an
 * outlined bolt for a complete stream-cache entry (plays offline until evicted); nothing for a
 * partial entry or an uncached item. [describe] false inside rows, whose state already says it.
 */
@Composable
fun OfflineBadge(state: OfflineState, describe: Boolean = true) {
    val (icon, text, tint) = when (state) {
        OfflineState.Downloaded -> Triple(HocketIcons.Filled.DownloadForOffline, R.string.badge_downloaded, MaterialTheme.colorScheme.primary)
        OfflineState.Cached -> Triple(HocketIcons.Outlined.OfflineBolt, R.string.badge_cached, MaterialTheme.colorScheme.onSurfaceVariant)
        else -> return
    }
    Icon(icon, if (describe) stringResource(text) else null, tint = tint, modifier = Modifier.size(16.dp).testTag("offlineBadge.${state.string}"))
    Spacer(Modifier.width(4.dp))
}

@Composable
fun AlbumCard(
    album: Album,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    selectionActive: Boolean = false,
    onToggleSelect: () -> Unit = {},
    /** 1 in a carousel row, where cells needn't line up with a row below. */
    titleLines: Int = 2,
    /** Shown first in its list as a pin: a small pin on the cover marks it. */
    pinned: Boolean = false,
) {
    val artist = album.artist ?: stringResource(R.string.unknown_artist)
    val label = stringResource(R.string.row_album_a11y, album.name, artist)
    val interaction = remember { MutableInteractionSource() }
    val share = rememberArtworkShareSource(ArtworkShare.album(album.id), album.coverArt)
    SelectableRow(selected, selectionActive, { share.prepare(); onClick() }, onToggleSelect, label, modifier, interactionSource = interaction, rowIndication = false) {
        Column(Modifier.padding(6.dp)) {
            Box {
                // The press ripple is drawn on the cover only (Navic): the text below stays calm.
                Box(Modifier.fillMaxWidth().aspectRatio(1f).then(share.modifier)) {
                    Artwork(
                        album.coverArt, ArtworkSizes.GRID, null,
                        Modifier.pressScale(interaction).fillMaxSize().clip(RoundedCornerShape(GridArtCorner)).indication(interaction, ripple()),
                        RoundedCornerShape(GridArtCorner),
                    )
                }
                if (selected) Box(Modifier.padding(8.dp)) {
                    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primary) { Icon(HocketIcons.Filled.Check, null, Modifier.padding(4.dp), tint = MaterialTheme.colorScheme.onPrimary) }
                }
                if (pinned) CoverPinnedMark(Modifier.align(Alignment.TopEnd).padding(8.dp))
            }
            Spacer(Modifier.height(8.dp))
            GridCellText(album.name, artist, titleLines)
        }
    }
}

/**
 * The two text lines under a grid or carousel cell: a title of up to two lines and a one-line
 * subtitle. The cell is always as tall as a two-line title, so cells in a row and their loading
 * skeletons line up, but the subtitle sits right under a one-line title and the spare line goes
 * below it, so an artist never drifts down toward the next row's cover.
 */
@Composable
fun GridCellText(title: String, subtitle: String, titleLines: Int = 2) {
    androidx.compose.ui.layout.Layout(content = {
        Text(title, style = GridTitleStyle, maxLines = titleLines, overflow = TextOverflow.Ellipsis)
        Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        // Never placed: only measured for the height a full-height title takes.
        Text("", style = GridTitleStyle, minLines = titleLines, maxLines = titleLines)
    }) { measurables, constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0, maxHeight = androidx.compose.ui.unit.Constraints.Infinity)
        val titleP = measurables[0].measure(loose)
        val subtitleP = measurables[1].measure(loose)
        val reserved = measurables[2].measure(loose)
        val width = maxOf(titleP.width, subtitleP.width).coerceIn(constraints.minWidth, constraints.maxWidth)
        layout(width, maxOf(reserved.height, titleP.height) + subtitleP.height) {
            titleP.placeRelative(0, 0)
            subtitleP.placeRelative(0, titleP.height)
        }
    }
}

internal val GridTitleStyle: androidx.compose.ui.text.TextStyle
    @Composable get() = MaterialTheme.typography.titleSmallEmphasized

/**
 * An artist in a grid: the round artist image, the name under it on one line and the album count
 * under that, centred. Selection works as on [AlbumCard] (long-press selects, the ripple stays on
 * the image).
 */
@Composable
fun ArtistCard(
    artist: Artist,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    selectionActive: Boolean = false,
    onToggleSelect: () -> Unit = {},
    /** Shown first in its list as a pin: a small pin on the image marks it. */
    pinned: Boolean = false,
) {
    val label = stringResource(R.string.row_artist_a11y, artist.name, artist.albumCount.toInt())
    val interaction = remember { MutableInteractionSource() }
    val share = rememberArtworkShareSource(ArtworkShare.artist(artist.id), artist.coverArt)
    SelectableRow(selected, selectionActive, { share.prepare(); onClick() }, onToggleSelect, label, modifier, interactionSource = interaction, rowIndication = false) {
        Column(Modifier.padding(6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Box {
                Artwork(artist.coverArt, ArtworkSizes.GRID, null, Modifier.fillMaxWidth().aspectRatio(1f).then(share.modifier).pressScale(interaction).clip(CircleShape).indication(interaction, ripple()), CircleShape)
                if (selected) Box(Modifier.padding(8.dp)) {
                    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primary) { Icon(HocketIcons.Filled.Check, null, Modifier.padding(4.dp), tint = MaterialTheme.colorScheme.onPrimary) }
                }
                if (pinned) CoverPinnedMark(Modifier.align(Alignment.TopEnd).padding(8.dp))
            }
            Spacer(Modifier.height(8.dp))
            Text(artist.name, style = GridTitleStyle, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
            Text(pluralStringResource(R.plurals.library_count_albums, artist.albumCount.toInt(), artist.albumCount.toInt()), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
        }
    }
}

@Composable
fun ArtistRow(artist: Artist, onClick: () -> Unit, modifier: Modifier = Modifier, selected: Boolean = false, selectionActive: Boolean = false, onToggleSelect: () -> Unit = {}, segment: Pair<Int, Int>? = null) {
    val label = stringResource(R.string.row_artist_a11y, artist.name, artist.albumCount.toInt())
    val share = rememberArtworkShareSource(ArtworkShare.artist(artist.id), artist.coverArt)
    SelectableRow(selected, selectionActive, { share.prepare(); onClick() }, onToggleSelect, label, modifier,
        shape = segment?.let { (i, n) -> segmentedShape(i, n) } ?: androidx.compose.ui.graphics.RectangleShape, color = if (segment != null) segmentColor() else MaterialTheme.colorScheme.surface) {
        Row(Modifier.heightIn(min = 64.dp).padding(start = if (segment != null) 8.dp else 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Artwork(artist.coverArt, ArtworkSizes.THUMB, null, Modifier.size(48.dp).then(share.modifier), CircleShape)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(artist.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(pluralStringResource(R.plurals.library_count_albums, artist.albumCount.toInt(), artist.albumCount.toInt()), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (selected) Icon(HocketIcons.Filled.Check, null, tint = MaterialTheme.colorScheme.primary)
            else if (segment != null) Icon(HocketIcons.Filled.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/**
 * A playlist under its shown name ([PlaylistNamer]). [showFolder]: a flat list mixing folders (search,
 * a filtered picker, the pins atop the Playlists list), so the folder it is in leads the second line
 * ("Rock › 90s · 12 songs"). A smart playlist's second line starts with its icon; [pinned] adds a pin
 * before that.
 */
@Composable
fun PlaylistRow(playlist: Playlist, onClick: () -> Unit, modifier: Modifier = Modifier, selected: Boolean = false, selectionActive: Boolean = false, onToggleSelect: () -> Unit = {}, segment: Pair<Int, Int>? = null, showFolder: Boolean = false, pinned: Boolean = false) {
    val namer = rememberPlaylistNamer()
    val name = namer.name(playlist)
    val folder = if (showFolder) namer.folderLabel(playlist) else null
    val label = listOfNotNull(
        stringResource(R.string.row_playlist_a11y, name, playlist.songCount.toInt()),
        folder?.let { stringResource(R.string.row_playlist_in_folder_a11y, it) },
    ).joinToString(", ")
    val share = rememberArtworkShareSource(ArtworkShare.playlist(playlist.id), playlist.coverArt)
    SelectableRow(selected, selectionActive, { share.prepare(); onClick() }, onToggleSelect, label, modifier, state = offlineStateText(playlist.offline),
        shape = segment?.let { (i, n) -> segmentedShape(i, n) } ?: androidx.compose.ui.graphics.RectangleShape, color = if (segment != null) segmentColor() else MaterialTheme.colorScheme.surface) {
        Row(Modifier.heightIn(min = 64.dp).padding(start = if (segment != null) 8.dp else 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Artwork(playlist.coverArt, ArtworkSizes.THUMB, null, Modifier.size(48.dp).then(share.modifier), RoundedCornerShape(ListArtCorner))
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (pinned) PinnedMark(Modifier.padding(end = 4.dp))
                    OfflineBadge(playlist.offline, describe = false)
                    // Read after the row's label: "…, Smart playlist".
                    if (playlist.isSmart) Icon(HocketIcons.Filled.AutoAwesome, stringResource(R.string.row_smart_playlist_a11y), Modifier.padding(end = 4.dp).size(16.dp).testTag("playlist.smart"),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    val songs = pluralStringResource(R.plurals.library_count_songs, playlist.songCount.toInt(), playlist.songCount.toInt())
                    Text(folder?.let { it + stringResource(R.string.dot_separator) + songs } ?: songs, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (selected) Icon(HocketIcons.Filled.Check, null, tint = MaterialTheme.colorScheme.primary)
            else if (segment != null) Icon(HocketIcons.Filled.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** A pinned card's mark, on its cover's corner: the pin on a small disc, read as "pinned". */
@Composable
private fun CoverPinnedMark(modifier: Modifier = Modifier) {
    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.surfaceContainerHighest, modifier = modifier) {
        PinnedMark(Modifier.padding(5.dp))
    }
}

/** The small pin that marks a pinned item shown first in its list; read as "pinned". */
@Composable
fun PinnedMark(modifier: Modifier = Modifier) {
    Icon(HocketIcons.Filled.PushPin, stringResource(R.string.row_pinned_a11y), modifier.size(14.dp).testTag("row.pinned"), tint = MaterialTheme.colorScheme.primary)
}

/**
 * A playlist folder ([app.hocket.core.PlaylistFolder]): its name and how many playlists are in it, all
 * the way down. [onMenu]: a long press opens the folder's menu ([PlaylistFolderMenu]).
 */
@Composable
fun PlaylistFolderRow(name: String, count: Int, onClick: () -> Unit, modifier: Modifier = Modifier, segment: Pair<Int, Int>? = null, onMenu: (() -> Unit)? = null) {
    val playlists = pluralStringResource(R.plurals.library_count_playlists, count, count)
    SelectableRow(false, false, onClick, onMenu ?: {}, stringResource(R.string.row_playlist_folder_a11y, name, playlists), modifier,
        shape = segment?.let { (i, n) -> segmentedShape(i, n) } ?: androidx.compose.ui.graphics.RectangleShape, color = if (segment != null) segmentColor() else MaterialTheme.colorScheme.surface,
        longClickLabel = onMenu?.let { stringResource(R.string.playlist_folder_menu_a11y) }) {
        Row(Modifier.heightIn(min = 64.dp).padding(start = if (segment != null) 8.dp else 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(48.dp).clip(RoundedCornerShape(ListArtCorner)).background(MaterialTheme.colorScheme.secondaryContainer), contentAlignment = Alignment.Center) {
                Icon(HocketIcons.Filled.Folder, null, tint = MaterialTheme.colorScheme.onSecondaryContainer)
            }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(playlists, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Icon(HocketIcons.Filled.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
fun GenreRow(genre: Genre, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val label = stringResource(R.string.row_genre_a11y, genre.name, genre.songCount.toInt())
    SelectableRow(false, false, onClick, {}, label, modifier) {
        Row(Modifier.heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(genre.name, style = MaterialTheme.typography.bodyLarge)
                Text(pluralStringResource(R.plurals.library_count_songs, genre.songCount.toInt(), genre.songCount.toInt()), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
fun Badge(text: String, modifier: Modifier = Modifier, container: androidx.compose.ui.graphics.Color = MaterialTheme.colorScheme.secondaryContainer) {
    Surface(shape = RoundedCornerShape(6.dp), color = container, modifier = modifier) {
        Text(text, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp))
    }
}

@Composable
fun SectionHeader(title: String, modifier: Modifier = Modifier, action: (@Composable () -> Unit)? = null) {
    Row(modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f).semantics { heading() })
        action?.invoke()
    }
}

/** The Queue section setting (`queue.section`, on by default): "Add to queue" and the "Next in queue" group are offered. */
@Composable
fun queueSectionOn(): Boolean = LocalRowEnv.current?.queueSectionOn
    ?: (app.hocket.ui.screens.settings.setting(app.hocket.core.SettingKeys.QUEUE_SECTION).bool ?: true)
