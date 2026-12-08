package app.hocket.ui.screens.library

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.InputChip
import androidx.compose.material3.InputChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.lazy.LazyListState
import app.hocket.R
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.Command
import app.hocket.core.api.FilterField
import app.hocket.core.api.FilterNode
import app.hocket.core.api.FilterOp
import app.hocket.core.api.FilterRule
import app.hocket.core.api.FilterValue
import app.hocket.core.api.FilterValueRangeInner
import app.hocket.core.api.Genre
import app.hocket.core.api.ListSource
import app.hocket.core.api.QueryResult
import app.hocket.core.client.Selection
import app.hocket.core.client.SelectionKind
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons

/**
 * The Songs list's filters, each one on narrowing the list (all must match): loved, downloaded,
 * available offline (downloaded or in the stream cache), any of [genres], a year range (either end
 * open) and a minimum rating.
 */
@Immutable
data class SongFilters(
    val loved: Boolean = false,
    val downloaded: Boolean = false,
    val availableOffline: Boolean = false,
    val genres: List<String> = emptyList(),
    val yearFrom: Int? = null,
    val yearTo: Int? = null,
    val minRating: Int? = null,
) {
    val isEmpty: Boolean get() = this == SongFilters()

    /** The year range low to high, whichever way round it was typed. */
    private val years: Pair<Int?, Int?>
        get() = if (yearFrom != null && yearTo != null && yearFrom > yearTo) yearTo to yearFrom else yearFrom to yearTo

    /** The core's filter: every filter on, all to match; null with none on. */
    fun toFilterNode(): FilterNode? {
        fun rule(field: FilterField, op: FilterOp, value: FilterValue) = FilterNode.Rule(FilterRule(field, op, value))
        val on = FilterValue.Bool(true)
        val rules = buildList {
            if (loved) add(rule(FilterField.Loved, FilterOp.IsTrue, on))
            if (downloaded) add(rule(FilterField.Downloaded, FilterOp.IsTrue, on))
            if (availableOffline) add(rule(FilterField.AvailableOffline, FilterOp.IsTrue, on))
            if (genres.isNotEmpty()) add(rule(FilterField.Genre, FilterOp.Is, FilterValue.List(genres)))
            val (from, to) = years
            when {
                from != null && to != null -> add(rule(FilterField.Year, FilterOp.InTheRange, FilterValue.Range(FilterValueRangeInner(from.toDouble(), to.toDouble()))))
                from != null -> add(rule(FilterField.Year, FilterOp.Gt, FilterValue.Number(from - 1.0)))
                to != null -> add(rule(FilterField.Year, FilterOp.Lt, FilterValue.Number(to + 1.0)))
            }
            minRating?.let { add(rule(FilterField.Rating, FilterOp.InTheRange, FilterValue.Range(FilterValueRangeInner(it.toDouble(), MAX_RATING.toDouble())))) }
        }
        return if (rules.isEmpty()) null else FilterNode.All(rules)
    }

    /** One chip per filter on (one per genre), in the filter sheet's order. */
    fun chips(): List<SongFilterChip> = buildList {
        if (loved) add(SongFilterChip.Loved)
        if (downloaded) add(SongFilterChip.Downloaded)
        if (availableOffline) add(SongFilterChip.AvailableOffline)
        minRating?.let { add(SongFilterChip.Rating(it)) }
        val (from, to) = years
        if (from != null || to != null) add(SongFilterChip.Years(from, to))
        genres.forEach { add(SongFilterChip.Genre(it)) }
    }

    fun toggleGenre(name: String): SongFilters = copy(genres = if (name in genres) genres - name else genres + name)
}

/** An active filter as the chip that shows it; tapping the chip takes it off ([removeFrom]). */
sealed interface SongFilterChip {
    fun removeFrom(filters: SongFilters): SongFilters

    data object Loved : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(loved = false) }
    data object Downloaded : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(downloaded = false) }
    data object AvailableOffline : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(availableOffline = false) }
    data class Rating(val min: Int) : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(minRating = null) }
    data class Years(val from: Int?, val to: Int?) : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(yearFrom = null, yearTo = null) }
    data class Genre(val name: String) : SongFilterChip { override fun removeFrom(filters: SongFilters) = filters.copy(genres = filters.genres - name) }
}

/** The highest rating, the top of a minimum-rating range. */
private const val MAX_RATING = 5

