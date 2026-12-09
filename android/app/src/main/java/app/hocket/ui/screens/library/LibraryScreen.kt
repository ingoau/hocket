package app.hocket.ui.screens.library

import app.hocket.ui.components.DragSelectHost
import app.hocket.ui.components.FastScrollbar
import app.hocket.ui.components.ProvideDragSelectHost
import app.hocket.ui.components.lazyListDragSelect
import app.hocket.ui.components.rememberCoreSelectionDrag
import app.hocket.ui.components.MenuDialog
import app.hocket.ui.components.MenuDialogHost
import app.hocket.ui.components.NewPlaylistRow
import app.hocket.ui.components.PlaylistFolderMenu
import app.hocket.core.PlaylistFolder
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.nav.ScrollToTopOnReselect
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.height
import app.hocket.ui.components.ListPaneWidth
import app.hocket.ui.components.TwoPaneMinWidth
import app.hocket.ui.components.maxWidthListPadding
import app.hocket.ui.components.adaptiveColumns
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MediumFlexibleTopAppBar
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.foundation.layout.offset
import androidx.compose.ui.res.pluralStringResource
import kotlin.math.roundToInt
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.navigation.NavHostController
import app.hocket.R
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import app.hocket.ui.nav.AccountButton
import app.hocket.ui.nav.NavItem
import app.hocket.ui.nav.icon
import app.hocket.ui.nav.route
import app.hocket.ui.nav.label
import app.hocket.ui.nav.BottomContentInset
import app.hocket.core.Commands
import app.hocket.core.ref
import app.hocket.core.Queries
import app.hocket.core.api.Filter
import app.hocket.core.api.FilterField
import app.hocket.core.api.FilterNode
import app.hocket.core.api.FilterOp
import app.hocket.core.api.FilterRule
import app.hocket.core.api.FilterValue
import app.hocket.core.api.Genre
import app.hocket.core.api.Playlist
import app.hocket.core.api.QueryResult
import app.hocket.core.api.SortOrder
import app.hocket.core.client.AlbumListKey
import app.hocket.core.client.ArtistListKey
import app.hocket.core.client.SelectionKind
import app.hocket.core.client.TrackListKey
import app.hocket.core.toSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.rememberCachedState
import app.hocket.ui.components.AlbumCard
import app.hocket.ui.components.EmptyState
import app.hocket.ui.components.GenreRow
import app.hocket.ui.components.PlaylistFolderRow
import app.hocket.ui.components.PlaylistRow
import app.hocket.ui.rememberPlaylistNamer
import app.hocket.core.PlaylistFolders
import app.hocket.ui.components.SelectionDrawer
import app.hocket.ui.components.TrackRow
import app.hocket.ui.components.AlbumCardSkeleton
import app.hocket.ui.components.ShimmerHost
import app.hocket.ui.components.TrackRowSkeleton
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.unit.Dp
import app.hocket.ui.nav.Route
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.toShape
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridItemSpanScope
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.items as gridItems
import androidx.compose.runtime.produceState
import app.hocket.core.api.Album
import app.hocket.core.api.Artist
import app.hocket.core.api.Track
import app.hocket.ui.components.ArtistCard
import app.hocket.ui.components.ArtistCardSkeleton

@Composable
fun sortLabel(sort: SortOrder): String = when (sort) {
    SortOrder.Default -> stringResource(R.string.sort_default); SortOrder.Title -> stringResource(R.string.sort_title); SortOrder.Artist -> stringResource(R.string.sort_artist)
    SortOrder.Album -> stringResource(R.string.sort_album); SortOrder.Year -> stringResource(R.string.sort_year); SortOrder.DateAdded -> stringResource(R.string.sort_date_added)
    SortOrder.Rating -> stringResource(R.string.sort_rating); SortOrder.PlayCount -> stringResource(R.string.sort_play_count); SortOrder.Duration -> stringResource(R.string.sort_duration)
    SortOrder.Random -> stringResource(R.string.sort_random); SortOrder.Bpm -> stringResource(R.string.sort_bpm); SortOrder.Energy -> stringResource(R.string.sort_energy)
    SortOrder.AlbumCount -> stringResource(R.string.sort_album_count); SortOrder.SongCount -> stringResource(R.string.sort_song_count)
}

/** What a wide layout shows in its detail pane. */
sealed interface DetailTarget {
    data class Album(val id: String) : DetailTarget
    data class Artist(val id: String) : DetailTarget
    data class Playlist(val id: String) : DetailTarget
    data class Genre(val name: String) : DetailTarget
}

/**
 * A library list with nothing in it: still filling while a sync runs, or else really empty, in the
 * list's own words ([title], [body]).
 */
@Composable
internal fun EmptyLibrary(@StringRes title: Int, @StringRes body: Int, modifier: Modifier = Modifier) {
    val sync by LocalCoreClient.current.syncProgress.collectAsStateWithLifecycle()
    if (sync?.finished == false) EmptyState(stringResource(R.string.empty_library_syncing_title), stringResource(R.string.empty_library_syncing_body), modifier)
    else EmptyState(stringResource(title), stringResource(body), modifier)
}

/** How many skeleton rows a paged list shows before its total is known. */
private const val SKELETON_COUNT = 12

/**
 * Album grids: two columns on phones, 150 dp cells (as many as fit) on wider panes, like Navic.
 */
internal val AlbumGridCells: GridCells = object : GridCells {
    private val adaptive = GridCells.Adaptive(150.dp)
    override fun androidx.compose.ui.unit.Density.calculateCrossAxisCellSizes(availableSize: Int, spacing: Int): List<Int> {
        if (availableSize.toDp() >= 480.dp) return with(adaptive) { calculateCrossAxisCellSizes(availableSize, spacing) }
        val cell = (availableSize - spacing) / 2
        return listOf(cell, availableSize - spacing - cell)
    }
}

