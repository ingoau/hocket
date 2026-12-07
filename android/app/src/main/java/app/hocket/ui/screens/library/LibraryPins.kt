package app.hocket.ui.screens.library

import androidx.annotation.StringRes
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialShapes
import androidx.compose.material3.toShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavHostController
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.ref
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.QueryResult
import app.hocket.core.client.CoreClient
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.rememberCachedState
import app.hocket.ui.nav.Route
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

/** What tapping a pin does (`library.pins` `tap`). */
enum class PinTap(val id: String, @StringRes val label: Int) {
    Open("open", R.string.library_pin_tap_open),
    Play("play", R.string.library_pin_tap_play),
    Shuffle("shuffle", R.string.library_pin_tap_shuffle);

    /** The next choice round Open → Play → Shuffle (the pin editor's chip steps through them). */
    val next: PinTap get() = entries[(ordinal + 1) % entries.size]

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: Open
    }
}

/** The kinds `library.pins` holds (the core's `LIBRARY_PIN_KINDS`). */
enum class PinKind(val id: String, @StringRes val label: Int) {
    Album("album", R.string.kind_album),
    Artist("artist", R.string.kind_artist),
    Playlist("playlist", R.string.kind_playlist),
    Track("track", R.string.kind_song),
    Genre("genre", R.string.kind_genre),
    Filter("filter", R.string.kind_filter);

    /** Play and Shuffle are offered as the tap for everything but songs (a song always plays). */
    val choosesTap: Boolean get() = this != Track

    companion object {
        fun of(id: String) = entries.firstOrNull { it.id == id }
    }
}

/**
 * One entry of `library.pins`. [kind] may be one this build doesn't know (kept, not shown), and
 * [extra] holds fields a newer device added, written back untouched.
 */
data class PinEntry(val kind: String, val id: String, val tap: String = "open", val extra: Map<String, JsonElement> = emptyMap()) {
    val pinKind: PinKind? get() = PinKind.of(kind)
    val pinTap: PinTap get() = PinTap.of(tap)

    fun same(other: PinEntry) = kind == other.kind && id == other.id

