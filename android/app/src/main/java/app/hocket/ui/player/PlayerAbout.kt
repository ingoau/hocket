package app.hocket.ui.player

import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationVector
import androidx.compose.animation.core.AnimationVector1D
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.TwoWayConverter
import androidx.compose.animation.core.VectorizedFiniteAnimationSpec
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.util.lerp
import app.hocket.core.api.Lyrics
import app.hocket.ui.components.BACK_PEEK
import app.hocket.ui.components.ExpandableText
import app.hocket.ui.components.PAGE_MS
import app.hocket.ui.components.PredictiveBackEasing
import app.hocket.ui.components.backPulled
import app.hocket.ui.components.trayPlacement
import app.hocket.ui.lyrics.LyricsPreviewCard
import app.hocket.ui.lyrics.SongLyricsPage
import app.hocket.ui.lyrics.hasWords
import app.hocket.ui.lyrics.rememberLyrics
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ButtonGroupDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import app.hocket.core.ArtworkSizes
import app.hocket.core.ref
import app.hocket.core.api.RelatedTrack
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.Segment
import app.hocket.ui.components.segmentColor
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.AssistChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import app.hocket.ui.icons.HocketIcons
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.api.QueryResult
import app.hocket.core.api.Album
import app.hocket.core.api.ExternalInfo
import app.hocket.core.api.Track
import app.hocket.core.api.TrackSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.RatingStars
import app.hocket.ui.components.formatBytes
import app.hocket.ui.components.formatClock
import java.text.DateFormat
import java.util.Date
import java.util.Locale

/** What the song's details show: the details, or the song's lyrics ([SongLyricsPage]). */
private enum class AboutPage { Info, Lyrics }

/**
 * The song's details in a sheet: from a tap on the player's title or artist line ([track] null: the
 * song playing), or a song menu's "Song info". Its lyrics open over the whole sheet, and back goes
 * back to the details ([PlayerAbout]).
 */
@Composable
internal fun SongInfoSheet(
    onDismiss: () -> Unit,
    testTag: String,
    onOpenAlbum: ((String) -> Unit)?,
    onOpenArtist: ((String) -> Unit)?,
    track: TrackSummary? = null,
    title: String = stringResource(R.string.menu_song_info),
) {
    val backPull = remember { Animatable(0f) }
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheet, modifier = Modifier.trayPlacement().backPulled { backPull.value }.testTag(testTag)) {
        PlayerAbout(Modifier.fillMaxWidth().navigationBarsPadding(), onOpenAlbum = onOpenAlbum, onOpenArtist = onOpenArtist, track = track, title = title, onClose = onDismiss, backPull = backPull, settled = { sheet.currentValue == SheetValue.Expanded })
    }
}

/**
 * The song's details, the content of [SongInfoSheet]: a header (the cover, the title, the artist and
 * album, which go to their pages; with several artists the artist string opens a menu of them), then
 * three tabs as a connected button group. Song: plays and last played, the rating (one adjustable
 * control, tag `rating`), length, track, year and genre as tiles, the album and each of the song's
 * artists as links, how its lyrics start (a tap opens them all, [SongLyricsPage]), the comment.
 * About: what the server adds from Last.fm and MusicBrainz (the album's notes, the artist's
 * biography, similar songs and artists, the two sites). File: format, quality, bitrate, size,
 * ReplayGain, the path and MusicBrainz id (copyable). Fetched once per track; while that loads, the
 * summary's fields show on their own. No other actions.
 *
 * The sheet follows its content's size and snaps to it if that jumps, so what changes its height
 * glides here: from one tab to another, and to the lyrics and back. [backPull] follows a predictive
 * back gesture out of the lyrics, for the sheet to draw in with it. Lyrics that come before the sheet
 * is up ([settled]) are just there: a height changing with every frame would hold up its opening.
 */
