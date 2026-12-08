package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.OfflineState
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * Renders the library list pages to PNGs on the fake core, for visual review: Songs with its
 * toolbar and an active filter chip (and the filter sheet), Albums with a pinned album first, and
 * Playlists with pins, a folder and a smart playlist. Only runs with an output directory:
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/shots ./gradlew :app:testDebugUnitTest --tests '*LibraryListsScreenshotTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LibraryListsScreenshotTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    @Test
    @Config(qualifiers = "+night")
    fun dark() = capture("dark")

    @Test
    @Config(qualifiers = "+notnight")
    fun light() = capture("light")

    private fun capture(prefix: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = false)
        // Two playlists in a folder, added straight to the fake's library (created through the core, each would toast).
        val lib = core.fake.library
        val base = lib.playlists.first()
        val newest = lib.playlists.mapNotNull { it.changed }.maxOrNull() ?: 0.0
        listOf("Rock/Grunge", "Rock/Classics").forEachIndexed { i, name ->
            val ids = lib.tracks.drop(40 + i * 3).take(6).map { it.id }
            lib.playlistTracks["shot$i"] = ids.toMutableList()
            lib.playlists += base.copy(id = "shot$i", name = name, songCount = ids.size.toUInt(), coverArt = lib.track(ids.first())?.coverArt, changed = newest + 1_000.0 * (i + 1),
                isMine = true, isSmart = false, offline = OfflineState.None)
        }
        val smart = lib.playlists.first { it.isSmart }
        val album = lib.albums[2]
        val pins = """[{"kind":"playlist","id":"shot0","tap":"open"},{"kind":"playlist","id":"${smart.id}","tap":"open"},{"kind":"album","id":"${album.id}","tap":"open"}]"""
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, pins))
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "true"))
        awaitTag("navBar.library")
        compose.onNodeWithTag("navBar.library").performClick()
        awaitTag("library.grid")
        settle()

        step {
            openList("songs")
            awaitTag("songs.toolbar")
            settle()
            compose.onNodeWithTag("songs.filter").performClick()
            awaitTag("songs.filterSheet")
            compose.onNodeWithTag("songs.filter.loved").performClick()
            settle()
            shot(dir, "$prefix-songs-filter-sheet")
            dismissSheet()
            awaitTag("songs.filterChip")
            settle()
            shot(dir, "$prefix-songs")
            back()
        }
        step {
            openList("albums")
            awaitTag("row.pinned", unmerged = true)
            settle()
            shot(dir, "$prefix-albums")
            back()
        }
        step {
            openList("playlists")
            awaitTag("playlist.smart", unmerged = true)
            awaitTag("library.playlistFolder")
            settle()
            shot(dir, "$prefix-playlists")
            back()
        }
    }

    private fun openList(list: String) {
        compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.$list"))
        compose.onNodeWithTag("library.browse.$list").performClick()
        awaitTag("libraryList.$list")
    }

    private fun back() {
        compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
        awaitTag("library.grid")
        settle()
    }

    private fun step(block: () -> Unit) {
        runCatching(block).onFailure { println("screenshot step failed: $it"); it.stackTrace.take(12).forEach { e -> println("   at $e") } }
    }

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
    }

    private fun awaitTag(tag: String, unmerged: Boolean = false) {
        compose.waitUntil(5_000) { compose.onAllNodesWithTag(tag, useUnmergedTree = unmerged).fetchSemanticsNodes().isNotEmpty() }
        compose.waitForIdle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<android.view.View> {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).toList()
    }

    /** Closes the sheet on top with its own back handling. */
    private fun dismissSheet() {
        rootViews().filter { it !== compose.activity.window.decorView }.lastOrNull()?.let { v ->
            val down = android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BACK)
            val up = android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BACK)
            compose.runOnUiThread { v.dispatchKeyEvent(down); v.dispatchKeyEvent(up) }
        }
        settle()
    }

    /** The activity's window with every other window (a sheet is one) drawn over it. */
    private fun shot(dir: File, name: String) {
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        val canvas = android.graphics.Canvas(bitmap)
        val activityDecor = compose.activity.window.decorView
        for (view in rootViews()) {
            if (view === activityDecor || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            canvas.save()
            canvas.translate(at[0].toFloat(), at[1].toFloat())
            view.draw(canvas)
            canvas.restore()
        }
        val file = File(dir, "$name.png")
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        println("screenshot: ${file.absolutePath}")
    }
}
