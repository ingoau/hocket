package app.hocket.ui

import android.graphics.Bitmap
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.ArtworkSizes
import app.hocket.core.Commands
import app.hocket.core.api.TrackRef
import app.hocket.ui.components.ArtworkPathCache
import app.hocket.ui.nav.AppRoot
import coil3.ImageLoader
import coil3.SingletonImageLoader
import coil3.imageDecoderEnabled
import coil3.request.ImageRequest
import kotlinx.coroutines.runBlocking
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.After
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.io.FileOutputStream

/**
 * Frame-by-frame recordings (30 fps) of an AutoMix transition between two albums, in the mini
 * player and in the full player: the incoming cover fades in over the fade while the title
 * switches at the handover. For review by eye (stitch with ffmpeg); only runs with an output
 * directory (HOCKET_COVERS, a folder of images, swaps the fake's look-alike gradients for real covers):
 *
 *     HOCKET_SCREENSHOT_DIR=/tmp/automix HOCKET_COVERS=/path/to/covers ./gradlew :app:testDebugUnitTest --tests '*AutomixArtworkRecordingTest*' --rerun
 *     ffmpeg -framerate 30 -i /tmp/automix/full/f%03d.png -pix_fmt yuv420p full.mp4
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AutomixArtworkRecordingTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    /** The clock the fake stamps with and the client extrapolates by, advanced with the frames. */
    private var clock = 1_800_000_000_000.0

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()

    @Test
    fun transitions() {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR to write recording frames", dir != null)
        dir!!.mkdirs()
        val core = TestCore(startPlaying = false, now = { clock })
        // Songs from different albums, so the covers differ.
        val picked = core.fake.library.tracks.distinctBy { it.coverArt }.take(4)
        useCovers(core, picked.mapNotNull { it.coverArt })
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }

        fun play() {
            core.client.dispatch(Commands.playTracks(picked.map { TrackRef(core.fake.library.serverId, it.id) }, 0, "Mix"))
            settle()
        }

        play()
        compose.waitUntil(5_000) { exists("miniPlayer") }
        settle()
        record(File(dir, "mini"), core)

        play()
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("player.playPause") }
        settle()
        record(File(dir, "full"), core)
    }

    /**
     * With HOCKET_COVERS (a folder of images), cover `i` stands for the `i`th song's: the fake's
     * gradients are too alike to see a fade between. Loaded into the image loader's memory first,
     * so they draw at once (a fresh load crossfades on a clock the test only advances by hand).
     */
    private fun useCovers(core: TestCore, ids: List<String>) {
        val files = System.getenv("HOCKET_COVERS")?.let { File(it).listFiles()?.filter(File::isFile)?.sortedBy(File::getName) }.orEmpty()
        if (files.isEmpty()) return
        val byId = ids.withIndex().associate { (i, id) -> id to files[i % files.size] }
        core.fake.artworkFile = { id, _ -> byId[id]?.absolutePath }
        val context = compose.activity
        // Robolectric's ImageDecoder throws ("Only supported on Android"): decode with BitmapFactory.
        SingletonImageLoader.setUnsafe(ImageLoader.Builder(context).imageDecoderEnabled(false).build())
        runBlocking {
            for ((id, file) in byId) for (size in listOf(ArtworkSizes.THUMB, ArtworkSizes.LIST, ArtworkSizes.GRID, ArtworkSizes.FULL, ArtworkSizes.HERO)) {
                ArtworkPathCache.put(ArtworkPathCache.key(id, size), file.absolutePath)
                SingletonImageLoader.get(context).execute(ImageRequest.Builder(context).data(file).size(size).build())
            }
        }
    }

    /**
     * Lets decoding (off the main thread) land and the UI settle. Robolectric's SystemClock stands
     * still unless advanced, and the image loader's crossfade runs on it.
     */
    @After
    fun resetImageLoader() = SingletonImageLoader.reset()

    private fun settle() {
        repeat(4) {
            Thread.sleep(300)
            clock += 400
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(400))
            compose.mainClock.advanceTimeBy(400)
            compose.waitForIdle()
        }
    }

    /** Half a second still, a [FADE_MS] transition handing over halfway, then half a second after. */
    private fun record(sub: File, core: TestCore) {
        sub.mkdirs()
        var n = 0
        fun frame() = shot(sub, "f" + (n++).toString().padStart(3, '0'))
        fun step() {
            clock += FRAME_MS
            compose.mainClock.advanceTimeBy(FRAME_MS)
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(FRAME_MS))
            frame()
        }
        compose.mainClock.autoAdvance = false
        repeat(15) { step() }
        core.fake.beginTransition(FADE_MS)
        shadowOf(Looper.getMainLooper()).idle()
        val frames = (FADE_MS / FRAME_MS).toInt()
        for (i in 0 until frames) {
            if (i == frames / 2) {
                core.fake.handOverTransition()
                shadowOf(Looper.getMainLooper()).idle()
            }
            step()
        }
        core.fake.endTransition()
        shadowOf(Looper.getMainLooper()).idle()
        repeat(15) { step() }
        compose.mainClock.autoAdvance = true
        compose.waitForIdle()
    }

    private fun shot(dir: File, name: String) {
        val bmp = compose.onRoot().captureToImage().asAndroidBitmap()
        FileOutputStream(File(dir, "$name.png")).use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    private companion object {
        const val FRAME_MS = 33L
        const val FADE_MS = 6_000L
    }
}