/** The grid's edge padding: with each card's 6 dp inner padding, Navic's 16 dp margin. */
private val GRID_EDGE = 10.dp

/** Grid padding: 10 dp at the edges plus each card's 6 dp inner padding is Navic's 16 dp margin; 12 dp between covers. */
internal fun albumGridPadding(top: Dp, bottom: Dp) = PaddingValues(start = GRID_EDGE, end = GRID_EDGE, top = top + 8.dp, bottom = bottom)

private val fullSpan: LazyGridItemSpanScope.() -> GridItemSpan = { GridItemSpan(maxLineSpan) }

/**
 * A list's top line: how many it holds (blank until known) and its sort chip. Tag `library.sortBar`.
 * [start] lines the count up with the rows under it (grids have their own edge padding).
 */
@Composable
private fun ListSortBar(count: String?, control: SortControl, start: Dp = 16.dp) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = start, end = 12.dp, top = 4.dp).testTag("library.sortBar"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(count.orEmpty(), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f))
        SortChip(control.sort, control.options, control.onSort)
    }
}

/**
 * A grid list's top: its count and sort chip, then its pins as the first cards (each marked; the
 * full list, which follows, leaves them out). The bar sits 6 dp in, to line up with the cards' art.
 */
private fun <T> LazyGridScope.gridTop(count: String?, control: SortControl, pinned: List<T>, key: (T) -> String, card: @Composable (T) -> Unit) {
    item(key = "sort", span = fullSpan, contentType = "header") { ListSortBar(count, control, start = 6.dp) }
    gridItems(pinned, key = { "pinned." + key(it) }, contentType = { "pinned" }) { card(it) }
}

/**
 * The Genres list's top: Pinned and Recent as rows (each hidden when empty, at most a few), then the
 * full list's header with its sort chip. Group rows are keyed apart from the full list's, which may
 * hold the same items.
 */
private fun <T> LazyListScope.listGroups(groups: ListGroups<T>, allTitle: Int, control: SortControl, key: (T) -> String, row: @Composable (T, List<T>) -> Unit) {
    if (groups.pinned.isNotEmpty()) {
        item(key = "pinned.h", contentType = "header") { ListHeader(stringResource(R.string.library_group_pinned), Modifier.testTag("library.group.pinned")) }
        items(groups.pinned, key = { "pinned." + key(it) }) { Box(Modifier.animateItem()) { row(it, groups.pinned) } }
    }
    if (groups.recent.isNotEmpty()) {
        item(key = "recent.h", contentType = "header") { ListHeader(stringResource(R.string.library_group_recent), Modifier.testTag("library.group.recent")) }
        items(groups.recent, key = { "recent." + key(it) }) { Box(Modifier.animateItem()) { row(it, groups.recent) } }
    }
    item(key = "all.h", contentType = "header") {
        ListHeader(stringResource(allTitle), Modifier.testTag("library.group.all")) { SortChip(control.sort, control.options, control.onSort) }
    }
}

/**
 * [fresh], or while it isn't [known] yet the last value that was: a list whose query changes keeps
 * showing the previous rows until the new ones arrive.
 */
@Composable
private fun <S : Any> carryOver(fresh: S, known: (S) -> Boolean): S {
    val last = remember { arrayOfNulls<Any>(1) }
    val isKnown = known(fresh)
    SideEffect { if (isKnown) last[0] = fresh }
    @Suppress("UNCHECKED_CAST")
    return if (isKnown) fresh else (last[0] as S?) ?: fresh
}

@Composable
internal fun AlbumsTab(serverId: String, control: SortControl, open: (DetailTarget) -> Unit, topPadding: Dp = 0.dp) {
    val client = LocalCoreClient.current
    val sort = control.sort
    // The pins lead and the paged list leaves them out, so none shows twice.
    val pinnedIds = rememberPinnedIds(PinKind.Album)
    val pinned = rememberPinnedItems(PinKind.Album) { id -> (client.query(Queries.album(id)) as? QueryResult.AlbumDetail)?.data }
    // The query leaves out the pins shown (not the ids alone, which change before their items
    // arrive: a just-pinned item would drop out of the list before it shows at the top).
    val shownPins = remember(pinned) { pinned.map { it.id } }
    val key = remember(serverId, sort, shownPins) { AlbumListKey(serverId, sort.order, sort.coreDescending, exclude = shownPins) }
    val fresh by client.albumPages.state(key).collectAsStateWithLifecycle()
    // A pin added or removed is a new query: the grid keeps the last one until it has its rows,
    // rather than going back to skeletons (and losing its place).
    val state = carryOver(fresh) { it.known }
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Albums
    LaunchedEffect(key, fresh.generation) { client.albumPages.ensure(key, 0) }
    val listed = remember(serverId, sort, shownPins) { Commands.albumsList(sort.order, sort.coreDescending, shownPins, serverId) }
    SelectableList(SelectionKind.Albums, listed, if (fresh.known) fresh.total + shownPins.size else -1)
    if (state.known && state.total == 0 && pinnedIds.isEmpty()) { EmptyLibrary(R.string.empty_albums_title, R.string.empty_albums_body, Modifier.padding(top = topPadding)); return }
    val grid = rememberLazyGridState()
    ScrollToTopOnReselect(grid)
    KeepTopAsItemsArrive(pinned.size, { grid.firstVisibleItemIndex == 0 && grid.firstVisibleItemScrollOffset == 0 }) { grid.requestScrollToItem(0) }
    @Composable fun Card(album: Album, pin: Boolean = false) = AlbumCard(
        album, onClick = { open(DetailTarget.Album(album.id)) }, modifier = Modifier.testTag("library.album"),
        selected = selecting && selection.contains(album.id), selectionActive = selecting, onToggleSelect = { client.toggleSelected(SelectionKind.Albums, album.id) }, pinned = pin,
    )
    val count = if (state.known) (state.total + pinned.size).let { pluralStringResource(R.plurals.library_count_albums, it, it) } else null
    Box(Modifier.fillMaxSize()) {
        LazyVerticalGrid(columns = AlbumGridCells, state = grid, contentPadding = albumGridPadding(topPadding, BottomContentInset), modifier = Modifier.fillMaxSize()) {
            gridTop(count, control, pinned, { it.id }) { Card(it, pin = true) }
            // Until the total is known, a screenful of skeletons; items are keyed by position so a
            // skeleton turns into its card in place (no remove and insert as pages arrive).
            val total = if (state.known) state.total else SKELETON_COUNT
            items(total, contentType = { i -> if (state.item(i, client.albumPages.pageSize) == null) "skeleton" else "album" }) { i ->
                val album = state.item(i, client.albumPages.pageSize)
                if (state.known) SideEffect { client.albumPages.ensure(key, i) }
                if (album == null) AlbumCardSkeleton() else Card(album)
            }
        }
        FastScrollbar(grid, Modifier.align(Alignment.TopEnd), top = topPadding, bottom = BottomContentInset)
    }
}

