package app.hocket.ui

import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ui.nav.AppRoot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Predictive back between screens:
 * - Page-to-page: camera pan reveals the previous screen sliding in from the leading edge while the
 *   current screen slides toward the trailing edge (right in LTR), the same direction from either
 *   swipe edge; cancelling restores it, releasing finishes the pop.
 * - Drawer-launched destinations (e.g. Settings opened from AccountSheet): collapses vertically
 *   downward instead of panning sideways.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PredictiveBackTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()

    private fun back(block: (androidx.activity.OnBackPressedDispatcher) -> Unit) {
        compose.activityRule.scenario.onActivity { block(it.onBackPressedDispatcher) }
        compose.waitForIdle()
    }

    private fun event(progress: Float, edge: Int = BackEventCompat.EDGE_LEFT) =
        BackEventCompat(touchX = 10f + progress * 400f, touchY = 800f, progress = progress, swipeEdge = edge)

    private fun openSubPage() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.category.appearance").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("settings.screen") && !exists("settings.categories") }
        compose.waitForIdle()
    }

    @Test
    fun theGestureSlidesThePageTowardTheTrailingEdgeAndCancelRestoresIt() {
        openSubPage()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        back { it.dispatchOnBackStarted(event(0f)) }
        back { it.dispatchOnBackProgressed(event(0.3f)) }
        // Both screens are composed: the settings list pans in from the leading edge while the sub-page moves right.
        assertTrue(exists("settings.categories"))
        val page = compose.onNodeWithTag("settings.screen").fetchSemanticsNode().boundsInRoot
        val prev = compose.onNodeWithTag("settings.categories").fetchSemanticsNode().boundsInRoot
        assertTrue("the page slides toward the trailing edge (right in LTR): $page in $full", page.left > full.left + 1f)
        // NavHost clips boundsInRoot to the viewport, so a screen entering from the left shows a smaller right edge.
        assertTrue("the previous page pans in from the leading edge: $prev in $full", prev.right < full.right - 1f)
        assertTrue("the two pages stay side-by-side with a gap: prev=$prev page=$page", page.left > prev.right + 1f)
        back { it.dispatchOnBackCancelled() }
        compose.waitUntil(5_000) { !exists("settings.categories") }
        val restored = compose.onNodeWithTag("settings.screen").fetchSemanticsNode().boundsInRoot
        assertEquals(full.width, restored.width, 1f)
        assertEquals(full.left, restored.left, 1f)
    }

    @Test
    fun fromTheRightEdgeThePageStillMovesRightAndReleasingPops() {
        openSubPage()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        back { it.dispatchOnBackStarted(event(0f, BackEventCompat.EDGE_RIGHT)) }
        back { it.dispatchOnBackProgressed(event(0.5f, BackEventCompat.EDGE_RIGHT)) }
        val page = compose.onNodeWithTag("settings.screen").fetchSemanticsNode().boundsInRoot
        assertTrue("same direction as a left-edge swipe: toward the trailing edge: $page", page.left > full.left + 1f)
        back { it.onBackPressed() }
        compose.waitUntil(5_000) { exists("settings.categories") && !exists("settings.screen") }
    }

    private fun startPushToSubPage() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        compose.mainClock.autoAdvance = false
        compose.onNodeWithTag("settings.category.appearance").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.mainClock.advanceTimeBy(60)
    }

    private fun pageLeft() = compose.onNodeWithTag("settings.screen").fetchSemanticsNode().boundsInRoot.left

    /** Swipes back while the push is still playing; returns the page's left edge after each step. */
    private fun swipeDuringPush(): List<Float> {
        val lefts = mutableListOf(pageLeft())
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.dispatchOnBackStarted(event(0f)) }
        for (p in listOf(0.2f, 0.4f, 0.6f)) {
            compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.dispatchOnBackProgressed(event(p)) }
            compose.mainClock.advanceTimeBy(32)
            lefts += pageLeft()
        }
        return lefts
    }

    // R-20261102-yyrs: a gesture that started mid-push seeked the NavHost toward the previous page
    // while the push kept running underneath, so both pages blended under the scrim and snapped to
    // the end of the push instead of following the finger.
    @Test
    fun aGestureDuringAPushDoesNotScrubItAndCancellingLeavesThePushToFinish() {
        startPushToSubPage()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        val lefts = swipeDuringPush()
        assertTrue("the push keeps sliding in smoothly, not seeked by the finger: $lefts", lefts.zipWithNext().all { (a, b) -> b < a } && lefts.last() > full.left)
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.dispatchOnBackCancelled() }
        compose.mainClock.autoAdvance = true
        compose.waitUntil(5_000) { !exists("settings.categories") }
        assertEquals(full.left, pageLeft(), 1f)
        // Settled: the next gesture is predictive again.
        back { it.dispatchOnBackStarted(event(0f)) }
        back { it.dispatchOnBackProgressed(event(0.3f)) }
        assertTrue(exists("settings.categories"))
        assertTrue(pageLeft() > full.left + 1f)
    }

    @Test
    fun releasingBackDuringAPushReversesItToThePreviousPage() {
        startPushToSubPage()
        val lefts = swipeDuringPush()
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
        compose.mainClock.advanceTimeBy(60)
        assertTrue("the page slides back out toward the trailing edge: ${pageLeft()} after $lefts", pageLeft() > lefts.last())
        compose.mainClock.autoAdvance = true
        compose.waitUntil(5_000) { exists("settings.categories") && !exists("settings.screen") }
    }

    /**
     * R-20261104-9x79: Search is a plain Column with no Scaffold behind it, so going back from it to
     * Home drew Home (dimmed by the covered-page scrim) straight through the search page. The page
     * must stay opaque: a blank spot on it looks the same mid-gesture as at rest.
     */
    @Test
    fun theSearchPageStaysOpaqueOverHomeDuringTheGesture() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { exists("home.screen") && exists("navBar.search") }
        compose.onNodeWithTag("navBar.search").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("search.screen") && !exists("home.screen") }
        compose.waitForIdle()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        // A blank spot on the search page, below its empty state and above the bottom bar.
        val dx = full.width * 0.15f
        val y = (full.top + full.height * 0.6f).toInt()
        val rest = compose.onRoot().captureToImage().asAndroidBitmap().getPixel((full.left + dx).toInt(), y)

        back { it.dispatchOnBackStarted(event(0f)) }
        back { it.dispatchOnBackProgressed(event(0.3f)) }
        assertTrue("home is revealed behind search", exists("home.screen"))
        val page = compose.onNodeWithTag("search.screen").fetchSemanticsNode().boundsInRoot
        assertTrue("the search page has moved: $page", page.left > full.left + 1f)
        val mid = compose.onRoot().captureToImage().asAndroidBitmap().getPixel((page.left + dx).toInt(), y)
        assertEquals("the same spot on the search page, mid-gesture (rest #%08x, mid #%08x)".format(rest, mid), rest, mid)
        back { it.dispatchOnBackCancelled() }
    }

    @Test
    fun exitingDrawerLaunchedSettingsCollapsesVerticallyInsteadOfPanningSideways() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { exists("home.screen") }
        compose.openSettingsFromAccount()
        compose.waitUntil(5_000) { exists("settings.categories") && !exists("home.screen") }
        compose.waitForIdle()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        val rest = compose.onNodeWithTag("settings.categories").fetchSemanticsNode().boundsInRoot

        back { it.dispatchOnBackStarted(event(0f)) }
        back { it.dispatchOnBackProgressed(event(0.35f)) }
        assertTrue("home is revealed behind collapsing settings", exists("home.screen"))
        val mid = compose.onNodeWithTag("settings.categories").fetchSemanticsNode().boundsInRoot
        assertTrue("settings moves downward as it collapses: mid=$mid rest=$rest", mid.top > rest.top + 10f)
        // Horizontally stays roughly centred (scaled slightly around centre, not panned off the trailing edge).
        val midCenter = (mid.left + mid.right) / 2f
        val fullCenter = (full.left + full.right) / 2f
        assertEquals("settings stays horizontally centred instead of panning sideways", fullCenter, midCenter, 8f)

        back { it.dispatchOnBackCancelled() }
        compose.waitUntil(5_000) { !exists("home.screen") }
        val restored = compose.onNodeWithTag("settings.categories").fetchSemanticsNode().boundsInRoot
        assertEquals(rest.left, restored.left, 1f)
        assertEquals(rest.top, restored.top, 1f)
        assertEquals(rest.right, restored.right, 1f)
        assertEquals(rest.bottom, restored.bottom, 1f)

        // Releasing pops Settings back to Home.
        back { it.dispatchOnBackStarted(event(0f, BackEventCompat.EDGE_RIGHT)) }
        back { it.dispatchOnBackProgressed(event(0.4f, BackEventCompat.EDGE_RIGHT)) }
        back { it.onBackPressed() }
        compose.waitUntil(5_000) { exists("home.screen") && !exists("settings.categories") }
    }

    @Test
    fun predictiveBackFromFanAlbumDetailToAlbumsPansAndSettlesCleanly() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { exists("home.screen") && exists("navBar.library") }
        compose.onNodeWithTag("navBar.library").performClick()
        compose.waitUntil(5_000) { exists("library.grid") }
        compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.albums"))
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("library.browse.albums.fan.0", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("library.browse.albums").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("library.album") }
        // First Recent album comes from the tilted Library Albums fan; opening its detail page and
        // scrubbing back must pan cleanly without resurrecting the fan tilt.
        compose.onAllNodesWithTag("library.album").onFirst().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("detail.header") && !exists("library.album") }
        compose.waitForIdle()
        val full = compose.onRoot().fetchSemanticsNode().boundsInRoot
        back { it.dispatchOnBackStarted(event(0f, BackEventCompat.EDGE_RIGHT)) }
        back { it.dispatchOnBackProgressed(event(0.35f, BackEventCompat.EDGE_RIGHT)) }
        assertTrue("albums list is revealed during predictive back", exists("library.album"))
        val detail = compose.onNodeWithTag("detail.header").fetchSemanticsNode().boundsInRoot
        assertTrue("detail page pans right regardless of right-edge swipe: $detail in $full", detail.left > full.left + 1f)
        back { it.dispatchOnBackCancelled() }
        compose.waitUntil(5_000) { !exists("library.album") }
        back { it.dispatchOnBackStarted(event(0f, BackEventCompat.EDGE_RIGHT)) }
        back { it.dispatchOnBackProgressed(event(0.4f, BackEventCompat.EDGE_RIGHT)) }
        back { it.onBackPressed() }
        compose.waitUntil(5_000) { exists("library.album") && !exists("detail.header") }
    }
}
