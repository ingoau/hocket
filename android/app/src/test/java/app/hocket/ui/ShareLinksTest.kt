package app.hocket.ui

import android.content.Intent
import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.core.view.captureToBitmapAsync
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.api.Command
import app.hocket.core.api.CommandStashAddInner
import app.hocket.core.api.TrackRef
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.io.File

/**
 * Sharing the stash: a whole album in it shares as the album's one link, the rest a link a song,
 * Navidrome's or Squigly's; the menu's pages take the songs' place; several links open the page that puts them together (on their own lines or one line, named
 * or bare) before the share sheet gets the text. With `HOCKET_SCREENSHOT_DIR` it also saves the page.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h915dp-night-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ShareLinksTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    @Test
    fun stashSharesAWholeAlbumAsItsLinkAndPutsTheLinksTogether() {
        val core = TestCore()
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        val lib = core.fake.library
        val source = core.client.queue.value.current!!.item.track.source
        val album = lib.albums.first { lib.albumTracks(it.id).size >= 2 }
        val other = lib.tracks.first { it.albumId != album.id }
        val refs = lib.albumTracks(album.id).map { TrackRef(source, it.id) } + TrackRef(source, other.id)
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(refs)))
        compose.waitUntil(5_000) { core.client.stash.value.size == refs.size }
        settle()

        compose.onNodeWithTag("stash.chip").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithTag("stash.list").performScrollToNode(hasTestTag("stash.menu"))
        settle()
        compose.onNodeWithTag("stash.menu.share").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithTag("stash.menu.share.navidrome").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("stash.menu.shareLinks.preview").fetchSemanticsNodes().isNotEmpty() }
        settle()

        // The page takes the songs' place.
        assertEquals(0, compose.onAllNodesWithTag("stash.row").fetchSemanticsNodes().size)

        val albumUrl = "https://navidrome.example/share/${album.id}"
        val songUrl = "https://navidrome.example/share/${other.id}"
        assertEquals("$albumUrl\n$songUrl", preview())
        shot("share-links-1-new-lines")

        compose.onNodeWithTag("stash.menu.shareLinks.labels").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertEquals("${album.name} – ${album.artist}: $albumUrl\n${other.title} – ${other.artist}: $songUrl", preview())
        shot("share-links-2-names")

        compose.onNodeWithTag("stash.menu.shareLinks.oneLine").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        val oneLine = "${album.name} – ${album.artist}: $albumUrl ${other.title} – ${other.artist}: $songUrl"
        assertEquals(oneLine, preview())
        shot("share-links-3-one-line")

        compose.onNodeWithTag("stash.menu.shareLinks.send").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        val chooser = shadowOf(compose.activity).nextStartedActivity
        assertEquals(Intent.ACTION_CHOOSER, chooser?.action)
        @Suppress("DEPRECATION")
        val sent = chooser!!.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)!!
        assertEquals(oneLine, sent.getStringExtra(Intent.EXTRA_TEXT))

        // Squigly: a page each for the album and the song, put together as chosen before.
        compose.onNodeWithTag("stash.list").performScrollToNode(hasTestTag("stash.menu.share"))
        settle()
        assertTrue(compose.onAllNodesWithTag("stash.row").fetchSemanticsNodes().isNotEmpty())
        compose.onNodeWithTag("stash.menu.share").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertEquals(0, compose.onAllNodesWithTag("stash.row").fetchSemanticsNodes().size)
        shot("share-links-4-choices", scrollTo = "stash.menu.share.songLink")
        compose.onNodeWithTag("stash.menu.share.songLink").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("stash.menu.shareLinks.preview").fetchSemanticsNodes().isNotEmpty() }
        settle()
        val squiglyAlbum = "https://squigly.link/?link=https%3A%2F%2Fwww.deezer.com%2Falbum%2F${album.id}"
        val squiglySong = "https://squigly.link/?link=https%3A%2F%2Fwww.deezer.com%2Ftrack%2F${other.id}"
        assertEquals("${album.name} – ${album.artist}: $squiglyAlbum ${other.title} – ${other.artist}: $squiglySong", preview())
        shot("share-links-5-squigly")

        // Back to the menu: it's in view where it was, and the songs are back above it.
        compose.onNodeWithTag("stash.menu.shareLinks.back").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithTag("stash.menu.share").assertIsDisplayed()
        compose.onNodeWithTag("stash.list").performScrollToNode(hasTestTag("stash.row"))
        settle()
        assertTrue(compose.onAllNodesWithTag("stash.row").fetchSemanticsNodes().isNotEmpty())
    }

    private fun preview(): String = compose.onNodeWithTag("stash.menu.shareLinks.preview").fetchSemanticsNode()
        .config.getOrNull(SemanticsProperties.Text)?.joinToString("") { it.text }.orEmpty()

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_200)
        compose.waitForIdle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<android.view.View> {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).toList()
    }

    /** The activity's window with every other window (the sheets) drawn over it; only with an output directory. */
    private fun shot(name: String, scrollTo: String = "stash.menu.shareLinks.send") {
        val dir = outDir ?: return
        dir.mkdirs()
        compose.onNodeWithTag("stash.list").performScrollToNode(hasTestTag(scrollTo))
        settle()
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        val canvas = android.graphics.Canvas(bitmap)
        val activityDecor = compose.activity.window.decorView
        for (view in rootViews()) {
            if (view === activityDecor || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            var drawn: Bitmap? = null
            compose.runOnUiThread {
                val future = view.captureToBitmapAsync(null)
                while (!future.isDone) ShadowLooper.idleMainLooper()
                drawn = future.get()
            }
            canvas.drawBitmap(drawn!!, at[0].toFloat(), at[1].toFloat(), null)
        }
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