@Composable
internal fun PlayerAbout(
    modifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(),
    onOpenAlbum: ((String) -> Unit)? = null,
    onOpenArtist: ((String) -> Unit)? = null,
    track: TrackSummary? = null,
    title: String = stringResource(R.string.player_about_title),
    onClose: (() -> Unit)? = null,
    backPull: Animatable<Float, AnimationVector1D>? = null,
    settled: () -> Boolean = { true },
) {
    val client = LocalCoreClient.current
    val scope = rememberCoroutineScope()
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    // [track] when given (a song menu's "Song info"), otherwise the song playing.
    val summary = track ?: entry?.track
    val id = summary?.id
    val detail by produceState<Track?>(initialValue = null, id, summary?.serverId) {
        value = null
        value = summary?.let { (client.query(Queries.track(it.ref)) as? QueryResult.TrackDetail)?.data }
    }
    val d = detail?.takeIf { it.id == id }
    val albumId = summary?.albumId
    val artistId = summary?.artistId
    val album by produceState<Album?>(initialValue = null, albumId) {
        value = null
        value = albumId?.let { (client.query(Queries.album(it)) as? QueryResult.AlbumDetail)?.data }
    }
    val albumInfo by produceState<ExternalInfo?>(initialValue = null, albumId) {
        value = null
        value = albumId?.let { (client.query(Queries.albumInfo(it)) as? QueryResult.ExternalInfo)?.data }
    }
    val artistInfo by produceState<ExternalInfo?>(initialValue = null, artistId) {
        value = null
        value = artistId?.let { (client.query(Queries.artistInfo(it)) as? QueryResult.ExternalInfo)?.data }
    }
    val similar by produceState<List<RelatedTrack>>(initialValue = emptyList(), id) {
        value = emptyList()
        value = id?.let { (client.query(Queries.related(it, 4)) as? QueryResult.Related)?.data }.orEmpty()
    }
    val lyrics = rememberLyrics(id, pinned = track != null).lyrics?.takeIf { it.hasWords() }

    val pages = remember { SeekableTransitionState(AboutPage.Info) }
    val pageTransition = rememberTransition(pages, label = "aboutPage")
    var page by remember { mutableStateOf(AboutPage.Info) }
    // The song and lyrics being read, as they were opened: the player moving on to its next song
    // doesn't take them away.
    var reading by remember { mutableStateOf<Pair<TrackSummary, Lyrics>?>(null) }
    fun goTo(to: AboutPage) {
        page = to
        scope.launch { pages.animateTo(to) }
    }
    // As a menu's sub-pages ([app.hocket.ui.components.MenuSheet]): the gesture draws the sheet in and
    // scrubs the first part of the way back to the details, letting go plays the rest.
    PredictiveBackHandler(enabled = page == AboutPage.Lyrics) { events ->
        val settle = spring<Float>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMediumLow)
        // Back while the lyrics are still opening goes back from where they are.
        val midSlide = pages.currentState == AboutPage.Info
        val start = if (midSlide) pages.fraction else 1f
        try {
            events.collect { e ->
                val p = PredictiveBackEasing.transform(e.progress)
                backPull?.snapTo(p)
                if (midSlide) pages.seekTo((start * (1f - p * BACK_PEEK)).coerceIn(0f, 1f), AboutPage.Lyrics)
                else pages.seekTo(p * BACK_PEEK, AboutPage.Info)
            }
            scope.launch { backPull?.animateTo(0f, settle) }
            goTo(AboutPage.Info)
        } catch (e: CancellationException) {
            scope.launch { backPull?.animateTo(0f, settle) }
            if (page == AboutPage.Lyrics) scope.launch { pages.animateTo(AboutPage.Lyrics) }
            throw e
        }
    }

    var tab by rememberSaveable { mutableIntStateOf(0) }
    val listState = rememberLazyListState()
    // What a tab or the details had open (an album's notes) is still open on coming back to them.
    val kept = rememberSaveableStateHolder()
    val dot = stringResource(R.string.dot_separator)
    // The tallest the details can be (px; not state: read as a tab's height starts to glide).
    val room = remember { IntArray(1) }
    val foot = contentPadding.calculateBottomPadding() + 32.dp
    val below = with(LocalDensity.current) { foot.roundToPx() }
    pageTransition.AnimatedContent(
        modifier,
        transitionSpec = { slideAcross(forward = targetState == AboutPage.Lyrics) using SizeTransform(clip = false) { _, _ -> tween(PAGE_MS, easing = FastOutSlowInEasing) } },
        contentAlignment = Alignment.TopCenter,
    ) { shownPage ->
        val read = reading
        if (shownPage == AboutPage.Lyrics) {
            if (read != null) SongLyricsPage(read.first, read.second, onBack = { goTo(AboutPage.Info) })
            return@AnimatedContent
        }
        LazyColumn(
            Modifier.fillMaxWidth().layout { measurable, constraints ->
                room[0] = constraints.maxHeight
                val placeable = measurable.measure(constraints)
                layout(placeable.width, placeable.height) { placeable.place(0, 0) }
            }.testTag("player.about"),
            state = listState,
            contentPadding = PaddingValues(top = contentPadding.calculateTopPadding(), bottom = foot),
        ) {
            if (summary == null) return@LazyColumn
            item(key = "head") { AboutHeader(summary, title, onClose, onOpenAlbum, onOpenArtist) }
            item(key = "tabs") {
                val tabs = listOf(R.string.about_tab_song, R.string.about_tab_about, R.string.about_tab_file)
                Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 10.dp).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(ButtonGroupDefaults.ConnectedSpaceBetween)) {
                    tabs.forEachIndexed { i, label ->
                        ToggleButton(
                            checked = tab == i, onCheckedChange = { tab = i },
                            shapes = when (i) { 0 -> ButtonGroupDefaults.connectedLeadingButtonShapes(); tabs.lastIndex -> ButtonGroupDefaults.connectedTrailingButtonShapes(); else -> ButtonGroupDefaults.connectedMiddleButtonShapes() },
                            colors = ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.secondaryContainer, contentColor = MaterialTheme.colorScheme.onSecondaryContainer),
                            modifier = Modifier.weight(1f).heightIn(min = 48.dp).semantics { role = Role.Tab; selected = tab == i }.testTag("player.about.tab.$i"),
                        ) { Text(stringResource(label)) }
                    }
                }
            }
            item(key = "tab") {
                AnimatedContent(
                    tab,
                    // Every tab as wide as the sheet, also one with only a line to say: they slide straight across.
                    Modifier.fillMaxWidth(),
                    transitionSpec = {
                        slideAcross(forward = targetState > initialState) using SizeTransform(clip = false) { _, _ ->
                            // Read once, unobserved: this runs as the list is measured.
                            val top = Snapshot.withoutReadObservation { listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == "tab" }?.offset ?: 0 }
                            // Down to the list's bottom padding, which a tab's content shows through on its way.
                            VisibleHeightSpec((room[0] - top - below).coerceAtLeast(0))
                        }
                    },
                    contentAlignment = Alignment.TopCenter,
                    label = "aboutTab",
                ) { shown ->
                    kept.SaveableStateProvider(shown) {
                        when (shown) {
                            0 -> SongTab(summary, d, album, dot, onOpenAlbum, onOpenArtist, lyrics, settled) { doc -> reading = summary to doc; goTo(AboutPage.Lyrics) }
                            1 -> AboutTab(albumInfo, artistInfo, similar, summary, onOpenArtist)
                            else -> FileTab(d)
                        }
                    }
                }
            }
        }
    }
}