/** [SongFilters] across a configuration change and process death. */
val SongFiltersSaver = listSaver<SongFilters, Any?>(
    save = { listOf(it.loved, it.downloaded, it.availableOffline, ArrayList(it.genres), it.yearFrom, it.yearTo, it.minRating) },
    restore = { v ->
        @Suppress("UNCHECKED_CAST")
        SongFilters(v[0] as Boolean, v[1] as Boolean, v[2] as Boolean, (v[3] as List<String>).toList(), v[4] as Int?, v[5] as Int?, v[6] as Int?)
    },
)

/**
 * How many songs the toolbar's Play and Shuffle name ("Play 12"): the selection's count while songs
 * are selected, null while they act on the whole list.
 */
fun toolbarSelectionCount(selection: Selection, kind: SelectionKind): Int? =
    if (selection.active && kind == SelectionKind.Tracks) selection.count else null

/**
 * What the toolbar's Play (or Shuffle) sends: with songs selected, the play action on them (a
 * select-all as every row of [list] but the ones taken out, resolved in the core); otherwise the
 * whole of [list] in its filter and sort, none of it needing to be loaded.
 */
fun songsToolbarPlay(list: ListSource, selection: Selection, kind: SelectionKind, selected: () -> ActionTarget, shuffle: Boolean): Command {
    if (toolbarSelectionCount(selection, kind) == null) return Commands.playList(list, shuffle = shuffle)
    val target = if (selection.inverted) Commands.rows(list, exclude = selection.ids.toList()) else selected()
    return Commands.runAction(if (shuffle) ActionIds.PLAY_SHUFFLED else ActionIds.PLAY, target)
}

/**
 * A toolbar that leaves as the list scrolls down and comes back as soon as it scrolls up (M3's
 * "enter always"): [offset] (0 shown, -[height] gone, in px) follows what the list actually scrolled,
 * so it moves with the rows. Put [connection] on the list's parent and [KeepShownAtTop] beside it.
 */
@Stable
internal class EnterAlwaysBar {
    var height by mutableIntStateOf(0)
    var offset by mutableFloatStateOf(0f)

    val connection = object : NestedScrollConnection {
        override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
            offset = (offset + consumed.y).coerceIn(-height.toFloat(), 0f)
            return Offset.Zero
        }
    }
}

/** Back at the very top (a reselect, a new sort), the bar shows whatever the scroll left it at. */
@Composable
internal fun EnterAlwaysBar.KeepShownAtTop(list: LazyListState) {
    LaunchedEffect(this, list) { snapshotFlow { list.canScrollBackward }.collect { if (!it) offset = 0f } }
}

