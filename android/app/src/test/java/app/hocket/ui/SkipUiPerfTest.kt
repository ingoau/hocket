package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.semantics.SemanticsActions
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.SettingKeys
import app.hocket.core.api.*
import app.hocket.core.client.CoreClient
import app.hocket.core.client.PageCache
import app.hocket.core.fake.FakeCore
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.theme.ArtworkColors
import app.hocket.ui.theme.HocketTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.merge
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Repeatable before/after measurements for skip-path jank and UI/library refreshes on Android:
 *  1. Root `HocketTheme` recomposition storm on a 20-row library list during 1 skip and a 5-skip burst.
 *  2. `PageCache` skeleton flashes (`known == false`) when `LibraryChanged(tables=["tracks"])` fires on skip.
 *  3. `HomeScreen` FFI query count on 3 skips + stream-cache `LibraryChanged(tracks)` events.
 *  4. `LibraryScreen` (with pins) FFI query count on 3 skips + stream-cache `LibraryChanged(tracks)` events.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SkipUiPerfTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    /** Wraps FakeCore to count queries by type and allow injecting synthetic core events (like stream-cache LibraryChanged). */
    private class SpyCore(seed: Long = 7, startPlaying: Boolean = true) : CoreHandle {
        val fake = FakeCore(seed = seed, startWithServer = true, startPlaying = startPlaying, timers = false, dispatcher = Dispatchers.Unconfined)
        val extraEvents = MutableSharedFlow<Event>(extraBufferCapacity = 64)
        override val kind = CoreKind.Fake
        override val events: SharedFlow<Event> = fake.events
        val queryCounts = ConcurrentHashMap<String, AtomicInteger>()
        val totalQueries = AtomicInteger(0)

        fun resetCounts() {
            queryCounts.clear()
            totalQueries.set(0)
        }

        override fun dispatch(command: Command) = fake.dispatch(command)

        override suspend fun query(query: Query): QueryResult {
            val name = query::class.simpleName ?: "Unknown"
            totalQueries.incrementAndGet()
            queryCounts.computeIfAbsent(name) { AtomicInteger(0) }.incrementAndGet()
            return fake.query(query)
        }

        override fun close() = fake.close()
    }

    @Composable
    private fun SpyLibraryList(onListRecompose: () -> Unit, onRowRecompose: () -> Unit) {
        SideEffect { onListRecompose() }
        val bg = MaterialTheme.colorScheme.surface
        val fg = MaterialTheme.colorScheme.onSurface
        Column {
            for (i in 0 until 20) {
                SpyLibraryRow(i, bg, fg, onRowRecompose)
            }
        }
    }

    @Composable
    private fun SpyLibraryRow(index: Int, bg: Color, fg: Color, onRowRecompose: () -> Unit) {
        SideEffect { onRowRecompose() }
        val accent = MaterialTheme.colorScheme.primary
        Text("Track $index ${bg.value} ${accent.value}", color = fg)
    }

    @Test
    fun measureHocketThemeSkipRecompositionStorm() {
        val core = TestCore(startPlaying = true)
        // Distinct cover IDs. None has a file here, so all take the theme's own colours
        // (ArtworkColors.NoArtwork): skips exercise the player, not theme changes.
        val covers = listOf("crimson-sun", "deep-ocean-99", "forest-moss-777", "amber-desert-42", "violet-night-1234", "glacial-teal-8888")

        var listRecompositions = 0
        var rowRecompositions = 0

        compose.mainClock.autoAdvance = false
        compose.setContent {
            HocketTheme(client = core.client) {
                SpyLibraryList(
                    onListRecompose = { listRecompositions++ },
                    onRowRecompose = { rowRecompositions++ },
                )
            }
        }
        core.start()
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()

        // Helper to emit a NowPlayingChanged with a specific coverArt.
        fun emitTrack(idx: Int) {
            val cover = covers[idx % covers.size]
            val track = TrackSummary("t$idx", "srv", "Track $idx", "Artist", "Album $idx", "al$idx", "ar1", 180_000u, cover, 0u, false, OfflineState.Cached)
            val entry = QueueEntry(QueueItem("k$idx", TrackRef("srv", "t$idx"), QueueSource.Inserted, false), track)
            compose.runOnUiThread {
                core.client.onEvent(Event.NowPlayingChanged(EventNowPlayingChangedInner(entry)))
            }
        }

        // Pre-warm artworkSeed LruCache for all covers so skips immediately receive their seeds
        // without async IO jitter skewing frame counts.
        for (i in covers.indices) {
            emitTrack(i)
            compose.mainClock.advanceTimeBy(100)
            compose.waitForIdle()
        }
        // Return to cover-a and let animations settle completely.
        emitTrack(0)
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()

        // 1) Measure a single skip over 1000 ms (~62 frames) of animation.
        listRecompositions = 0
        rowRecompositions = 0
        emitTrack(1)
        repeat(65) {
            compose.mainClock.advanceTimeByFrame()
        }
        compose.waitForIdle()
        val singleList = listRecompositions
        val singleRows = rowRecompositions

        // 2) Measure a 5-skip rapid burst (one skip every 112 ms = 7 frames), then settle 1000 ms.
        listRecompositions = 0
        rowRecompositions = 0
        for (i in 2..6) {
            emitTrack(i)
            repeat(7) { compose.mainClock.advanceTimeByFrame() }
        }
        repeat(65) { compose.mainClock.advanceTimeByFrame() }
        compose.waitForIdle()
        val burstList = listRecompositions
        val burstRows = rowRecompositions

        println("MEASURE HocketTheme single skip: listRecompositions=$singleList rowRecompositions=$singleRows")
        println("MEASURE HocketTheme 5-skip burst: listRecompositions=$burstList rowRecompositions=$burstRows")
    }

    @Test
    fun measurePageCacheSkeletonFlashesOnTrackCacheEvent() {
        val spy = SpyCore(startPlaying = true)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val client = CoreClient(spy, scope)
        client.requestSnapshot()
        compose.waitForIdle()

        val serverId = client.account.value?.id ?: "s1"
        val key = app.hocket.core.client.TrackListKey(serverId, SortOrder.Title, false, null)
        val stateFlow = client.trackPages.state(key)

        // Load page 0.
        client.trackPages.ensure(key, 0)
        compose.waitUntil(5_000) { stateFlow.value.known }

        var skeletonFlashes = 0
        spy.resetCounts()

        // Simulate 5 skips triggering stream-cache / scrobble LibraryChanged(tables=["tracks"], ids=[trackId]).
        for (i in 0 until 5) {
            val tid = stateFlow.value.item(i, client.trackPages.pageSize)?.id ?: "t$i"
            client.onEvent(
                Event.LibraryChanged(
                    EventLibraryChangedInner(serverId, listOf("tracks"), listOf(tid)),
                ),
            )
            if (!stateFlow.value.known) skeletonFlashes++
            // Simulate LazyColumn recomposing visible item 0 right after invalidation.
            client.trackPages.ensure(key, 0)
            compose.waitUntil(5_000) { stateFlow.value.known }
        }

        val trackQueries = spy.queryCounts["Tracks"]?.get() ?: 0
        println("MEASURE PageCache 5 track-cache LibraryChanged: skeletonFlashes=$skeletonFlashes trackPageQueries=$trackQueries")
    }

    @Test
    fun measureHomeAndLibraryScreenQueriesOnSkip() {
        val spy = SpyCore(startPlaying = true)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val client = CoreClient(spy, scope)

        compose.setContent {
            HocketTheme(client = client) {
                androidx.compose.runtime.CompositionLocalProvider(LocalCoreClient provides client) {
                    AppRoot(client)
                }
            }
        }
        client.requestSnapshot()
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("navBar").fetchSemanticsNodes().isNotEmpty() }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()

        val serverId = client.account.value?.id ?: "s1"

        // --- HomeScreen: 3 skips + stream-cache LibraryChanged(tracks) after each ---
        spy.resetCounts()
        repeat(3) { i ->
            client.dispatch(Command.Next)
            compose.waitForIdle()
            val curId = client.nowPlaying.value?.track?.id ?: "t$i"
            client.onEvent(Event.LibraryChanged(EventLibraryChangedInner(serverId, listOf("tracks"), listOf(curId))))
            compose.mainClock.advanceTimeBy(700)
            compose.waitForIdle()
        }
        val homeTotal = spy.totalQueries.get()
        val homeBreakdown = spy.queryCounts.mapValues { it.value.get() }.toSortedMap()
        println("MEASURE HomeScreen 3 skips + cache events: totalQueries=$homeTotal breakdown=$homeBreakdown")

        // --- LibraryScreen (with 4 pins): navigate to Library, then 3 skips + stream-cache LibraryChanged(tracks) ---
        val pins = listOf(
            PinEntry(PinKind.Album.id, "al-0"),
            PinEntry(PinKind.Artist.id, "ar-0"),
            PinEntry(PinKind.Playlist.id, "pl-0"),
            PinEntry(PinKind.Track.id, "t-0"),
        )
        client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, LibraryPins.encode(pins)))
        compose.onAllNodesWithTag("navBar.library")[0].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("library.grid").fetchSemanticsNodes().isNotEmpty() }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()

        spy.resetCounts()
        repeat(3) { i ->
            client.dispatch(Command.Next)
            compose.waitForIdle()
            val curId = client.nowPlaying.value?.track?.id ?: "t$i"
            client.onEvent(Event.LibraryChanged(EventLibraryChangedInner(serverId, listOf("tracks"), listOf(curId))))
            compose.mainClock.advanceTimeBy(700)
            compose.waitForIdle()
        }
        val libTotal = spy.totalQueries.get()
        val libBreakdown = spy.queryCounts.mapValues { it.value.get() }.toSortedMap()
        println("MEASURE LibraryScreen 3 skips + cache events: totalQueries=$libTotal breakdown=$libBreakdown")
    }
}