/**
 * One page giving way to the next: in from the end and out to the start going [forward], the other
 * way back, where the old one stays a little longer, so a held back gesture shows both.
 */
private fun slideAcross(forward: Boolean): ContentTransform {
    val spec = tween<IntOffset>(PAGE_MS, easing = FastOutSlowInEasing)
    return (slideInHorizontally(spec) { w -> if (forward) w / 4 else -w / 4 } + fadeIn(tween(PAGE_MS / 2, delayMillis = PAGE_MS / 6)))
        .togetherWith(slideOutHorizontally(spec) { w -> if (forward) -w / 4 else w / 4 } + fadeOut(tween(if (forward) PAGE_MS / 3 else PAGE_MS / 2)))
}

/**
 * A tab's height easing into the next one's, counting only the [room] it has on screen: a tab that
 * runs on below the fold starts and ends at the fold, so the sheet moves for the whole of the glide
 * rather than waiting out the part nobody sees.
 */
private class VisibleHeightSpec(private val room: Int) : FiniteAnimationSpec<IntSize> {
    override fun <V : AnimationVector> vectorize(converter: TwoWayConverter<IntSize, V>): VectorizedFiniteAnimationSpec<V> = object : VectorizedFiniteAnimationSpec<V> {
        private val nanos = PAGE_MS * 1_000_000L

        override fun getDurationNanos(initialValue: V, targetValue: V, initialVelocity: V): Long = nanos

        override fun getValueFromNanos(playTimeNanos: Long, initialValue: V, targetValue: V, initialVelocity: V): V {
            if (playTimeNanos >= nanos) return targetValue
            val from = converter.convertFromVector(initialValue)
            val to = converter.convertFromVector(targetValue)
            val t = FastOutSlowInEasing.transform((playTimeNanos.toFloat() / nanos).coerceIn(0f, 1f))
            return converter.convertToVector(IntSize(to.width, lerp(minOf(from.height, room), minOf(to.height, room), t)))
        }

        override fun getVelocityFromNanos(playTimeNanos: Long, initialValue: V, targetValue: V, initialVelocity: V): V = converter.convertToVector(IntSize.Zero)
    }
}

