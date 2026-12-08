package app.hocket.ui.screens.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.ButtonGroupDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.ToggleButton
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.font.FontWeight
import app.hocket.ui.components.formatClock
import app.hocket.ui.components.skeleton
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.LargeFlexibleTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import app.hocket.core.api.Command
import app.hocket.core.api.EventLibraryChangedInner
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.ui.unit.Dp
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavHostController
import app.hocket.R
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import app.hocket.ui.icons.HocketIcons
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import androidx.compose.runtime.snapshotFlow
import app.hocket.core.api.NetworkKind
import app.hocket.ui.nav.BottomContentInset
import app.hocket.core.ArtworkSizes
import app.hocket.core.ref
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.Queries
import app.hocket.core.api.Album
import app.hocket.core.api.MenuScreen
import app.hocket.core.api.Artist
import app.hocket.core.api.ReleaseKind
import app.hocket.core.byReleaseKind
import app.hocket.core.api.Page
import app.hocket.core.api.Playlist
import app.hocket.core.api.QueryResult
import app.hocket.core.api.Track
import app.hocket.core.client.SelectionKind
import app.hocket.core.toSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.rememberPlaylistNamer
import app.hocket.ui.rememberCachedState
import app.hocket.ui.components.ActionSheet
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.Badge
import app.hocket.ui.components.EmptyState
import app.hocket.ui.components.DragSelectCallbacks
import app.hocket.ui.components.DragSelectHost
import app.hocket.ui.components.FastScrollbar
import app.hocket.ui.components.LocalDragSelectHost
import app.hocket.ui.components.dragSelectIgnored
import app.hocket.ui.components.lazyListDragSelect
import app.hocket.ui.components.rememberCoreSelectionDrag
import app.hocket.ui.components.ContentMaxWidth
import app.hocket.ui.components.adaptiveColumns
import app.hocket.ui.components.contentMaxWidth
import app.hocket.ui.components.maxWidthListPadding
import app.hocket.ui.components.RatingStars
import app.hocket.ui.components.SectionHeader
import app.hocket.ui.components.SelectionDrawer
import app.hocket.ui.components.TrackRow
import app.hocket.ui.components.ShimmerHost
import app.hocket.ui.components.SkeletonLine
import app.hocket.ui.components.TrackRowSkeleton
import app.hocket.ui.components.skeleton
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.semantics.clearAndSetSemantics
import app.hocket.ui.components.formatDurationWords
import app.hocket.ui.nav.ArtworkShare
import app.hocket.ui.nav.flyingCoverArt
import app.hocket.ui.nav.Route
import app.hocket.ui.nav.sharedArtworkDestination
import app.hocket.ui.screens.home.AlbumStrip
import app.hocket.ui.screens.library.DetailTarget
import sh.calvin.reorderable.ReorderableItem
import sh.calvin.reorderable.rememberReorderableLazyListState

/**
 * The right-hand pane of the two-pane library. Keyed on the target, so picking another item starts
 * its page afresh (scroll, sheets) as a push would.
 */