/** Artists as a grid of round images, in the core's order (name, album or song count, plays, date added, shuffle), the pinned ones first. */
@Composable
internal fun ArtistsTab(serverId: String, control: SortControl, open: (DetailTarget) -> Unit, topPadding: Dp = 0.dp) {
    val client = LocalCoreClient.current
    val sort = control.sort
    // The pins lead and the paged list leaves them out, so none shows twice.
    val pinnedIds = rememberPinnedIds(PinKind.Artist)
    val pinned = rememberPinnedItems(PinKind.Artist) { id -> (client.query(Queries.artist(id)) as? QueryResult.ArtistDetail)?.data }
    // The query leaves out the pins shown (not the ids alone, which change before their items
    // arrive: a just-pinned item would drop out of the list before it shows at the top).
    val shownPins = remember(pinned) { pinned.map { it.id } }
    val key = remember(serverId, sort, shownPins) { ArtistListKey(serverId, sort.order, sort.coreDescending, exclude = shownPins) }
    val fresh by client.artistPages.state(key).collectAsStateWithLifecycle()
    // A pin added or removed is a new query: the grid keeps the last one until it has its rows,
    // rather than going back to skeletons (and losing its place).
    val state = carryOver(fresh) { it.known }
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Artists
    LaunchedEffect(key, fresh.generation) { client.artistPages.ensure(key, 0) }
    val listed = remember(serverId, sort, shownPins) { Commands.artistsList(sort.order, sort.coreDescending, shownPins, serverId) }
    SelectableList(SelectionKind.Artists, listed, if (fresh.known) fresh.total + shownPins.size else -1)
    if (state.known && state.total == 0 && pinnedIds.isEmpty()) { EmptyLibrary(R.string.empty_artists_title, R.string.empty_artists_body, Modifier.padding(top = topPadding)); return }
    val grid = rememberLazyGridState()
    ScrollToTopOnReselect(grid)
    KeepTopAsItemsArrive(pinned.size, { grid.firstVisibleItemIndex == 0 && grid.firstVisibleItemScrollOffset == 0 }) { grid.requestScrollToItem(0) }
    @Composable fun Card(artist: Artist, pin: Boolean = false) = ArtistCard(artist, onClick = { open(DetailTarget.Artist(artist.id)) }, modifier = Modifier.testTag("library.artist"),
        selected = selecting && selection.contains(artist.id), selectionActive = selecting, onToggleSelect = { client.toggleSelected(SelectionKind.Artists, artist.id) }, pinned = pin)
    val count = if (state.known) (state.total + pinned.size).let { pluralStringResource(R.plurals.library_count_artists, it, it) } else null
    Box(Modifier.fillMaxSize()) {
        LazyVerticalGrid(columns = AlbumGridCells, state = grid, contentPadding = albumGridPadding(topPadding, BottomContentInset), modifier = Modifier.fillMaxSize().testTag("library.artists")) {
            gridTop(count, control, pinned, { it.id }) { Card(it, pin = true) }
            val total = if (state.known) state.total else SKELETON_COUNT
            items(total, contentType = { i -> if (state.item(i, client.artistPages.pageSize) == null) "skeleton" else "artist" }) { i ->
                val artist = state.item(i, client.artistPages.pageSize)
                if (state.known) SideEffect { client.artistPages.ensure(key, i) }
                if (artist == null) ArtistCardSkeleton() else Card(artist)
            }
        }
        FastScrollbar(grid, Modifier.align(Alignment.TopEnd), top = topPadding, bottom = BottomContentInset)
    }
}

/**
 * Playlists (one whole list, sorted here), the pinned ones first. With playlist folders on
 * ([rememberPlaylistNamer]) the list is one [folder] of the tree: its folders (opened with
 * [openFolder]), then its playlists in the list's sort; pins lead only at the root, wherever their
 * folder (which their row names), and aren't listed again below.
 */