@Composable
private fun AboutHeader(summary: TrackSummary, title: String, onClose: (() -> Unit)?, onOpenAlbum: ((String) -> Unit)?, onOpenArtist: ((String) -> Unit)?) {
    Column {
        Row(Modifier.fillMaxWidth().padding(start = if (onClose != null) 4.dp else 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            if (onClose != null) IconButton(onClick = onClose, shapes = IconButtonDefaults.shapes()) { Icon(HocketIcons.Filled.Close, stringResource(R.string.about_close)) }
            Artwork(summary.coverArt, ArtworkSizes.LIST, null, Modifier.size(64.dp), RoundedCornerShape(16.dp))
            Column(Modifier.weight(1f)) {
                // The sheet's name for a screen reader; the song's title is what shows.
                Text(summary.title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading(); contentDescription = "$title: ${summary.title}" })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    summary.artist?.let { a -> HeaderArtists(a, summary.trackArtists(), onOpenArtist, Modifier.weight(1f, fill = false)) }
                    summary.album?.let { al ->
                        Text(stringResource(R.string.dot_separator), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(al, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false).heightIn(min = 36.dp).wrapContentHeight().then(if (onOpenAlbum != null && summary.albumId != null) Modifier.clickable(onClickLabel = stringResource(R.string.action_go_to_album)) { onOpenAlbum(summary.albumId!!) } else Modifier))
                    }
                }
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
    }
}

/** One of a song's artists: its library id (when the server gave one) and its name. */
data class TrackArtist(val id: String?, val name: String)

/**
 * The song's artists, in the order the server lists them (the core's `artists`), or without that
 * list the one artist the summary names (its `artistId` and its artist string).
 */
internal fun TrackSummary.trackArtists(): List<TrackArtist> =
    artists?.filter { it.name.isNotBlank() }?.takeIf { it.isNotEmpty() }?.map { TrackArtist(it.id?.takeIf { id -> id.isNotBlank() }, it.name) }
        ?: listOfNotNull(artist?.takeIf { it.isNotBlank() }?.let { TrackArtist(artistId, it) })

/**
 * The header's artist string, as the server gives it ("A feat. B"). A tap goes to the artist's
 * page; with several artists in the library it opens a menu of them to pick from.
 */
@Composable
private fun HeaderArtists(text: String, artists: List<TrackArtist>, onOpenArtist: ((String) -> Unit)?, modifier: Modifier = Modifier) {
    val linked = if (onOpenArtist == null) emptyList() else artists.filter { it.id != null }
    // Closed again with a new song (the header item outlives the track).
    var menu by remember(artists) { mutableStateOf(false) }
    Box(modifier) {
        Text(text, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.heightIn(min = 36.dp).wrapContentHeight().then(when (linked.size) {
                0 -> Modifier
                1 -> Modifier.clickable(onClickLabel = stringResource(R.string.action_go_to_artist)) { onOpenArtist!!(linked[0].id!!) }
                else -> Modifier.clickable(onClickLabel = stringResource(R.string.player_about_choose_artist), role = Role.DropdownList) { menu = true }
            }).testTag("player.about.artist"))
        if (linked.size > 1) DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, shape = RoundedCornerShape(16.dp)) {
            linked.forEachIndexed { i, a ->
                DropdownMenuItem(text = { Text(a.name) }, onClick = { menu = false; onOpenArtist!!(a.id!!) }, modifier = Modifier.testTag("player.about.artist.menu.$i"))
            }
        }
    }
}

/** A song tab link row's avatar: the artist's picture, where the library has one. */
@Composable
private fun artistCover(id: String): String? {
    val client = LocalCoreClient.current
    val cover by produceState<String?>(null, id) {
        value = (client.query(Queries.artist(id)) as? QueryResult.ArtistDetail)?.data?.coverArt
    }
    return cover
}

/** A bento tile: a small label over a value, in a group's segment shape. */
@Composable
private fun Tile(label: String, shape: Shape, modifier: Modifier = Modifier, container: Color = segmentColor(), content: Color = MaterialTheme.colorScheme.onSurface, minHeight: Dp = 88.dp, body: @Composable ColumnScope.() -> Unit) {
    Surface(shape = shape, color = container, contentColor = content, modifier = modifier) {
        Column(Modifier.heightIn(min = minHeight).padding(horizontal = 14.dp, vertical = 14.dp).semantics(mergeDescendants = true) { }, verticalArrangement = Arrangement.SpaceBetween) {
            Text(label, style = MaterialTheme.typography.labelLarge, color = content.copy(alpha = 0.78f))
            body()
        }
    }
}

private val Big = 22.dp
private val Small = 8.dp
private fun corners(ts: Dp = Small, te: Dp = Small, bs: Dp = Small, be: Dp = Small) = RoundedCornerShape(topStart = ts, topEnd = te, bottomStart = bs, bottomEnd = be)

