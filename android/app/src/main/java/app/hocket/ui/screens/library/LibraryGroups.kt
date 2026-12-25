package app.hocket.ui.screens.library

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.drop
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.Album
import app.hocket.core.api.PlayHistoryEntry
import app.hocket.core.api.QueryResult
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.rememberCachedState

/** What the Genres list shows above its full list: its pins (pin order), then the genres played last. */
data class ListGroups<T>(val pinned: List<T>, val recent: List<T>)

/** A list's sort and the orders it offers, for its "All …" header. */
data class SortControl(val sort: ListSort, val options: List<SortKey>, val onSort: (ListSort) -> Unit)

/** The ids `library.pins` holds for [kind], in pin order. */
@Composable
internal fun rememberPinnedIds(kind: PinKind): List<String> {
    val client = LocalCoreClient.current
    val settings by client.settings.collectAsStateWithLifecycle()
    val raw = settings[SettingKeys.LIBRARY_PINS]?.value
    return remember(raw, kind) { pinnedIds(LibraryPins.parse(raw), kind) }
}

/** How long the library generation must stay put before the groups reload (a sync bumps it in bursts). */
private const val GENERATION_SETTLE_MS = 500L

/**
 * The library generation, settled and optionally filtered: it bumps on every play, stream-cache
 * change, and sync batch, so callers pass the [tables] (and optionally [ids]) they actually read.
 * An empty [tables] set watches every event; a sync with empty `event.tables` always counts. When
 * [ignoreTrackRowEdits] is true, per-track updates (`tables == ["tracks"]` with non-empty `ids`,
 * such as stream-cache offline state changes) are skipped unless [ids] intersects them.
 */
@OptIn(FlowPreview::class)
@Composable
internal fun rememberSettledGeneration(
    tables: Set<String> = emptySet(),
    ids: Set<String> = emptySet(),
    ignoreTrackRowEdits: Boolean = false,
): Int {
    val client = LocalCoreClient.current
    val generation by produceState(client.libraryGeneration.value, client, tables, ids, ignoreTrackRowEdits) {
        var lastSeen = client.libraryGeneration.value
        value = lastSeen
        client.libraryGeneration.drop(1).debounce(GENERATION_SETTLE_MS).collect { next ->
            val relevant = if (tables.isEmpty() && !ignoreTrackRowEdits) {
                true
            } else {
                val changes = client.libraryChanges(lastSeen, next)
                changes == null || changes.any { e ->
                    if (e.tables.isEmpty()) return@any true
                    val tableHit = tables.isEmpty() || e.tables.any { it in tables }
                    if (!tableHit) return@any false
                    if (ignoreTrackRowEdits && e.ids.isNotEmpty() && e.tables.all { it == "tracks" }) {
                        return@any ids.isNotEmpty() && e.ids.any { it in ids }
                    }
                    if (ids.isNotEmpty() && e.ids.isNotEmpty() && e.tables.all { it == "tracks" || it == "play_history" }) {
                        return@any e.ids.any { it in ids }
                    }
                    true
                }
            }
            lastSeen = next
            if (relevant) value = next
        }
    }
    return generation
}

/** The signed-in server's id, for keying [rememberCachedState] (null before sign-in). */
@Composable
internal fun rememberServerId(): String? = LocalCoreClient.current.account.collectAsStateWithLifecycle().value?.id

/**
 * This account's latest plays, newest first (as Home's Recently played reads them); null while
 * loading. Starts from the last answer (see [rememberCachedState]) when coming back to a page.
 */
@Composable
internal fun rememberRecentHistory(): List<PlayHistoryEntry>? {
    val client = LocalCoreClient.current
    // Only play history updates (recorded scrobbles / syncs) can change recent plays; stream-cache
    // track events during skipping must not trigger redundant Queries.recentlyPlayed calls.
    val generation = rememberSettledGeneration(tables = setOf("play_history"))
    var history by rememberCachedState<List<PlayHistoryEntry>?>(listOf("library.history", rememberServerId())) { null }
    LaunchedEffect(generation) {
        if (generation < 0) return@LaunchedEffect
        history = (client.query(Queries.recentlyPlayed(RECENT_HISTORY)) as? QueryResult.History)?.data.orEmpty()
    }
    return history
}

/**
 * The pins of [kind] (pin order), each resolved by [resolve] (all at once; there is no batch query
 * for albums or artists); gone items are left out. The lists show them first. Starts from the last
 * answer for this list, and loads again when the pins change.
 */
@Composable
internal fun <T : Any> rememberPinnedItems(kind: PinKind, resolve: suspend (String) -> T?): List<T> {
    val pinned = rememberPinnedIds(kind)
    var items by rememberCachedState(listOf("library.pinned", rememberServerId(), kind)) { emptyList<T>() }
    LaunchedEffect(pinned) {
        items = coroutineScope { pinned.map { async { resolve(it) } }.awaitAll().filterNotNull() }
    }
    return items
}

/** The albums the Library's Albums tile fans out: those of the latest plays, pinned albums left out. */
@Composable
internal fun rememberRecentAlbums(limit: Int): List<Album> {
    val client = LocalCoreClient.current
    val pinned = rememberPinnedIds(PinKind.Album)
    val history = rememberRecentHistory()
    var albums by rememberCachedState(listOf("library.recentAlbums", rememberServerId(), limit)) { emptyList<Album>() }
    LaunchedEffect(pinned, history, limit) {
        if (history == null) return@LaunchedEffect
        albums = coroutineScope {
            recentAlbumIds(history, limit, pinned).map { id ->
                async { (client.query(Queries.album(id)) as? QueryResult.AlbumDetail)?.data }
            }.awaitAll().filterNotNull()
        }
    }
    return albums
}

/**
 * A group's header in a library list ("Pinned", "Recent", "All genres"), a heading, with an
 * optional [action] at its end (the full list's sort chip). [start] lines the title up with the
 * rows under it (grids have their own edge padding).
 */
@Composable
internal fun ListHeader(title: String, modifier: Modifier = Modifier, start: Dp = 16.dp, action: (@Composable () -> Unit)? = null) {
    Row(
        modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = start, end = if (action != null) 12.dp else 16.dp, top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).semantics { heading() })
        action?.invoke()
    }
}

/**
 * Items arriving above a list that has started showing (the pins, a list's groups): while the list
 * is still at its very top, it stays there, so they appear in view (a lazy list would otherwise keep
 * its first visible item in place and push the new ones off the top). Call in composition, before
 * those items are emitted; [shown] changes as they arrive (how many there are, or which is first),
 * [atTop] whether the list is at its top. The list's content must take the items from values read in
 * composition: reading the state itself, it could measure them before this has asked for the top.
 */
@Composable
internal fun KeepTopAsItemsArrive(shown: Any?, atTop: () -> Boolean, requestTop: () -> Unit) {
    val last = remember { arrayOf<Any?>(null) }
    if (shown != last[0]) {
        // Read only when [shown] changes, so scrolling never recomposes the list for it.
        if (atTop()) requestTop()
        last[0] = shown
    }
}
