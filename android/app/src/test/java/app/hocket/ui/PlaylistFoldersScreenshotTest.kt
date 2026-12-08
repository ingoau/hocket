package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.TrackRef
import app.hocket.ui.components.PlaylistPicker
import app.hocket.ui.nav.AppRoot
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * Renders playlist folders on the fake core with the setting on and a few foldered playlists: the
 * Library's Playlists root (folders, then the root's playlists), the Rock folder's page, the add to
 * playlist sheet at its root, a foldered playlist's page (titled with its own name) and the Library
 * settings with the toggle. Only runs with an output directory:
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/shots ./gradlew :app:testDebugUnitTest --tests '*PlaylistFoldersScreenshotTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PlaylistFoldersScreenshotTest {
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

    private var picker by mutableStateOf<List<TrackRef>?>(null)

    private fun capture(prefix: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = false)
        // Added straight to the fake's library (created through the core, each would toast).
        val lib = core.fake.library
        val songs = lib.tracks.drop(40).take(12).map { TrackRef(it.serverId, it.id) }
        val base = lib.playlists.first()
        val newest = lib.playlists.mapNotNull { it.changed }.maxOrNull() ?: 0.0
        listOf("Rock/90s/Grunge", "Rock/90s/Britpop", "Rock/Classics", "Chill/Late night", "AC\\/DC essentials").forEachIndexed { i, name ->
            val ids = songs.drop(i * 2).take(6).map { it.id }
            lib.playlistTracks["folders$i"] = ids.toMutableList()
            lib.playlists += base.copy(id = "folders$i", name = name, songCount = ids.size.toUInt(), coverArt = lib.track(ids.first())?.coverArt, changed = newest + 1_000.0 * (i + 1), isMine = true, isSmart = false, offline = app.hocket.core.api.OfflineState.None)
        }
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "true"))
        compose.setThemedContent(core) {
            AppRoot(core.client)
            picker?.let { refs -> PlaylistPicker(Commands.tracks(refs), onDismiss = { picker = null }) }
        }
        core.start()
        awaitTag("navBar")
        settle()

        step {
            click("navBar.library")
            awaitTag("library.grid")
            compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.playlists"))
            click("library.browse.playlists")
            awaitTag("library.playlistFolder")
            settle()
            shot(dir, "$prefix-01-playlists-root")
        }
        step {
            val rock = compose.onAllNodesWithTag("library.playlistFolder").fetchSemanticsNodes()
                .indexOfFirst { it.config[SemanticsProperties.ContentDescription].first().startsWith("Folder Rock") }
            compose.onAllNodesWithTag("library.playlistFolder")[rock].performSemanticsAction(SemanticsActions.OnClick)
            compose.waitUntil(5_000) {
                compose.onAllNodesWithTag("library.playlistFolder").fetchSemanticsNodes().map { it.config[SemanticsProperties.ContentDescription].first() } == listOf("Folder 90s, 2 playlists")
            }
            settle()
            shot(dir, "$prefix-02-rock-folder")
        }
        step {
            picker = songs.take(1)
            awaitTag("picker.folder")
            settle()
            shot(dir, "$prefix-03-picker-root")
            val rock = compose.onAllNodesWithTag("picker.folder").fetchSemanticsNodes()
                .indexOfFirst { it.config[SemanticsProperties.ContentDescription].first().startsWith("Folder Rock") }
            compose.onAllNodesWithTag("picker.folder")[rock].performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("picker.folder.up")
            settle()
            shot(dir, "$prefix-03b-picker-rock")
            picker = null
            settle()
        }
        step {
            compose.onAllNodesWithTag("library.playlist")[0].performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("detail.play")
            settle()
            shot(dir, "$prefix-04-playlist-in-folder")
            back()
            back()
            back()
        }
        step {
            compose.openSettingsFromAccount()
            compose.onNodeWithTag("settings.category.appearance").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("setting.library.playlistFolders")
            compose.onNodeWithTag("setting.library.playlistFolders").performScrollTo()
            settle()
            shot(dir, "$prefix-05-appearance-settings")
        }
    }

    private fun step(block: () -> Unit) {
        runCatching(block).onFailure { println("screenshot step failed: $it"); it.stackTrace.take(12).forEach { e -> println("   at $e") } }
    }

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
    }

    private fun awaitTag(tag: String) {
        compose.waitUntil(5_000) { compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
        compose.waitForIdle()
    }

    private fun click(tag: String) {
        awaitTag(tag)
        compose.onAllNodesWithTag(tag)[0].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
    }

    private fun back() {
        compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
        settle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<android.view.View> {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).toList()
    }

    /** The activity's window with every other window (sheets, dialogs, menus) drawn over it. */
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