@Composable
private fun TileValue(value: String, suffix: String? = null) {
    Row(verticalAlignment = Alignment.Bottom) {
        Text(value, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        if (suffix != null) Text(suffix, style = MaterialTheme.typography.bodyMedium, color = LocalContentColor.current.copy(alpha = 0.78f), maxLines = 1, modifier = Modifier.padding(start = 2.dp, bottom = 3.dp))
    }
}

@Composable
private fun SongTab(summary: TrackSummary, d: Track?, album: Album?, dot: String, onOpenAlbum: ((String) -> Unit)?, onOpenArtist: ((String) -> Unit)?, lyrics: Lyrics?, settled: () -> Boolean, onOpenLyrics: (Lyrics) -> Unit) {
    val client = LocalCoreClient.current
    val gap = ListItemDefaults.SegmentedGap
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(gap)) {
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(gap)) {
            Tile(stringResource(R.string.player_about_play_count), corners(ts = Big), Modifier.weight(1f).fillMaxHeight(), container = MaterialTheme.colorScheme.primary, content = MaterialTheme.colorScheme.onPrimary, minHeight = 112.dp) {
                Text((d?.playCount ?: 0u).toString(), style = MaterialTheme.typography.displayMedium, fontWeight = FontWeight.Bold)
            }
            Tile(stringResource(R.string.player_about_last_played), corners(te = Big), Modifier.weight(1f).fillMaxHeight(), minHeight = 112.dp) {
                val last = d?.lastPlayed
                if (last == null) TileValue(stringResource(R.string.about_never))
                else Column {
                    TileValue(relativeDay(last.toLong()))
                    Text(DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(last.toLong())), style = MaterialTheme.typography.bodySmall, color = LocalContentColor.current.copy(alpha = 0.78f), maxLines = 1)
                }
            }
        }
        Surface(shape = corners(), color = segmentColor()) {
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 14.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.player_about_rating), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                RatingStars(summary.rating.toInt(), onRate = { client.dispatch(Commands.rateTrack(summary.ref, it)) }, starSize = 26.dp, spacing = 16.dp, tint = MaterialTheme.colorScheme.primary)
            }
        }
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(gap)) {
            Tile(stringResource(R.string.player_about_duration), corners(), Modifier.weight(1f).fillMaxHeight()) { TileValue(formatClock(summary.durationMs)) }
            Tile(stringResource(R.string.player_about_track), corners(), Modifier.weight(1f).fillMaxHeight()) {
                val n = d?.trackNumber?.takeIf { it > 0u }
                if (n == null) TileValue("–")
                else TileValue(n.toString(), listOfNotNull(album?.songCount?.takeIf { it > 0u }?.let { stringResource(R.string.about_of, it.toInt()) }, d.discNumber?.takeIf { it > 0u }?.let { stringResource(R.string.about_disc, it.toInt()) }).joinToString(dot).ifEmpty { null }?.let { " $it" })
            }
        }
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(gap)) {
            Tile(stringResource(R.string.player_about_year), corners(bs = Big), Modifier.weight(1f).fillMaxHeight()) { TileValue(d?.year?.takeIf { it > 0u }?.toString() ?: "–") }
            Tile(stringResource(R.string.player_about_genre), corners(be = Big), Modifier.weight(1f).fillMaxHeight()) { TileValue(d?.genre?.takeIf { it.isNotBlank() } ?: "–") }
        }
        Spacer(Modifier.height(14.dp))
        // The album, then each of the song's artists (by name, to its own page).
        val albumLink = summary.albumId?.takeIf { onOpenAlbum != null }
        val artistLinks = if (onOpenArtist == null) emptyList() else summary.trackArtists().filter { it.id != null }
        val count = (if (albumLink != null) 1 else 0) + artistLinks.size
        albumLink?.let { aid ->
            LinkRow(0, count, stringResource(R.string.player_about_album), summary.album.orEmpty(), Modifier.testTag("player.about.album"), onClick = { onOpenAlbum!!(aid) }) {
                Artwork(summary.coverArt, ArtworkSizes.THUMB, null, Modifier.size(52.dp), RoundedCornerShape(14.dp))
            }
        }
        val first = if (albumLink != null) 1 else 0
        artistLinks.forEachIndexed { i, a ->
            LinkRow(first + i, count, stringResource(R.string.player_about_artist), a.name, Modifier.testTag("player.about.artistLink.$i"), onClick = { onOpenArtist!!(a.id!!) }) {
                Artwork(artistCover(a.id!!), ArtworkSizes.THUMB, null, Modifier.size(52.dp), CircleShape)
            }
        }
        // How the lyrics start. They may come from the server a moment after the rest: a sheet that is up by then makes room.
        val glide = remember(lyrics != null) { settled() }
        AnimatedVisibility(lyrics != null, enter = if (glide) expandVertically(tween(PAGE_MS, easing = FastOutSlowInEasing)) + fadeIn(tween(PAGE_MS)) else EnterTransition.None, exit = ExitTransition.None) {
            lyrics?.let { LyricsPreviewCard(it, RoundedCornerShape(Big), onOpen = { onOpenLyrics(it) }, modifier = Modifier.padding(top = 14.dp)) }
        }
        d?.comment?.takeIf { it.isNotBlank() }?.let { c ->
            Spacer(Modifier.height(14.dp))
            Surface(shape = RoundedCornerShape(Big), color = MaterialTheme.colorScheme.surfaceContainer) {
                Column(Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 16.dp).semantics(mergeDescendants = true) { }) {
                    Text(stringResource(R.string.player_about_comment), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text("“$c”", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 6.dp))
                }
            }
        }
        if (d == null) Text(stringResource(R.string.player_about_loading), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(4.dp))
    }
}