/**
 * The Songs list's toolbar: Play (filled, the one accent), Shuffle, Filter and the sort chip
 * ("Date added ↓"), then a chip per active filter (tap to remove). With songs selected, Play and
 * Shuffle act on them and say how many ("Play 12"). Tags: `songs.toolbar`, `songs.play`,
 * `songs.shuffle`, `songs.filter`, `songs.filterChip`.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun SongsToolbar(
    control: SortControl,
    filters: SongFilters,
    onFilters: (SongFilters) -> Unit,
    selectedCount: Int?,
    onPlay: () -> Unit,
    onShuffle: () -> Unit,
    scrolled: Boolean,
    modifier: Modifier = Modifier,
) {
    // Kept across rotation (and process death), as the sheet it opens is.
    var sheet by rememberSaveable { mutableStateOf(false) }
    // As the top app bar above it: its scrolled colour once rows pass under the two.
    val color by animateColorAsState(if (scrolled) MaterialTheme.colorScheme.surfaceContainer else MaterialTheme.colorScheme.surface, label = "songsToolbar")
    val chips = remember(filters) { filters.chips() }
    Column(modifier.fillMaxWidth().background(color).padding(start = 16.dp, end = 12.dp, top = 4.dp, bottom = 8.dp).testTag("songs.toolbar")) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            Button(onClick = onPlay, shapes = ButtonDefaults.shapes(), modifier = Modifier.testTag("songs.play")) {
                Icon(HocketIcons.Filled.PlayArrow, null, Modifier.size(ButtonDefaults.IconSize))
                Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                Text(if (selectedCount != null) stringResource(R.string.songs_play_selected, selectedCount) else stringResource(R.string.action_play), maxLines = 1)
            }
            Spacer(Modifier.width(8.dp))
            val shuffleLabel = if (selectedCount != null) stringResource(R.string.songs_shuffle_selected, selectedCount) else stringResource(R.string.action_shuffle)
            FilledTonalIconButton(onClick = onShuffle, shapes = IconButtonDefaults.shapes(), modifier = Modifier.testTag("songs.shuffle")) {
                Icon(HocketIcons.Filled.Shuffle, shuffleLabel)
            }
            Row(Modifier.weight(1f).padding(start = 8.dp), horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                FilterButton(chips.size) { sheet = true }
                SortChip(control.sort, control.options, control.onSort, Modifier.weight(1f, fill = false))
            }
        }
        if (chips.isNotEmpty()) {
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                chips.forEach { chip ->
                    val label = filterChipLabel(chip)
                    val remove = stringResource(R.string.songs_filter_remove_a11y, label)
                    InputChip(
                        selected = true,
                        onClick = { onFilters(chip.removeFrom(filters)) },
                        label = { Text(label, maxLines = 1) },
                        trailingIcon = { Icon(HocketIcons.Filled.Close, null, Modifier.size(InputChipDefaults.IconSize)) },
                        modifier = Modifier.testTag("songs.filterChip").semantics { onClick(label = remove) { onFilters(chip.removeFrom(filters)); true } },
                    )
                }
            }
        }
    }
    if (sheet) SongFilterSheet(filters, onFilters, onDismiss = { sheet = false })
}

/** The Filter button: outlined with nothing on, tonal and badged with how many filters are on. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun FilterButton(active: Int, onClick: () -> Unit) {
    val description = if (active > 0) pluralStringResource(R.plurals.songs_filter_active_a11y, active, active) else stringResource(R.string.songs_filter)
    val modifier = Modifier.testTag("songs.filter").semantics { contentDescription = description }
    if (active == 0) IconButton(onClick = onClick, shapes = IconButtonDefaults.shapes(), modifier = modifier) { Icon(HocketIcons.Outlined.FilterAlt, null) }
    else FilledTonalIconButton(onClick = onClick, shapes = IconButtonDefaults.shapes(), modifier = modifier) {
        BadgedBox(badge = { Badge { Text("$active") } }) { Icon(HocketIcons.Filled.FilterAlt, null) }
    }
}

/** What an active filter's chip says: "Loved", "1990–1999", "4+ stars", "Jazz". */
@Composable
internal fun filterChipLabel(chip: SongFilterChip): String = when (chip) {
    SongFilterChip.Loved -> stringResource(R.string.songs_filter_loved)
    SongFilterChip.Downloaded -> stringResource(R.string.songs_filter_downloaded)
    SongFilterChip.AvailableOffline -> stringResource(R.string.available_offline)
    is SongFilterChip.Rating -> pluralStringResource(R.plurals.songs_filter_chip_rating, chip.min, chip.min)
    is SongFilterChip.Years -> when {
        chip.from != null && chip.to != null -> if (chip.from == chip.to) chip.from.toString() else stringResource(R.string.songs_filter_chip_years, chip.from, chip.to)
        chip.from != null -> stringResource(R.string.songs_filter_chip_year_from, chip.from)
        else -> stringResource(R.string.songs_filter_chip_year_to, chip.to ?: 0)
    }
    is SongFilterChip.Genre -> chip.name
}

/** How many genres the filter sheet lists before "Show all" (the most songs first). */
private const val GENRES_SHOWN = 12