@Composable
internal fun PlaylistsTab(serverId: String, control: SortControl, open: (DetailTarget) -> Unit, topPadding: Dp = 0.dp, folder: List<String> = emptyList(), openFolder: (List<String>) -> Unit = {}) {
    val client = LocalCoreClient.current
    val libraryGen = rememberSettledGeneration(tables = setOf("playlists"))
    var playlists by rememberCachedState<List<Playlist>?>(listOf("library.playlists", serverId)) { null }
    LaunchedEffect(serverId, libraryGen) {
        if (libraryGen < 0) return@LaunchedEffect
        playlists = (client.query(Queries.playlists(serverId)) as? QueryResult.Playlists)?.data ?: playlists ?: emptyList()
    }
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Playlists
    val list = playlists
    val pinnedIds = rememberPinnedIds(PinKind.Playlist)
    val namer = rememberPlaylistNamer()
    val folders = namer.folders
    val atRoot = !folders || folder.isEmpty()
    val sorted = remember(list, control.sort, namer) { list?.let { sortPlaylists(it, control.sort, namer) } }
    // With folders on: this folder of the tree (null once nothing is left in it).
    val level = remember(sorted, folders, folder) { if (folders && sorted != null) PlaylistFolders.tree(sorted) { it.name }.find(folder) else null }
    val pinned = remember(list, pinnedIds, atRoot) {
        val byId = list.orEmpty().associateBy { it.id }
        if (atRoot) pinnedIds.mapNotNull { byId[it] } else emptyList()
    }
    // The playlists listed after the folders: the pins aren't listed twice.
    val rest = remember(sorted, level, pinned) { pinned.mapTo(HashSet()) { it.id }.let { ids -> (level?.items ?: sorted)?.filter { it.id !in ids } } }
    // New playlist (inside a folder, in it; the folder it goes in, fixed when it opens) and a folder's
    // menu (a long press on its row).
    var creating by remember { mutableStateOf<List<String>?>(null) }
    var folderMenu by remember { mutableStateOf<PlaylistFolder<Playlist>?>(null) }
    creating?.let { inFolder -> MenuDialogHost(MenuDialog.NewPlaylist(inFolder), onDone = { creating = null }) }
    folderMenu?.let { f -> PlaylistFolderMenu(f.path, f.count, onDismiss = { folderMenu = null }) }
    if (list != null && (list.isEmpty() || (folders && level == null))) {
        // This folder may be gone (its last playlist moved out): a new playlist goes to the top level, not back into it.
        EmptyState(stringResource(R.string.empty_playlists_title), stringResource(R.string.empty_playlists_body), Modifier.padding(top = topPadding),
            actionLabel = stringResource(R.string.playlist_new), onAction = { creating = emptyList() })
        return
    }
    val listState = rememberLazyListState()
    ScrollToTopOnReselect(listState)
    KeepTopAsItemsArrive(pinned.size, { listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0 }) { listState.requestScrollToItem(0) }
    @Composable fun Item(p: Playlist, modifier: Modifier, pin: Boolean = false) = PlaylistRow(p, onClick = { open(DetailTarget.Playlist(p.id)) }, modifier = modifier, selected = selecting && selection.contains(p.id),
        selectionActive = selecting, onToggleSelect = { client.toggleSelected(SelectionKind.Playlists, p.id) }, showFolder = pin, pinned = pin)
    val count = (level?.count ?: sorted?.size)?.let { pluralStringResource(R.plurals.library_count_playlists, it, it) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(state = listState, contentPadding = maxWidthListPadding(maxWidth, topPadding, BottomContentInset), modifier = Modifier.fillMaxSize().testTag("library.playlists")) {
            item(key = "sort", contentType = "header") { ListSortBar(count, control) }
            // Pinned: each row names the folder it is in.
            items(pinned, key = { "pinned." + it.id }, contentType = { "playlist" }) { p -> Item(p, Modifier.animateItem().testTag("library.playlist"), pin = true) }
            if (sorted != null) item(key = "new", contentType = "new") { NewPlaylistRow(onClick = { creating = if (folders) folder else emptyList() }, modifier = Modifier.testTag("library.newPlaylist")) }
            if (sorted == null) items(SKELETON_COUNT, contentType = { "skeleton" }) { TrackRowSkeleton() }
            else if (level != null) {
                items(level.folders, key = { "folder." + PlaylistFolders.encodePath(it.path) }, contentType = { "folder" }) { f ->
                    PlaylistFolderRow(f.name, f.count, onClick = { openFolder(f.path) }, modifier = Modifier.animateItem().testTag("library.playlistFolder"), onMenu = { folderMenu = f })
                }
            }
            if (rest != null) items(rest, key = { it.id }, contentType = { "playlist" }) { p -> Item(p, Modifier.animateItem().testTag("library.playlist")) }
        }
        FastScrollbar(listState, Modifier.align(Alignment.TopEnd), top = topPadding, bottom = BottomContentInset)
    }
}

/** The rule of the core's built-in "Available offline" filter (downloaded, or complete in the stream cache). */
fun availableOfflineFilter(filters: List<Filter>): Filter = filters.firstOrNull { it.id == BUILTIN_AVAILABLE_OFFLINE }
    ?: Filter(BUILTIN_AVAILABLE_OFFLINE, "Available offline", FilterNode.All(listOf(FilterNode.Rule(FilterRule(FilterField.AvailableOffline, FilterOp.IsTrue, FilterValue.Bool(true))))), SortOrder.Artist, false, null)

const val BUILTIN_AVAILABLE_OFFLINE = "builtin:available-offline"

/**
 * The songs list over the track page cache, in [sort] order. [offlineOnly] narrows it to the
 * built-in "Available offline" filter (the Available offline page: the bare list). With a [control]
 * (the Songs page) it opens with the [SongsToolbar] (Play, Shuffle, Filter, sort, and a chip per
 * filter of [filters] on), which leaves as the list scrolls down and comes back as it scrolls up.
 */
