package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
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

/**
 * The playlist editing tools on the fake core, with playlist folders on: the Playlists root (folders,
 * New playlist), "Road trip" picked (its menu, Edit details, Move to folder), a folder's menu, the
 * playlist's page and its menu, Sort, Change cover and Delete's confirm. Only runs with an output directory:
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/shots ./gradlew :app:testDebugUnitTest --tests '*PlaylistEditingScreenshotTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h915dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PlaylistEditingScreenshotTest {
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
        logFile = File(dir, "log-$prefix.txt").apply { delete() }
        val core = TestCore(startPlaying = false)
        // The foldered ones straight into the fake's library (created through the core, each would toast).
        val lib = core.fake.library
        val songs = lib.tracks.drop(40).take(14).map { TrackRef(it.serverId, it.id) }
        val base = lib.playlists.first()
        val newest = lib.playlists.mapNotNull { it.changed }.maxOrNull() ?: 0.0
        listOf("Rock/90s/Grunge", "Rock/Classics", "Chill/Late night").forEachIndexed { i, name ->
            val ids = songs.drop(i * 2).take(6).map { it.id }
            lib.playlistTracks["edit$i"] = ids.toMutableList()
            lib.playlists += base.copy(id = "edit$i", name = name, songCount = ids.size.toUInt(), coverArt = lib.track(ids.first())?.coverArt, changed = newest + 1_000.0 * (i + 1), isMine = true, isSmart = false, offline = app.hocket.core.api.OfflineState.None)
        }
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "true"))
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        // Road trip through the core, with a few songs.
        lib.playlists.removeAll { it.name == "Road trip" }
        core.client.dispatch(Commands.createPlaylist("Road trip", songs.drop(6).take(8)))
        compose.waitUntil(5_000) { lib.playlists.any { it.name == "Road trip" } }
        // Its description, as if typed into Edit details (typing needs an idle test, which that dialog never gives).
        lib.playlists.indexOfFirst { it.name == "Road trip" }.let { i -> lib.playlists[i] = lib.playlists[i].copy(comment = "Windows down, volume up. Songs for the long drive south.") }
        awaitTag("navBar")
        settle(); settle(); settle()
        // A dialog's loading indicator never lets the clock go idle: drive it by hand from here.
        compose.mainClock.autoAdvance = false

        fun openPlaylists() {
            click("navBar.library")
            awaitTag("library.grid")
            scrollList("library.grid", hasTestTag("library.browse.playlists"))
            click("library.browse.playlists")
            awaitTag("library.playlistFolder")
            settle()
        }
        fun rowIndex(tag: String, prefix: String): Int = compose.onAllNodesWithTag(tag).fetchSemanticsNodes()
            .indexOfFirst { n -> n.config.getOrElseNullable(SemanticsProperties.ContentDescription) { null }?.firstOrNull()?.startsWith(prefix) == true }
        fun roadTrip(): Int {
            scrollList("library.playlists", hasTestTag("library.playlist") and hasContentDescription("Playlist Road trip", substring = true))
            settle()
            return rowIndex("library.playlist", "Playlist Road trip")
        }
        fun pickRoadTrip() {
            compose.onAllNodesWithTag("library.playlist")[roadTrip()].performSemanticsAction(SemanticsActions.OnLongClick)
            awaitTag("selection.drawer")
            settle()
        }
        fun openSelectionMenu() {
            compose.onNodeWithTag("selection.handle").performSemanticsAction(SemanticsActions.Expand)
            awaitTag("selectionMenu.header")
            settle()
            if (exists("selectionMenu.more")) { compose.onNodeWithTag("selectionMenu.more").scrollToAuto().performSemanticsAction(SemanticsActions.OnClick); settle() }
        }
        fun selectionAction(id: String) {
            compose.onNodeWithTag("selectionMenu.action.$id").scrollToAuto().performSemanticsAction(SemanticsActions.OnClick)
            settle()
        }

        step {
            openPlaylists()
            shot(dir, "$prefix-01-playlists-root")
            scrollList("library.playlists", hasTestTag("library.playlistFolder"))
            settle()
            shot(dir, "$prefix-01b-playlists-folders")
        }
        step {
            scrollList("library.playlists", hasTestTag("library.playlistFolder"))
            settle()
            compose.onAllNodesWithTag("library.playlistFolder")[rowIndex("library.playlistFolder", "Folder Rock")].performSemanticsAction(SemanticsActions.OnLongClick)
            awaitTag("folderMenu.rename")
            settle()
            shot(dir, "$prefix-05-folder-menu")
            // Back goes to the activity, not the sheet's window: it leaves Playlists, so come back.
            back()
            if (!exists("library.playlists")) openPlaylists()
        }
        step {
            pickRoadTrip()
            shot(dir, "$prefix-02-roadtrip-picked")
            compose.onNodeWithTag("selection.handle").performSemanticsAction(SemanticsActions.Expand)
            awaitTag("selectionMenu.header")
            settle()
            shot(dir, "$prefix-02b-roadtrip-menu")
            if (exists("selectionMenu.more")) {
                compose.onNodeWithTag("selectionMenu.more").scrollToAuto().performSemanticsAction(SemanticsActions.OnClick)
                settle()
                shot(dir, "$prefix-02c-roadtrip-menu-more")
            }
            compose.onNodeWithTag("selectionMenu.action.${ActionIds.SORT_PLAYLIST}").scrollToAuto()
            settle()
            shot(dir, "$prefix-02d-roadtrip-menu-tools")
            core.client.clearSelection()
            settle()
        }
        step {
            compose.onAllNodesWithTag("library.playlist")[roadTrip()].performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("playlist.edit")
            settle()
            shot(dir, "$prefix-06-playlist-page")
        }
        fun openPage() {
            if (exists("detail.more")) return
            if (!exists("library.playlists")) openPlaylists()
            compose.onAllNodesWithTag("library.playlist")[roadTrip()].performSemanticsAction(SemanticsActions.OnClick)
            awaitTag("playlist.edit")
            settle()
        }
        fun openPageMenu() {
            openPage()
            click("detail.more")
            awaitTag("itemMenu.header")
            settle()
        }
        fun pageAction(id: String) {
            if (!exists("itemMenu.action.$id") && exists("itemMenu.more")) { compose.onNodeWithTag("itemMenu.more").performSemanticsAction(SemanticsActions.OnClick); settle() }
            compose.onNodeWithTag("itemMenu.action.$id", useUnmergedTree = true).scrollToAuto().performSemanticsAction(SemanticsActions.OnClick)
            settle()
        }
        step {
            openPageMenu()
            shot(dir, "$prefix-06c-page-menu")
            if (exists("itemMenu.more")) {
                compose.onNodeWithTag("itemMenu.more").performSemanticsAction(SemanticsActions.OnClick)
                settle()
                shot(dir, "$prefix-06d-page-menu-more")
            }
            compose.onNodeWithTag("itemMenu.action.${ActionIds.SORT_PLAYLIST}", useUnmergedTree = true).scrollToAuto()
            settle()
            shot(dir, "$prefix-06e-page-menu-sort")
        }
        step {
            if (!exists("itemMenu.header")) openPageMenu()
            pageAction(ActionIds.SORT_PLAYLIST)
            awaitTag("sortPlaylist.sort")
            settle()
            shot(dir, "$prefix-07-sort")
            cancel()
        }
        step {
            openPageMenu()
            pageAction(ActionIds.CHANGE_PLAYLIST_COVER)
            awaitTag("playlistCover.choose")
            settle()
            shot(dir, "$prefix-08-change-cover")
            back()
        }
        step {
            openPageMenu()
            pageAction(ActionIds.DELETE_PLAYLIST)
            settle()
            settle()
            shot(dir, "$prefix-09-delete-confirm")
            cancel()
        }
        step {
            openPageMenu()
            pageAction(ActionIds.MOVE_TO_FOLDER)
            awaitTag("moveToFolder.top")
            settle()
            shot(dir, "$prefix-04-move-to-folder")
            cancel()
            log("after cancel: dialog=${exists("moveToFolder.top")} cancels=${compose.onAllNodesWithText("Cancel").fetchSemanticsNodes().size}")
        }
        // Last: with a text field in it, Robolectric relays the dialog's window out on every frame, so
        // the test never goes idle again. Driven by hand from here; the description was set up front.
        step {
            openPage()
            compose.onNodeWithTag("playlist.edit").performSemanticsAction(SemanticsActions.OnClick)
            pump(2_000)
            rawShot(dir, "$prefix-03-edit-details")
        }
    }

    /** A lazy list composes the rows it scrolls to only on frames: let the clock run while it does. */
    private fun scrollList(tag: String, to: androidx.compose.ui.test.SemanticsMatcher) {
        compose.mainClock.autoAdvance = true
        try { compose.onNodeWithTag(tag).performScrollToNode(to) } finally { compose.mainClock.autoAdvance = false }
    }

    /** Scrolls into view with the clock running (a scroll container only moves on frames). */
    private fun androidx.compose.ui.test.SemanticsNodeInteraction.scrollToAuto(): androidx.compose.ui.test.SemanticsNodeInteraction {
        compose.mainClock.autoAdvance = true
        try { return performScrollTo() } finally { compose.mainClock.autoAdvance = false }
    }

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    private fun cancel() {
        log("cancel: before=${compose.onAllNodesWithText("Cancel").fetchSemanticsNodes().size}")
        compose.mainClock.autoAdvance = true
        try {
            compose.onAllNodesWithText("Cancel")[0].performClick()
            compose.mainClock.advanceTimeBy(1_500)
            compose.waitForIdle()
        } finally { compose.mainClock.autoAdvance = false }
        log("cancel: after=${compose.onAllNodesWithText("Cancel").fetchSemanticsNodes().size} sort=${exists("sortPlaylist.sort")} sheet=${exists("itemMenu.header")}")
    }

    private var logFile: File? = null
    private fun log(msg: String) { logFile?.appendText(msg + "\n") }

    private fun step(block: () -> Unit) {
        runCatching(block).onFailure { log("FAILED $it"); println("screenshot step failed: $it"); it.stackTrace.take(12).forEach { e -> println("   at $e") } }
    }

    private fun settle() {
        log("settle " + Throwable().stackTrace[1].lineNumber)
        repeat(15) { compose.mainClock.advanceTimeBy(100); Thread.sleep(5) }
        compose.waitForIdle()
    }

    private fun awaitTag(tag: String) {
        log("await $tag")
        repeat(100) {
            if (exists(tag)) return
            compose.mainClock.advanceTimeBy(50); Thread.sleep(20)
        }
        error("no $tag")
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

    /** Runs the main looper and the clock by hand for [ms], without waiting for idle. */
    private fun pump(ms: Int) {
        val looper = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
        repeat(ms / 16) {
            compose.mainClock.advanceTimeBy(16L, ignoreFrameDuration = true)
            var n = 0
            while (!looper.isIdle && n++ < 40) looper.runOneTask()
        }
    }

    /** As [shot], drawn straight from the windows (no idle wait). */
    private fun rawShot(dir: File, name: String) {
        val decor = compose.activity.window.decorView
        val bitmap = Bitmap.createBitmap(decor.width, decor.height, Bitmap.Config.ARGB_8888)
        decor.draw(android.graphics.Canvas(bitmap))
        overlay(bitmap, name, dir)
    }

    /** The activity's window with every other window (sheets, dialogs, menus) drawn over it. */
    private fun shot(dir: File, name: String) {
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        overlay(bitmap, name, dir)
    }

    private fun overlay(bitmap: Bitmap, name: String, dir: File) {
        val canvas = android.graphics.Canvas(bitmap)
        val activityDecor = compose.activity.window.decorView
        for (view in rootViews()) {
            if (view === activityDecor || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            val lp = view.layoutParams as? android.view.WindowManager.LayoutParams
            // Robolectric leaves a dialog's window at the top left, without its dim: centre and dim it as a device would.
            if (lp != null && lp.flags and android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND != 0) {
                canvas.drawColor(android.graphics.Color.argb((lp.dimAmount * 255).toInt(), 0, 0, 0))
            }
            if (at[0] == 0 && at[1] == 0 && view.width < bitmap.width) {
                at[0] = (bitmap.width - view.width) / 2
                at[1] = (bitmap.height - view.height) / 2
            }
            canvas.save()
            canvas.translate(at[0].toFloat(), at[1].toFloat())
            view.draw(canvas)
            canvas.restore()
        }
        val file = File(dir, "$name.png")
        log("shot $name")
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        println("screenshot: ${file.absolutePath}")
    }
}
