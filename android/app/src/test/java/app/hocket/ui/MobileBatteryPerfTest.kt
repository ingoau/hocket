package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.api.*
import app.hocket.core.client.CoreClient
import app.hocket.core.fake.FakeCore
import app.hocket.ui.lyrics.LyricsPage
import app.hocket.ui.lyrics.kawaseBlur
import app.hocket.ui.player.NowPlayingSheet
import app.hocket.ui.player.NowPlayingSheetState
import app.hocket.ui.theme.HocketTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.SharedFlow
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Repeatable before/after measurements for mobile performance & battery audit items:
 *  1. `LyricsPage` playhead position reads over 1 s for Unsynced & Line-synced lyrics.
 *  2. Collapsed `NowPlayingSheet` artwork queries across 3 track skips.
 *  3. `kawaseBlur` CPU execution time across 50 iterations (48x48, 4 passes).
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class MobileBatteryPerfTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private class SpyCore(seed: Long = 7, startPlaying: Boolean = true) : CoreHandle {
        val fake = FakeCore(seed = seed, startWithServer = true, startPlaying = startPlaying, timers = false, dispatcher = Dispatchers.Unconfined)
        override val kind = CoreKind.Fake
        override val events: SharedFlow<Event> = fake.events
        val recordedQueries = CopyOnWriteArrayList<Query>()

        override fun dispatch(command: Command) = fake.dispatch(command)
        override suspend fun query(query: Query): QueryResult {
            recordedQueries.add(query)
            return fake.query(query)
        }
        override fun close() = fake.close()
    }

    @Test
    fun measureLyricsPagePlayheadTicksForUnsyncedAndLineLyrics() {
        var nowMs = 1_000_000.0
        var positionReads = 0
        val core = TestCore(startPlaying = true, now = { positionReads++; nowMs })
        val unsynced = Lyrics(
            trackId = "t-unsynced",
            tier = LyricsTier.Unsynced,
            source = LyricsSource.Embedded,
            lang = "en",
            offsetMs = 0,
            lines = (0 until 20).map { i -> LyricLine(null, null, "Static line $i", emptyList(), null, false, null) },
            displayTitle = "Song",
            displayArtist = "Artist",
            agents = emptyList(),
        )
        val lineSynced = Lyrics(
            trackId = "t-line",
            tier = LyricsTier.Line,
            source = LyricsSource.Embedded,
            lang = "en",
            offsetMs = 0,
            lines = (0 until 20).map { i ->
                LyricLine((i * 4_000).toUInt(), ((i + 1) * 4_000).toUInt(), "Timed line $i", emptyList(), null, false, null)
            },
            displayTitle = "Song",
            displayArtist = "Artist",
            agents = emptyList(),
        )

        compose.mainClock.autoAdvance = false
        compose.setContent {
            HocketTheme(client = core.client) {
                CompositionLocalProvider(LocalCoreClient provides core.client) {
                    LyricsPage(visible = true, backdrop = false)
                }
            }
        }
        core.start()
        compose.mainClock.advanceTimeBy(200)
        compose.waitForIdle()

        val unsyncedEntry = QueueEntry(
            QueueItem("k-u", TrackRef("srv", "t-unsynced"), QueueSource.Inserted, false),
            TrackSummary("t-unsynced", "srv", "Unsynced", "Artist", "Album", "al", "ar", 180_000u, null, 0u, false, OfflineState.Cached),
        )
        compose.runOnUiThread {
            core.client.onEvent(Event.NowPlayingChanged(EventNowPlayingChangedInner(unsyncedEntry)))
            core.client.onEvent(Event.LyricsChanged(EventLyricsChangedInner("t-unsynced", unsynced)))
        }
        compose.mainClock.advanceTimeBy(100)
        compose.waitForIdle()
        positionReads = 0
        repeat(62) {
            nowMs += 16.0
            compose.mainClock.advanceTimeByFrame()
        }
        val unsyncedReads = positionReads

        val lineEntry = QueueEntry(
            QueueItem("k-l", TrackRef("srv", "t-line"), QueueSource.Inserted, false),
            TrackSummary("t-line", "srv", "LineSynced", "Artist", "Album", "al", "ar", 180_000u, null, 0u, false, OfflineState.Cached),
        )
        compose.runOnUiThread {
            core.client.onEvent(Event.NowPlayingChanged(EventNowPlayingChangedInner(lineEntry)))
            core.client.onEvent(Event.LyricsChanged(EventLyricsChangedInner("t-line", lineSynced)))
        }
        compose.mainClock.advanceTimeBy(100)
        compose.waitForIdle()
        positionReads = 0
        repeat(62) {
            nowMs += 16.0
            compose.mainClock.advanceTimeByFrame()
        }
        val lineReads = positionReads
        println("MEASURE LyricsPage 1s playing positionReads: unsynced=$unsyncedReads lineSynced=$lineReads")
    }

    @Test
    fun measureCollapsedSheetArtworkQueriesOnSkips() {
        val spy = SpyCore(startPlaying = true)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val client = CoreClient(spy, scope)
        val sheetState = NowPlayingSheetState()
        compose.setContent {
            HocketTheme(client = client) {
                CompositionLocalProvider(LocalCoreClient provides client) {
                    Box(Modifier.fillMaxSize()) {
                        NowPlayingSheet(
                            state = sheetState,
                            bottomInset = 0.dp,
                            onOpenAlbum = {},
                            onOpenArtist = {},
                        )
                    }
                }
            }
        }
        client.dispatch(Command.Start)
        compose.waitUntil(5_000) { client.started.value }
        compose.waitForIdle()
        spy.recordedQueries.clear()
        val covers = listOf("crimson-sun", "deep-ocean-99", "golden-forest-7")
        for ((i, c) in covers.withIndex()) {
            compose.runOnUiThread {
                val track = TrackSummary("t$i", "srv", "Song $i", "Artist", "Album $i", "al$i", "ar1", 180_000u, c, 0u, false, OfflineState.Cached)
                val entry = QueueEntry(QueueItem("k$i", TrackRef("srv", "t$i"), QueueSource.Inserted, false), track)
                client.onEvent(Event.NowPlayingChanged(EventNowPlayingChangedInner(entry)))
            }
            compose.waitForIdle()
        }
        val artworkQueries = spy.recordedQueries.filterIsInstance<Query.Artwork>()
        val fullQueries = artworkQueries.count { it.data.size.toInt() >= 600 }
        println("MEASURE CollapsedSheet 3 skips: totalArtworkQueries=${artworkQueries.size} fullSizeQueries=$fullQueries sizes=${artworkQueries.map { it.data.size }}")
    }

    @Test
    fun measureKawaseBlurCpuTime() {
        val src = Bitmap.createBitmap(48, 48, Bitmap.Config.ARGB_8888)
        for (y in 0 until 48) for (x in 0 until 48) {
            src.setPixel(x, y, (0xff shl 24) or ((x * 5) shl 16) or ((y * 5) shl 8) or 0x80)
        }
        // Warmup
        repeat(5) { kawaseBlur(src, passes = 4).recycle() }
        val t0 = System.nanoTime()
        repeat(50) {
            kawaseBlur(src, passes = 4).recycle()
        }
        val elapsedMs = (System.nanoTime() - t0) / 1_000_000.0
        src.recycle()
        println("MEASURE kawaseBlur 50x (48x48, 4 passes): totalMs=${"%.2f".format(elapsedMs)} avgMs=${"%.3f".format(elapsedMs / 50.0)}")
    }
}