@Composable
fun DetailPane(nav: NavHostController, target: DetailTarget?, modifier: Modifier = Modifier) {
    Box(modifier.testTag("library.pane")) {
        androidx.compose.runtime.key(target) {
            when (target) {
                is DetailTarget.Album -> AlbumDetailScreen(nav, target.id, embedded = true)
                is DetailTarget.Artist -> ArtistDetailScreen(nav, target.id, embedded = true)
                is DetailTarget.Playlist -> PlaylistDetailScreen(nav, target.id, embedded = true)
                is DetailTarget.Genre -> GenreDetailScreen(nav, target.name, embedded = true)
                null -> Box(Modifier.fillMaxSize().testTag("library.pane.empty"), contentAlignment = Alignment.Center) {
                    Text(stringResource(R.string.library_pane_empty), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

/** In a pane beside the library list, a detail page's toolbar is for its songs only; the list's own covers the rest. */
private fun paneSelectionKinds(embedded: Boolean): Set<SelectionKind>? = if (embedded) setOf(SelectionKind.Tracks) else null

/**
 * A detail page: the header ([DetailHero], in the mode the artwork allows) as the list's first item
 * under a floating bar (back, the page's [barActions]) that fills in with the name once the header
 * has scrolled away, then [content]. While [loading] (the page's first answer has not arrived) the
 * header is a banner with the title as a skeleton and the rows are skeletons of the same size, so
 * opening a page never shows a blank screen.
 */
@Composable
private fun DetailScaffold(
    nav: NavHostController, embedded: Boolean, title: String?, coverArt: String?, roundArtwork: Boolean = false,
    /** False for a page whose artwork is never edge to edge (a playlist's, a genre's first album). */
    immersive: Boolean = true,
    loading: Boolean = false,
    shareKey: String? = null,
    listState: androidx.compose.foundation.lazy.LazyListState = rememberLazyListState(),
    barActions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit = {},
    eyebrow: (@Composable () -> Unit)? = null,
    below: @Composable androidx.compose.foundation.layout.ColumnScope.() -> Unit = {},
    heroActions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit = {},
    /** A card joined under Play and Shuffle (an album's notes). */
    heroFooter: (@Composable () -> Unit)? = null,
    overlay: @Composable androidx.compose.foundation.layout.BoxScope.() -> Unit = { SelectionDrawer(Modifier.matchParentSize(), kinds = paneSelectionKinds(embedded)) },
    /** An album's song preview: pulling the page down from its top brings the cover out ([AlbumPreviewOverlay], in [overlay]). */
    preview: AlbumPreviewState? = null,
    /** Press-and-hold drag-to-select for track lists inside this scaffold. */
    dragSelect: DragSelectCallbacks? = null,
    /** Measured height of any bottom overlay (e.g. [SelectionDrawer] peek) for drag-select edge clamping. */
    bottomOverlayInset: Dp = 0.dp,
    content: androidx.compose.foundation.lazy.LazyListScope.() -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val look = rememberDetailLook(coverArt, roundArtwork || !immersive, maxWidth)
        val previewLabel = stringResource(R.string.album_preview_open)
        // The bar fills in as the title passes under it (or once the header has gone).
        var titleBottom by remember { androidx.compose.runtime.mutableFloatStateOf(Float.MAX_VALUE) }
        val barBottom = with(LocalDensity.current) { (androidx.compose.foundation.layout.WindowInsets.statusBars.asPaddingValues().calculateTopPadding() + 64.dp).toPx() }
        val collapsed by remember(barBottom) { androidx.compose.runtime.derivedStateOf { listState.firstVisibleItemIndex > 0 || titleBottom < barBottom } }
        // Over a cover the bar's icons (and the status bar's) are white on a shade: the cover's
        // own at the top, then the bar's once that has scrolled away.
        val pastShadePx = with(LocalDensity.current) { 32.dp.toPx() }
        val pastShade by remember(pastShadePx) { androidx.compose.runtime.derivedStateOf { listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > pastShadePx } }
        val scrolled by remember { androidx.compose.runtime.derivedStateOf { listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > 0 } }
        val overArt = if (look.immersive && !collapsed) false else null
        // The whole page in the artwork's colours, and the bar floating over it too, with the status
        // bar's icons over the cover, then over the filled-in bar (on a phone: a wide layout's pane
        // shares the status bar with the list beside it).
        // The preview is dark (the player's blurred cover), whatever the header had under the status bar.
        val previewUp by remember(preview) { androidx.compose.runtime.derivedStateOf { preview != null && (preview.open || preview.progress > 0.5f) } }
        if (!embedded) app.hocket.ui.nav.PageColors(look.scheme, statusLight = if (previewUp) false else overArt ?: !look.dark)
        MaterialTheme(colorScheme = look.scheme) {
            androidx.compose.runtime.CompositionLocalProvider(app.hocket.ui.theme.LocalDarkTheme provides look.dark, androidx.compose.material3.LocalContentColor provides look.scheme.onBackground) {
                val dragHost = remember { DragSelectHost() }
                val barBottomDp = with(LocalDensity.current) { barBottom.toDp() }
                val effectiveBottomInset = maxOf(BottomContentInset, bottomOverlayInset)
                Box(Modifier.fillMaxSize().background(look.scheme.background)) {
                    ShimmerHost {
                        androidx.compose.runtime.CompositionLocalProvider(LocalDragSelectHost provides (if (dragSelect != null) dragHost else null)) {
                            LazyColumn(
                                state = listState,
                                contentPadding = PaddingValues(bottom = BottomContentInset),
                                modifier = Modifier.fillMaxSize()
                                    .then(if (dragSelect != null) Modifier.lazyListDragSelect(listState, dragHost, dragSelect, topEdgeInset = barBottomDp, bottomEdgeInset = effectiveBottomInset) else Modifier)
                                    .then(if (preview != null) Modifier.albumPreviewPull(preview, listState) else Modifier),
                            ) {
                            item(key = "header", contentType = "header") {
                                DetailHero(
                                    look = look,
                                    title = if (loading) title else title.orEmpty(), coverArt = coverArt, shareKey = shareKey, round = roundArtwork,
                                    eyebrow = eyebrow.takeIf { !loading }, below = { if (loading) SkeletonLine(Modifier.padding(top = 10.dp).fillMaxWidth(0.4f), 14.dp) else below() },
                                    onTitleBottom = { titleBottom = it },
                                    footer = heroFooter.takeIf { !loading },
                                    artModifier = { radius, size -> if (preview != null && !loading) Modifier.albumPreviewSource(preview, radius, size, previewLabel) else Modifier },
                                    coverAlpha = { preview?.let(::albumPreviewCoverAlpha) ?: 1f },
                                    actions = { if (loading) { Box(Modifier.weight(1f).height(56.dp).skeleton(CircleShape)); Box(Modifier.weight(1f).height(56.dp).skeleton(CircleShape)) } else heroActions() },
                                )
                            }
                            if (loading) {
                                items(8, key = { "skeleton.row$it" }, contentType = { "skeletonRow" }) { TrackRowSkeleton() }
                                return@LazyColumn
                            }
                            content()
                            }
                        }
                    }
                    // A long playlist's thumb, under the bar and clear of the bottom chrome.
                    FastScrollbar(listState, Modifier.align(Alignment.TopEnd), top = with(LocalDensity.current) { barBottom.toDp() }, bottom = BottomContentInset)
                    // Out of the way early in an album preview's pull (its own close button comes in
                    // where the page's actions were), back as the cover goes home.
                    Box(Modifier.then(if (preview != null) Modifier.graphicsLayer { alpha = albumPreviewChromeAlpha(preview) } else Modifier)) {
                        DetailTopBar(title, collapsed = collapsed, onBack = if (embedded) null else ({ nav.popBackStack() }), overArt = overArt, shade = look.immersive && pastShade && !collapsed,
                            // A card page: the bar fills in as soon as the tile reaches it.
                            filled = collapsed || (!look.immersive && scrolled), actions = barActions)
                    }
                    overlay()
                }
            }
        }
    }
}

/** Why a detail page has nothing to show once the core has answered. */
private enum class DetailUnavailable {
    /** The core answered: it doesn't have it (removed from the server, or never synced). */
    Missing,
    /** The query failed. */
    Failed,
}

/**
 * An album's or playlist's page that couldn't load, in place of a skeleton that would never fill
 * (like an artist's "Not in your library"). Offline it says so whatever the reason, and tries again
 * once back online; a failed load online offers Retry.
 */
@Composable
private fun UnavailableDetail(
    nav: NavHostController, embedded: Boolean, coverArt: String?, shareKey: String?, immersive: Boolean, why: DetailUnavailable,
    @androidx.annotation.StringRes missingBody: Int, @androidx.annotation.StringRes failedTitle: Int, onRetry: () -> Unit,
) {
    val client = LocalCoreClient.current
    val network by client.network.collectAsStateWithLifecycle()
    val offline = network?.kind == NetworkKind.Offline
    var wasOffline by remember { mutableStateOf(offline) }
    LaunchedEffect(offline) {
        if (wasOffline && !offline) onRetry()
        wasOffline = offline
    }
    DetailScaffold(nav, embedded, null, coverArt, immersive = immersive, shareKey = shareKey) {
        item(key = "unavailable") {
            val modifier = Modifier.padding(top = 48.dp).testTag("detail.unavailable")
            when {
                offline -> EmptyState(stringResource(R.string.detail_offline_title), stringResource(R.string.detail_offline_body), modifier)
                why == DetailUnavailable.Missing -> EmptyState(stringResource(R.string.detail_missing_title), stringResource(missingBody), modifier)
                else -> EmptyState(stringResource(failedTitle), stringResource(R.string.detail_failed_body), modifier, actionLabel = stringResource(R.string.action_retry), onAction = onRetry)
            }
        }
    }
}

/**
 * A group's rows in a list: inset from the screen's edges, 2dp below the one before, and no wider
 * than [ContentMaxWidth] (centred) on a wide content area.
 */
internal fun Modifier.segmentItem(index: Int): Modifier = contentMaxWidth().padding(start = 16.dp, end = 16.dp, top = if (index > 0) androidx.compose.material3.ListItemDefaults.SegmentedGap else 0.dp)

/** How long an album page stays resumed and on screen before its first track is primed. */
internal const val PRIME_DWELL_MS = 2_000L

/** `LibraryChanged` for a refreshed cached top-songs answer; its ids are the artists'. */
private const val TOP_SONGS = "artistTopSongs"

/** `LibraryChanged` for refreshed cached artist or album notes; its ids are the artists' and albums'. */
private const val EXTERNAL_INFO = "externalInfo"

/**
 * Tables a detail page doesn't show: Home's live shelves, the play log (a play changes `tracks` too),
 * top songs and the notes (the pages watch those themselves, [rememberNotesGeneration]).
 */
internal val DETAIL_IGNORED = setOf("home", "play_history", TOP_SONGS, EXTERNAL_INFO)

/** Moves when the core refreshed [id]'s cached notes (artist biography, album notes) behind the page. */
@Composable
private fun rememberNotesGeneration(id: String): Int = rememberLibraryGeneration(id) { change ->
    EXTERNAL_INFO in change.tables && (change.ids.isEmpty() || id in change.ids)
}

/**
 * Whether a `LibraryChanged` can change what a detail page shows. Tables in [ignored] never do. A
 * change to `tracks` (or [TOP_SONGS]) alone that names its items, which is what a play and a
 * stream-cache fill or eviction send, does only when [shown] holds one of them. Anything else,
 * "everything" (no tables) included, does.
 */
internal fun touches(change: EventLibraryChangedInner, ignored: Set<String>, shown: (String) -> Boolean): Boolean {
    if (change.tables.isEmpty()) return true
    val tables = change.tables.filter { it !in ignored }
    if (tables.isEmpty()) return false
    if (change.ids.isNotEmpty() && tables.all { it == "tracks" || it == TOP_SONGS }) return change.ids.any(shown)
    return true
}

/**
 * [app.hocket.core.client.CoreClient.libraryGeneration] for one page ([key]): it moves only for the
 * changes [relevant] keeps, or for any once the client's log has lost track of them, so a page keyed
 * on it refetches on what can change it rather than on every play, cache fill or Home refresh.
 * Watched while started, like `collectAsStateWithLifecycle`; what changed while stopped is judged
 * on return.
 */
@Composable
internal fun rememberLibraryGeneration(key: Any?, relevant: (EventLibraryChangedInner) -> Boolean): Int {
    val client = LocalCoreClient.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val keep by rememberUpdatedState(relevant)
    val watch = remember(client, key) { LibraryWatch(client.libraryGeneration.value) }
    LaunchedEffect(watch, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            client.libraryGeneration.collect { now ->
                if (now == watch.seen) return@collect
                val changes = client.libraryChanges(after = watch.seen, upTo = now)
                watch.seen = now
                if (changes == null || changes.any(keep)) watch.generation.intValue++
            }
        }
    }
    return watch.generation.intValue
}

/** [rememberLibraryGeneration]'s state: the client generation judged so far, and the page's own. */
private class LibraryWatch(var seen: Int) {
    val generation = mutableIntStateOf(0)
}

/**
 * The album primer: once per visit, when the page has been resumed (on screen, app in front) for
 * [PRIME_DWELL_MS] without a break, ask the core to prime the album's first seconds so pressing
 * play starts from disk. Leaving or backgrounding before then restarts the wait; a new visit (the
 * page composed again) may prime again, which the core deduplicates. The core decides whether
 * priming is allowed (the playback owner's network and battery state).
 */
@Composable
fun PrimeAlbumOnDwell(albumId: String) {
    val client = LocalCoreClient.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val primed = remember(albumId) { java.util.concurrent.atomic.AtomicBoolean(false) }
    LaunchedEffect(albumId, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            if (primed.get()) return@repeatOnLifecycle
            delay(PRIME_DWELL_MS)
            if (primed.compareAndSet(false, true)) client.dispatch(Commands.primeAlbum(albumId))
        }
    }
}

@Composable
fun AlbumDetailScreen(nav: NavHostController, id: String, embedded: Boolean = false) {
    val client = LocalCoreClient.current
    PrimeAlbumOnDwell(id)
    val shareKey = ArtworkShare.album(id)
    val flyingCover = flyingCoverArt(shareKey)
    // Start from the last answer for this album: a pop back here (or a second visit) has the header
    // and its artwork on the first frame, ready for a flight back into it.
    var album by rememberCachedState<Album?>(listOf("detail.album", id)) { null }
    var tracks by rememberCachedState<List<Track>?>(listOf("detail.albumTracks", id)) { null }
    var more by rememberCachedState(listOf("detail.albumMore", id)) { emptyList<Album>() }
    // The album's notes (Last.fm, through the server), under Play and Shuffle.
    var notes by rememberCachedState<String?>(listOf("detail.albumNotes", id)) { null }
    val notesGen = rememberNotesGeneration(id)
    LaunchedEffect(id, notesGen) { notes = (client.query(Queries.albumInfo(id)) as? QueryResult.ExternalInfo)?.data?.text?.takeIf { it.isNotBlank() } ?: notes }
    // Set once the core answered without the album, or couldn't answer: the page says so.
    var unavailable by remember(id) { mutableStateOf<DetailUnavailable?>(null) }
    var attempt by remember(id) { mutableIntStateOf(0) }
    val libraryGen = rememberLibraryGeneration(id) { change ->
        touches(change, DETAIL_IGNORED) { item -> item == id || tracks?.any { it.id == item } != false || more.any { it.id == item } }
    }
    LaunchedEffect(id, libraryGen, attempt) {
        val res = client.query(Queries.album(id))
        val a = (res as? QueryResult.AlbumDetail)?.data
        val t = (client.query(Queries.albumTracks(id)) as? QueryResult.TrackList)?.data
        // Both at once, so the header and its rows land together.
        album = a ?: album
        tracks = t ?: tracks ?: emptyList()
        unavailable = if (album != null) null else if (res is QueryResult.AlbumDetail) DetailUnavailable.Missing else DetailUnavailable.Failed
        // The artist's other releases, for "More by" under the tracks.
        val artistId = (a ?: album)?.artistId
        if (artistId != null) more = ((client.query(Queries.albums("", Page(0u, 50u), app.hocket.core.api.SortOrder.Year, artistId = artistId)) as? QueryResult.Albums)?.data?.items ?: more).filter { it.id != id }
    }
    val a = album
    if (a == null) {
        val why = unavailable
        if (why != null) UnavailableDetail(nav, embedded, flyingCover, shareKey, immersive = true, why, R.string.album_missing_body, R.string.album_failed_title, onRetry = {
            unavailable = null
            // A retry asks the server again, even moments after it failed.
            client.dispatch(Command.RetryFailedFetches)
            attempt++
        })
        else DetailScaffold(nav, embedded, null, flyingCover, shareKey = shareKey, loading = true) {}
        return
    }
    val nowPlaying by client.nowPlaying.collectAsStateWithLifecycle()
    val transport by client.transport.collectAsStateWithLifecycle()
    val session by client.session.collectAsStateWithLifecycle()
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val pins by client.pins.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Tracks
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    var albumSheet by remember { mutableStateOf(false) }
    val context = Commands.albumContext(a.serverId, a.id, a.name)
    val target = Commands.albums(listOf(a.id))
    val downloaded = pins.any { it.target == Commands.albumPin(a.id) }
    val dot = stringResource(R.string.dot_separator)
    val settings by client.settings.collectAsStateWithLifecycle()
    val resumeRev by client.albumResumeRevision.collectAsStateWithLifecycle()
    var resume by remember(id) { mutableStateOf<app.hocket.core.api.AlbumResumePoint?>(null) }
    LaunchedEffect(id, resumeRev) {
        resume = (client.query(Queries.albumResume(id)) as? QueryResult.AlbumResumeState)?.data
    }
    // While this album is what is playing, Play stays Play. Paused, or after you leave, it is Resume.
    val inThisAlbum = (session?.context?.kind as? app.hocket.core.api.ContextKind.Album)?.data?.id == a.id
    val offer = resume?.takeIf { !(inThisAlbum && transport.position.isPlaying) }
    val allArtists = settings[SettingKeys.DISPLAY_ALBUM_TRACK_ARTISTS]?.value?.trim() == "true"
    val startOver = {
        client.dispatch(Commands.clearAlbumResume(a.id))
        client.dispatch(Commands.playContext(context))
    }
    val preview = rememberAlbumPreviewState()
    val previewTracks = tracks.orEmpty()
    var albumDrawerPeekPx by remember { androidx.compose.runtime.mutableIntStateOf(0) }
    val albumDragSelect = rememberCoreSelectionDrag(
        client = client,
        kind = SelectionKind.Tracks,
        total = { tracks?.size ?: 0 },
        itemIdAt = { lazyIndex -> tracks?.getOrNull(lazyIndex - 2)?.id },
        trackRefAt = { lazyIndex -> tracks?.getOrNull(lazyIndex - 2)?.ref },
        indexOfId = { trackId -> tracks?.indexOfFirst { it.id == trackId }?.takeIf { it >= 0 }?.let { it + 2 } },
    )
    DetailScaffold(nav, embedded, a.name, a.coverArt, shareKey = shareKey,
        preview = preview.takeIf { previewTracks.isNotEmpty() && !selecting },
        dragSelect = albumDragSelect,
        bottomOverlayInset = with(LocalDensity.current) { albumDrawerPeekPx.toDp() },
        barActions = {
            DetailLoveButton(a.loved, onToggle = { client.dispatch(Commands.loveAlbum(a.id, it)) })
            DetailDownloadButton(downloaded, onToggle = { client.dispatch(Commands.runAction(if (it) ActionIds.DOWNLOAD else ActionIds.UNPIN, target)) })
        },
        below = {
            a.artist?.let { name ->
                HeroLine(name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary, maxLines = 1,
                    modifier = Modifier.heightIn(min = 40.dp).wrapContentHeight().then(a.artistId?.let { aid -> Modifier.clickable(onClickLabel = stringResource(R.string.action_go_to_artist)) { nav.navigate(Route.Artist(aid)) } } ?: Modifier).testTag("album.artist"))
            }
            listOfNotNull(a.genre?.takeIf { it.isNotBlank() }, a.year?.takeIf { it > 0u }?.toString()).takeIf { it.isNotEmpty() }?.let { HeroLine(it.joinToString(dot), style = MaterialTheme.typography.bodySmall) }
        },
        heroActions = {
            HeroPlayButton(
                onClick = { if (offer != null) client.dispatch(Commands.resumeAlbum(a.id)) else client.dispatch(Commands.playContext(context)) },
                resume = offer != null,
                onLongClick = startOver,
            )
            HeroShuffleButton(onClick = { client.dispatch(Commands.playContext(context, shuffle = true)) }, pos = GroupPos.Middle)
            HeroMoreButton(onClick = { albumSheet = true })
        },
        heroFooter = notes?.let { text -> { DetailNotes(text, PaddingValues(horizontal = 18.dp, vertical = 14.dp)) } },
        overlay = {
            SelectionDrawer(Modifier.matchParentSize(), kinds = paneSelectionKinds(embedded), screen = MenuScreen.AlbumPage,
                onPeekHeight = { albumDrawerPeekPx = it },
                onSelectAll = tracks?.takeIf { it.isNotEmpty() }?.let { list -> { client.selectTracks(list.map { it.ref }) } })
            // Opens on the song that's playing when it's this album's, else past an intro.
            AlbumPreviewOverlay(preview, previewTracks, a.coverArt, a.artist,
                startIndex = albumPreviewStart(previewTracks, nowPlaying?.track?.id),
                onPlayFrom = { i -> client.dispatch(Commands.playContext(context, startIndex = i)) })
        },
    ) {
        val list = tracks
        item(key = "tracks.top") { Spacer(Modifier.height(16.dp)) }
        if (list == null) items(8, key = { "skeleton.row$it" }, contentType = { "skeletonRow" }) { TrackRowSkeleton(showArtwork = false) }
        else itemsIndexed(list, key = { _, t -> t.id }, contentType = { _, _ -> "track" }) { i, t ->
            val playing = nowPlaying?.track?.id == t.id
            val resumeHere = offer?.takeIf { it.trackId == t.id && !playing }
            TrackRow(t.toSummary(), onClick = { client.dispatch(Commands.playContext(context, startIndex = i)) }, onMore = { songMenu.open(t.toSummary(), screen = MenuScreen.AlbumPage) }, showArtwork = false,
                leading = {
                    Box(Modifier.width(40.dp), contentAlignment = Alignment.Center) {
                        val number = (t.trackNumber?.toInt() ?: (i + 1)).toString()
                        if (playing) Icon(HocketIcons.Filled.GraphicEq, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                        else if (resumeHere != null) ResumeRing(resumeFraction(resumeHere.positionMs, t.durationMs.takeIf { it > 0u } ?: resumeHere.durationMs), number)
                        else Text(number, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Spacer(Modifier.width(4.dp))
                },
                selected = selecting && selection.contains(t.id), selectionActive = selecting, onToggleSelect = { client.toggleSelected(t.ref) }, nowPlaying = playing,
                // The artist under the title where it isn't the album's (a feature, a compilation), or on every track by the setting.
                segment = i to list.size, showSubtitle = allArtists || !sameArtist(t.artist, a.artist), nowPlayingMark = false, modifier = Modifier.segmentItem(i))
        }
        item(key = "footer") {
            val date = java.text.DateFormat.getDateInstance(java.text.DateFormat.LONG)
            val facts = listOfNotNull(
                list?.let { pluralStringResource(R.plurals.album_tracks_count, it.size, it.size, formatDurationWords(it.sumOf { t -> t.durationMs.toLong() })) },
                a.year?.takeIf { it > 0u }?.let { stringResource(R.string.album_released, it.toInt()) },
                a.created?.let { stringResource(R.string.album_added, date.format(java.util.Date(it.toLong()))) },
                a.playCount.takeIf { it > 0u }?.let { pluralStringResource(R.plurals.album_plays, it.toInt(), it.toInt()) },
            )
            // Non-breaking spaces inside each fact so a narrow screen wraps between facts, never strands "plays" on its own line.
            Text(facts.joinToString(dot) { it.replace(' ', '\u00A0') }, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.contentMaxWidth().padding(start = 20.dp, end = 20.dp, top = 14.dp))
        }
        if (more.isNotEmpty() && a.artistId != null) {
            item(key = "h.more") {
                DetailSectionHead(stringResource(R.string.album_more_by, a.artist ?: ""), Modifier.padding(top = 24.dp)) {
                    ViewMoreButton(onClick = { nav.navigate(Route.Artist(a.artistId!!)) })
                }
            }
            item(key = "more") {
                ReleaseShelf(more, onOpen = { nav.navigate(Route.Album(it.id)) }, onPlay = { m -> client.dispatch(Commands.playContext(Commands.albumContext(m.serverId, m.id, m.name))) }, modifier = Modifier.padding(top = 4.dp)) { m ->
                    listOfNotNull(m.year?.takeIf { it > 0u }?.toString(), pluralStringResource(R.plurals.saved_tracks, m.songCount.toInt(), m.songCount.toInt())).joinToString(dot)
                }
            }
        }
    }
    if (albumSheet) ActionSheet(
        target, a.name, a.artist, onDismiss = { albumSheet = false }, onGoToArtist = { aid -> nav.navigate(Route.Artist(aid)) }, screen = MenuScreen.AlbumPage,
        extras = if (offer == null) emptyList() else listOf(app.hocket.ui.components.SongMenuExtra(
            stringResource(R.string.action_start_over), HocketIcons.Filled.RestartAlt, onClick = { albumSheet = false; startOver() }, testTag = "album.startOver",
        )),
    )
}

/** How far through the resumed track the ring draws. */
internal fun resumeFraction(positionMs: UInt, durationMs: UInt): Float {
    val d = durationMs.toLong()
    if (d <= 0L) return 0f
    return (positionMs.toLong().toFloat() / d.toFloat()).coerceIn(0f, 1f)
}

/** A small ring in place of a track number, showing how far that track had played. */
@Composable
private fun ResumeRing(fraction: Float, number: String) {
    val color = MaterialTheme.colorScheme.primary
    val track = MaterialTheme.colorScheme.outlineVariant
    androidx.compose.foundation.Canvas(Modifier.size(18.dp).semantics { contentDescription = number }) {
        val stroke = 2.dp.toPx()
        val inset = stroke / 2
        drawArc(track, 0f, 360f, false, topLeft = androidx.compose.ui.geometry.Offset(inset, inset), size = androidx.compose.ui.geometry.Size(this.size.width - stroke, this.size.height - stroke), style = androidx.compose.ui.graphics.drawscope.Stroke(stroke))
        drawArc(color, -90f, 360f * fraction, false, topLeft = androidx.compose.ui.geometry.Offset(inset, inset), size = androidx.compose.ui.geometry.Size(this.size.width - stroke, this.size.height - stroke), style = androidx.compose.ui.graphics.drawscope.Stroke(stroke, cap = androidx.compose.ui.graphics.StrokeCap.Round))
    }
}

/** Whether a track's artist is its album's: the same name, ignoring case and spacing (a track with none counts as the album's). */
internal fun sameArtist(track: String?, album: String?): Boolean =
    track.isNullOrBlank() || track.trim().equals(album?.trim(), ignoreCase = true)

@Composable
fun PlayShuffleRow(onPlay: () -> Unit, onShuffle: () -> Unit) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(onClick = onPlay, shapes = ButtonDefaults.shapes()) { Icon(HocketIcons.Filled.PlayArrow, null); Spacer(Modifier.width(6.dp)); Text(stringResource(R.string.action_play)) }
        FilledTonalButton(onClick = onShuffle, shapes = ButtonDefaults.shapes()) { Icon(HocketIcons.Filled.Shuffle, null); Spacer(Modifier.width(6.dp)); Text(stringResource(R.string.action_shuffle)) }
    }
}

/** How many top songs an artist page lists. */
private const val ARTIST_TOP_SONGS = 10

/** Top songs to a column of the sideways pager. */
private const val TOP_PER_COLUMN = 3

/** The widest a column of the top songs pager grows. */
private val TOP_COLUMN_MAX_WIDTH = 420.dp

/** The narrowest a release tile gets once a sub-page's grid holds more than two to a row. */
private val RELEASE_TILE_MIN = 160.dp

/** Releases on a shelf before "View more" opens the kind's full grid. */
private const val SHELF = 8

/** The artist page's own sub-views: all the top songs, or one release kind's full grid. */
private sealed interface ArtistView {
    data object TopSongs : ArtistView
    data class Releases(val kind: ReleaseKind) : ArtistView
    data object Featured : ArtistView
}

private val ArtistViewSaver = androidx.compose.runtime.saveable.Saver<ArtistView?, String>(
    save = { v -> when (v) { null -> null; ArtistView.TopSongs -> "top"; ArtistView.Featured -> "featured"; is ArtistView.Releases -> v.kind.string } },
    restore = { v ->
        when (v) {
            "top" -> ArtistView.TopSongs
            "featured" -> ArtistView.Featured
            else -> ReleaseKind.entries.firstOrNull { it.string == v }?.let { ArtistView.Releases(it) }
        }
    },
)

@Composable
fun ArtistDetailScreen(nav: NavHostController, id: String, embedded: Boolean = false) {
    val client = LocalCoreClient.current
    val server by client.account.collectAsStateWithLifecycle()
    val shareKey = ArtworkShare.artist(id)
    val flyingCover = flyingCoverArt(shareKey)
    var artist by rememberCachedState<Artist?>(listOf("detail.artist", id)) { null }
    var albums by rememberCachedState(listOf("detail.artistAlbums", id)) { emptyList<Album>() }
    // Others' albums they're credited on: a guest with no albums of their own still has a page.
    var featured by rememberCachedState(listOf("detail.artistFeatured", id)) { emptyList<Album>() }
    // The core answered and knows no such artist: say so rather than load forever.
    var missing by remember(id) { mutableStateOf(false) }
    // null until the first answer: the section keeps its rows' space (skeletons) meanwhile, so the
    // albums below never jump when the songs arrive.
    var top by rememberCachedState<List<Track>?>(listOf("detail.artistTop", id)) { null }
    var about by rememberCachedState<String?>(listOf("detail.artistAbout", id)) { null }
    // The header and the releases show no track's plays or cache state: a change naming only
    // tracks (a play, a cache fill) leaves them as they are.
    val infoGen = rememberLibraryGeneration(id) { change ->
        touches(change, DETAIL_IGNORED) { item -> item == id || albums.any { it.id == item } || featured.any { it.id == item } }
    }
    // The top songs: their own refresh, any of them changing, and any play (with no server answer
    // the core ranks them by local plays).
    val topGen = rememberLibraryGeneration(id) { change ->
        touches(change, setOf("home", EXTERNAL_INFO)) { item -> item == id || top?.any { it.id == item } != false }
    }
    // The artist and its albums come from the local mirror: show them as soon as they are read.
    // They used to wait for the top songs too, which on a first visit means a server round trip.
    LaunchedEffect(id, infoGen, server?.id) {
        val detail = client.query(Queries.artist(id)) as? QueryResult.ArtistDetail
        val ar = detail?.data
        val al = server?.id?.let { sid -> (client.query(Queries.albums("", Page(0u, 200u), app.hocket.core.api.SortOrder.Year, artistId = id)) as? QueryResult.Albums)?.data?.items }
        val fe = (client.query(Queries.artistAppearsOn(id)) as? QueryResult.Albums)?.data?.items
        // Together, so the header and the albums do not pop in one after another.
        albums = al ?: albums
        featured = fe ?: featured
        artist = ar ?: artist
        missing = detail != null && artist == null
    }
    // Cached by the core (and refreshed behind the page), so usually as quick as the rest.
    LaunchedEffect(id, topGen) {
        val t = (client.query(Queries.artistTopSongs(id, ARTIST_TOP_SONGS)) as? QueryResult.TrackList)?.data
        top = t ?: top ?: emptyList()
    }
    // About: the server's biography (Last.fm), when the artist record has none of its own.
    val aboutGen = rememberNotesGeneration(id)
    LaunchedEffect(id, aboutGen) { about = (client.query(Queries.artistInfo(id)) as? QueryResult.ExternalInfo)?.data?.text ?: about }
    val ar = artist
    if (ar == null) {
        DetailScaffold(nav, embedded, null, flyingCover, roundArtwork = true, shareKey = shareKey, loading = !missing) {
            if (missing) item(key = "missing") { EmptyState(stringResource(R.string.artist_missing_title), stringResource(R.string.artist_missing_body), Modifier.padding(top = 48.dp)) }
        }
        return
    }
    val context = Commands.artistContext(ar.serverId, ar.id, ar.name)
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    val nowPlaying by client.nowPlaying.collectAsStateWithLifecycle()
    val shelves = albums.byReleaseKind()
    val dot = stringResource(R.string.dot_separator)
    val counts = shelves.map { (kind, list) -> pluralStringResource(releaseCountRes(kind), list.size, list.size) }.joinToString(dot)
    // Saved as text, so the sub-view survives rotation: "top", or a release kind's id.
    var view by rememberSaveable(id, stateSaver = ArtistViewSaver) { mutableStateOf<ArtistView?>(null) }
    var oldest by remember(id) { mutableStateOf(false) }
    androidx.activity.compose.BackHandler(enabled = view != null) { view = null }
    val openAlbum = { al: Album -> nav.navigate(Route.Album(al.id)) }
    val playAlbum = { al: Album -> client.dispatch(Commands.playContext(Commands.albumContext(al.serverId, al.id, al.name))) }
    val releaseMeta = @Composable { al: Album -> listOfNotNull(al.year?.takeIf { it > 0u }?.toString(), pluralStringResource(R.plurals.saved_tracks, al.songCount.toInt(), al.songCount.toInt())).joinToString(dot) }
    // Featured on names whose album it is.
    val featuredMeta = { al: Album -> listOfNotNull(al.artist, al.year?.takeIf { it > 0u }?.toString()).joinToString(dot) }
    val playTop = { i: Int -> top?.let { list -> client.dispatch(Commands.playTracks(list.map { it.ref }, i, ar.name)) } }
    // [swipe] off where the rows page sideways (the page's shelf), so a horizontal drag scrolls it.
    val topRow = @Composable { i: Int, t: Track, segment: Pair<Int, Int>, swipe: Boolean, modifier: Modifier ->
        TrackRow(t.toSummary(), onClick = { playTop(i) }, onMore = { songMenu.open(t.toSummary(), screen = if (t.artistId == id) MenuScreen.ArtistPage else MenuScreen.List) }, nowPlaying = nowPlaying?.track?.id == t.id, segment = segment, rank = i + 1,
            subtitle = listOfNotNull(t.album, formatClock(t.durationMs.toLong())).joinToString(dot), showDuration = false, nowPlayingMark = false,
            swipe = if (swipe) app.hocket.ui.components.SwipeSurface.List else null, modifier = modifier)
    }
    when (val v = view) {
        ArtistView.TopSongs -> ArtistSubPage(ar.name, stringResource(R.string.artist_top_songs), null, onBack = { view = null }) {
            val list = top.orEmpty()
            itemsIndexed(list, key = { _, t -> "all" + t.id }) { i, t -> topRow(i, t, i to list.size, true, Modifier.segmentItem(i)) }
        }
        is ArtistView.Releases, ArtistView.Featured -> {
            val kind = (v as? ArtistView.Releases)?.kind
            val list = if (kind == null) featured else shelves.firstOrNull { it.first == kind }?.second.orEmpty()
            val countRes = releaseCountRes(kind ?: ReleaseKind.Album)
            val meta = @Composable { al: Album -> if (kind == null) featuredMeta(al) else releaseMeta(al) }
            ArtistSubPage(ar.name, stringResource(if (kind == null) R.string.artist_featured_on else releaseKindRes(kind)), pluralStringResource(countRes, list.size, list.size), onBack = { view = null }, trailing = {
                ConnectedPair(stringResource(R.string.release_newest), stringResource(R.string.release_oldest), first = !oldest, onPick = { oldest = !it })
            }) { width ->
                val ordered = if (oldest) list.reversed() else list
                val columns = adaptiveColumns(width - 32.dp, RELEASE_TILE_MIN, 12.dp)
                items(ordered.chunked(columns), key = { row -> "grid." + row.first().id }) { row ->
                    Row(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 20.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        row.forEach { al ->
                            BoxWithConstraints(Modifier.weight(1f)) { ReleaseTile(al, meta(al), onOpen = { openAlbum(al) }, onPlay = { playAlbum(al) }, size = maxWidth) }
                        }
                        repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
        null -> DetailScaffold(nav, embedded, ar.name, ar.coverArt, roundArtwork = true, shareKey = shareKey,
            // A song of this artist's opens its menu as the page's (no Go to artist); a featured one by someone else keeps it.
            overlay = { SelectionDrawer(Modifier.matchParentSize(), kinds = paneSelectionKinds(embedded), pageArtistId = id) },
            barActions = { DetailLoveButton(ar.loved, onToggle = { client.dispatch(Commands.setArtistLoved(ar.id, it)) }) },
            below = { HeroLine(counts.ifEmpty { if (ar.albumCount == 0u && ar.songCount > 0u) pluralStringResource(R.plurals.saved_tracks, ar.songCount.toInt(), ar.songCount.toInt()) else pluralStringResource(R.plurals.library_count_albums, ar.albumCount.toInt(), ar.albumCount.toInt()) }, Modifier.padding(top = 4.dp), style = MaterialTheme.typography.bodySmall) },
            heroActions = {
                HeroPlayButton(onClick = { client.dispatch(Commands.playContext(context)) })
                HeroShuffleButton(onClick = { client.dispatch(Commands.playContext(context, shuffle = true)) })
            },
        ) {
            val topSongs = top
            if (topSongs == null) {
                item(key = "h.top") { DetailSectionHead(stringResource(R.string.artist_top_songs), Modifier.padding(top = 20.dp)) }
                items(TOP_PER_COLUMN, key = { "top.skeleton$it" }, contentType = { "skeletonRow" }) { TrackRowSkeleton() }
            } else if (topSongs.isNotEmpty()) {
                item(key = "h.top") {
                    DetailSectionHead(stringResource(R.string.artist_top_songs), Modifier.padding(top = 20.dp)) {
                        if (topSongs.size > TOP_PER_COLUMN) ViewMoreButton(onClick = { view = ArtistView.TopSongs }, modifier = Modifier.testTag("artist.top.more"))
                    }
                }
                // Columns of three, paged sideways: the next column peeks in at the edge.
                item(key = "top") {
                    BoxWithConstraints(Modifier.fillMaxWidth()) {
                        // A phone's column leaves the next one peeking in; a wide one caps it so several show.
                        val columnWidth = (maxWidth - 72.dp).coerceAtMost(TOP_COLUMN_MAX_WIDTH)
                        val rowState = androidx.compose.foundation.lazy.rememberLazyListState()
                        androidx.compose.foundation.lazy.LazyRow(
                            state = rowState,
                            contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
                            flingBehavior = androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior(rowState),
                            modifier = Modifier.padding(top = 4.dp).testTag("artist.top"),
                        ) {
                            val columns = topSongs.withIndex().chunked(TOP_PER_COLUMN)
                            items(columns.size, key = { "topcol$it" }) { c ->
                                Column(Modifier.width(columnWidth), verticalArrangement = Arrangement.spacedBy(androidx.compose.material3.ListItemDefaults.SegmentedGap)) {
                                    columns[c].forEachIndexed { j, (i, t) -> topRow(i, t, j to columns[c].size, false, Modifier) }
                                }
                            }
                        }
                    }
                }
            }
            // The discography, one shelf per release kind (albums, EPs, singles, compilations).
            shelves.forEach { (kind, list) ->
                item(key = "h.${kind.string}") {
                    DetailSectionHead(stringResource(releaseKindRes(kind)), Modifier.padding(top = 24.dp)) {
                        if (list.size > SHELF) ViewMoreButton(onClick = { view = ArtistView.Releases(kind); oldest = false }, modifier = Modifier.testTag("artist.shelf.more.${kind.string}"))
                    }
                }
                item(key = "shelf.${kind.string}") { ReleaseShelf(list.take(SHELF), onOpen = openAlbum, onPlay = playAlbum, modifier = Modifier.padding(top = 4.dp)) { releaseMeta(it) } }
            }
            if (featured.isNotEmpty()) {
                item(key = "h.featured") {
                    DetailSectionHead(stringResource(R.string.artist_featured_on), Modifier.padding(top = 24.dp)) {
                        if (featured.size > SHELF) ViewMoreButton(onClick = { view = ArtistView.Featured; oldest = false }, modifier = Modifier.testTag("artist.shelf.more.featured"))
                    }
                }
                item(key = "shelf.featured") { ReleaseShelf(featured.take(SHELF), onOpen = openAlbum, onPlay = playAlbum, modifier = Modifier.padding(top = 4.dp).testTag("artist.featured")) { featuredMeta(it) } }
            }
            // About comes last: the server's biography (Last.fm).
            (ar.biography?.takeIf { it.isNotBlank() } ?: about?.takeIf { it.isNotBlank() })?.let { bio ->
                item(key = "bio") {
                    Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 28.dp)) {
                        Text(stringResource(R.string.artist_biography), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 8.dp).semantics { heading() })
                        Text(bio, style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }
}

/**
 * One of the artist page's own views (all top songs, a release kind's grid): the artist's name
 * over the view's title, a count, an optional control on the right, then [content].
 */
@Composable
private fun ArtistSubPage(artist: String, title: String, count: String?, onBack: () -> Unit, trailing: (@Composable () -> Unit)? = null, content: androidx.compose.foundation.lazy.LazyListScope.(width: Dp) -> Unit) {
    val listState = rememberLazyListState()
    val collapsed by remember { androidx.compose.runtime.derivedStateOf { listState.firstVisibleItemIndex > 0 } }
    BoxWithConstraints(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        // The view's content, centred at ContentMaxWidth: [content] is told the width it gets.
        val width = maxWidth.coerceAtMost(ContentMaxWidth)
        androidx.compose.runtime.CompositionLocalProvider(androidx.compose.material3.LocalContentColor provides MaterialTheme.colorScheme.onBackground) {
            LazyColumn(state = listState, contentPadding = maxWidthListPadding(maxWidth, bottom = BottomContentInset), modifier = Modifier.fillMaxSize().testTag("artist.subpage")) {
                item(key = "head") {
                    Column(Modifier.statusBarsPadding().padding(top = 72.dp, start = 16.dp, end = 16.dp, bottom = 16.dp)) {
                        Text(artist, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Row(verticalAlignment = Alignment.Bottom) {
                            Text(title, style = MaterialTheme.typography.displaySmall, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f).semantics { heading() })
                            trailing?.invoke()
                        }
                        if (count != null) Text(count, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
                    }
                }
                content(width)
            }
            FastScrollbar(listState, Modifier.align(Alignment.TopEnd), top = androidx.compose.foundation.layout.WindowInsets.statusBars.asPaddingValues().calculateTopPadding() + 64.dp, bottom = BottomContentInset)
            DetailTopBar(title, collapsed = collapsed, onBack = onBack, actions = {})
        }
    }
}

/** Two connected toggle buttons, one of which is on (Newest | Oldest). */
@Composable
private fun ConnectedPair(firstLabel: String, secondLabel: String, first: Boolean, onPick: (Boolean) -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(ButtonGroupDefaults.ConnectedSpaceBetween)) {
        ToggleButton(checked = first, onCheckedChange = { onPick(true) }, shapes = ButtonGroupDefaults.connectedLeadingButtonShapes(), modifier = Modifier.semantics { role = androidx.compose.ui.semantics.Role.RadioButton }) { Text(firstLabel) }
        ToggleButton(checked = !first, onCheckedChange = { onPick(false) }, shapes = ButtonGroupDefaults.connectedTrailingButtonShapes(), modifier = Modifier.semantics { role = androidx.compose.ui.semantics.Role.RadioButton }) { Text(secondLabel) }
    }
}

private fun releaseKindRes(kind: ReleaseKind): Int = when (kind) {
    ReleaseKind.Album -> R.string.artist_albums
    ReleaseKind.Ep -> R.string.artist_eps
    ReleaseKind.Single -> R.string.artist_singles
    ReleaseKind.Compilation -> R.string.artist_compilations
}

private fun releaseCountRes(kind: ReleaseKind): Int = when (kind) {
    ReleaseKind.Album -> R.plurals.release_count_albums
    ReleaseKind.Ep -> R.plurals.release_count_eps
    ReleaseKind.Single -> R.plurals.release_count_singles
    ReleaseKind.Compilation -> R.plurals.release_count_compilations
}

/** One playlist row: its track and a key that stays with it while the list is reordered. */
@androidx.compose.runtime.Immutable
internal data class PlaylistEntry(val key: String, val track: Track)

/** Rows per playlist query: big enough that most playlists are one, small enough to show the first quickly. */
private const val PLAYLIST_PAGE = 1000u
/** Asks for a failing page of a playlist, 1 s then 2 s apart. */
private const val PLAYLIST_PAGE_TRIES = 3
private const val PLAYLIST_PAGE_RETRY_MS = 1_000L

/** Keys by id plus occurrence ("id#0", "id#1" for a track listed twice), never by position. */
internal fun playlistEntries(tracks: List<Track>): List<PlaylistEntry> {
    val seen = HashMap<String, Int>()
    return tracks.map { t -> val n = seen.merge(t.id, 1, Int::plus)!! - 1; PlaylistEntry("${t.id}#$n", t) }
}

/**
 * Playlists: drag-reorder with haptics unless smart (read-only: no reorder, no manual add).
 *
 * A drag moves rows locally only; the one move from where the row was picked up to where it was
 * dropped goes to the core on release. Re-queries that land during a drag, or that started before
 * the last committed move, are dropped, so the list never jumps under the finger.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PlaylistDetailScreen(nav: NavHostController, id: String, embedded: Boolean = false) {
    val client = LocalCoreClient.current
    val shareKey = ArtworkShare.playlist(id)
    val flyingCover = flyingCoverArt(shareKey)
    var playlist by rememberCachedState<Playlist?>(listOf("detail.playlist", id)) { null }
    var entries by rememberCachedState<List<PlaylistEntry>?>(listOf("detail.playlistEntries", id)) { null }
    var dragKey by remember { mutableStateOf<String?>(null) }
    var dragFrom by remember { mutableIntStateOf(-1) }
    var commits by remember { mutableIntStateOf(0) }
    // Set once the core answered without the playlist, or couldn't answer: the page says so.
    var unavailable by remember(id) { mutableStateOf<DetailUnavailable?>(null) }
    var attempt by remember(id) { mutableIntStateOf(0) }
    // A page of tracks failed (after retries) with no whole list to show: the page says so, rather
    // than showing a playlist cut short.
    var incomplete by remember(id) { mutableStateOf(false) }
    // A smart playlist's rules may follow plays of songs it doesn't hold yet: any track change counts.
    val libraryGen = rememberLibraryGeneration(id) { change ->
        touches(change, DETAIL_IGNORED) { item -> item == id || playlist?.isSmart != false || entries?.any { it.track.id == item } != false }
    }
    LaunchedEffect(id, libraryGen, attempt) {
        val startedAt = commits
        val res = client.query(Queries.playlist(id))
        playlist = (res as? QueryResult.PlaylistDetail)?.data ?: playlist
        unavailable = if (playlist != null) null else if (res is QueryResult.PlaylistDetail) DetailUnavailable.Missing else DetailUnavailable.Failed
        // The whole playlist, a page at a time. On a first visit the first pages show as they land;
        // a list already on screen is only replaced once this has caught up, so it never shrinks.
        val loaded = ArrayList<Track>()
        var failed = false
        var total: Int? = null
        while (true) {
            // A page that fails is asked again a couple of times before the load gives up.
            var page: app.hocket.core.api.TrackPage? = null
            for (tries in 0 until PLAYLIST_PAGE_TRIES) {
                if (tries > 0) delay(PLAYLIST_PAGE_RETRY_MS * tries)
                page = (client.query(Queries.playlistTracks(id, Page(loaded.size.toUInt(), PLAYLIST_PAGE))) as? QueryResult.Tracks)?.data
                if (page != null) break
            }
            if (page == null) { failed = true; break }
            total = page.total.toInt()
            loaded += page.items
            if (page.items.isEmpty() || loaded.size >= page.total.toInt()) break
            if (dragKey == null && commits == startedAt && loaded.size >= (entries?.size ?: 0)) entries = playlistEntries(loaded)
        }
        // Never under the finger: a drag in progress keeps its rows until it's dropped.
        snapshotFlow { dragKey }.first { it == null }
        if (commits == startedAt) {
            val shown = entries
            if (!failed) entries = playlistEntries(loaded)
            // A list already whole (from before) stays; one cut short, or none at all, is a failure.
            incomplete = failed && (shown == null || (total != null && shown.size < total))
        }
    }
    val p = playlist
    val haptics = LocalHapticFeedback.current
    val nowPlaying by client.nowPlaying.collectAsStateWithLifecycle()
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Tracks
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    val resources = androidx.compose.ui.platform.LocalResources.current
    var playlistSheet by remember { mutableStateOf(false) }
    // Edit details from the bar (the menu has it too, with the playlist's other tools).
    var editing by remember { mutableStateOf(false) }
    val listState = rememberLazyListState()
    val reorderable = rememberReorderableLazyListState(listState) { from, to ->
        val list = entries ?: return@rememberReorderableLazyListState
        val fromIdx = list.indexOfFirst { it.key == from.key }
        val toIdx = list.indexOfFirst { it.key == to.key }
        if (fromIdx >= 0 && toIdx >= 0) {
            entries = list.toMutableList().apply { add(toIdx, removeAt(fromIdx)) }
            haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
        }
    }
    fun commitDrag() {
        val key = dragKey ?: return
        val to = entries?.indexOfFirst { it.key == key } ?: -1
        if (p != null && dragFrom >= 0 && to >= 0 && to != dragFrom) {
            commits++
            client.dispatch(Commands.playlistMove(p.id, dragFrom, to))
        }
        dragKey = null
        dragFrom = -1
    }
    val pins by client.pins.collectAsStateWithLifecycle()
    // "Select" turns tapping into choosing before anything is chosen; the toolbar takes over from the first pick.
    var selectMode by remember(id) { mutableStateOf(false) }
    if (selecting) selectMode = false
    val choosing = selecting || selectMode
    androidx.activity.compose.BackHandler(enabled = selectMode) { selectMode = false }
    if (p == null || incomplete) {
        val why = unavailable ?: DetailUnavailable.Failed.takeIf { incomplete }
        if (why != null) UnavailableDetail(nav, embedded, flyingCover, shareKey, immersive = false, why, R.string.playlist_missing_body, R.string.playlist_failed_title, onRetry = {
            unavailable = null
            // The part-list goes too: the retry shows the load from the start, not the same cut.
            if (incomplete) { incomplete = false; entries = null }
            client.dispatch(Command.RetryFailedFetches)
            attempt++
        })
        else DetailScaffold(nav, embedded, null, flyingCover, immersive = false, shareKey = shareKey, loading = true, listState = listState) {}
        return
    }
    // The name as shown (playlist folders): the queue's "Playing from", menus, the title.
    val shown = rememberPlaylistNamer().name(p)
    val context = Commands.playlistContext(p.serverId, p.id, shown)
    val target = Commands.playlists(listOf(p.id))
    val downloaded = pins.any { it.target == Commands.playlistPin(p.id) }
    val editable = !p.isSmart && p.isMine
    val dot = stringResource(R.string.dot_separator)
    var playlistDrawerPeekPx by remember { androidx.compose.runtime.mutableIntStateOf(0) }
    val playlistDragSelect = rememberCoreSelectionDrag(
        client = client,
        kind = SelectionKind.Tracks,
        total = { entries?.size ?: 0 },
        itemIdAt = { lazyIndex -> entries?.getOrNull(lazyIndex - 2)?.track?.id },
        trackRefAt = { lazyIndex -> entries?.getOrNull(lazyIndex - 2)?.track?.ref },
        indexOfId = { trackId -> entries?.indexOfFirst { it.track.id == trackId }?.takeIf { it >= 0 }?.let { it + 2 } },
    )
    // A playlist's cover (often a mosaic of its albums) shows as a tile, never edge to edge.
    DetailScaffold(nav, embedded, shown, p.coverArt, immersive = false, shareKey = shareKey, listState = listState, dragSelect = playlistDragSelect,
        bottomOverlayInset = with(LocalDensity.current) { playlistDrawerPeekPx.toDp() },
        barActions = {
            if (p.isMine) DetailBarButton(HocketIcons.Filled.Edit, stringResource(R.string.playlist_edit), onClick = { editing = true }, modifier = Modifier.testTag("playlist.edit"))
            DetailDownloadButton(downloaded, onToggle = { client.dispatch(Commands.runAction(if (it) ActionIds.DOWNLOAD else ActionIds.UNPIN, target)) })
        },
        eyebrow = {
            val badges = listOfNotNull(
                stringResource(R.string.badge_smart).takeIf { p.isSmart },
                stringResource(R.string.badge_read_only).takeIf { p.isSmart || !p.isMine },
                stringResource(R.string.playlist_public).takeIf { p.public },
            )
            if (badges.isNotEmpty()) Row(Modifier.padding(bottom = 10.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) { badges.forEach { HeroBadge(it) } }
        },
        below = {
            p.owner?.let { HeroLine(it, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary, maxLines = 1, modifier = Modifier.padding(top = 2.dp)) }
            p.comment?.takeIf { it.isNotBlank() }?.let { HeroLine(it, Modifier.padding(top = 6.dp), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurface, maxLines = 4) }
            if (p.isSmart) HeroLine(stringResource(R.string.smart_playlist_note), Modifier.padding(top = 4.dp), style = MaterialTheme.typography.bodySmall)
        },
        heroActions = {
            HeroPlayButton(onClick = { client.dispatch(Commands.playContext(context)) })
            HeroShuffleButton(onClick = { client.dispatch(Commands.playContext(context, shuffle = true)) }, pos = GroupPos.Middle)
            HeroMoreButton(onClick = { playlistSheet = true })
        },
        overlay = {
            SelectionDrawer(Modifier.matchParentSize(), context = shown, kinds = paneSelectionKinds(embedded),
                onPeekHeight = { playlistDrawerPeekPx = it },
                onSelectAll = entries?.takeIf { it.isNotEmpty() }?.let { list -> { client.selectTracks(list.map { it.track.ref }) } },
                onRemoveFromContext = if (editable) ({
                    // The selected songs' entries, by position (highest first, so each index stays valid).
                    val sel = client.selection.value
                    val indices = entries.orEmpty().mapIndexedNotNull { i, e -> i.takeIf { sel.contains(e.track.id) } }.sortedDescending()
                    if (indices.isNotEmpty()) client.dispatch(Commands.playlistRemove(p.id, indices))
                }) else null)
        },
    ) {
        val list = entries
        // No heading over the songs. Choosing them (Select songs, in the menu) shows Cancel here
        // until the first pick brings up the selection drawer.
        item(key = "tracks.top") {
            if (selectMode && !selecting) Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.detail_select), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                FilledTonalButton(onClick = { client.clearSelection(); selectMode = false }, shapes = ButtonDefaults.shapes(), modifier = Modifier.testTag("playlist.select")) {
                    Icon(HocketIcons.Filled.Close, null, Modifier.size(ButtonDefaults.IconSize))
                    Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                    Text(stringResource(R.string.action_cancel))
                }
            } else Spacer(Modifier.height(16.dp))
        }
        if (list == null) items(8, key = { "skeleton.row$it" }, contentType = { "skeletonRow" }) { TrackRowSkeleton() }
        else itemsIndexed(list, key = { _, e -> e.key }, contentType = { _, _ -> "track" }) { i, e ->
            val t = e.track
            ReorderableItem(reorderable, key = e.key, enabled = editable) { dragging ->
                TrackRow(t.toSummary(), onClick = { client.dispatch(Commands.playContext(context, startIndex = i)) }, onMore = {
                    // The playlist's own extra: remove this entry (by its position, right for a song
                    // listed twice), standing in for the core's Remove from playlist, which this
                    // menu (opened as a plain list) never offers.
                    val extras = if (editable) listOf(app.hocket.ui.components.SongMenuExtra(resources.getString(R.string.menu_remove_from, shown), HocketIcons.Filled.PlaylistRemove,
                        onClick = { client.dispatch(Commands.playlistRemove(p.id, listOf(i))) }, destructive = true, testTag = "songMenu.removeFromPlaylist",
                        replaces = ActionIds.REMOVE_FROM_PLAYLIST)) else emptyList()
                    songMenu.open(t.toSummary(), extras = extras, context = shown)
                },
                    selected = selecting && selection.contains(t.id), selectionActive = choosing, onToggleSelect = { client.toggleSelected(t.ref) },
                    nowPlaying = nowPlaying?.track?.id == t.id,
                    segment = i to list.size, subtitle = listOfNotNull(t.artist, formatClock(t.durationMs.toLong())).joinToString(dot), showDuration = false,
                    modifier = Modifier.segmentItem(i),
                    trailing = if (editable) ({
                        Icon(HocketIcons.Filled.DragHandle, stringResource(R.string.playlist_reorder_handle), tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.dragSelectIgnored().padding(horizontal = 12.dp).draggableHandle(
                                onDragStarted = {
                                    dragKey = e.key
                                    dragFrom = entries?.indexOfFirst { it.key == e.key } ?: -1
                                    haptics.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
                                },
                                onDragStopped = { commitDrag(); haptics.performHapticFeedback(HapticFeedbackType.GestureEnd) },
                            ))
                    }) else null)
            }
        }
        // How many songs and how long, at the foot.
        if (!list.isNullOrEmpty()) item(key = "footer") {
            Text(pluralStringResource(R.plurals.album_tracks_count, list.size, list.size, formatDurationWords(list.sumOf { it.track.durationMs.toLong() })), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.contentMaxWidth().padding(start = 20.dp, end = 20.dp, top = 14.dp))
        }
    }
    if (editing) app.hocket.ui.components.MenuDialogHost(app.hocket.ui.components.MenuDialog.EditPlaylist(p.id), onDone = { editing = false })
    if (playlistSheet) ActionSheet(target, shown, p.owner, onDismiss = { playlistSheet = false },
        // Choosing songs starts here (a long press on one does too).
        extras = if (entries.isNullOrEmpty()) emptyList() else listOf(app.hocket.ui.components.SongMenuExtra(resources.getString(R.string.detail_select), HocketIcons.Filled.SelectAll,
            onClick = { selectMode = true }, testTag = "playlist.selectSongs")))
}

/** An album's notes, in their card: three lines, then the rest behind More (tapping anywhere on the card toggles). */
@Composable
private fun DetailNotes(text: String, padding: PaddingValues, modifier: Modifier = Modifier) {
    var expanded by rememberSaveable(text) { mutableStateOf(false) }
    var overflows by remember(text) { mutableStateOf(false) }
    Column(modifier.fillMaxWidth().clickable(enabled = overflows || expanded, onClickLabel = stringResource(if (expanded) R.string.detail_notes_less else R.string.detail_notes_more)) { expanded = !expanded }.padding(padding).testTag("album.notes")) {
        Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = if (expanded) Int.MAX_VALUE else 3,
            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis, onTextLayout = { if (!expanded) overflows = it.hasVisualOverflow })
        if (overflows || expanded) Text(stringResource(if (expanded) R.string.detail_notes_less else R.string.detail_notes_more), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.primary, modifier = Modifier.align(Alignment.End).padding(top = 2.dp).clearAndSetSemantics { })
    }
}

/** A small pill over a playlist's name (Public, Smart, Read-only). */
@Composable
private fun HeroBadge(text: String) {
    Surface(shape = CircleShape, color = app.hocket.ui.components.segmentColor()) {
        Text(text, style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
    }
}

@Composable
fun GenreDetailScreen(nav: NavHostController, name: String, embedded: Boolean = false) {
    val client = LocalCoreClient.current
    val server by client.account.collectAsStateWithLifecycle()
    val serverId = server?.id ?: return
    var albums by rememberCachedState<List<Album>?>(listOf("detail.genreAlbums", serverId, name)) { null }
    var tracks by rememberCachedState<List<Track>?>(listOf("detail.genreTracks", serverId, name)) { null }
    val libraryGen = rememberLibraryGeneration(name) { change ->
        touches(change, DETAIL_IGNORED) { item -> tracks?.any { it.id == item } != false || albums?.any { it.id == item } != false }
    }
    LaunchedEffect(name, libraryGen) {
        val al = (client.query(Queries.albums("", Page(0u, 200u), app.hocket.core.api.SortOrder.Year, genre = name)) as? QueryResult.Albums)?.data?.items
        val t = (client.query(Queries.tracks("", Page(0u, 500u), app.hocket.core.api.SortOrder.Title, filter = app.hocket.core.api.FilterNode.Rule(app.hocket.core.api.FilterRule(app.hocket.core.api.FilterField.Genre, app.hocket.core.api.FilterOp.Is, app.hocket.core.api.FilterValue.Text(name))))) as? QueryResult.Tracks)?.data?.items
        albums = al ?: albums ?: emptyList()
        tracks = t ?: tracks ?: emptyList()
    }
    val context = Commands.genreContext(serverId, name)
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    val al = albums
    val tr = tracks
    // The genre's name is known up front: the bar shows it at once, the rest loads under it.
    val settings by client.settings.collectAsStateWithLifecycle()
    val allPins = app.hocket.ui.screens.library.LibraryPins.parse(settings[app.hocket.core.SettingKeys.LIBRARY_PINS]?.value)
    val pinned = allPins.any { it.kind == "genre" && it.id == name }
    DetailScaffold(nav, embedded, name, al?.firstOrNull()?.coverArt, immersive = false, loading = al == null || tr == null, barActions = {
        // Genres have no registry menu: pinning is the genre page's own toggle.
        // A full Library can still unpin, not pin.
        DetailBarButton(if (pinned) HocketIcons.Filled.PushPin else HocketIcons.Outlined.PushPin, stringResource(if (pinned) R.string.library_pin_remove else R.string.library_pin_add),
            onClick = { app.hocket.ui.screens.library.LibraryPins.toggle(client, app.hocket.ui.screens.library.PinKind.Genre, name) }, enabled = pinned || app.hocket.ui.screens.library.LibraryPins.canPin(allPins), modifier = Modifier.testTag("genre.pin"))
    }, below = {
        tr?.let { HeroLine(pluralStringResource(R.plurals.library_count_songs, it.size, it.size), Modifier.padding(top = 8.dp)) }
    }, heroActions = {
        HeroPlayButton(onClick = { client.dispatch(Commands.playContext(context)) })
        HeroShuffleButton(onClick = { client.dispatch(Commands.playContext(context, shuffle = true)) })
    }) {
        if (al == null || tr == null) return@DetailScaffold
        if (al.isEmpty() && tr.isEmpty()) {
            item(key = "empty") { EmptyState(stringResource(R.string.empty_genre_title), stringResource(R.string.empty_genre_body)) }
            return@DetailScaffold
        }
        if (al.isNotEmpty()) {
            item(key = "h.albums") { DetailSectionHead(stringResource(R.string.genre_albums), Modifier.padding(top = 20.dp)) }
            item(key = "albums") { ReleaseShelf(al, onOpen = { nav.navigate(Route.Album(it.id)) }, onPlay = { a -> client.dispatch(Commands.playContext(Commands.albumContext(a.serverId, a.id, a.name))) }, modifier = Modifier.padding(top = 4.dp)) { it.artist.orEmpty() } }
        }
        item(key = "h.songs") { DetailSectionHead(stringResource(R.string.genre_songs), Modifier.padding(top = 20.dp)) }
        itemsIndexed(tr, key = { _, t -> t.id }, contentType = { _, _ -> "track" }) { i, t ->
            TrackRow(t.toSummary(), onClick = { client.dispatch(Commands.playContext(context, startIndex = i)) }, onMore = { songMenu.open(t.toSummary()) }, segment = i to tr.size, modifier = Modifier.segmentItem(i))
        }
    }
}