    /** A song pin as a reference: its `source` (the account), else [fallback] (a pin made before songs named theirs). */
    fun trackRef(fallback: String): app.hocket.core.api.TrackRef =
        app.hocket.core.api.TrackRef((extra["source"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: fallback, id)
}

object LibraryPins {
    fun parse(value: String?): List<PinEntry> = runCatching {
        (Json.parseToJsonElement(value ?: "[]") as JsonArray).mapNotNull { e ->
            val o = e as? JsonObject ?: return@mapNotNull null
            val kind = (o["kind"] as? JsonPrimitive)?.contentOrNull ?: return@mapNotNull null
            val id = (o["id"] as? JsonPrimitive)?.contentOrNull ?: return@mapNotNull null
            if (id.isEmpty()) return@mapNotNull null
            PinEntry(kind, id, (o["tap"] as? JsonPrimitive)?.contentOrNull ?: "open", o - setOf("kind", "id", "tap"))
        }.distinctBy { it.kind to it.id }
    }.getOrDefault(emptyList())

    fun encode(pins: List<PinEntry>): String = JsonArray(pins.map { p ->
        JsonObject(p.extra + mapOf("kind" to JsonPrimitive(p.kind), "id" to JsonPrimitive(p.id), "tap" to JsonPrimitive(p.tap)))
    }).toString()

    /** Most pins the Library keeps (the core's validator refuses more). */
    const val MAX = 200

    fun canPin(pins: List<PinEntry>) = pins.size < MAX

    /** Pins or unpins; a song plays when tapped, everything else opens. A full Library is left as it is. */
    fun toggled(pins: List<PinEntry>, kind: PinKind, id: String): List<PinEntry> = when {
        pins.any { it.kind == kind.id && it.id == id } -> pins.filterNot { it.kind == kind.id && it.id == id }
        canPin(pins) -> pins + PinEntry(kind.id, id, if (kind == PinKind.Track) "play" else "open")
        else -> pins
    }

    /** The pin [by] places from [pin] among [shown] (the pins drawn), or null at either end. */
    fun shownNeighbour(shown: List<PinEntry>, pin: PinEntry, by: Int): PinEntry? {
        val i = shown.indexOfFirst { it.same(pin) }
        return if (i < 0) null else shown.getOrNull(i + by)
    }

    /**
     * [pin] moved one place earlier ([by] -1) or later (1) among [shown], past its shown neighbour;
     * pins that aren't shown (their album or filter is gone) keep their place.
     */
    fun moved(pins: List<PinEntry>, pin: PinEntry, by: Int, shown: List<PinEntry> = pins): List<PinEntry> {
        val other = shownNeighbour(shown, pin, by) ?: return pins
        return movedPast(pins, pin, other, later = by > 0)
    }

    /** [pin] moved to just after [other] ([later]) or just before it; the rest keep their order. */
    fun movedPast(pins: List<PinEntry>, pin: PinEntry, other: PinEntry, later: Boolean): List<PinEntry> {
        if (pin.same(other)) return pins
        val moving = pins.firstOrNull { it.same(pin) } ?: return pins
        val list = pins.filterNot { it.same(pin) }.toMutableList()
        val j = list.indexOfFirst { it.same(other) }
        if (j < 0) return pins
        list.add(if (later) j + 1 else j, moving)
        return list
    }

    /** [pins] without [pin], and where it was (-1 when it wasn't pinned), for Undo. */
    fun unpinned(pins: List<PinEntry>, pin: PinEntry): Pair<List<PinEntry>, Int> {
        val at = pins.indexOfFirst { it.same(pin) }
        return (if (at < 0) pins else pins.filterIndexed { i, _ -> i != at }) to at
    }

    /** Whether the pin editor's [draft] differs from the [saved] pins (Done saves only then). */
    fun changed(saved: List<PinEntry>, draft: List<PinEntry>) = saved != draft

    /**
     * The pin editor's [draft] merged with the pins as they are at Done ([current]), against the pins
     * when it opened ([original]): the draft's order and edits win, but a pin unpinned elsewhere
     * meanwhile stays unpinned, one pinned elsewhere is added at the end, and a tap changed
     * elsewhere is kept where the draft left that tap alone. Unknown kinds and extra fields pass
     * through untouched.
     */
    fun merged(original: List<PinEntry>, draft: List<PinEntry>, current: List<PinEntry>): List<PinEntry> {
        fun List<PinEntry>.find(p: PinEntry) = firstOrNull { it.same(p) }
        val kept = draft.mapNotNull { d ->
            val o = original.find(d)
            val c = current.find(d)
            when {
                o != null && c == null -> null
                o != null && c != null && d.tap == o.tap -> d.copy(tap = c.tap, extra = c.extra)
                else -> d
            }
        }
        val added = current.filter { c -> original.find(c) == null && kept.find(c) == null }
        return (kept + added).take(MAX)
    }

    /** [pins] with [pin]'s tap set to [tap]. */
    fun withTap(pins: List<PinEntry>, pin: PinEntry, tap: PinTap): List<PinEntry> = pins.map { if (it.same(pin)) it.copy(tap = tap.id) else it }

    /** [pin] put back at [at], for Undo; the rest of the list stays as it is now. */
    fun restored(pins: List<PinEntry>, pin: PinEntry, at: Int): List<PinEntry> {
        val list = pins.filterNot { it.same(pin) }.toMutableList()
        if (canPin(list)) list.add(at.coerceIn(0, list.size), pin)
        return list
    }

    fun current(client: CoreClient): List<PinEntry> = parse(client.settings.value[SettingKeys.LIBRARY_PINS]?.value)

    fun save(client: CoreClient, pins: List<PinEntry>) = client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, encode(pins)))

    fun isPinned(client: CoreClient, kind: PinKind, id: String) = current(client).any { it.kind == kind.id && it.id == id }

    fun toggle(client: CoreClient, kind: PinKind, id: String) = save(client, toggled(current(client), kind, id))

    fun remove(client: CoreClient, pin: PinEntry): Int {
        val (pins, at) = unpinned(current(client), pin)
        if (at >= 0) save(client, pins)
        return at
    }

    /** Puts [pin] back where it was ([at]), for Undo. */
    fun restore(client: CoreClient, pin: PinEntry, at: Int) = save(client, restored(current(client), pin, at))

    fun setTap(client: CoreClient, pin: PinEntry, tap: PinTap) = save(client, withTap(current(client), pin, tap))

    fun move(client: CoreClient, pin: PinEntry, by: Int, shown: List<PinEntry>) = save(client, moved(current(client), pin, by, shown))
}

/** A pin with what it shows: its title, artwork and kind. */
data class ResolvedPin(val entry: PinEntry, val kind: PinKind, val title: String, val coverArt: String?, val target: ActionTarget?)

/**
 * The pins this build can show, resolved against the library (a pin whose album, artist, playlist,
 * song or filter is gone is left out, not removed: it may be back after a sync).
 */