/** A song tab link: its picture, a label over a name, and a chevron; a tap goes to the page. */
@Composable
private fun LinkRow(index: Int, count: Int, label: String, name: String, modifier: Modifier, onClick: () -> Unit, leading: @Composable () -> Unit) {
    Segment(index, count, onClick = onClick, modifier = modifier) {
        Row(Modifier.heightIn(min = 72.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            leading()
            Column(Modifier.weight(1f)) {
                Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Icon(HocketIcons.Filled.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun AboutTab(albumInfo: ExternalInfo?, artistInfo: ExternalInfo?, similar: List<RelatedTrack>, summary: TrackSummary, onOpenArtist: ((String) -> Unit)?) {
    val client = LocalCoreClient.current
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    val parts = buildList<@Composable (Shape) -> Unit> {
        albumInfo?.text?.takeIf { it.isNotBlank() }?.let { text -> add { shape -> TextCard(stringResource(R.string.player_about_album_notes), text, shape) } }
        artistInfo?.text?.takeIf { it.isNotBlank() }?.let { text -> add { shape -> TextCard(stringResource(R.string.player_about_artist_bio), text, shape) } }
        if (similar.isNotEmpty()) add { shape ->
            Surface(shape = shape, color = segmentColor()) {
                Column(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 14.dp, bottom = 12.dp)) {
                    Text(stringResource(R.string.about_similar_songs), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 4.dp, bottom = 10.dp).semantics { heading() })
                    androidx.compose.foundation.layout.BoxWithConstraints {
                        // Two to a row on a phone; more once each still has room for its title.
                        val columns = app.hocket.ui.components.adaptiveColumns(maxWidth, 220.dp, 8.dp)
                        Column { similar.chunked(columns).forEach { row ->
                            Row(Modifier.padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                row.forEach { r ->
                                    val playNext = { client.dispatch(Commands.playNext(listOf(r.track.ref))) }
                                    val playNextLabel = stringResource(R.string.action_play_next)
                                    // Tap plays next; Add to queue (when offered) and Play later are the card's other actions.
                                    val addToQueueLabel = stringResource(R.string.action_label_add_to_queue)
                                    val playLaterLabel = stringResource(R.string.queue_play_later)
                                    val section = app.hocket.ui.components.queueSectionOn()
                                    val more = buildList {
                                        if (section) add(androidx.compose.ui.semantics.CustomAccessibilityAction(addToQueueLabel) { client.dispatch(Commands.addToQueue(listOf(r.track.ref))); true })
                                        add(androidx.compose.ui.semantics.CustomAccessibilityAction(playLaterLabel) { client.dispatch(Commands.playLater(listOf(r.track.ref))); true })
                                    }
                                    Surface(onClick = playNext, shape = RoundedCornerShape(16.dp), color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.weight(1f)
                                        .semantics { contentDescription = "${r.track.title}, ${r.track.artist.orEmpty()}"; onClick(label = playNextLabel) { playNext(); true }; customActions = more }) {
                                        Row(Modifier.heightIn(min = 56.dp).padding(6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                            Artwork(r.track.coverArt, ArtworkSizes.THUMB, null, Modifier.size(44.dp), RoundedCornerShape(12.dp))
                                            Column(Modifier.weight(1f)) {
                                                Text(r.track.title, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                                Text(r.track.artist.orEmpty(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                            }
                                        }
                                    }
                                }
                                repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                            }
                        } }
                    }
                }
            }
        }
        artistInfo?.similarArtists?.takeIf { it.isNotEmpty() }?.let { list -> add { shape ->
            Surface(shape = shape, color = segmentColor()) {
                Column(Modifier.fillMaxWidth().padding(top = 14.dp, bottom = 10.dp)) {
                    Text(stringResource(R.string.player_about_similar_artists), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 16.dp, bottom = 10.dp).semantics { heading() })
                    androidx.compose.foundation.lazy.LazyRow(contentPadding = PaddingValues(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        items(list.size) { i ->
                            val a = list[i]
                            Column(Modifier.width(84.dp).clickable(enabled = onOpenArtist != null) { onOpenArtist?.invoke(a.id) }.padding(vertical = 4.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Artwork(a.coverArt, ArtworkSizes.THUMB, null, Modifier.size(68.dp), CircleShape)
                                Text(a.name, style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
                            }
                        }
                    }
                }
            }
        } }
        val lastFm = artistInfo?.lastFmUrl ?: albumInfo?.lastFmUrl
        // The album's id is a MusicBrainz release, the artist's an artist.
        val mbid = albumInfo?.musicBrainzId?.let { "release/$it" } ?: artistInfo?.musicBrainzId?.let { "artist/$it" }
        if (lastFm != null || mbid != null) add { shape ->
            Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
                val tonal = ButtonDefaults.filledTonalButtonColors()
                lastFm?.let { url -> FilledTonalButton(onClick = { runCatching { uri.openUri(url) } }, colors = tonal, shape = if (mbid != null) corners(bs = Big) else corners(bs = Big, be = Big), modifier = Modifier.weight(1f).heightIn(min = 56.dp)) { Text("Last.fm"); Spacer(Modifier.width(8.dp)); Icon(HocketIcons.Filled.OpenInNew, null, Modifier.size(18.dp)) } }
                mbid?.let { m -> FilledTonalButton(onClick = { runCatching { uri.openUri("https://musicbrainz.org/$m") } }, colors = tonal, shape = if (lastFm != null) corners(be = Big) else corners(bs = Big, be = Big), modifier = Modifier.weight(1f).heightIn(min = 56.dp)) { Text("MusicBrainz"); Spacer(Modifier.width(8.dp)); Icon(HocketIcons.Filled.OpenInNew, null, Modifier.size(18.dp)) } }
            }
        }
    }
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
        if (parts.isEmpty()) Text(stringResource(R.string.about_nothing), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(8.dp))
        parts.forEachIndexed { i, part -> part(when { parts.size == 1 -> RoundedCornerShape(Big); i == 0 -> corners(ts = Big, te = Big); i == parts.lastIndex -> corners(bs = Big, be = Big); else -> corners() }) }
        if (albumInfo != null || artistInfo != null) Text(stringResource(R.string.player_about_source), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 4.dp, top = 8.dp))
    }
}

/** A titled card of server-provided text, a few rows of it until tapped. */
@Composable
private fun TextCard(title: String, text: String, shape: Shape) {
    Surface(shape = shape, color = segmentColor()) { ExpandableText(text, title = title, padding = PaddingValues(16.dp)) }
}

@Composable
private fun FileTab(d: Track?) {
    val gap = ListItemDefaults.SegmentedGap
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(gap)) {
        if (d == null) { Text(stringResource(R.string.player_about_loading), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(4.dp)); return@Column }
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(gap)) {
            Tile(stringResource(R.string.player_about_format), corners(ts = Big), Modifier.weight(1f).fillMaxHeight(), container = MaterialTheme.colorScheme.secondaryContainer, content = MaterialTheme.colorScheme.onSecondaryContainer, minHeight = 112.dp) {
                Column {
                    Text(d.suffix?.uppercase(Locale.ROOT) ?: "–", style = MaterialTheme.typography.displaySmall, fontWeight = FontWeight.Bold, maxLines = 1)
                    d.contentType?.let { Text(it, style = MaterialTheme.typography.bodySmall, maxLines = 1) }
                }
            }
            Tile(stringResource(R.string.about_quality), corners(te = Big), Modifier.weight(1f).fillMaxHeight(), minHeight = 112.dp) {
                Column {
                    TileValue(d.bitDepth?.takeIf { it > 0u }?.let { stringResource(R.string.player_about_bit_depth_value, it.toInt()) } ?: d.sampleRate?.let { stringResource(R.string.player_about_sample_rate_value, kilo(it.toInt())) } ?: "–")
                    Text(listOfNotNull(d.sampleRate?.takeIf { it > 0u && d.bitDepth != null }?.let { stringResource(R.string.player_about_sample_rate_value, kilo(it.toInt())) }, d.channels?.takeIf { it > 0u }?.let { pluralStringResource(R.plurals.about_channels, it.toInt(), it.toInt()) }).joinToString(stringResource(R.string.dot_separator)),
                        style = MaterialTheme.typography.bodySmall, color = LocalContentColor.current.copy(alpha = 0.78f), maxLines = 1)
                }
            }
        }
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(gap)) {
            Tile(stringResource(R.string.player_about_bitrate), corners(), Modifier.weight(1f).fillMaxHeight()) { TileValue(d.bitRate?.takeIf { it > 0u }?.toString() ?: "–", d.bitRate?.takeIf { it > 0u }?.let { " " + stringResource(R.string.about_kbps) }) }
            Tile(stringResource(R.string.player_about_size), corners(), Modifier.weight(1f).fillMaxHeight()) {
                val size = d.sizeBytes?.takeIf { it > 0.0 }?.let { formatBytes(it) }
                val (n, unit) = size?.split(' ', limit = 2)?.let { it[0] to it.getOrNull(1) } ?: ("–" to null)
                TileValue(n, unit?.let { " $it" })
            }
        }
        val rg = d.replayGain
        val last = listOfNotNull(d.path?.takeIf { it.isNotBlank() }, d.musicBrainzId?.takeIf { it.isNotBlank() }).isEmpty()
        if (rg?.trackGainDb != null || rg?.albumGainDb != null) Tile(stringResource(R.string.about_replaygain), if (last) corners(bs = Big, be = Big) else corners(), Modifier.fillMaxWidth(), minHeight = 64.dp) {
            Text(listOfNotNull(
                rg.trackGainDb?.let { g -> stringResource(R.string.about_rg_track, db(g)) + (rg.trackPeak?.let { p -> stringResource(R.string.about_rg_peak, String.format(Locale.getDefault(), "%.2f", p)) } ?: "") },
                rg.albumGainDb?.let { g -> stringResource(R.string.about_rg_album, db(g)) },
            ).joinToString(stringResource(R.string.dot_separator)), style = MaterialTheme.typography.bodyLarge)
        }
        d.path?.takeIf { it.isNotBlank() }?.let { path ->
            CopyTile(stringResource(R.string.about_path), path, if (d.musicBrainzId.isNullOrBlank()) corners(bs = Big, be = Big) else corners(), stringResource(R.string.about_copy_path)) { clipboard.setText(androidx.compose.ui.text.AnnotatedString(path)) }
        }
        d.musicBrainzId?.takeIf { it.isNotBlank() }?.let { id ->
            CopyTile(stringResource(R.string.about_mbid), id, corners(bs = Big, be = Big), stringResource(R.string.about_copy_mbid)) { clipboard.setText(androidx.compose.ui.text.AnnotatedString(id)) }
        }
    }
}

@Composable
private fun CopyTile(label: String, value: String, shape: Shape, copyLabel: String, onCopy: () -> Unit) {
    Surface(shape = shape, color = segmentColor()) {
        Row(Modifier.fillMaxWidth().heightIn(min = 72.dp).padding(start = 14.dp, end = 4.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f)) {
                Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(value, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 2.dp))
            }
            FilledTonalIconButton(onClick = onCopy, shapes = IconButtonDefaults.shapes()) { Icon(HocketIcons.Filled.ContentCopy, copyLabel) }
        }
    }
}

/** "Thursday" within the week, "Today", or the date further back. */
@Composable
private fun relativeDay(epochMs: Long): String {
    val days = ((System.currentTimeMillis() - epochMs) / 86_400_000L)
    return when {
        days < 1 && android.text.format.DateUtils.isToday(epochMs) -> stringResource(R.string.about_today)
        days < 7 -> java.text.SimpleDateFormat("EEEE", Locale.getDefault()).format(Date(epochMs))
        else -> DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(epochMs))
    }
}

private fun db(g: Double): String = String.format(Locale.getDefault(), "%+.1f dB", g).replace('-', '−')

@Composable
private fun DetailRow(label: String, value: String, link: Pair<String, () -> Unit>? = null) {
    // One item for a screen reader: "Album, Trench" (and "Go to album" where it links).
    val base = Modifier.fillMaxWidth().heightIn(min = 48.dp)
    Row(
        (if (link != null) base.clickable(onClickLabel = link.first, onClick = link.second) else base)
            .semantics(mergeDescendants = true) { }
            .padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.4f))
        Text(value, style = MaterialTheme.typography.bodyLarge, maxLines = 4, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(0.6f))
        if (link != null) Icon(HocketIcons.Filled.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 4.dp))
    }
}

