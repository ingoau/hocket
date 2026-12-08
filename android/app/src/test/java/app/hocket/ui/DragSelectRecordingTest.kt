package app.hocket.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.api.LyricsTier
import app.hocket.core.api.TrackRef
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.io.FileOutputStream

/**
 * Frame-by-frame recordings (one frame per 16 ms) with a visible finger indicator for:
 * 1. Song multi-select press-and-hold drag + bottom-edge auto-scroll + drag-up deselect.
 * 2. Lyrics press-and-hold drag multi-select + drag-up deselect + share card handoff.
 *
 * Stitch with ffmpeg at 60 fps; only runs when `HOCKET_SCREENSHOT_DIR` is set:
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/drag-select ./gradlew :app:testDebugUnitTest --tests '*DragSelectRecordingTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DragSelectRecordingTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
    private fun density() = compose.activity.resources.displayMetrics.density
    private fun height() = compose.onRoot().fetchSemanticsNode().size.height.toFloat()

    private fun advanceUntil(what: String, condition: () -> Boolean) {
        repeat(600) {
            if (condition()) return
            compose.mainClock.advanceTimeByFrame()
        }
        throw AssertionError("timed out waiting for $what")
    }

    private var n = 0
    private var finger: Offset? = null
    private lateinit var dir: File

    private val dot = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = android.graphics.Color.argb(125, 255, 255, 255) }
    private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = android.graphics.Color.argb(180, 40, 40, 40); style = Paint.Style.STROKE }

    private fun frames(count: Int) = repeat(count) {
        compose.mainClock.advanceTimeBy(16)
        val bmp = compose.onRoot().captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        finger?.let { f ->
            val r = 20f * density()
            ring.strokeWidth = 2.5f * density()
            Canvas(bmp).apply { drawCircle(f.x, f.y, r, dot); drawCircle(f.x, f.y, r, ring) }
        }
        FileOutputStream(File(dir, "f" + (n++).toString().padStart(4, '0') + ".png")).use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    private fun moveSmooth(from: Offset, to: Offset, count: Int) {
        for (i in 1..count) {
            val t = i / count.toFloat()
            val e = t * t * (3f - 2f * t)
            val at = from + (to - from) * e
            finger = at
            compose.onRoot().performTouchInput { moveTo(at, 16) }
            frames(1)
        }
    }

    @Test
    fun songsDragSelectAndAutoScroll() {
        val out = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR to write recording frames", out != null)
        dir = File(out!!, "songs-drag-select").apply { mkdirs() }
        n = 0

        val core = TestCore(startPlaying = true)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { exists("home.screen") }
        compose.onNodeWithTag("navBar.library").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("library.browse.songs") }
        compose.onNodeWithTag("library.browse.songs").performTouchInput { click() }
        compose.waitUntil(5_000) {
            exists("library.songs") && compose.onNodeWithTag("library.songs").fetchSemanticsNode().children.size >= 8
        }
        compose.mainClock.advanceTimeBy(1_200)
        compose.waitForIdle()

        val rows = compose.onNodeWithTag("library.songs").fetchSemanticsNode().children
        // Pick the first actual track row (skip header row if present).
        val trackRows = rows.filter { it.boundsInRoot.height >= 50f * density() }
        val startPos = trackRows[1].boundsInRoot.center
        val midPos = trackRows[4].boundsInRoot.center
        val bottomEdge = Offset(startPos.x, height() - 72f * density())
        val pullBackPos = Offset(startPos.x, height() * 0.48f)

        compose.mainClock.autoAdvance = false
        frames(20)

        // Press and hold on a song until selection activates & drawer rises.
        finger = startPos
        compose.onRoot().performTouchInput { down(startPos) }
        frames(34)

        // Drag smoothly down over several visible songs.
        moveSmooth(startPos, midPos, 28)
        frames(10)

        // Drag to the bottom of the screen to trigger smooth auto-scrolling & continuous selection.
        moveSmooth(midPos, bottomEdge, 24)
        frames(75)

        // Move back up slightly to deselect the last few rows.
        moveSmooth(bottomEdge, pullBackPos, 24)
        frames(16)

        // Release finger; selection persists with SelectionDrawer showing count.
        compose.onRoot().performTouchInput { up() }
        finger = null
        frames(45)
        compose.mainClock.autoAdvance = true
    }

    @Test
    fun lyricsDragSelectAndShare() {
        val out = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR to write recording frames", out != null)
        dir = File(out!!, "lyrics-drag-select").apply { mkdirs() }
        n = 0

        val core = TestCore(startPlaying = true)
        val (trackId, doc) = core.fake.library.lyricsByTrack.entries.first {
            it.value != null && it.value!!.tier == LyricsTier.Syllable &&
                it.value!!.lines.count { l -> !l.background && l.text.isNotBlank() } >= 8
        }
        val lyrics = doc!!
        val mainLines = lyrics.lines.indices.filter { !lyrics.lines[it].background && lyrics.lines[it].text.isNotBlank() }

        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        advanceUntil("core started and mini player shown") { core.client.started.value && exists("miniPlayer") }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, trackId)), 0, "Lyrics demo"))
        advanceUntil("lyrics track playing") { core.client.nowPlaying.value?.track?.id == trackId }
        compose.onNodeWithTag("nowPlaying.sheet").performSemanticsAction(SemanticsActions.Expand)
        advanceUntil("lyrics mode button") { exists("player.mode.lyrics") }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        compose.onNodeWithTag("player.mode.lyrics").performSemanticsAction(SemanticsActions.OnClick)
        advanceUntil("lyrics lines rendered") { exists("lyrics.line.${mainLines[0]}") && exists("lyrics.line.${mainLines[3]}") }
        repeat(25) { compose.mainClock.advanceTimeByFrame() }
        // Pause playback so the lines stay steady while we demonstrate press-hold-drag-deselect.
        core.client.dispatch(app.hocket.core.api.Command.Pause)
        advanceUntil("paused") { !core.client.isPlaying.value }
        repeat(10) { compose.mainClock.advanceTimeByFrame() }

        val listBounds = compose.onNodeWithTag("lyrics.list").fetchSemanticsNode().boundsInRoot
        val visibleLines = mainLines.filter { idx ->
            exists("lyrics.line.$idx") &&
                compose.onNodeWithTag("lyrics.line.$idx").fetchSemanticsNode().boundsInRoot.center.y in
                (listBounds.top + 16f * density())..(listBounds.bottom - 16f * density())
        }
        fun lineCenter(idx: Int): Offset =
            compose.onNodeWithTag("lyrics.line.$idx").fetchSemanticsNode().boundsInRoot.center

        val p0 = lineCenter(visibleLines[0])
        val p1 = lineCenter(visibleLines[1])
        val p2 = lineCenter(visibleLines[2])
        val p3 = if (visibleLines.size >= 4) lineCenter(visibleLines[3]) else p2

        frames(20)

        // Press and hold on the first visible lyric line -> live highlight + crisp badge appear.
        finger = p0
        compose.onRoot().performTouchInput { down(p0) }
        frames(34)

        // Drag down across the visible lyric lines.
        moveSmooth(p0, p1, 16)
        frames(6)
        moveSmooth(p1, p2, 16)
        frames(6)
        if (visibleLines.size >= 4) {
            moveSmooth(p2, p3, 16)
            frames(16)
            // Drag back up 1 line -> last line deselects cleanly.
            moveSmooth(p3, p2, 20)
            frames(18)
        } else {
            frames(14)
            moveSmooth(p2, p1, 20)
            frames(18)
        }

        // Release -> LyricsShareDialog opens smoothly with the selected lines on the card.
        compose.onRoot().performTouchInput { up() }
        finger = null
        frames(65)
    }
}