@Composable
internal fun SongsTab(
    serverId: String,
    sort: SortOrder,
    descending: Boolean,
    nav: NavHostController,
    offlineOnly: Boolean = false,
    topPadding: Dp = 0.dp,
    control: SortControl? = null,
    filters: SongFilters = SongFilters(),
    onFiltersChange: (SongFilters) -> Unit = {},
    bottomOverlayInset: Dp = 0.dp,
) {
    val client = LocalCoreClient.current
    val coreFilters by client.filters.collectAsStateWithLifecycle()
    val effectiveSort = if (sort == SortOrder.Default) SortOrder.Title else sort
    val filterRoot = if (offlineOnly) availableOfflineFilter(coreFilters).root else if (control != null) remember(filters) { filters.toFilterNode() } else null
    val key = remember(serverId, effectiveSort, descending, filterRoot) { TrackListKey(serverId, effectiveSort, descending, filterRoot) }
    val state by client.trackPages.state(key).collectAsStateWithLifecycle()
    val selection by client.selection.collectAsStateWithLifecycle()
    val kind by client.selectionKind.collectAsStateWithLifecycle()
    val nowPlaying by client.nowPlaying.collectAsStateWithLifecycle()
    val selecting = selection.active && kind == SelectionKind.Tracks
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    LaunchedEffect(key, state.generation) { client.trackPages.ensure(key, 0) }
    // The list as shown (filter and sort): rows play and select-all act on by query, loaded or not.
    val listed = remember(serverId, effectiveSort, descending, filterRoot) { Commands.songsList(effectiveSort, descending, filterRoot, serverId) }
    SelectableList(SelectionKind.Tracks, listed, if (state.known) state.total else -1)
    val empty = state.known && state.total == 0
    if (empty && control == null) {
        if (offlineOnly) EmptyState(stringResource(R.string.available_offline_empty_title), stringResource(R.string.available_offline_empty_body), Modifier.padding(top = topPadding))
        else EmptyLibrary(R.string.empty_songs_title, R.string.empty_songs_body, Modifier.padding(top = topPadding))
        return
    }
    val listState = rememberLazyListState()
    val dragHost = remember { DragSelectHost() }
    ScrollToTopOnReselect(listState)
    val toolbar = remember(listState) { ScrollAwayBar(listState) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    val toolbarHeight = if (control != null) with(density) { toolbar.height.toDp() } else 0.dp
    // The part of the toolbar still on screen (it scrolls away): what covers the list's top edge.
    val toolbarShown by remember(toolbar, density, control != null) {
        derivedStateOf { if (control == null) 0.dp else with(density) { (toolbar.height + toolbar.offset).coerceAtLeast(0f).toDp() } }
    }
    // The list's own rows come after the empty state (the only row before them).
    val lead = if (empty) 1 else 0
    fun pageIndexOf(lazyIndex: Int): Int = lazyIndex - lead
    fun trackRefAt(lazyIndex: Int): app.hocket.core.api.TrackRef? {
        val pageIdx = pageIndexOf(lazyIndex)
        if (pageIdx < 0 || !state.known || pageIdx >= state.total) return null
        return state.item(pageIdx, client.trackPages.pageSize)?.ref
    }
    fun isTargetable(lazyIndex: Int): Boolean {
        if (trackRefAt(lazyIndex) != null) return true
        val pageIdx = pageIndexOf(lazyIndex)
        return state.known && pageIdx in 0 until state.total
    }
    fun indexOfTrackId(id: String): Int? {
        val pageSize = client.trackPages.pageSize
        for ((page, items) in state.pages) {
            val offset = items.indexOfFirst { it.id == id }
            if (offset >= 0) return lead + page * pageSize + offset
        }
        return null
    }
    val dragSelect = rememberCoreSelectionDrag(
        client = client,
        kind = SelectionKind.Tracks,
        total = { if (state.known) state.total else 0 },
        itemIdAt = { trackRefAt(it)?.id },
        trackRefAt = ::trackRefAt,
        isTargetable = ::isTargetable,
        indexOfId = ::indexOfTrackId,
        onEnsureRange = { range ->
            if (state.known && state.total > 0) {
                val lo = pageIndexOf(range.first).coerceIn(0, state.total - 1)
                val hi = pageIndexOf(range.last).coerceIn(0, state.total - 1)
                val pageSize = client.trackPages.pageSize
                var page = lo / pageSize
                val endPage = hi / pageSize
                while (page <= endPage) {
                    client.trackPages.ensure(key, page * pageSize)
                    page++
                }
            }
        },
    )
    // When pages finish loading while a drag-select is active, include any tracks that were skeletons.
    LaunchedEffect(state.pages, dragHost.active) {
        if (dragHost.active) dragSelect.reapply()
    }
    val effectiveBottomInset = maxOf(BottomContentInset, bottomOverlayInset)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        ProvideDragSelectHost(host = dragHost) {
            LazyColumn(
                state = listState,
                contentPadding = maxWidthListPadding(maxWidth, topPadding + toolbarHeight, BottomContentInset),
                modifier = Modifier.fillMaxSize().lazyListDragSelect(
                    listState = listState,
                    host = dragHost,
                    callbacks = dragSelect,
                    topEdgeInset = topPadding + toolbarShown,
                    bottomEdgeInset = effectiveBottomInset,
                ).testTag("library.songs"),
            ) {
            if (empty) item(key = "empty") {
                if (!filters.isEmpty) EmptyState(stringResource(R.string.songs_filtered_empty_title), stringResource(R.string.songs_filtered_empty_body),
                    actionLabel = stringResource(R.string.songs_filter_clear_all), onAction = { onFiltersChange(SongFilters()) })
                else EmptyLibrary(R.string.empty_songs_title, R.string.empty_songs_body)
            }
            val count = if (state.known) state.total else SKELETON_COUNT
            items(count, contentType = { i -> if (state.item(i, client.trackPages.pageSize) == null) "skeleton" else "track" }) { i ->
                val track = state.item(i, client.trackPages.pageSize)
                if (state.known) SideEffect { client.trackPages.ensure(key, i) }
                if (track != null) {
                    TrackRow(track.toSummary(), onClick = {
                        // The whole list (filter and sort) from this row, resolved by the core: not just the loaded pages.
                        client.dispatch(Commands.playList(listed, startIndex = i))
                    }, onMore = { songMenu.open(track.toSummary()) }, selected = selecting && selection.contains(track.id), selectionActive = selecting,
                        onToggleSelect = { client.toggleSelected(track.ref) }, nowPlaying = nowPlaying?.track?.id == track.id)
                } else TrackRowSkeleton()
            }
            }
        }
        if (control != null) {
            fun play(shuffle: Boolean) {
                val command = songsToolbarPlay(listed, client.selection.value, client.selectionKind.value, client::selectionTarget, shuffle)
                client.dispatch(command)
                if (command !is app.hocket.core.api.Command.PlayList) client.clearSelection()
            }
            SongsToolbar(
                control, filters, onFiltersChange, toolbarSelectionCount(selection, kind),
                onPlay = { play(false) }, onShuffle = { play(true) },
                modifier = Modifier
                    .padding(maxWidthListPadding(maxWidth, 0.dp, 0.dp))
                    .onSizeChanged { toolbar.height = it.height }
                    .offset { androidx.compose.ui.unit.IntOffset(0, topPadding.roundToPx() + toolbar.offset.roundToInt()) }
                    // It scrolls away under the page's header: cut it off at the header's bottom edge, so its
                    // controls don't show through the header's scrim.
                    .drawWithContent { clipRect(top = -toolbar.offset) { this@drawWithContent.drawContent() } }
                    // Taps and long-presses on the bar's empty parts are the bar's, not the row's under it;
                    // a vertical drag on it still scrolls the list (and the bar with it).
                    .pointerInput(Unit) { detectTapGestures(onTap = {}, onLongPress = {}) }
                    .scrollable(listState, Orientation.Vertical, reverseDirection = true),
            )
        }
        FastScrollbar(listState, Modifier.align(Alignment.TopEnd), top = topPadding, bottom = BottomContentInset)
    }
}

