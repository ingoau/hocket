package app.hocket.ui

import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.api.Command
import app.hocket.core.api.Event
import app.hocket.core.api.EventLyricsChangedInner
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsSource
import app.hocket.core.api.LyricsTier
import app.hocket.core.api.Track
import app.hocket.core.api.TrackRef
import app.hocket.core.client.CoreClient
import app.hocket.core.toSummary
import app.hocket.ui.lyrics.opening
import app.hocket.ui.player.SongInfoSheet
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import kotlin.math.abs

/**
 * The song's details in their sheet: how its lyrics start on a card, opening to all of them over the
 * whole sheet, back to the details first and only then out of the sheet, lines held there to share;
 * and the sheet gliding from one tab's height to another's.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SongInfoSheetTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private var dismissed = 0

    private fun has(tag: String) = compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    @Test
    fun theLyricsOpenOverTheSheetAndBackReturnsToTheDetails() {
        open(TestCore(startPlaying = false))
        assertEquals("Show all lyrics", compose.onNodeWithTag("player.about.lyrics").fetchSemanticsNode().config[SemanticsActions.OnClick].label)

        openLyrics()
        assertTrue("the lyrics take the details' place", has("songLyrics") && !has("player.about"))
        val sheet = compose.onNodeWithTag("info").fetchSemanticsNode().boundsInRoot
        val page = compose.onNodeWithTag("songLyrics").fetchSemanticsNode()
        assertTrue("the lyrics fill the screen (${page.boundsInWindow} in $sheet)", page.size.height > compose.activity.window.decorView.height * 0.8f)

        val at = page.boundsInWindow
        gesture(0.6f, commit = false)
        assertTrue("a cancelled back gesture stays on the lyrics", has("songLyrics") && !has("player.about"))
        assertEquals("back where they were", at, compose.onNodeWithTag("songLyrics").fetchSemanticsNode().boundsInWindow)
        gesture(1f, commit = true)
        assertTrue("back returns to the details", has("player.about") && !has("songLyrics"))
        assertEquals(0, dismissed)

        openLyrics()
        compose.onNodeWithTag("songLyrics.back").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertTrue("so does the arrow", has("player.about") && !has("songLyrics"))
        assertEquals(0, dismissed)

        gesture(1f, commit = true)
        assertEquals("back on the details closes the sheet", 1, dismissed)
    }

    @Test
    fun holdingALineSharesIt() {
        open(TestCore(startPlaying = false))
        openLyrics()
        compose.mainClock.autoAdvance = false
        // Held, then dragged on to the next one.
        val next = compose.onNodeWithTag("songLyrics.line.1").fetchSemanticsNode().boundsInRoot.center
        val from = compose.onNodeWithTag("songLyrics.line.0").fetchSemanticsNode().boundsInRoot
        compose.onNodeWithTag("songLyrics.line.0").performTouchInput { down(center) }
        repeat(40) { compose.mainClock.advanceTimeByFrame() }
        assertTrue("the badge counts the picked lines", has("lyrics.dragSelect.badge"))
        assertFalse("nothing opens until the finger lifts", has("lyrics.share"))
        compose.onNodeWithTag("songLyrics.line.0").performTouchInput { moveTo(androidx.compose.ui.geometry.Offset(next.x - from.left, next.y - from.top), 16) }
        compose.mainClock.advanceTimeByFrame()
        assertEquals(listOf(true, true, false), (0..2).map { compose.onNodeWithTag("songLyrics.line.$it").fetchSemanticsNode().config.getOrNull(SemanticsProperties.Selected) == true })
        compose.onNodeWithTag("songLyrics.line.0").performTouchInput { up() }
        advanceUntil("the share card") { has("lyrics.share.card") }
        val card = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].joinToString()
        assertTrue("both lines are on the card: $card", card.contains("Line 1 of the song") && card.contains("Line 2 of the song") && !card.contains("Line 3"))
    }

    /** As the accessibility services do it. */
    @Test
    fun aLinesLongClickSharesIt() {
        open(TestCore(startPlaying = false))
        openLyrics()
        compose.mainClock.autoAdvance = false
        val action = compose.onNodeWithTag("songLyrics.line.5").fetchSemanticsNode().config[SemanticsActions.OnLongClick]
        assertEquals("Share lyrics", action.label)
        compose.onNodeWithTag("songLyrics.line.5").performSemanticsAction(SemanticsActions.OnLongClick)
        advanceUntil("the share card") { has("lyrics.share.card") }
        val card = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].joinToString()
        assertTrue("the held line is on the card: $card", card.contains("Line 6 of the song"))
    }

    /** The player's own details follow the song playing, but lyrics being read stay put. */
    @Test
    fun theNextSongDoesNotTakeTheLyricsAway() {
        val core = TestCore(startPlaying = false)
        val (first, second) = core.fake.library.tracks.take(2)
        core.fake.library.lyricsByTrack[first.id] = lyricsOf(first)
        core.fake.library.lyricsByTrack[second.id] = null
        start(core)
        val refs = listOf(first, second).map { TrackRef(core.fake.library.serverId, it.id) }
        core.client.dispatch(Commands.playTracks(refs, 0, "Info"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == first.id }
        compose.setThemedContent(core) { SongInfoSheet(onDismiss = { dismissed++ }, testTag = "info", onOpenAlbum = null, onOpenArtist = null) }
        settle()
        openLyrics()
        core.client.dispatch(Command.Next)
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == second.id }
        settle()
        assertTrue("still reading the first song", has("songLyrics.line.0"))
        compose.onNodeWithTag("songLyrics.back").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertTrue(has("player.about"))
        assertFalse("the second song has no lyrics to show", has("player.about.lyrics"))
    }

    /** The core has none cached: they come a moment later, and stay while the client lets go of older songs' lyrics. */
    @Test
    fun lyricsThatComeLaterGetTheirCardAndKeepIt() {
        val core = TestCore(startPlaying = false)
        val track = open(core) { null }
        assertFalse(has("player.about.lyrics"))
        announce(core, track.id, lyricsOf(track))
        settle()
        assertTrue("the card comes with them", has("player.about.lyrics"))
        repeat(CoreClient.LYRICS_CACHE_CAP + 1) { announce(core, "other$it", null) }
        settle()
        assertFalse(core.client.lyrics.value.containsKey(track.id))
        assertTrue("and stays", has("player.about.lyrics"))
    }

    /** "None" from while the server was out of reach: the core has found some since, without saying so. */
    @Test
    fun lyricsFoundSinceReplaceNone() {
        val core = TestCore(startPlaying = false)
        announce(core, core.fake.library.tracks.first().id, null)
        open(core)
        assertTrue(has("player.about.lyrics"))
    }

    /** The core drops this song's fetch when another starts playing: the sheet asks again. */
    @Test
    fun lyricsAreAskedForAgainWhenAnotherSongStarts() {
        val core = TestCore(startPlaying = false)
        val track = open(core) { null }
        core.fake.library.lyricsByTrack[track.id] = lyricsOf(track)
        settle()
        assertFalse(has("player.about.lyrics"))
        val other = core.fake.library.tracks[1]
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, other.id)), 0, "Other"))
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.id == other.id }
        settle()
        assertTrue(has("player.about.lyrics"))
    }

    /** Growing with every frame would hold up the sheet's opening: its card is there at once then. */
    @Test @Config(qualifiers = "w411dp-h1200dp-xxhdpi")
    fun lyricsThatComeWhileTheSheetOpensDoNotGlideIn() {
        val core = TestCore(startPlaying = false)
        val track = core.fake.library.tracks.first()
        core.fake.library.lyricsByTrack[track.id] = null
        start(core)
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { SongInfoSheet(onDismiss = { dismissed++ }, testTag = "info", onOpenAlbum = {}, onOpenArtist = {}, track = track.toSummary()) }
        advanceUntil("the details") { has("player.about") }
        repeat(3) { compose.mainClock.advanceTimeByFrame() }
        fun height() = compose.onNodeWithTag("player.about").fetchSemanticsNode().size.height
        val before = height()
        announce(core, track.id, lyricsOf(track))
        compose.waitForIdle()
        repeat(3) { compose.mainClock.advanceTimeByFrame() }
        val soon = height()
        settle()
        assertTrue("the card makes the details taller ($before to ${height()})", height() > before + 60)
        assertEquals("all at once", height(), soon)
    }

    @Test
    fun aSongWithoutWordsHasNoLyricsCard() {
        open(TestCore(startPlaying = false)) { t -> lyricsOf(t).copy(lines = listOf(line(""), line("  "))) }
        assertTrue(has("player.about"))
        assertFalse(has("player.about.lyrics"))
    }

    @Test
    fun theCardStartsWithTheMainVoicesFirstLines() {
        val doc = lyrics("t", listOf(line(""), line("One "), line("(ooh)", background = true), line(""), line("Two"), line("Three"), line("Four")))
        assertEquals("One\nTwo\nThree", doc.opening())
        assertEquals("only sub-voices: those, then", "(ooh)", doc.copy(lines = listOf(line("(ooh)", background = true))).opening())
    }

    /** On a screen tall enough for the Song tab to leave room above it. */
    @Test @Config(qualifiers = "w411dp-h1200dp-xxhdpi")
    fun theSheetGlidesFromTabToTab() {
        open(TestCore(startPlaying = false))
        compose.mainClock.autoAdvance = false
        glides("to File", 150) { tab(2) }
        glides("back to Song", 150) { tab(0) }
        glides("into the lyrics", 150) { compose.onNodeWithTag("player.about.lyrics").performSemanticsAction(SemanticsActions.OnClick) }
    }

    /** The Song tab runs on below the fold here: the sheet still moves from the start. */
    @Test @Config(qualifiers = "w411dp-h700dp-xxhdpi")
    fun aTabBelowTheFoldGlidesFromTheFold() {
        open(TestCore(startPlaying = false))
        compose.mainClock.autoAdvance = false
        glides("to File", 100, least = 5f) { tab(2) }
        glides("back to Song", 200, least = 5f) { tab(0) }
    }

    private fun tab(i: Int) = compose.onNodeWithTag("player.about.tab.$i").performSemanticsAction(SemanticsActions.OnClick)

    /** [go] changes the sheet's height, and [ms] in it is on its way there, at least [least] px from both ends. */
    private fun glides(label: String, ms: Long, least: Float = 20f, go: () -> Unit) {
        fun top() = compose.onAllNodesWithTag(if (has("songLyrics")) "songLyrics" else "player.about").fetchSemanticsNodes().first().boundsInWindow.top
        val from = top()
        go()
        // The tap's state change is announced on the looper: let it land before the clock moves.
        compose.waitForIdle()
        compose.mainClock.advanceTimeBy(ms)
        val mid = top()
        settle()
        val to = top()
        assertTrue("$label: the sheet's height changes ($from to $to)", abs(to - from) > 60f)
        assertTrue("$label: $ms ms in, the sheet is on its way ($from, $mid, $to)", mid > minOf(from, to) + least && mid < maxOf(from, to) - least)
    }

    private fun start(core: TestCore) {
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
    }

    private fun announce(core: TestCore, trackId: String, lyrics: Lyrics?) = compose.runOnUiThread { core.client.onEvent(Event.LyricsChanged(EventLyricsChangedInner(trackId, lyrics))) }

    /** The sheet for a song that is not playing, with [lyrics]. */
    private fun open(core: TestCore, lyrics: (Track) -> Lyrics? = ::lyricsOf): Track {
        val track = core.fake.library.tracks.first()
        core.fake.library.lyricsByTrack[track.id] = lyrics(track)
        start(core)
        compose.setThemedContent(core) { SongInfoSheet(onDismiss = { dismissed++ }, testTag = "info", onOpenAlbum = {}, onOpenArtist = {}, track = track.toSummary()) }
        settle()
        return track
    }

    private fun openLyrics() {
        compose.onNodeWithTag("player.about.lyrics").performSemanticsAction(SemanticsActions.OnClick)
        settle()
    }

    private fun line(text: String, background: Boolean = false) = LyricLine(text = text, background = background, syllables = emptyList())

    private fun lyrics(trackId: String, lines: List<LyricLine>) = Lyrics(trackId = trackId, tier = LyricsTier.Unsynced, source = LyricsSource.Server, lines = lines, agents = emptyList(), offsetMs = 0)

    private fun lyricsOf(track: Track) = lyrics(track.id, (1..30).map { line(if (it == 4) "" else "Line $it of the song") })

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
    }

    private fun advanceUntil(what: String, condition: () -> Boolean) {
        repeat(600) {
            if (condition()) return
            compose.mainClock.advanceTimeByFrame()
        }
        throw AssertionError("timed out waiting for $what")
    }

    @Suppress("UNCHECKED_CAST")
    private fun dispatcher(): androidx.activity.OnBackPressedDispatcher {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        val sheet = (field.get(global) as List<android.view.View>).last { it !== compose.activity.window.decorView }
        return sheet.findViewTreeOnBackPressedDispatcherOwner()!!.onBackPressedDispatcher
    }

    /** A back swipe from the left edge to [to], then let go ([commit]) or cancelled. */
    private fun gesture(to: Float, commit: Boolean) {
        val d = dispatcher()
        compose.runOnUiThread { d.dispatchOnBackStarted(BackEventCompat(0f, 1200f, 0f, BackEventCompat.EDGE_LEFT)) }
        for (i in 1..10) {
            val p = to * i / 10
            compose.runOnUiThread { d.dispatchOnBackProgressed(BackEventCompat(p * 400f, 1200f, p, BackEventCompat.EDGE_LEFT)) }
            compose.mainClock.advanceTimeBy(16)
        }
        compose.runOnUiThread { if (commit) d.onBackPressed() else d.dispatchOnBackCancelled() }
        settle()
    }
}
