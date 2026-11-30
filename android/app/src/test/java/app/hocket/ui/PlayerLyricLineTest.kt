package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.ui.semantics.SemanticsActions
import android.graphics.Bitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.click
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsSource
import app.hocket.core.api.LyricsTier
import app.hocket.core.api.TrackRef
import app.hocket.ui.lyrics.PlayerLyricLineShown
import app.hocket.ui.nav.AppRoot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * The line being sung in the full player (`lyrics.playerLine`): off by default (no line); on, it
 * shows above the title with the artwork moved up to make room, and nothing else on the page moves.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PlayerLyricLineTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private fun exists(tag: String) = runCatching { compose.onNodeWithTag(tag).assertExists() }.isSuccess

    private fun bounds(tag: String) = compose.onNodeWithTag(tag, useUnmergedTree = true).fetchSemanticsNode().boundsInRoot

    private fun shown() = compose.onNodeWithTag("player.lyricLine", useUnmergedTree = true).fetchSemanticsNode().config.getOrNull(PlayerLyricLineShown) == true

    /** The clock the fake core and the player run on: moved by hand, so the playhead is where the test puts it. */
    private var clock = 1_000_000.0

    /** On a tall phone the band comes out of the artwork's spare room: the artwork moves up, the same size. */
    @Test
    fun offByDefaultAndOnWithoutMovingTheControls() = check(shrinks = false)

    /** On a short phone there's no spare room: the artwork shrinks by the band instead. The controls still stay put. */
    @Test
    @Config(qualifiers = "w411dp-h640dp")
    fun onAShortPhoneTheArtworkShrinks() = check(shrinks = true)

    private fun check(shrinks: Boolean) {
        val core = TestCore(now = { clock })
        val lyrics = core.fake.library.lyricsByTrack
        val track = lyrics.entries.first { it.value?.tier == LyricsTier.Syllable }.key
        val plain = core.fake.library.tracks.first { lyrics[it.id] == null }.id
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, track)), 0, "Lyrics"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == track }
        assertEquals("false", core.client.settings.value[SettingKeys.LYRICS_PLAYER_LINE]?.value?.trim())
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("player.playPause") }
        compose.waitForIdle()
        assertFalse("no line by default", exists("player.lyricLine"))
        val controls = listOf("player.title", "player.artistLine", "player.elapsed", "player.playPause", "player.mode.queue")
        val before = controls.associateWith { bounds(it) }
        val art = bounds("player.artwork")
        // The line's playhead ticks every frame while a song plays: the clock goes by hand.
        compose.mainClock.autoAdvance = false
        fun frames(n: Int = 30) = repeat(n) { compose.mainClock.advanceTimeByFrame() }

        core.client.dispatch(Commands.setSetting(SettingKeys.LYRICS_PLAYER_LINE, "true"))
        frames()
        // Into the first line (the fake's lyrics start 8 s in).
        clock += 9_000
        frames(60)
        assertTrue("a line shows", shown())
        for (t in controls) assertEquals("$t moved", before[t], bounds(t))
        // The artwork moves up to make room for it (and only up); on a short phone it is smaller.
        val up = bounds("player.artwork")
        assertTrue("the artwork up: $art -> $up", up.bottom < art.bottom && up.top <= art.top)
        if (shrinks) assertTrue("the artwork smaller: $art -> $up", up.height < art.height)

        // A song without lyrics keeps the room: the artwork stays where it is from song to song.
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, plain)), 0, "Plain"))
        frames(60)
        assertEquals(plain, core.client.nowPlaying.value?.track?.id)
        assertFalse("no line without lyrics", shown())
        assertEquals("the artwork without lyrics", up, bounds("player.artwork"))
        for (t in listOf("player.elapsed", "player.playPause", "player.mode.queue")) assertEquals("$t moved", before[t], bounds(t))

        core.client.dispatch(Commands.setSetting(SettingKeys.LYRICS_PLAYER_LINE, "false"))
        frames()
        assertFalse("off again", exists("player.lyricLine"))
        assertEquals("the artwork back", art, bounds("player.artwork"))
    }

    /**
     * A line much too wide for one line comes up in pieces, one line each, without moving anything
     * (saved as PNGs for a look with HOCKET_SCREENSHOT_DIR set). It stays as the player is swiped
     * down, and a tap on it opens the lyrics.
     */
    @Test
    fun aLongLineComesUpInPiecesStaysAsThePlayerIsSwipedAndOpensTheLyrics() {
        val core = TestCore(now = { clock })
        val lyrics = core.fake.library.lyricsByTrack
        val track = lyrics.entries.first { it.value?.tier == LyricsTier.Line }.key
        val long = "I've been waiting here all night long, for you to call me back again tonight, my love"
        lyrics[track] = Lyrics(track, LyricsTier.Line, "en", null, null, emptyList(),
            listOf(LyricLine(8_000u, null, long, emptyList(), null, false, null), LyricLine(20_000u, null, "Short and sweet", emptyList(), null, false, null)), LyricsSource.Server, 0)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, track)), 0, "Lyrics"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == track }
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("player.playPause") }
        compose.waitForIdle()
        compose.mainClock.autoAdvance = false
        fun frames(n: Int = 60) = repeat(n) { compose.mainClock.advanceTimeByFrame() }
        core.client.dispatch(Commands.setSetting(SettingKeys.LYRICS_PLAYER_LINE, "true"))
        frames()
        val controls = listOf("player.title", "player.artwork", "player.elapsed", "player.playPause")
        val before = controls.associateWith { bounds(it) }
        val dir = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))?.takeIf { it.isNotBlank() }?.let(::File)
        for ((i, at) in listOf(9_000L, 17_000L).withIndex()) {
            clock += at - if (i == 0) 0L else 9_000L
            frames()
            assertTrue("a line shows at $at", shown())
            for (t in controls) assertEquals("$t moved", before[t], bounds(t))
            dir?.let { d ->
                d.mkdirs()
                val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap()
                File(d, "player-long-line-$i.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
            }
        }

        // Swiped part way down (and held): the player moves, the line stays.
        val title = bounds("player.title")
        compose.onNodeWithTag("player.title").performTouchInput { down(center); repeat(10) { moveBy(Offset(0f, 30f)) } }
        frames()
        assertTrue("the player moved", bounds("player.title").top > title.top)
        assertTrue("the line stays as the player is swiped", shown())
        compose.onNodeWithTag("player.title").performTouchInput { repeat(10) { moveBy(Offset(0f, -30f)) }; up() }
        frames(120)
        assertEquals("back open", title, bounds("player.title"))
        assertTrue(shown())

        // A tap on the line (just above the title) opens the lyrics.
        val y = title.top - 28f * compose.density.density
        compose.onRoot().performTouchInput { click(Offset(title.center.x, y)) }
        frames(120)
        assertTrue("the lyrics open", exists("lyrics.page"))
    }
}