/**
 * Names [list] (what the screen shows, by query) to the client for [kind]'s selection, with its
 * [total] rows (-1 until known): select all then covers every row of it, loaded or not.
 */
@Composable
private fun SelectableList(kind: SelectionKind, list: app.hocket.core.api.ListSource, total: Int) {
    val client = LocalCoreClient.current
    val selectionKind by client.selectionKind.collectAsStateWithLifecycle()
    DisposableEffect(client, list) { onDispose { client.clearSelectionList(list) } }
    LaunchedEffect(client, list, total) { if (total >= 0) client.setSelectionList(kind, list, total) }
    LaunchedEffect(total, selectionKind) { if (total >= 0 && selectionKind == kind) client.setSelectionTotal(total) }
}

/** Genres (one whole list, sorted here), the pinned ones first, then those of the songs played last. */
@Composable
internal fun GenresTab(serverId: String, control: SortControl, open: (DetailTarget) -> Unit, topPadding: Dp = 0.dp) {
    val client = LocalCoreClient.current
    val libraryGen = rememberSettledGeneration(tables = setOf("genres", "tracks"), ignoreTrackRowEdits = true)
    var genres by remember { mutableStateOf<List<Genre>?>(null) }
    LaunchedEffect(serverId, libraryGen) {
        if (libraryGen < 0) return@LaunchedEffect
        genres = (client.query(Queries.genres("")) as? QueryResult.Genres)?.data ?: genres ?: emptyList()
    }
    val list = genres
    val pinnedIds = rememberPinnedIds(PinKind.Genre)
    val history = rememberRecentHistory()
    // The history's songs carry no genre: the most recent ones are looked up whole.
    val played by produceState(emptyList<Track>(), history) {
        if (history == null) return@produceState
        val recent = recentTracks(history.orEmpty(), RECENT_GENRE_SONGS)
        val ids = recent.map { it.id }
        val byId = (client.query(Queries.tracksByIds(recent.map { it.ref })) as? QueryResult.TrackList)?.data.orEmpty().associateBy { it.id }
        value = ids.mapNotNull { byId[it] }
    }
    val sorted = remember(list, control.sort) { list?.let { sortGenres(it, control.sort) } }
    val groups = remember(list, pinnedIds, played) {
        val byName = list.orEmpty().associateBy { it.name }
        ListGroups(pinnedIds.take(PINNED_LIMIT).mapNotNull { byName[it] }, recentGenres(played, list.orEmpty(), RECENT_ROWS, pinnedIds))
    }
    if (list != null && list.isEmpty()) { EmptyLibrary(R.string.empty_genres_title, R.string.empty_genres_body, Modifier.padding(top = topPadding)); return }
    val listState = rememberLazyListState()
    ScrollToTopOnReselect(listState)
    KeepTopAsItemsArrive(groups.pinned.size + groups.recent.size, { listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0 }) { listState.requestScrollToItem(0) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(state = listState, contentPadding = maxWidthListPadding(maxWidth, topPadding, BottomContentInset), modifier = Modifier.fillMaxSize().testTag("library.genres")) {
            listGroups(groups, R.string.library_all_genres, control, { it.name }) { g, _ -> GenreRow(g, onClick = { open(DetailTarget.Genre(g.name)) }) }
            if (sorted == null) items(SKELETON_COUNT, contentType = { "skeleton" }) { TrackRowSkeleton(showArtwork = false) }
            else items(sorted, key = { it.name }, contentType = { "genre" }) { g -> GenreRow(g, onClick = { open(DetailTarget.Genre(g.name)) }, modifier = Modifier.animateItem().testTag("library.genre")) }
        }
        FastScrollbar(listState, Modifier.align(Alignment.TopEnd), top = topPadding, bottom = BottomContentInset)
    }
}

