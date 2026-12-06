package app.hocket.ui

import app.hocket.core.api.TrackRef

import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.api.Event
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsTier
import app.hocket.core.lyrics.LyricsCursor
import app.hocket.ui.lyrics.LyricsPage
import app.hocket.ui.lyrics.LyricsSemantics
import app.hocket.ui.lyrics.MAX_SHARED_LINES
import app.hocket.ui.lyrics.interlude
import app.hocket.ui.lyrics.interludeSlots
import app.hocket.ui.lyrics.isLineVisibleInViewport
import app.hocket.ui.lyrics.shouldReturnToLine
import app.hocket.ui.lyrics.toggleSharedLine
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.performSemanticsAction
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.concurrent.CopyOnWriteArrayList

/**
 * The syllable renderer against lyrics in Navidrome's enhanced shape (served by the fake core the
 * way the real core adapts them): the sweep follows each syllable's own cue start/end, is driven by
 * the extrapolated position (`PositionStamp` + clock) rather than by event arrival, lights a
 * background-vocal line as a sub-voice beside its main line, holds the last syllable through a gap
 * and shows the instrumental marker only for a long one.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LyricsPageTest {
    @get:Rule
    val compose = createComposeRule()

    private var clock = 1_000_000.0
    /** Every read of the clock (the fake's stamps and the client's extrapolation). */
    private var clockReads = 0
    private val core = TestCore(startPlaying = false, now = { clockReads++; clock })
    private val events = CopyOnWriteArrayList<Event>()

    private fun sweep(line: Int): List<Float> = compose.onNodeWithTag("lyrics.line.$line").fetchSemanticsNode().config[LyricsSemantics.Sweep]
    private fun lit(line: Int): Boolean = compose.onNodeWithTag("lyrics.line.$line").fetchSemanticsNode().config[LyricsSemantics.Lit]
    private fun focused(line: Int): Boolean = compose.onNodeWithTag("lyrics.line.$line").fetchSemanticsNode().config[LyricsSemantics.Focused]
    private fun voice(line: Int): String = compose.onNodeWithTag("lyrics.line.$line").fetchSemanticsNode().config[LyricsSemantics.Voice]

    /** Moves the clock (no core event) and lets the frame loop pick the new position up. */
    private fun at(positionMs: Long) {
        clock = 1_000_000.0 + positionMs
        // 8 × 16 ms frames: the page samples every frame (every 33 ms on battery saver), so the
        // springs and the scroll have frames to run too.
        repeat(8) { compose.mainClock.advanceTimeByFrame() }
        compose.waitForIdle()
    }

    /**
     * The page runs a frame loop for as long as it is shown, so the test clock is advanced by hand
     * (an automatic clock would wait forever for an idle frame).
     */
    private fun advanceUntil(what: String, condition: () -> Boolean) {
        repeat(600) { if (condition()) return; compose.mainClock.advanceTimeByFrame() }
        throw AssertionError("timed out waiting for $what")
    }

    private fun exists(tag: String) = runCatching { compose.onNodeWithTag(tag).assertExists() }.isSuccess

    /** Opens the page and starts playing [trackId] from 0 at [clock]. */
    private fun open(trackId: String) {
        core.fake.events.onEach { events += it }.launchIn(CoroutineScope(SupervisorJob() + Dispatchers.Unconfined))
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { LyricsPage(visible = true) }
        core.start()
        advanceUntil("the core to start") { core.client.started.value }
        core.client.dispatch(Commands.playTracks((listOf(trackId)).map { TrackRef(core.fake.library.serverId, it) }, 0, "Lyrics test"))
        advanceUntil("$trackId to play") { core.client.nowPlaying.value?.track?.id == trackId }
        advanceUntil("the lyrics to show") { exists("lyrics.line.0") }
    }

    /** What the renderer must show for [line] at [t]: each syllable swept by its own cue start/end. */
    private fun expectedSweep(line: app.hocket.core.api.LyricLine, t: Long): List<Float> = line.syllables.map { s ->
        val start = s.startMs.toLong(); val end = s.endMs.toLong()
        when { t < start -> 0f; t >= end -> 1f; else -> (t - start).toFloat() / (end - start) }
    }

    /** Navidrome's real `enhanced=true` answer for "Tally", from the core's fixtures. */
    private fun tallyRaw(): String {
        var dir: java.io.File? = java.io.File(System.getProperty("user.dir")).absoluteFile
        while (dir != null) {
            val f = java.io.File(dir, "crates/hocket-core/src/subsonic/fixtures/lyrics_enhanced.json")
            if (f.exists()) return f.readText()
            dir = dir.parentFile
        }
        error("lyrics_enhanced.json not found")
    }

    @Test
    fun theRealSyllableLyricsSweepPerSyllableFromTheExtrapolatedPosition() {
        // The fake core serves Navidrome's real answer for "Tally", adapted the way the core adapts it,
        // on the longest track so the position is never clamped by the duration.
        val track = core.fake.library.lyricsByTrack.keys.maxBy { id -> core.fake.library.track(id)?.durationMs ?: 0u }
        val doc = core.fake.serveServerLyrics(track, tallyRaw())!!
        assertEquals(LyricsTier.Syllable, doc.tier)
        open(track)
        // "Lost it all at a discount" with the background "(Yeah, yeah)" sung over its end.
        val main = doc.lines.indexOfFirst { it.text == "Lost it all at a discount" }
        val bg = main + 1
        assertTrue(doc.lines[bg].background)
        val s = doc.lines[main].syllables
        val eventsBefore = events.size
        val stampBefore = core.client.transport.value.position
        for (k in listOf(0, 2, s.lastIndex)) {
            val t = (s[k].startMs.toLong() + s[k].endMs.toLong()) / 2
            at(t)
            assertSweep(expectedSweep(doc.lines[main], t), sweep(main))
            assertEquals("the syllable being sung is half swept", 0.5f, sweep(main)[k], 0.05f)
            assertTrue(lit(main))
            assertEquals("main", voice(main))
        }
        // The background vocal: rendered as a sub-voice line, lit and swept by its own cues while the
        // main line still runs.
        val b = doc.lines[bg].syllables
        val tb = (b[0].startMs.toLong() + b[0].endMs.toLong()) / 2
        at(tb)
        assertEquals("bg", voice(bg))
        assertTrue(lit(bg))
        assertSweep(expectedSweep(doc.lines[bg], tb), sweep(bg))
        assertFalse("the main voice keeps the focus", focused(bg))
        // Once both have been sung (before the next line): the main line stays lit and held at 1, the
        // finished background line goes dim, whichever of the two the cursor calls primary.
        val done = maxOf(doc.lines[main].endMs!!.toLong(), doc.lines[bg].endMs!!.toLong()) + 100
        assertTrue("the fixture shape: a pause before the next line", done < doc.lines[bg + 1].startMs!!.toLong())
        at(done)
        assertTrue(lit(main))
        assertTrue(focused(main))
        assertFalse(lit(bg))
        assertSweep(s.map { 1f }, sweep(main))
        assertSweep(b.map { 1f }, sweep(bg))
        // All of it from the stamp and the clock: no event arrived while the sweep moved.
        assertEquals(eventsBefore, events.size)
        assertEquals(stampBefore, core.client.transport.value.position)
    }

    private fun assertSweep(expected: List<Float>, actual: List<Float>) {
        assertEquals(expected.size, actual.size)
        expected.zip(actual).forEach { (e, a) -> assertEquals("sweep $expected vs $actual", e, a, 0.03f) }
    }

    /** Starts the fake playing (from 0, at [clock]) a track with syllable lyrics and opens the page on it. */
    private fun play(): Lyrics {
        val (trackId, doc) = core.fake.library.lyricsByTrack.entries.first { it.value?.tier == LyricsTier.Syllable && it.value!!.lines.any { l -> l.background } }
        open(trackId)
        return doc!!
    }

    @Test
    fun syllablesSweepFromTheirOwnCueTimingDrivenByTheClockNotByEvents() {
        val doc = play()
        val bg = doc.lines.indexOfFirst { it.background }
        val main = bg - 1 // the adapter puts a sub-voice line right after the line it sings over
        assertEquals("the fixture shape: the background line starts with its main line", doc.lines[main].startMs, doc.lines[bg].startMs)
        val s = doc.lines[main].syllables
        assertTrue(s.size >= 4)
        val stampBefore = core.client.transport.value.position
        val eventsBefore = events.size

        // Mid-way through the second syllable: the first is done, the second half swept, the rest untouched.
        at((s[1].startMs.toLong() + s[1].endMs.toLong()) / 2)
        val expected = s.indices.map { i -> if (i == 0) 1f else if (i == 1) 0.5f else 0f }
        assertSweep(expected, sweep(main))
        assertTrue(lit(main))
        assertTrue("the main voice keeps the focus although the background line is the later-starting primary", focused(main))
        assertEquals("main", voice(main))
        // The background line is lit beside it as a sub-voice, sweeping its own cues.
        assertTrue(lit(bg))
        assertFalse(focused(bg))
        assertEquals("bg", voice(bg))
        assertSweep(LyricsCursor.sweep(doc.lines[bg], s[1].startMs.toLong() + (s[1].endMs.toLong() - s[1].startMs.toLong()) / 2), sweep(bg))
        assertTrue("some of the background line has been sung", sweep(bg).any { it > 0f })
        // Nothing arrived from the core: the position came from the stamp and the clock alone.
        assertEquals(stampBefore, core.client.transport.value.position)
        assertEquals(eventsBefore, events.size)

        // Later in the same line: the sweep moved on with the clock only.
        at((s[3].startMs.toLong() + s[3].endMs.toLong()) / 2)
        assertSweep(s.indices.map { i -> if (i < 3) 1f else if (i == 3) 0.5f else 0f }, sweep(main))
        assertEquals(eventsBefore, events.size)

        // Past the line's end but before the next line starts: every syllable held at 1, still lit (no
        // flash); the background line, which ended half-way through, is dim although the cursor
        // calls it the primary line.
        at(doc.lines[main].endMs!!.toLong() + 200)
        assertSweep(s.map { 1f }, sweep(main))
        assertTrue(lit(main))
        assertTrue(focused(main))
        assertSweep(doc.lines[bg].syllables.map { 1f }, sweep(bg))
        assertFalse(lit(bg))
    }

    @Test
    fun aLongGapHoldsTheLastSyllableAndShowsTheInstrumentalMarker() {
        val doc = play()
        // The fake leaves a 10 s instrumental gap before its ninth verse; the line before it is index 8
        // (one background line was inserted above it).
        val line = 8
        val next = doc.lines.drop(line + 1).first { !it.background }
        val end = doc.lines[line].endMs!!.toLong()
        assertTrue("the fixture shape: a gap longer than the cursor's instrumental threshold", next.startMs!!.toLong() - end > LyricsCursor.GAP_MS)
        at(end - 100)
        assertTrue(lit(line))
        assertTrue(sweep(line).last() < 1f)
        // Within the grace period after the end: held, still lit, no marker.
        at(end + 500)
        assertSweep(doc.lines[line].syllables.map { 1f }, sweep(line))
        assertTrue(lit(line))
        assertFalse(exists("lyrics.interlude"))
        // Deep in the gap: the breathing dots show (one labelled item), the line dims, the sweep
        // stays held at 1 (never swept further).
        at(end + 2_500)
        compose.onNodeWithTag("lyrics.interlude").assertIsDisplayed()
        assertEquals(listOf("Instrumental"), compose.onNodeWithTag("lyrics.interlude").fetchSemanticsNode().config[SemanticsProperties.ContentDescription])
        assertFalse(lit(line))
        assertSweep(doc.lines[line].syllables.map { 1f }, sweep(line))
        // Once the next line begins, the interlude closes cleanly.
        at(next.startMs!!.toLong() + 200)
        assertFalse(exists("lyrics.interlude"))
    }

    @Test
    fun pausedLyricsRunNoFrameLoopUntilASeekWakesThem() {
        val doc = play()
        val line = doc.lines.indexOfFirst { it.syllables.isEmpty() && it.startMs != null && !it.background }
        assertTrue(line >= 0)
        core.client.dispatch(app.hocket.core.api.Command.Pause)
        advanceUntil("the pause") { !core.client.isPlaying.value }
        repeat(8) { compose.mainClock.advanceTimeByFrame() }
        val before = clockReads
        repeat(120) { compose.mainClock.advanceTimeByFrame() }
        val reads = clockReads - before
        println("MEASURE paused lyrics page, 120 frames: $reads position reads")
        assertTrue("paused: the frozen position is not re-read every frame ($reads reads)", reads <= 2)
        // A seek while paused still moves the lines.
        core.client.dispatch(Commands.seekTo(doc.lines[line].startMs!!.toLong() + 300))
        // (The list brings the line into view as it lights.)
        advanceUntil("the paused seek to show") { exists("lyrics.line.$line") && lit(line) }
    }

    @Test
    fun aLineWithoutCuesIsHighlightedWholeWithoutFakedSyllables() {
        val doc = play()
        val line = doc.lines.indexOfFirst { it.syllables.isEmpty() && it.startMs != null && !it.background }
        assertTrue(line >= 0)
        val start = doc.lines[line].startMs!!.toLong()
        at(start + 300)
        assertTrue(lit(line))
        assertTrue("no syllable sweep for a line the server timed only as a whole", sweep(line).isEmpty())
        compose.onNodeWithTag("lyrics.line.$line").assertIsDisplayed()
    }

    @Test
    fun theOffsetMovesTheLyricsTheCoreWay() {
        val doc = play()
        val bg = doc.lines.indexOfFirst { it.background }
        val main = bg - 1
        val s = doc.lines[main].syllables
        // A positive offset shows the lyrics later: at the syllable's own start nothing has been sung yet.
        core.client.dispatch(Commands.setLyricsOffset(doc.trackId, 400))
        advanceUntil("the offset") { core.client.lyrics.value[doc.trackId]?.offsetMs == 400 }
        at(s[1].startMs.toLong())
        val effective = s[1].startMs.toLong() - 400
        assertSweep(s.indices.map { i -> if (i == 0) ((effective - s[0].startMs.toLong()).toFloat() / (s[0].endMs.toLong() - s[0].startMs.toLong())).coerceIn(0f, 1f) else 0f }, sweep(main))
        at(s[1].startMs.toLong() + 400)
        assertEquals(1f, sweep(main)[0], 0.001f)
        assertEquals(0f, sweep(main)[1], 0.03f)
    }

    private fun card(): String = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].joinToString()

    @Test
    fun holdingALineOpensTheShareCardWithItAndMoreLinesCanBeAdded() {
        val doc = play()
        val first = doc.lines.indexOfFirst { !it.background && it.text.isNotBlank() }
        val next = (first + 1 until doc.lines.size).first { doc.lines[it].text.isNotBlank() }
        compose.onNodeWithTag("lyrics.line.$first").performSemanticsAction(SemanticsActions.OnLongClick)
        advanceUntil("the share card") { exists("lyrics.share.card") }
        assertTrue("the held line is on the card", card().contains(doc.lines[first].text))
        assertFalse(card().contains(doc.lines[next].text))
        compose.onNodeWithTag("lyrics.share.line.$next").performSemanticsAction(SemanticsActions.OnClick)
        advanceUntil("the second line on the card") { card().contains(doc.lines[next].text) }
        // The last line cannot be taken off: a card always has one.
        compose.onNodeWithTag("lyrics.share.line.$first").performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithTag("lyrics.share.line.$next").performSemanticsAction(SemanticsActions.OnClick)
        advanceUntil("the line removed") { !card().contains(doc.lines[first].text) }
        assertTrue(card().contains(doc.lines[next].text))
        compose.onNodeWithTag("lyrics.share.close").performSemanticsAction(SemanticsActions.OnClick)
        advanceUntil("the share screen to close") { !exists("lyrics.share") }
    }

    @Test
    fun sharedLinesStayBetweenOneAndTheCap() {
        assertEquals(setOf(1), toggleSharedLine(setOf(1), 1))
        assertEquals(setOf(1, 2), toggleSharedLine(setOf(1), 2))
        assertEquals(setOf(2), toggleSharedLine(setOf(1, 2), 1))
        val full = (0 until MAX_SHARED_LINES).toSet()
        assertEquals(full, toggleSharedLine(full, 99))
        assertEquals("Hocket - a_b_c.png", app.hocket.share.ShareImages.fileName("a/b:c"))
    }

    @Test
    fun shareDrawerCanBeSwipedAway() {
        val doc = play()
        val first = doc.lines.indexOfFirst { !it.background && it.text.isNotBlank() }
        compose.onNodeWithTag("lyrics.line.$first").performSemanticsAction(SemanticsActions.OnLongClick)
        advanceUntil("the share drawer") { exists("lyrics.share.drawer") }
        // Let the open spring settle before dragging.
        repeat(40) { compose.mainClock.advanceTimeByFrame() }
        compose.waitForIdle()
        compose.onNodeWithTag("lyrics.share.handle").performTouchInput {
            swipeDown(startY = centerY, endY = centerY + 600f, durationMillis = 150)
        }
        advanceUntil("the share drawer to swipe away") { !exists("lyrics.share") }
    }

    @Test
    fun shareDrawerCanBeSwipedAwayFromOptionsListAllTheWayPastBottom() {
        val doc = play()
        val first = doc.lines.indexOfFirst { !it.background && it.text.isNotBlank() }
        compose.onNodeWithTag("lyrics.line.$first").performSemanticsAction(SemanticsActions.OnLongClick)
        advanceUntil("the share drawer") { exists("lyrics.share.options") }
        repeat(40) { compose.mainClock.advanceTimeByFrame() }
        compose.waitForIdle()
        // Dragging inside the scrollable options past the full drawer height clamps offset at dist
        // via nestedScroll.onPostScroll; release must still dismiss the dialog cleanly.
        compose.onNodeWithTag("lyrics.share.options").performTouchInput {
            swipeDown(startY = top + 20f, endY = bottom + 1200f, durationMillis = 300)
        }
        advanceUntil("the share drawer to dismiss after full options drag") { !exists("lyrics.share") }
    }

    @Test
    fun closingShareDrawerAfterHeldLineScrollsOffScreenDismissesCleanly() {
        val doc = play()
        val first = doc.lines.indexOfFirst { !it.background && it.text.isNotBlank() }
        val farLine = doc.lines.indexOfLast { !it.background && it.startMs != null }
        assertTrue(farLine > first + 5)
        at(doc.lines[first].startMs!!.toLong() + 200)
        compose.onNodeWithTag("lyrics.line.$first").performSemanticsAction(SemanticsActions.OnLongClick)
        advanceUntil("the share drawer") { exists("lyrics.share.drawer") }
        repeat(40) { compose.mainClock.advanceTimeByFrame() }
        // Playback moves far past the held line so it scrolls off screen underneath the drawer.
        at(doc.lines[farLine].startMs!!.toLong() + 200)
        assertFalse("the held line scrolled off screen", exists("lyrics.line.$first"))
        compose.onNodeWithTag("lyrics.share.close").performSemanticsAction(SemanticsActions.OnClick)
        advanceUntil("the share drawer to close") { !exists("lyrics.share") }
    }

    @Test
    fun returnToLineDecisionRespectsVisibilitySelectionSwipeAndOpenState() {
        assertTrue("on-screen selected line returns to place", shouldReturnToLine(hasSource = true, lineSelected = true, reducedMotion = false, opening = false, sheetOffset = 0f))
        assertFalse("scrolled-off line does not return to place", shouldReturnToLine(hasSource = false, lineSelected = true, reducedMotion = false, opening = false, sheetOffset = 0f))
        assertFalse("deselected line does not return to place", shouldReturnToLine(hasSource = true, lineSelected = false, reducedMotion = false, opening = false, sheetOffset = 0f))
        assertFalse("already-dragged drawer finishes as drawer", shouldReturnToLine(hasSource = true, lineSelected = true, reducedMotion = false, opening = false, sheetOffset = 40f))
        assertTrue("closing mid-open reverses smoothly to line", shouldReturnToLine(hasSource = true, lineSelected = true, reducedMotion = false, opening = true, sheetOffset = 180f))
        assertFalse("reduced motion skips return motion", shouldReturnToLine(hasSource = true, lineSelected = true, reducedMotion = true, opening = false, sheetOffset = 0f))
    }

    @Test
    fun interludeSlotsMatchInterludeAcrossTheEntireSong() {
        val doc = play()
        val slots = interludeSlots(doc)
        // Intro is 8 s (>= 5 s) before line 0, and the 10 s instrumental gap sits before line 9
        // (line 8 is the eighth verse after one inserted background vocal).
        assertEquals(listOf(0, 9), slots)
        val endMs = doc.lines.mapNotNull { it.endMs?.toLong() ?: it.startMs?.toLong() }.maxOrNull() ?: 0L
        var t = 0L
        while (t <= endMs + 2_000L) {
            val activeGap = interlude(doc, LyricsCursor.at(doc, t))
            if (activeGap != null) {
                assertTrue("interlude before ${activeGap.before} at ${t}ms missing from slots $slots", activeGap.before in slots)
            }
            t += 250L
        }
        val viewport = Rect(0f, 100f, 400f, 700f)
        assertTrue(isLineVisibleInViewport(Rect(20f, 200f, 380f, 280f), viewport))
        assertFalse("scrolled off top", isLineVisibleInViewport(Rect(20f, -20f, 380f, 60f), viewport))
        assertFalse("mostly clipped at top", isLineVisibleInViewport(Rect(20f, 60f, 380f, 140f), viewport))
        assertFalse("scrolled off bottom", isLineVisibleInViewport(Rect(20f, 720f, 380f, 800f), viewport))
    }
}
