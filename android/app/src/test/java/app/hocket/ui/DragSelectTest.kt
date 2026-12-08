package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import androidx.navigation.compose.rememberNavController
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.ref
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsSource
import app.hocket.core.api.LyricsTier
import app.hocket.core.api.SortOrder
import app.hocket.core.api.TrackRef
import app.hocket.core.client.SelectionKind
import app.hocket.ui.components.autoScrollVelocityPxPerSec
import app.hocket.ui.lyrics.LyricsPage
import app.hocket.ui.lyrics.MAX_SHARED_LINES
import app.hocket.ui.lyrics.applySharedLineDragRange
import app.hocket.ui.lyrics.dragSharedLineRange
import app.hocket.ui.queue.QueueList
import app.hocket.ui.screens.library.SongsTab
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DragSelectTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private fun advanceUntil(what: String, condition: () -> Boolean) {
        repeat(600) {
            if (condition()) return
            compose.mainClock.advanceTimeByFrame()
        }
        throw AssertionError("timed out waiting for $what")
    }

    private fun exists(tag: String): Boolean =
        compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    private fun lyricsDoc(lines: List<String>): Lyrics = Lyrics(
        trackId = "t0",
        tier = LyricsTier.Line,
        source = LyricsSource.Server,
        lines = lines.mapIndexed { i, text ->
            LyricLine(
                startMs = (i * 4_000).toUInt(),
                endMs = ((i + 1) * 4_000 - 200).toUInt(),
                text = text,
                translation = null,
                agent = null,
                background = false,
                syllables = emptyList(),
            )
        },
        agents = emptyList(),
        offsetMs = 0,
    )

    // -- Pure math & range logic tests ------------------------------------------------------------

    @Test
    fun autoScrollVelocityRampsAtEdgesAndZeroesInMiddle() {
        val vh = 1000f
        val hot = 100f
        val max = 1000f
        assertEquals(0f, autoScrollVelocityPxPerSec(500f, vh, 0f, 0f, hot, max), 0.01f)

        val bottomGentle = autoScrollVelocityPxPerSec(920f, vh, 0f, 0f, hot, max)
        val bottomEdge = autoScrollVelocityPxPerSec(1000f, vh, 0f, 0f, hot, max)
        val bottomPast = autoScrollVelocityPxPerSec(1200f, vh, 0f, 0f, hot, max)
        assertTrue("gentle entry scrolls down slowly: $bottomGentle", bottomGentle > 0f && bottomGentle < bottomEdge)
        assertEquals(max, bottomEdge, 0.01f)
        assertEquals(max, bottomPast, 0.01f)

        val topGentle = autoScrollVelocityPxPerSec(80f, vh, 0f, 0f, hot, max)
        val topEdge = autoScrollVelocityPxPerSec(0f, vh, 0f, 0f, hot, max)
        val topPast = autoScrollVelocityPxPerSec(-100f, vh, 0f, 0f, hot, max)
        assertTrue("gentle entry scrolls up slowly: $topGentle", topGentle < 0f && topGentle > topEdge)
        assertEquals(-max, topEdge, 0.01f)
        assertEquals(-max, topPast, 0.01f)

        // Respects bottom inset (e.g. SelectionDrawer peek at bottom).
        val aboveDrawer = autoScrollVelocityPxPerSec(760f, vh, topEdgeInsetPx = 80f, bottomEdgeInsetPx = 200f, hotZonePx = 100f, maxSpeedPxPerSec = max)
        assertTrue("triggers before reaching the drawer inset: $aboveDrawer", aboveDrawer > 0f)
    }

    @Test
    fun dragSharedLineRangeSelectsDeselectsSkipsBlanksAndCapsAtMax() {
        val doc = lyricsDoc(listOf("L0", "L1", "", "L3", "L4", "L5", "L6", "L7", "L8"))
        assertEquals(setOf(0), dragSharedLineRange(doc, anchorLine = 0, currentLine = 0))
        assertEquals(setOf(0, 1, 3, 4), dragSharedLineRange(doc, anchorLine = 0, currentLine = 4))
        // Moving back up shrinks the range (deselects L3, L4).
        assertEquals(setOf(0, 1), dragSharedLineRange(doc, anchorLine = 0, currentLine = 1))
        // Capped at MAX_SHARED_LINES (6 non-blank lines).
        val capped = dragSharedLineRange(doc, anchorLine = 0, currentLine = 8)
        assertEquals(MAX_SHARED_LINES, capped.size)
        assertEquals(setOf(0, 1, 3, 4, 5, 6), capped)
        // Dragging upwards past anchor works too.
        assertEquals(setOf(4, 3, 1), dragSharedLineRange(doc, anchorLine = 4, currentLine = 1))
    }

    @Test
    fun applySharedLineDragRangeRespectsBoundsAndPreservesBase() {
        val pickable = listOf(0, 1, 2, 3, 4, 5, 6, 7)
        // Selecting over an existing base respects MAX_SHARED_LINES.
        val added = applySharedLineDragRange(
            base = setOf(0, 1),
            pickableIndices = pickable,
            anchorPos = 2,
            currentPos = 7,
            targetSelected = true,
        )
        assertEquals(setOf(0, 1, 2, 3, 4, 5), added)
        // Shrinking the range back toward anchor deselects the extra lines while preserving base.
        val shrunk = applySharedLineDragRange(
            base = setOf(0, 1),
            pickableIndices = pickable,
            anchorPos = 2,
            currentPos = 3,
            targetSelected = true,
        )
        assertEquals(setOf(0, 1, 2, 3), shrunk)
        // Deselecting never drops below 1 selected line.
        val neverEmpty = applySharedLineDragRange(
            base = setOf(2, 3),
            pickableIndices = pickable,
            anchorPos = 2,
            currentPos = 3,
            targetSelected = false,
        )
        assertEquals(setOf(2), neverEmpty)
    }

    // -- Song multi-select UI gesture tests -------------------------------------------------------

    @Test
    fun songPressHoldAndDragSelectsRangeAndMovingUpDeselects() {
        val core = TestCore(startPlaying = false)
        val lib = core.fake.library
        val tracks = lib.tracks.sortedBy { it.title.lowercase() }
        assertTrue(tracks.size >= 10)
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) {
            SongsTab(lib.serverId, SortOrder.Title, descending = false, nav = rememberNavController())
        }
        core.start()
        val tracksKey = app.hocket.core.client.TrackListKey(lib.serverId, SortOrder.Title, descending = false, filter = null)
        advanceUntil("songs loaded") {
            val st = core.client.trackPages.state(tracksKey).value
            st.known && st.item(0, core.client.trackPages.pageSize) != null &&
                compose.onNodeWithTag("library.songs").fetchSemanticsNode().children.size >= 5
        }
        val pageState = core.client.trackPages.state(tracksKey).value
        val ordered = (0 until 6).map { pageState.item(it, core.client.trackPages.pageSize)!! }
        val rowNodes = compose.onNodeWithTag("library.songs").fetchSemanticsNode().children
        fun rowCenter(index: Int): Offset = rowNodes[index].boundsInRoot.center

        val p0 = rowCenter(0)
        val p1 = rowCenter(1)
        val p2 = rowCenter(2)
        val p3 = rowCenter(3)

        // Press and hold on song 0 until long-press activates.
        compose.onRoot().performTouchInput { down(p0) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        assertEquals(SelectionKind.Tracks, core.client.selectionKind.value)
        assertEquals(setOf(ordered[0].id), core.client.selection.value.ids)

        // Drag down across songs 1, 2, 3 without lifting finger.
        compose.onRoot().performTouchInput { moveTo(p1, 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { moveTo(p2, 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { moveTo(p3, 16) }
        compose.mainClock.advanceTimeByFrame()
        assertEquals(setOf(ordered[0].id, ordered[1].id, ordered[2].id, ordered[3].id), core.client.selection.value.ids)

        // Drag back up to song 1 -> songs 2 and 3 deselect.
        compose.onRoot().performTouchInput { moveTo(p1, 16) }
        compose.mainClock.advanceTimeByFrame()
        assertEquals(setOf(ordered[0].id, ordered[1].id), core.client.selection.value.ids)

        // Lift finger -> selection persists.
        compose.onRoot().performTouchInput { up() }
        repeat(5) { compose.mainClock.advanceTimeByFrame() }
        assertEquals(setOf(ordered[0].id, ordered[1].id), core.client.selection.value.ids)
    }

    @Test
    fun songDragToBottomEdgeAutoScrollsAndSelectsOffscreenSongs() {
        val core = TestCore(startPlaying = false)
        val lib = core.fake.library
        val tracks = lib.tracks.sortedBy { it.title.lowercase() }
        assertTrue("need enough tracks to overflow the viewport", tracks.size >= 25)
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) {
            SongsTab(lib.serverId, SortOrder.Title, descending = false, nav = rememberNavController())
        }
        core.start()
        val tracksKey = app.hocket.core.client.TrackListKey(lib.serverId, SortOrder.Title, descending = false, filter = null)
        advanceUntil("first tracks visible") {
            val st = core.client.trackPages.state(tracksKey).value
            st.known && st.item(0, core.client.trackPages.pageSize) != null &&
                compose.onNodeWithTag("library.songs").fetchSemanticsNode().children.size >= 5
        }
        val initialVisibleCount = compose.onNodeWithTag("library.songs").fetchSemanticsNode().children.size
        val pageState = core.client.trackPages.state(tracksKey).value
        val firstTrack = pageState.item(0, core.client.trackPages.pageSize)!!

        val rootBounds = compose.onRoot().fetchSemanticsNode().boundsInRoot
        val start = compose.onNodeWithTag("library.songs").fetchSemanticsNode().children[0].boundsInRoot.center
        val bottomEdge = Offset(start.x, rootBounds.bottom - 20f)

        // Press and hold song 0, then move finger to the bottom of the screen and hold while frames tick.
        compose.onRoot().performTouchInput { down(start) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        assertEquals(setOf(firstTrack.id), core.client.selection.value.ids)

        compose.onRoot().performTouchInput { moveTo(bottomEdge, 16) }
        // Advance ~1.5 seconds of frames so edge auto-scroll scrolls past the initial viewport.
        repeat(95) { compose.mainClock.advanceTimeByFrame() }

        val selected = core.client.selection.value.ids
        assertTrue(
            "auto-scroll should select more songs than initially visible ($initialVisibleCount), got ${selected.size}",
            selected.size > initialVisibleCount,
        )
        assertTrue("anchor song 0 remains selected", firstTrack.id in selected)
        val offscreenTrack = core.client.trackPages.state(tracksKey).value.item(initialVisibleCount, core.client.trackPages.pageSize)!!
        assertTrue("off-screen song scrolled into view and selected", offscreenTrack.id in selected)

        compose.onRoot().performTouchInput { up() }
        repeat(5) { compose.mainClock.advanceTimeByFrame() }
        assertEquals(selected, core.client.selection.value.ids)
    }

    @Test
    fun songQuickScrollAndMoreButtonDoNotTriggerDragSelect() {
        val core = TestCore(startPlaying = false)
        val lib = core.fake.library
        val tracks = lib.tracks.sortedBy { it.title.lowercase() }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) {
            SongsTab(lib.serverId, SortOrder.Title, descending = false, nav = rememberNavController())
        }
        core.start()
        advanceUntil("songs loaded") {
            compose.onAllNodesWithText(tracks[0].title).fetchSemanticsNodes().isNotEmpty()
        }

        // Immediate vertical scroll does not activate selection.
        compose.onNodeWithTag("library.songs").performTouchInput { swipeUp(durationMillis = 150) }
        repeat(60) { compose.mainClock.advanceTimeByFrame() }
        assertFalse("normal scroll must not select songs", core.client.selection.value.active)

        // Holding on a track's MoreVert button does not trigger drag-select.
        val moreNode = compose.onAllNodesWithContentDescription("More options for", substring = true, useUnmergedTree = true)[1]
            .fetchSemanticsNode()
        val moreCenter = moreNode.boundsInRoot.center
        compose.onRoot().performTouchInput { down(moreCenter) }
        repeat(40) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { up() }
        repeat(5) { compose.mainClock.advanceTimeByFrame() }
        assertFalse("holding overflow button must not start drag-select", core.client.selection.value.active)
    }

    @Test
    fun songDragStartingOnSelectedRowDeselectsRange() {
        val core = TestCore(startPlaying = false)
        val lib = core.fake.library
        val tracks = lib.tracks.sortedBy { it.title.lowercase() }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) {
            SongsTab(lib.serverId, SortOrder.Title, descending = false, nav = rememberNavController())
        }
        core.start()
        val tracksKey = app.hocket.core.client.TrackListKey(lib.serverId, SortOrder.Title, descending = false, filter = null)
        advanceUntil("songs loaded") {
            val st = core.client.trackPages.state(tracksKey).value
            st.known && st.item(4, core.client.trackPages.pageSize) != null &&
                compose.onNodeWithTag("library.songs").fetchSemanticsNode().children.size >= 5
        }
        val pageState = core.client.trackPages.state(tracksKey).value
        val ordered = (0 until 5).map { pageState.item(it, core.client.trackPages.pageSize)!! }
        core.client.selectTracks(ordered.map { it.ref })
        repeat(4) { compose.mainClock.advanceTimeByFrame() }

        val rowNodes = compose.onNodeWithTag("library.songs").fetchSemanticsNode().children
        val p4 = rowNodes[4].boundsInRoot.center
        val p2 = rowNodes[2].boundsInRoot.center
        compose.onRoot().performTouchInput { down(p4) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { moveTo(p2, 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { up() }
        repeat(5) { compose.mainClock.advanceTimeByFrame() }

        assertEquals(setOf(ordered[0].id, ordered[1].id), core.client.selection.value.ids)
    }

    @Test
    fun queuePressHoldAndDragSelectsMultipleQueueItems() {
        val core = TestCore(startPlaying = true)
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { QueueList(Modifier.fillMaxSize()) }
        core.start()
        advanceUntil("queue loaded") {
            core.client.queue.value.entries.size >= 5 && exists("queue.list")
        }
        repeat(10) { compose.mainClock.advanceTimeByFrame() }
        val q = core.client.queue.value
        val curIdx = q.entries.indexOfFirst { it.item.key == q.current?.item?.key }.coerceAtLeast(0)
        val keys = q.entries.drop(curIdx).take(3).map { it.item.key }
        assertTrue(keys.size == 3)
        advanceUntil("queue rows laid out") { keys.all { exists("queue.row.$it") } }

        val p0 = compose.onNodeWithTag("queue.row.${keys[0]}").fetchSemanticsNode().boundsInRoot.center
        val p2 = compose.onNodeWithTag("queue.row.${keys[2]}").fetchSemanticsNode().boundsInRoot.center

        compose.onRoot().performTouchInput { down(p0) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { moveTo(p2, 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { up() }
        repeat(5) { compose.mainClock.advanceTimeByFrame() }

        assertEquals(SelectionKind.QueueItems, core.client.selectionKind.value)
        assertEquals(keys.toSet(), core.client.selection.value.ids)
    }

    // -- Lyrics press-and-hold drag-to-share UI gesture tests -------------------------------------

    @Test
    fun lyricsPressHoldDragSelectsMultipleLinesMovingUpDeselectsAndReleaseOpensShareCard() {
        val core = TestCore(startPlaying = false)
        val (trackId, doc) = core.fake.library.lyricsByTrack.entries.first {
            it.value != null && it.value!!.lines.count { l -> !l.background && l.text.isNotBlank() } >= 6
        }
        val lyrics = doc!!
        val mainLines = lyrics.lines.indices.filter { !lyrics.lines[it].background && lyrics.lines[it].text.isNotBlank() }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { LyricsPage(visible = true) }
        core.start()
        advanceUntil("core started") { core.client.started.value }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, trackId)), 0, "Lyrics drag"))
        advanceUntil("lyrics shown") { exists("lyrics.line.${mainLines[0]}") && exists("lyrics.line.${mainLines[3]}") }
        repeat(10) { compose.mainClock.advanceTimeByFrame() }

        fun lineCenter(idx: Int): Offset =
            compose.onNodeWithTag("lyrics.line.$idx").fetchSemanticsNode().boundsInRoot.center

        fun isLineSelected(idx: Int): Boolean =
            compose.onNodeWithTag("lyrics.line.$idx").fetchSemanticsNode().config.getOrElse(SemanticsProperties.Selected) { false }

        val l0 = mainLines[0]
        val l1 = mainLines[1]
        val l2 = mainLines[2]
        val l3 = mainLines[3]

        // Press and hold on line 0: enters live drag-select, does NOT open share dialog yet.
        compose.onRoot().performTouchInput { down(lineCenter(l0)) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        assertTrue("live badge appears while holding", exists("lyrics.dragSelect.badge"))
        assertFalse("share dialog waits until finger lifts", exists("lyrics.share"))
        assertTrue(isLineSelected(l0))
        assertFalse(isLineSelected(l1))

        // Drag down across l1, l2, l3 -> all 4 selected live.
        compose.onRoot().performTouchInput { moveTo(lineCenter(l1), 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { moveTo(lineCenter(l2), 16) }
        compose.mainClock.advanceTimeByFrame()
        compose.onRoot().performTouchInput { moveTo(lineCenter(l3), 16) }
        compose.mainClock.advanceTimeByFrame()
        assertTrue(isLineSelected(l0))
        assertTrue(isLineSelected(l1))
        assertTrue(isLineSelected(l2))
        assertTrue(isLineSelected(l3))

        // Drag back up to l1 -> l2 and l3 deselect live.
        compose.onRoot().performTouchInput { moveTo(lineCenter(l1), 16) }
        compose.mainClock.advanceTimeByFrame()
        assertTrue(isLineSelected(l0))
        assertTrue(isLineSelected(l1))
        assertFalse("moving up deselects line 2", isLineSelected(l2))
        assertFalse("moving up deselects line 3", isLineSelected(l3))

        // Lift finger -> LyricsShareDialog opens with l0 and l1 (not l2 or l3).
        compose.onRoot().performTouchInput { up() }
        advanceUntil("share card opens") { exists("lyrics.share.card") }
        advanceUntil("drag badge clears after release") { !exists("lyrics.dragSelect.badge") }
        val cardDesc = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode()
            .config[SemanticsProperties.ContentDescription].joinToString()
        assertTrue("card contains l0", cardDesc.contains(lyrics.lines[l0].text))
        assertTrue("card contains l1", cardDesc.contains(lyrics.lines[l1].text))
        assertFalse("card excludes deselected l2", cardDesc.contains(lyrics.lines[l2].text))
        assertFalse("card excludes deselected l3", cardDesc.contains(lyrics.lines[l3].text))
    }

    @Test
    fun lyricsPressHoldAndReleaseWithoutDragOpensSingleLineShareCard() {
        val core = TestCore(startPlaying = false)
        val (trackId, doc) = core.fake.library.lyricsByTrack.entries.first {
            it.value != null && it.value!!.lines.any { l -> !l.background && l.text.isNotBlank() }
        }
        val lyrics = doc!!
        val l0 = lyrics.lines.indexOfFirst { !it.background && it.text.isNotBlank() }
        val l1 = (l0 + 1 until lyrics.lines.size).first { !lyrics.lines[it].background && lyrics.lines[it].text.isNotBlank() }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { LyricsPage(visible = true) }
        core.start()
        advanceUntil("core started") { core.client.started.value }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, trackId)), 0, "Lyrics hold"))
        advanceUntil("lyrics shown") { exists("lyrics.line.$l0") }
        repeat(10) { compose.mainClock.advanceTimeByFrame() }

        val center = compose.onNodeWithTag("lyrics.line.$l0").fetchSemanticsNode().boundsInRoot.center
        compose.onRoot().performTouchInput { down(center) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { up() }
        advanceUntil("share card opens") { exists("lyrics.share.card") }
        compose.onNodeWithTag("lyrics.share.card").assertIsDisplayed()
        val cardDesc = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode()
            .config[SemanticsProperties.ContentDescription].joinToString()
        assertTrue(cardDesc.contains(lyrics.lines[l0].text))
        assertFalse(cardDesc.contains(lyrics.lines[l1].text))
    }

    @Test
    fun lyricsDragToBottomAutoScrollsAndCapsAtMaxSharedLines() {
        val core = TestCore(startPlaying = false)
        val (trackId, doc) = core.fake.library.lyricsByTrack.entries.first {
            it.value != null && it.value!!.lines.count { l -> !l.background && l.text.isNotBlank() } >= 10
        }
        val lyrics = doc!!
        val mainLines = lyrics.lines.indices.filter { !lyrics.lines[it].background && lyrics.lines[it].text.isNotBlank() }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { LyricsPage(visible = true) }
        core.start()
        advanceUntil("core started") { core.client.started.value }
        core.client.dispatch(Commands.playTracks(listOf(TrackRef(core.fake.library.serverId, trackId)), 0, "Lyrics scroll"))
        advanceUntil("lyrics shown") { exists("lyrics.line.${mainLines[0]}") }
        repeat(10) { compose.mainClock.advanceTimeByFrame() }

        val rootBounds = compose.onRoot().fetchSemanticsNode().boundsInRoot
        val start = compose.onNodeWithTag("lyrics.line.${mainLines[0]}").fetchSemanticsNode().boundsInRoot.center
        val bottomEdge = Offset(start.x, rootBounds.bottom - 16f)

        compose.onRoot().performTouchInput { down(start) }
        repeat(35) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { moveTo(bottomEdge, 16) }
        repeat(90) { compose.mainClock.advanceTimeByFrame() }
        compose.onRoot().performTouchInput { up() }

        advanceUntil("share card opens") { exists("lyrics.share.card") }
        val cardDesc = compose.onNodeWithTag("lyrics.share.card").fetchSemanticsNode()
            .config[SemanticsProperties.ContentDescription].joinToString()
        // First 6 visible lines should be included, 7th excluded by MAX_SHARED_LINES cap.
        for (k in 0 until MAX_SHARED_LINES) {
            assertTrue("expected line ${mainLines[k]} on card", cardDesc.contains(lyrics.lines[mainLines[k]].text))
        }
        assertFalse("7th line exceeds MAX_SHARED_LINES cap", cardDesc.contains(lyrics.lines[mainLines[MAX_SHARED_LINES]].text))
    }
}