/** How many recently played songs the Genres list looks up for its Recent group. */
private const val RECENT_GENRE_SONGS = 40

/** The library's lists as bottom-bar places of their own. */
enum class LibraryList(@StringRes val title: Int) {
    Albums(R.string.library_albums), Artists(R.string.library_artists), Playlists(R.string.library_playlists), Songs(R.string.library_songs), Genres(R.string.library_genres)
}

/**
 * One library list on its own screen (a bottom-bar place): its top app bar (the title in the word
 * mark, the account button), then the list: its count and sort chip (Songs: its toolbar), its pins, then the rest.
 * The sort is this device's last for the list ([rememberListSort]). [folder]: a playlist folder's
 * page (Playlists only), titled with the folder's name.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryListScreen(nav: NavHostController, list: LibraryList, folder: List<String>? = null) {
    val client = LocalCoreClient.current
    val server by client.account.collectAsStateWithLifecycle()
    val serverId = server?.id ?: return
    val scroll = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    val (sort, setSort) = rememberListSort(list)
    val control = SortControl(sort, list.sortKeys, setSort)
    val sharedArtwork = app.hocket.ui.nav.LocalSharedArtwork.current
    // What the detail pane shows beside the list on a wide content area; saved as text, so it
    // survives rotation.
    var paneTarget by rememberSaveable(stateSaver = DetailTargetSaver) { mutableStateOf<DetailTarget?>(null) }
    fun push(target: DetailTarget) = when (target) {
        is DetailTarget.Album -> nav.navigate(Route.Album(target.id))
        is DetailTarget.Artist -> nav.navigate(Route.Artist(target.id))
        is DetailTarget.Playlist -> nav.navigate(Route.Playlist(target.id))
        is DetailTarget.Genre -> nav.navigate(Route.Genre(target.name))
    }
    // A bottom-bar place of its own is top level; opened from the Library, it has a way back.
    val barItems = app.hocket.ui.nav.LocalShellNavigator.current?.items.orEmpty()
    val own = when (list) {
        LibraryList.Albums -> NavItem.Albums
        LibraryList.Artists -> NavItem.Artists
        LibraryList.Playlists -> NavItem.Playlists
        LibraryList.Songs -> NavItem.Songs
        LibraryList.Genres -> NavItem.Genres
    }
    // A playlist folder is always a page pushed over the list.
    val fromLibrary = folder != null || own !in barItems
    // Playlist folders turned off (on another device, say) with a folder's page open: the page
    // leaves, once the settings are in (not on a restore before they arrive) and while it shows.
    if (folder != null) {
        val settings by client.settings.collectAsStateWithLifecycle()
        val off = settings[app.hocket.core.SettingKeys.LIBRARY_PLAYLIST_FOLDERS]?.let { !PlaylistFolders.enabled(settings) } == true
        val owner = androidx.lifecycle.compose.LocalLifecycleOwner.current
        LaunchedEffect(off, owner) {
            if (off) owner.lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
                if (owner.lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) nav.popBackStack()
            }
        }
    }
    // Songs play where they are tapped: that list has nothing to show beside it.
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val twoPane = list != LibraryList.Songs && maxWidth >= TwoPaneMinWidth
        fun open(target: DetailTarget) {
            if (!twoPane) { push(target); return }
            // No page is pushed, so the flight the card prepared is spent here, not on the next push.
            sharedArtwork?.prepareAll(emptyList())
            // Songs picked on the page in the pane belong to that page: another pick drops them, as
            // leaving the page does on a phone.
            if (target != paneTarget && client.selection.value.active && client.selectionKind.value == SelectionKind.Tracks) client.clearSelection()
            paneTarget = target
        }
        // Narrowed (a rotation, the side panel opening) with something in the pane: carry on with it
        // as its own page rather than drop it. Back stays the list's: the pane isn't a page of its own.
        // (Only while this is the page showing: composed underneath, as the page under a back
        // gesture is, it waits.)
        val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
        LaunchedEffect(twoPane, lifecycle) {
            lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
                val target = paneTarget
                if (!twoPane && target != null) { paneTarget = null; push(target) }
            }
        }
        Row(Modifier.fillMaxSize()) {
            // The list is in a tab of its own: it says whether it's scrolled (for the header's scrim).
            val headerScroll = remember { app.hocket.ui.components.HeaderScroll() }
            androidx.compose.runtime.CompositionLocalProvider(app.hocket.ui.components.LocalHeaderScroll provides headerScroll) {
            Scaffold(
                modifier = (if (twoPane) Modifier.width(ListPaneWidth).fillMaxHeight() else Modifier.fillMaxSize()).nestedScroll(scroll.nestedScrollConnection).testTag("libraryList.${list.name.lowercase()}"),
                topBar = { app.hocket.ui.components.HeaderScrim(scroll, scrolled = { headerScroll.scrolled }, expandOnReselect = true) {
                    app.hocket.ui.components.ContentWidthTopBar { insets -> MediumFlexibleTopAppBar(windowInsets = insets, colors = app.hocket.ui.components.clearTopBarColors(),
                        title = { Text(folder?.lastOrNull() ?: stringResource(list.title), style = app.hocket.ui.brand.brandTitleStyle(), maxLines = 1, modifier = Modifier.semantics { heading() }) },
                        navigationIcon = { if (fromLibrary) IconButton(onClick = { nav.popBackStack() }) { Icon(HocketIcons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.action_back)) } },
                        actions = { AccountButton() },
                        scrollBehavior = scroll,
                    ) }
                } },
            ) { padding ->
                val top = padding.calculateTopPadding()
                // No source filter ("").
                val source = ""
                var drawerPeekPx by remember { androidx.compose.runtime.mutableIntStateOf(0) }
                val drawerPeekDp = with(androidx.compose.ui.platform.LocalDensity.current) { drawerPeekPx.toDp() }
                Box(Modifier.fillMaxSize()) {
                    ShimmerHost {
                        when (list) {
                            LibraryList.Albums -> AlbumsTab(source, control, ::open, top)
                            LibraryList.Artists -> ArtistsTab(source, control, ::open, top)
                            LibraryList.Playlists -> PlaylistsTab(source, control, ::open, top, folder.orEmpty()) { path -> nav.navigate(Route.PlaylistFolder(PlaylistFolders.encodePath(path))) }
                            LibraryList.Songs -> {
                                var filters by rememberSaveable(stateSaver = SongFiltersSaver) { mutableStateOf(SongFilters()) }
                                SongsTab(source, sort.order, sort.coreDescending, nav, topPadding = top, control = control, filters = filters, onFiltersChange = { filters = it },
                                    bottomOverlayInset = drawerPeekDp)
                            }
                            LibraryList.Genres -> GenresTab(serverId, control, ::open, top)
                        }
                    }
                    // Beside the pane this toolbar is for the list's own picks; the pane's page has its own for songs.
                    SelectionDrawer(Modifier.matchParentSize(),
                        kinds = if (twoPane) setOf(SelectionKind.Albums, SelectionKind.Artists, SelectionKind.Playlists) else null,
                        // Songs, Albums and Artists select all by query (the core resolves the rows).
                        onSelectAll = if (list == LibraryList.Songs || list == LibraryList.Albums || list == LibraryList.Artists) ({ client.selectAllListed(); Unit }) else null,
                        onPeekHeight = { drawerPeekPx = it })
                }
            }
            }
            if (twoPane) app.hocket.ui.screens.detail.DetailPane(nav, paneTarget, Modifier.weight(1f).fillMaxHeight())
        }
    }
}

/** The narrowest a library link gets before the four go back to a 2×2 block. */
private val LINK_MIN_WIDTH = 180.dp

