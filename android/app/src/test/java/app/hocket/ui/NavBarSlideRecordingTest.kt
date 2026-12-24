package app.hocket.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.InMemoryNavBarPrefs
import app.hocket.RecentSearchPrefs
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.Command
import app.hocket.core.api.CommandStashAddInner
import app.hocket.core.ref
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.PinTap
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import app.hocket.ui.nav.LocalNavBarPrefs
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.nio.ByteBuffer

/** Pipe the real Compose frames straight to ffmpeg to avoid gigabytes of temporary files.
 * HOCKET_SLIDE_VIDEO_DIR=/tmp/slides ./gradlew :app:testDebugUnitTest --tests '*NavBarSlideRecordingTest*' --rerun
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NavBarSlideRecordingTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    @Test fun glide() = record("Glide")
    @Test fun reversals() = record("Reversals")
    @Test fun overswipe() = record("Overswipe")
    @Test fun directMenu() = record("Direct")
    @Test fun slideMenu() = record("Across")
    @Test fun taps() = record("Taps")
    @Test fun stash() = record("Stash")
    @Test fun snapToMenu() = record("Snap")
    @Test fun drawers() = record("Drawers")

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
            val prefs = remember {
                InMemoryNavBarPrefs(if (take == "Drawers") listOf("home", "library", "devices") else emptyList())
            }
            CompositionLocalProvider(LocalFakeCoreBanner provides false, LocalNavBarPrefs provides prefs) {
                AppRoot(core.client)
            }
        }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("home.item").fetchSemanticsNodes().isNotEmpty() }
        if (take == "Stash") {
            core.client.dispatch(Command.StashAdd(CommandStashAddInner(core.fake.library.tracks.take(3).map { it.ref })))
            compose.waitUntil(5_000) { core.client.stash.value.isNotEmpty() }
        }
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
            fun lift(settleFrames: Int = 44) {
                compose.onRoot().performTouchInput { up() }
                finger = null
                frames(settleFrames)
            }
            fun tap(item: String, settleFrames: Int = 45) {
                val center = compose.onNodeWithTag("navBar.$item").fetchSemanticsNode().boundsInRoot.center
                press((center.x - size.width / 2f) / density)
                lift(settleFrames)
            }
            frames(24)
            if (take == "Reversals") {
                press(-72f)
                slide(-32f, 18)
                slide(0f, 5)
                slide(-72f, 7)
                frames(18)
                slide(72f, 16)
                slide(-72f, 16)
                frames(16)
                lift()
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
            } else if (take == "Drawers") {
                press(-72f)
                slide(0f, 36)
                frames(15)
                slide(74f, 30)
                frames(14)
                lift(56)
                compose.onNodeWithTag("handoff.sheet").assertIsDisplayed()
                compose.onNode(hasAnyAncestor(hasTestTag("handoff.sheet")) and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss), useUnmergedTree = true)
                    .performSemanticsAction(SemanticsActions.Dismiss)
                frames(62)
                compose.onNodeWithTag("handoff.sheet").assertDoesNotExist()
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
            } else if (take == "Stash") {
                fun x(tag: String) = (compose.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot.center.x - size.width / 2f) / density
                val chip = x("stash.chip")
                press(x("navBar.home"))
                slide(chip - 44f, 58)
                frames(12)
                slide(chip, 22)
                frames(22)
                rise()
                hover("stash.chip.menu.playNext", 19)
                slide(chip, 27)
                frames(14)
                slide(x("navBar.library"), 29)
                lift()
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
                tap("home")
                press(x("navBar.home"))
                slide(x("stash.chip"), 58)
                frames(22)
                lift(54)
                compose.onNodeWithTag("stash.sheet").assertIsDisplayed()
                compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
                frames(60)
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
            } else if (take == "Snap") {
                press(-72f)
                slide(72f, 42)
                slide(-47f, 50)
                frames(12)
                rise()
                compose.onNodeWithTag("navBar.home.menu").assertIsDisplayed()
                hover("navBar.home.menu.settings", 24)
                frames(12)
                slide(-47f, 30)
                slide(74f, 40)
                lift()
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
            } else if (take == "Taps") {
                tap("search")
                compose.onNodeWithTag("search.screen").assertIsDisplayed()
                tap("library")
                compose.onNodeWithTag("library.grid").assertIsDisplayed()
                tap("home")
                tap("library")
                tap("search", 9)
                tap("home", 9)
                tap("library")
                tap("home")
                compose.onNodeWithTag("home.screen").assertIsDisplayed()
            } else if (take == "Overswipe") {
                press(-72f)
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
                press(-72f)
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
                press(-72f)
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
                press(-72f)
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