@Composable
fun rememberResolvedPins(): List<ResolvedPin>? {
    val client = LocalCoreClient.current
    val settings by client.settings.collectAsStateWithLifecycle()
    val filters by client.filters.collectAsStateWithLifecycle()
    val pins = LibraryPins.parse(settings[SettingKeys.LIBRARY_PINS]?.value)
    val pinTables = remember(pins) {
        pins.flatMap {
            when (it.pinKind) {
                PinKind.Album -> listOf("albums")
                PinKind.Artist -> listOf("artists")
                PinKind.Playlist -> listOf("playlists")
                PinKind.Track -> listOf("tracks")
                PinKind.Genre -> listOf("genres", "tracks")
                PinKind.Filter -> listOf("tracks")
                else -> emptyList()
            }
        }.toSet()
    }
    val hasFilterPin = remember(pins) { pins.any { it.pinKind == PinKind.Filter } }
    val pinnedTrackIds = remember(pins, hasFilterPin) {
        if (hasFilterPin) emptySet()
        else pins.filter { it.pinKind == PinKind.Track }.map { it.id }.toSet()
    }
    // Debounced and scoped to the pinned tables/track IDs so unrelated stream-cache/scrobble
    // track events during skips do not sequentially re-query every pin over FFI (unless a
    // Filter pin such as "Available offline" is present and depends on per-track cache edits).
    val libraryGen = rememberSettledGeneration(
        tables = pinTables,
        ids = pinnedTrackIds,
        ignoreTrackRowEdits = !hasFilterPin,
    )
    val namer = app.hocket.ui.rememberPlaylistNamer()
    // Starts from the last answer, so the hub's pins are there on the first frame of a pop back to it.
    var resolved by rememberCachedState<List<ResolvedPin>?>(listOf("library.pins", rememberServerId())) { null }
    LaunchedEffect(pins, filters, libraryGen, namer) {
        resolved = pins.mapNotNull { p ->
            when (p.pinKind) {
                PinKind.Album -> (client.query(Queries.album(p.id)) as? QueryResult.AlbumDetail)?.data?.let { ResolvedPin(p, PinKind.Album, it.name, it.coverArt, Commands.albums(listOf(it.id))) }
                PinKind.Artist -> (client.query(Queries.artist(p.id)) as? QueryResult.ArtistDetail)?.data?.let { ResolvedPin(p, PinKind.Artist, it.name, it.coverArt, Commands.artists(listOf(it.id))) }
                PinKind.Playlist -> (client.query(Queries.playlist(p.id)) as? QueryResult.PlaylistDetail)?.data?.let { ResolvedPin(p, PinKind.Playlist, namer.name(it), it.coverArt, Commands.playlists(listOf(it.id))) }
                PinKind.Track -> (client.query(Queries.track(p.trackRef(client.account.value?.id.orEmpty()))) as? QueryResult.TrackDetail)?.data?.let { ResolvedPin(p, PinKind.Track, it.title, it.coverArt, Commands.tracks(listOf(it.ref))) }
                PinKind.Genre -> ResolvedPin(p, PinKind.Genre, p.id, null, null)
                PinKind.Filter -> filters.firstOrNull { it.id == p.id }?.let { ResolvedPin(p, PinKind.Filter, it.name, null, null) }
                null -> null
            }
        }
    }
    return resolved
}

/** Each kind's artwork shape: the shape says what a pin is at a glance. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun pinShape(kind: PinKind): Shape = when (kind) {
    PinKind.Album -> RoundedCornerShape(12.dp)
    PinKind.Artist -> CircleShape
    PinKind.Playlist -> RoundedCornerShape(20.dp)
    PinKind.Track -> RoundedCornerShape(8.dp)
    PinKind.Genre -> MaterialShapes.Flower.toShape()
    PinKind.Filter -> MaterialShapes.Clover4Leaf.toShape()
}

/** Performs a pin's tap: open it, or play / shuffle it. */
fun performPin(client: CoreClient, nav: NavHostController, serverId: String, pin: ResolvedPin, tap: PinTap = pin.entry.pinTap) {
    val id = pin.entry.id
    val shuffle = tap == PinTap.Shuffle
    when (pin.kind) {
        PinKind.Track -> client.dispatch(Commands.playTracks(listOf(pin.entry.trackRef(serverId)), 0, pin.title))
        PinKind.Album -> if (tap == PinTap.Open) nav.navigate(Route.Album(id)) else client.dispatch(Commands.playContext(Commands.albumContext(serverId, id, pin.title), shuffle = shuffle))
        PinKind.Artist -> if (tap == PinTap.Open) nav.navigate(Route.Artist(id)) else client.dispatch(Commands.playContext(Commands.artistContext(serverId, id, pin.title), shuffle = shuffle))
        PinKind.Playlist -> if (tap == PinTap.Open) nav.navigate(Route.Playlist(id)) else client.dispatch(Commands.playContext(Commands.playlistContext(serverId, id, pin.title), shuffle = shuffle))
        PinKind.Genre -> if (tap == PinTap.Open) nav.navigate(Route.Genre(id)) else client.dispatch(Commands.playContext(Commands.genreContext(serverId, id), shuffle = shuffle))
        // A filter that isn't loaded (yet) can't be played: its pin opens it instead.
        PinKind.Filter -> {
            val filter = client.filters.value.firstOrNull { it.id == id }
            if (tap == PinTap.Open || filter == null) nav.navigate(Route.FilterBuilder(id))
            else client.dispatch(Commands.playContext(Commands.filterContext(serverId, filter), shuffle = shuffle))
        }
    }
}