/** A [DetailTarget] as text ("album:<id>"), for rememberSaveable. */
internal val DetailTargetSaver = androidx.compose.runtime.saveable.Saver<DetailTarget?, String>(
    save = { t ->
        when (t) {
            null -> null
            is DetailTarget.Album -> "album:" + t.id
            is DetailTarget.Artist -> "artist:" + t.id
            is DetailTarget.Playlist -> "playlist:" + t.id
            is DetailTarget.Genre -> "genre:" + t.name
        }
    },
    restore = { v ->
        val (kind, value) = v.substringBefore(':') to v.substringAfter(':')
        when (kind) {
            "album" -> DetailTarget.Album(value)
            "artist" -> DetailTarget.Artist(value)
            "playlist" -> DetailTarget.Playlist(value)
            "genre" -> DetailTarget.Genre(value)
            else -> null
        }
    },
)

/**
 * Links from the Library to the places its lists don't cover: recent queues, downloads, filters,
 * statistics. An M3 Expressive connected group: four tonal tiles in a 2×2 block, large corners
 * outside and tight ones where the tiles meet, each with its icon in a shape. [joinedAbove]: the
 * group carries on from tiles above it (the Library's Browse), so only its bottom corners are large.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun LibraryLinks(nav: NavHostController, joinedAbove: Boolean = false) {
    val links = listOf(
        NavItem.RecentQueues to MaterialShapes.Cookie6Sided,
        NavItem.Downloads to MaterialShapes.Pill,
        NavItem.Filters to MaterialShapes.Clover4Leaf,
        NavItem.Stats to MaterialShapes.Sunny,
    )
    val openQueues = app.hocket.ui.player.LocalOpenQueues.current
    BoxWithConstraints(Modifier.fillMaxWidth().padding(horizontal = 6.dp)) {
        // A 2×2 block on a phone; one row of four once that fits (never three and one).
        val columns = if (adaptiveColumns(maxWidth, LINK_MIN_WIDTH, GROUP_GAP) >= links.size) links.size else 2
        val rows = (links.size + columns - 1) / columns
        Column(Modifier.fillMaxWidth().testTag("library.links"), verticalArrangement = Arrangement.spacedBy(GROUP_GAP)) {
            links.chunked(columns).forEachIndexed { r, row ->
                // As tall as the tallest tile: a label that wraps (a narrow phone, a large font) grows its row evenly.
                Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(GROUP_GAP)) {
                    row.forEachIndexed { c, (item, iconShape) ->
                        val shape = groupShape(top = r == 0 && !joinedAbove, bottom = r == rows - 1, start = c == 0, end = c == columns - 1)
                        Surface(
                            onClick = { item.route()?.let { nav.navigate(it) { launchSingleTop = true } } ?: openQueues?.invoke() },
                            shape = shape,
                            color = MaterialTheme.colorScheme.surfaceContainer,
                            modifier = Modifier.weight(1f).fillMaxHeight().heightIn(min = 64.dp).testTag("library.link.${item.id}"),
                        ) {
                            Row(Modifier.padding(horizontal = 12.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                                Box(Modifier.size(40.dp).background(MaterialTheme.colorScheme.tertiaryContainer, iconShape.toShape()), contentAlignment = Alignment.Center) {
                                    Icon(item.icon(false), null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onTertiaryContainer)
                                }
                                Spacer(Modifier.width(12.dp))
                                Text(item.label(), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            }
        }
    }
}