/**
 * The filter sheet: toggles (Loved, Downloaded, Available offline), a minimum rating, a year range
 * and genres. Like the sort sheet, everything applies at once and the sheet stays open. Tag
 * `songs.filterSheet`.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SongFilterSheet(filters: SongFilters, onFilters: (SongFilters) -> Unit, onDismiss: () -> Unit) {
    val client = LocalCoreClient.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val genres by produceState<List<Genre>?>(null, client) {
        value = ((client.query(Queries.genres("")) as? QueryResult.Genres)?.data ?: emptyList()).sortedByDescending { it.songCount }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState, modifier = Modifier.testTag("songs.filterSheet")) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Row(Modifier.fillMaxWidth().padding(start = 24.dp, end = 16.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.songs_filter), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f).semantics { heading() })
                if (!filters.isEmpty) TextButton(onClick = { onFilters(SongFilters()) }, modifier = Modifier.testTag("songs.filter.clear")) { Text(stringResource(R.string.songs_filter_clear_all)) }
            }
            FlowRow(Modifier.padding(horizontal = 24.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ToggleChip(stringResource(R.string.songs_filter_loved), HocketIcons.Filled.Favorite, filters.loved, "loved") { onFilters(filters.copy(loved = it)) }
                ToggleChip(stringResource(R.string.songs_filter_downloaded), HocketIcons.Filled.DownloadDone, filters.downloaded, "downloaded") { onFilters(filters.copy(downloaded = it)) }
                ToggleChip(stringResource(R.string.available_offline), HocketIcons.Outlined.OfflineBolt, filters.availableOffline, "availableOffline") { onFilters(filters.copy(availableOffline = it)) }
            }
            SectionTitle(stringResource(R.string.songs_filter_rating))
            RatingPicker(filters.minRating) { onFilters(filters.copy(minRating = it)) }
            SectionTitle(stringResource(R.string.songs_filter_year))
            YearRange(filters, onFilters)
            SectionTitle(stringResource(R.string.songs_filter_genre))
            var all by remember { mutableStateOf(false) }
            val list = genres.orEmpty()
            // Collapsed: the biggest genres, plus any chosen further down.
            val shown = if (all) list else list.filterIndexed { i, g -> i < GENRES_SHOWN || g.name in filters.genres }
            FlowRow(Modifier.padding(horizontal = 24.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                shown.forEach { g -> ToggleChip(g.name, null, g.name in filters.genres, "genre") { onFilters(filters.toggleGenre(g.name)) } }
                if (list.size > GENRES_SHOWN) TextButton(onClick = { all = !all }, modifier = Modifier.testTag("songs.filter.genresAll")) {
                    Text(stringResource(if (all) R.string.songs_filter_genres_fewer else R.string.songs_filter_genres_all))
                }
            }
        }
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(text, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 20.dp, bottom = 8.dp).semantics { heading() })
}

@Composable
private fun ToggleChip(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector?, selected: Boolean, tag: String, onChange: (Boolean) -> Unit) {
    FilterChip(
        selected = selected,
        onClick = { onChange(!selected) },
        label = { Text(label) },
        leadingIcon = (if (selected) HocketIcons.Filled.Check else icon)?.let { i -> { Icon(i, null, Modifier.size(FilterChipDefaults.IconSize)) } },
        modifier = Modifier.testTag("songs.filter.$tag"),
    )
}

/** Five stars: the one tapped is the minimum (and the ones before it fill); tapping it again clears it. */
@Composable
private fun RatingPicker(min: Int?, onChange: (Int?) -> Unit) {
    Row(Modifier.padding(horizontal = 16.dp).selectableGroup()) {
        (1..MAX_RATING).forEach { n ->
            val on = min != null && n <= min
            val label = pluralStringResource(R.plurals.songs_filter_rating_star_a11y, n, n)
            Icon(
                if (on) HocketIcons.Filled.Star else HocketIcons.Filled.StarOutline, null,
                tint = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier
                    .size(48.dp)
                    .toggleable(value = min == n, role = Role.RadioButton, onValueChange = { onChange(if (min == n) null else n) })
                    .semantics { contentDescription = label }
                    .padding(10.dp)
                    .testTag("songs.filter.rating.$n"),
            )
        }
    }
}

/**
 * From and To years; a field applies once it holds a whole year. Anything less (cleared, or a year
 * being edited: "1990" to "199") applies no bound, so the list never filters by a year the field
 * no longer shows.
 */
@Composable
private fun YearRange(filters: SongFilters, onFilters: (SongFilters) -> Unit) {
    var from by remember { mutableStateOf(filters.yearFrom?.toString().orEmpty()) }
    var to by remember { mutableStateOf(filters.yearTo?.toString().orEmpty()) }
    // Cleared elsewhere (a chip, Clear all): the fields follow.
    LaunchedEffect(filters.yearFrom, filters.yearTo) {
        if (filters.yearFrom == null && from.length == 4) from = ""
        if (filters.yearTo == null && to.length == 4) to = ""
    }
    fun year(text: String): Int? = text.takeIf { it.length == 4 }?.toIntOrNull()
    Row(Modifier.fillMaxWidth().padding(horizontal = 24.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        listOf(true, false).forEach { isFrom ->
            val text = if (isFrom) from else to
            OutlinedTextField(
                value = text,
                onValueChange = { raw ->
                    val digits = raw.filter(Char::isDigit).take(4)
                    if (isFrom) from = digits else to = digits
                    val y = year(digits)
                    if (y != (if (isFrom) filters.yearFrom else filters.yearTo)) {
                        onFilters(if (isFrom) filters.copy(yearFrom = y) else filters.copy(yearTo = y))
                    }
                },
                label = { Text(stringResource(if (isFrom) R.string.songs_filter_year_from else R.string.songs_filter_year_to)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.weight(1f).testTag(if (isFrom) "songs.filter.yearFrom" else "songs.filter.yearTo"),
            )
        }
    }
}
