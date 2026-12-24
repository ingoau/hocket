package app.hocket.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.RecentSearchPrefs
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.PinTap
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.ByteBuffer

/** Same motion in each take. Pipe frames straight to ffmpeg to avoid gigabytes of temporary files.
 * HOCKET_SLIDE_VIDEO_DIR=/tmp/slides ./gradlew :app:testDebugUnitTest --tests '*NavBarSlideRecordingTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NavBarSlideRecordingTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    @Test fun glide() = record("Glide")
    @Test fun overswipe() = record("Overswipe")
    @Test fun directMenu() = record("Direct")
    @Test fun slideMenu() = record("Across")

    private fun record(take: String) {
        val path = System.getenv("HOCKET_SLIDE_VIDEO_DIR")
        assumeTrue(!path.isNullOrBlank())
        val dir = File(path!!).apply { mkdirs() }
        val core = TestCore(startPlaying = false)
        if (take == "Across") {
            val recent = RecentSearchPrefs(compose.activity)
            listOf("Wild Static", "Halfway Home", "Arrivals").forEach { recent.remember(it) }
        }
        compose.setThemedContent(core) {
            CompositionLocalProvider(LocalFakeCoreBanner provides false) {
                AppRoot(core.client)
            }
        }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("home.item").fetchSemanticsNodes().isNotEmpty() }
        if (take == "Across") {
            val pins = core.fake.library.albums.take(4).map { PinEntry(PinKind.Album.id, it.id, PinTap.Open.id) }
            core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, LibraryPins.encode(pins)))
        }
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
        compose.mainClock.autoAdvance = false
        val size = compose.onRoot().fetchSemanticsNode().size
        val density = compose.activity.resources.displayMetrics.density
        val y = compose.onNodeWithTag("navBar.home").fetchSemanticsNode().boundsInRoot.center.y
        fun point(dp: Float) = Offset(size.width / 2f + dp * density, y)
        val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.argb(115, 255, 255, 255) }
        val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.argb(145, 55, 50, 62)
            this.style = Paint.Style.STROKE
            strokeWidth = density * 1.5f
        }
        val pixels = ByteBuffer.allocate(size.width * size.height * 4)
        val video = ProcessBuilder(
            "ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pixel_format", "rgba",
            "-video_size", "${size.width}x${size.height}", "-framerate", "60", "-i", "-",
            "-threads", "2", "-c:v", "libx264", "-preset", "veryfast", "-crf", "15",
            "-pix_fmt", "yuv420p", "-movflags", "+faststart", File(dir, "$take.mp4").absolutePath,
        ).redirectError(ProcessBuilder.Redirect.INHERIT).start()
        video.outputStream.use { stream ->
            var finger: Offset? = null
            fun frames(count: Int) = repeat(count) {
                compose.mainClock.advanceTimeByFrame()
                val capture = compose.onRoot().captureToImage().asAndroidBitmap()
                val bmp = if (capture.isMutable) capture else capture.copy(Bitmap.Config.ARGB_8888, true)
                if (bmp !== capture) capture.recycle()
                finger?.let { at ->
                    Canvas(bmp).apply {
                        drawCircle(at.x, at.y, 14f * density, fill)
                        drawCircle(at.x, at.y, 14f * density, ring)
                    }
                }
                pixels.clear()
                bmp.copyPixelsToBuffer(pixels)
                stream.write(pixels.array())
                bmp.recycle()
            }
            fun press(x: Float) {
                finger = point(x)
                compose.onRoot().performTouchInput { down(point(x)) }
                frames(3)
            }
            fun moveToPoint(to: Offset, count: Int) {
                val from = finger!!
                for (i in 1..count) {
                    val t = i.toFloat() / count
                    val at = from + (to - from) * (t + t * t - t * t * t)
                    finger = at
                    compose.onRoot().performTouchInput { moveTo(at, 1) }
                    frames(1)
                }
            }
            fun slide(x: Float, count: Int) = moveToPoint(point(x), count)
            fun rise() {
                moveToPoint(finger!! - Offset(0f, 46f * density), 12)
                frames(16)
            }
            fun hover(tag: String, count: Int) {
                val row = compose.onNodeWithTag(tag, useUnmergedTree = true).fetchSemanticsNode().boundsInRoot
                moveToPoint(Offset(finger!!.x.coerceIn(row.left + 12f, row.right - 12f), row.center.y), count)
                frames(14)
            }
            fun lift() {
                compose.onRoot().performTouchInput { up() }
                finger = null
                frames(44)
            }
            frames(24)
            press(-72f)
            if (take == "Overswipe") {
                slide(-158f, 35)
                frames(12)
                slide(0f, 55)
                frames(10)
                slide(166f, 58)
                frames(15)
                lift()
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
                press(72f)
                slide(-162f, 73)
                frames(12)
                lift()
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
            } else if (take == "Direct") {
                rise()
                hover("navBar.home.menu.settings", 24)
                hover("navBar.home.menu.downloads", 28)
                slide(-72f, 38)
                frames(20)
                slide(0f, 36)
                frames(12)
                slide(78f, 36)
                frames(14)
                lift()
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
            } else if (take == "Across") {
                slide(0f, 37)
                frames(12)
                slide(70f, 37)
                frames(16)
                rise()
                val albums = core.fake.library.albums
                hover("navBar.library.menu.${PinKind.Album.id}.${albums[2].id}", 23)
                hover("navBar.library.menu.${PinKind.Album.id}.${albums[0].id}", 27)
                slide(70f, 37)
                frames(14)
                slide(0f, 38)
                frames(14)
                rise()
                hover("navBar.search.menu.1", 26)
                hover("navBar.search.menu.0", 22)
                lift()
                compose.onNodeWithTag("search.screen").assertIsDisplayed()
            } else {
                slide(22f, 52)
                frames(18)
                compose.onNodeWithTag("search.screen").assertIsDisplayed()
                slide(80f, 42)
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
                frames(24)
                slide(-23f, 54)
                frames(12)
                slide(-82f, 38)
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
                frames(8)
                lift()
                press(-72f)
                slide(82f, 53)
                lift()
            }
        }
        check(video.waitFor() == 0)
    }
}