/** A titled tonal card of server-provided text (clamped), with room for more below it. */
@Composable
private fun InfoCard(title: String, text: String?, color: androidx.compose.ui.graphics.Color, more: @Composable () -> Unit = {}) {
    Surface(shape = RoundedCornerShape(24.dp), color = color, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 20.dp, vertical = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            if (!text.isNullOrBlank()) Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 8, overflow = TextOverflow.Ellipsis)
            more()
        }
    }
}

/**
 * An album's details ("Album info" in its menu) on the same tonal card as [PlayerAbout]: artist,
 * year, genre, songs and length, plays, added and last played. The artist row goes to its page.
 */
@Composable
internal fun AlbumAbout(album: Album, title: String, modifier: Modifier = Modifier, onOpenArtist: ((String) -> Unit)? = null) {
    val date = DateFormat.getDateInstance(DateFormat.MEDIUM)
    val artistLabel = stringResource(R.string.player_about_artist)
    val artistLink = album.artistId?.takeIf { onOpenArtist != null }?.let { id -> stringResource(R.string.action_go_to_artist) to { onOpenArtist!!(id) } }
    val rows = buildList {
        album.artist?.let { add(artistLabel to it) }
        album.year?.takeIf { it > 0u }?.let { add(stringResource(R.string.player_about_year) to it.toString()) }
        album.genre?.takeIf { it.isNotBlank() }?.let { add(stringResource(R.string.player_about_genre) to it) }
        add(stringResource(R.string.library_songs) to album.songCount.toString())
        add(stringResource(R.string.player_about_duration) to formatClock(album.durationMs.toLong()))
        add(stringResource(R.string.player_about_play_count) to album.playCount.toString())
        album.created?.let { add(stringResource(R.string.album_info_added) to date.format(Date(it.toLong()))) }
        album.lastPlayed?.let { add(stringResource(R.string.player_about_last_played) to date.format(Date(it.toLong()))) }
    }
    val card = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.55f)
    LazyColumn(
        modifier.testTag("album.about"),
        contentPadding = PaddingValues(start = 24.dp, end = 24.dp, top = 8.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(key = "title") {
            Text(title, style = MaterialTheme.typography.titleLargeEmphasized, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold, modifier = Modifier.semantics { heading() })
        }
        item(key = "details") {
            Surface(shape = RoundedCornerShape(24.dp), color = card, modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(vertical = 8.dp)) {
                    rows.forEachIndexed { i, (label, value) ->
                        if (i > 0) HorizontalDivider(Modifier.padding(horizontal = 20.dp), color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
                        DetailRow(label, value, artistLink.takeIf { label == artistLabel })
                    }
                }
            }
        }
    }
}

/** 44100 -> "44.1", 48000 -> "48". */
private fun kilo(hz: Int): String = if (hz % 1000 == 0) (hz / 1000).toString() else String.format(Locale.getDefault(), "%.1f", hz / 1000f)
