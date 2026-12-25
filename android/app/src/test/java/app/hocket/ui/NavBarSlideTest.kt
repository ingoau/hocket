package app.hocket.ui

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.InMemoryNavBarPrefs
import app.hocket.core.Commands
import app.hocket.core.api.Command
import app.hocket.core.api.CommandStashAddInner
import app.hocket.core.ref
import app.hocket.core.SettingKeys
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.NavBarSlide
import app.hocket.ui.nav.NavItem
import app.hocket.ui.nav.PillMorph
import app.hocket.ui.nav.SlidePages
import app.hocket.ui.nav.rememberPillMorph
import app.hocket.ui.nav.overswipeDistance
import app.hocket.ui.nav.LocalNavBarPrefs
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NavBarSlideTest {
    @get:Rule val compose = createComposeRule()
    private val ticks = mutableListOf<HapticFeedbackType>()
    private val haptics = object : HapticFeedback {
        override fun performHapticFeedback(hapticFeedbackType: HapticFeedbackType) {
            ticks += hapticFeedbackType
        }
    }

    private fun start(middle: String = "search", floating: Boolean = true, direction: LayoutDirection = LayoutDirection.Ltr, reduced: Boolean = false): TestCore {
        val core = TestCore(startPlaying = false)
        val prefs = InMemoryNavBarPrefs(listOf("home", middle, "library"))
        compose.setThemedContent(core) {
            CompositionLocalProvider(
                LocalHapticFeedback provides haptics,
                LocalNavBarPrefs provides prefs,
                LocalLayoutDirection provides direction,
                LocalReducedMotion provides reduced,
            ) {
                AppRoot(core.client)
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        if (!floating) core.client.dispatch(Commands.setSetting(SettingKeys.DISPLAY_FLOATING_NAV_BAR, "false"))
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
        return core
    }

    private fun center(id: String) = compose.onNodeWithTag("navBar.$id").fetchSemanticsNode().boundsInRoot.center

    private fun move(point: Offset) {
        compose.onRoot().performTouchInput { moveTo(point, 32) }
        compose.waitForIdle()
    }

    @Test
    fun pagesChangeBeforeLiftAndReversingTicksOnlyOnEachCrossing() {
        start()
        val home = center("home")
        val search = center("search")
        val library = center("library")
        compose.onRoot().performTouchInput { down(home) }
        move(search)
        compose.onNodeWithTag("search.screen").assertIsDisplayed()
        compose.onNodeWithTag("search.input").assertIsNotFocused()
        move(center("search"))
        move(library)
        compose.onNodeWithTag("library.grid").assertIsDisplayed()
        move(center("search"))
        compose.onNodeWithTag("search.screen").assertIsDisplayed()
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("navBar.search").assertIsSelected()
        compose.onNodeWithTag("search.input").assertIsFocused()
        assertEquals(List(3) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun passingOverASheetDoesNotOpenItOrReselectTheUnderlyingPage() {
        start(middle = "devices")
        val home = center("home")
        val devices = center("devices")
        val library = center("library")
        compose.onRoot().performTouchInput { down(home) }
        move(devices)
        assertEquals(listOf(HapticFeedbackType.SegmentTick), ticks)
        move(center("home"))
        move(library)
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("library.grid").assertIsDisplayed()
        assertEquals(List(3) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun sheetOpensOnlyOnLift() {
        start(middle = "devices")
        val home = center("home")
        compose.onRoot().performTouchInput { down(home) }
        move(center("devices"))
        compose.onNodeWithTag("handoff.sheet").assertDoesNotExist()
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("handoff.sheet").assertIsDisplayed()
        assertEquals(listOf(HapticFeedbackType.SegmentTick), ticks)
    }

    @Test
    fun fastRoundTripBeforeRecompositionStillTicksTwice() {
        start()
        val home = center("home")
        val search = center("search")
        compose.onRoot().performTouchInput {
            down(home)
            moveTo(search, 16)
            moveTo(home, 16)
            up()
        }
        compose.onNodeWithTag("navBar.home").assertIsSelected()
        assertEquals(List(2) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun rtlSlideUsesMirroredCellsAndCancellationDoesNotOpenASheet() {
        start(middle = "devices", direction = LayoutDirection.Rtl)
        val home = center("home")
        val library = center("library")
        check(home.x > library.x)
        compose.onRoot().performTouchInput { down(home) }
        move(library)
        compose.onNodeWithTag("library.grid").assertIsDisplayed()
        move(center("devices"))
        compose.onRoot().performTouchInput { cancel() }
        compose.onNodeWithTag("handoff.sheet").assertDoesNotExist()
        compose.onNodeWithTag("navBar.library").assertIsSelected()
        assertEquals(List(2) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun initialMoveUsesTheGlideSlotsEvenBeforeTheLabelFolds() {
        start()
        val home = center("home")
        val first = compose.onNodeWithTag("navBar.home").fetchSemanticsNode().boundsInRoot
        val last = compose.onNodeWithTag("navBar.library").fetchSemanticsNode().boundsInRoot
        // Still within the old Home label, already in the second equal slot.
        val x = first.left + (last.right - first.left) * 0.43f
        check(x < first.right)
        compose.onRoot().performTouchInput { down(home); moveTo(Offset(x, home.y), 16); up() }
        compose.onNodeWithTag("navBar.search").assertIsSelected()
        assertEquals(listOf(HapticFeedbackType.SegmentTick), ticks)
    }

    @Test
    fun reducedMotionTracksTabsWithoutRecedingOrPullingThePage() {
        start(reduced = true)
        val home = center("home")
        fun bounds() = compose.onNodeWithTag("home.screen").fetchSemanticsNode().boundsInRoot
        val rest = bounds()
        compose.onRoot().performTouchInput { down(home) }
        move(Offset(home.x / 2, home.y))
        assertEquals(rest, bounds())
        move(center("library"))
        compose.onNodeWithTag("navBar.library").assertIsSelected()
        compose.onRoot().performTouchInput { up() }
    }

    @Test
    fun mirroredStashHasOneThresholdTickAndCancellingDoesNotOpenIt() {
        val core = start(direction = LayoutDirection.Rtl)
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(listOf(core.fake.library.tracks.first().ref))))
        compose.waitUntil(5_000) { core.client.stash.value.isNotEmpty() }
        compose.mainClock.advanceTimeBy(500)
        val home = center("home")
        val chip = compose.onNodeWithTag("stash.chip").fetchSemanticsNode().boundsInRoot.center
        check(chip.x < home.x)
        compose.onRoot().performTouchInput { down(home) }
        move(center("library"))
        move(chip)
        move(chip + Offset(3f, 0f))
        assertEquals(List(2) { HapticFeedbackType.SegmentTick }, ticks)
        compose.onRoot().performTouchInput { cancel() }
        compose.onNodeWithTag("stash.sheet").assertDoesNotExist()
        compose.onNodeWithTag("navBar.library").assertIsSelected()
        val library = center("library")
        compose.onRoot().performTouchInput { down(library) }
        move(compose.onNodeWithTag("stash.chip").fetchSemanticsNode().boundsInRoot.center)
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("stash.sheet").assertIsDisplayed()
    }

    @Test
    fun tappingMovesBothPagesInTheSameDirectionAndSettles() = checkTap(LayoutDirection.Ltr)

    @Test
    fun rtlTapsMoveBothPagesTowardsTheRight() = checkTap(LayoutDirection.Rtl)

    private fun checkTap(direction: LayoutDirection) {
        start(direction = direction)
        val rest = compose.onNodeWithTag("home.screen").fetchSemanticsNode().boundsInRoot
        compose.mainClock.autoAdvance = false
        try {
            compose.onNodeWithTag("navBar.search").performClick()
            compose.mainClock.advanceTimeBy(96)
            val outgoing = compose.onNodeWithTag("home.screen").fetchSemanticsNode().boundsInRoot
            val incoming = compose.onNodeWithTag("search.screen").fetchSemanticsNode().boundsInRoot
            val gap = if (direction == LayoutDirection.Ltr) incoming.left - outgoing.right else outgoing.left - incoming.right
            check(outgoing.width > rest.width * 0.1f && incoming.width > rest.width * 0.1f)
            check(gap in 0f..(rest.width * 0.05f)) { "Tap should pan adjacent pages: $outgoing, $incoming" }
            if (direction == LayoutDirection.Ltr) {
                check(outgoing.right < rest.right - 2f && incoming.left > rest.left + 2f)
            } else {
                check(outgoing.left > rest.left + 2f && incoming.right < rest.right - 2f)
            }
            compose.mainClock.advanceTimeBy(500)
            assertEquals(rest.left, compose.onNodeWithTag("search.screen").fetchSemanticsNode().boundsInRoot.left, 1f)
        } finally {
            compose.mainClock.autoAdvance = true
        }
    }

    @Test
    fun tappingBackMidPanKeepsBothPagesTogetherAndSettlesAtHome() {
        start()
        fun page(tag: String) = compose.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot
        val rest = page("home.screen")
        compose.mainClock.autoAdvance = false
        try {
            compose.onNodeWithTag("navBar.search").performClick()
            compose.mainClock.advanceTimeBy(96)
            val before = page("home.screen")
            compose.onNodeWithTag("navBar.home").performClick()
            compose.mainClock.advanceTimeBy(112)
            val after = page("home.screen")
            check(after.right > before.right)
            check(page("search.screen").left - after.right in 0f..(rest.width * 0.05f))
            compose.mainClock.advanceTimeBy(500)
            assertEquals(rest, page("home.screen"))
        } finally {
            compose.mainClock.autoAdvance = true
        }
        compose.onNodeWithTag("search.screen").assertDoesNotExist()
        compose.onNodeWithTag("navBar.home").assertIsSelected()
    }

    @Test
    fun hiddenPlaceInterruptingATapDiscardsThePreviousHighlight() {
        val selected = mutableStateOf<NavItem?>(NavItem.Home)
        val slide = NavBarSlide(NavItem.DEFAULT, { null }) { selected.value }
        slide.widths.fill(100)
        var morph: PillMorph? = null
        compose.setContent { morph = rememberPillMorph(slide, selected.value, reduced = false) }
        fun switchTo(item: NavItem?) {
            compose.runOnUiThread {
                selected.value = item
                Snapshot.sendApplyNotifications()
            }
            compose.mainClock.advanceTimeBy(64)
        }
        compose.mainClock.autoAdvance = false
        try {
            switchTo(NavItem.Library)
            compose.runOnIdle {
                checkNotNull(morph).bounds(slide, selected.value, Rect(0f, 0f, 100f, 48f), 300f, rtl = false)
                checkNotNull(slide.lastHighlight)
            }
            switchTo(null)
            compose.runOnIdle { check(slide.lastHighlight == null) }
            switchTo(NavItem.Search)
            compose.runOnIdle { check(morph == null) }
        } finally {
            compose.mainClock.autoAdvance = true
        }
    }

    @Test
    fun reducedMotionTapsStayInPlaceAndStashStillOpens() {
        val core = start(reduced = true)
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(listOf(core.fake.library.tracks.first().ref))))
        compose.waitUntil(5_000) { core.client.stash.value.isNotEmpty() }
        val rest = compose.onNodeWithTag("home.screen").fetchSemanticsNode().boundsInRoot
        compose.mainClock.autoAdvance = false
        try {
            compose.onNodeWithTag("navBar.search").performClick()
            compose.mainClock.advanceTimeBy(80)
            val page = compose.onNodeWithTag("search.screen").fetchSemanticsNode().boundsInRoot
            assertEquals(rest.left, page.left, 1f)
            assertEquals(rest.right, page.right, 1f)
        } finally {
            compose.mainClock.autoAdvance = true
        }
        val search = center("search")
        compose.onRoot().performTouchInput { down(search) }
        move(compose.onNodeWithTag("stash.chip").fetchSemanticsNode().boundsInRoot.center)
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("stash.sheet").assertIsDisplayed()
    }

    @Test
    fun immediateTapDoesNotInheritTheReleasingPagesTransform() {
        start()
        val home = center("home")
        compose.onRoot().performTouchInput { down(home) }
        move(center("library"))
        compose.mainClock.autoAdvance = false
        try {
            compose.onRoot().performTouchInput { up() }
            compose.onNodeWithTag("navBar.search").performClick()
            compose.mainClock.advanceTimeBy(64)
            fun searchTop() = compose.onNodeWithTag("search.screen").fetchSemanticsNode().boundsInRoot.top
            val duringRelease = searchTop()
            compose.mainClock.advanceTimeBy(1_000)
            assertEquals(searchTop(), duringRelease, 1f)
        } finally {
            compose.mainClock.autoAdvance = true
        }
    }

    @Test
    fun overswipeIsSymmetricResistedAndBounded() {
        fun pull(x: Float) = overswipeDistance(x, width = 300f, count = 3, limit = 16f)
        assertEquals(0f, pull(50f), 0f)
        assertEquals(0f, pull(250f), 0f)
        assertEquals(-pull(-60f), pull(360f), 0.001f)
        val near = pull(270f)
        val far = pull(290f)
        check(near > 0f && far > near && far - near < near)
        check(pull(1_000f) < 16f)
    }

    @Test
    fun drawerReturnAcrossTwoTabsDisplacesTheRetainedMiddlePage() {
        val pages = SlidePages("home", 0)
        compose.setContent { LaunchedEffect(pages) { pages.follow() } }
        compose.mainClock.autoAdvance = false
        try {
            fun visit(id: String, index: Int) {
                compose.runOnUiThread {
                    pages.visit(id, index)
                    Snapshot.sendApplyNotifications()
                }
                compose.mainClock.advanceTimeBy(64)
            }
            visit("search", 1)
            visit("library", 2)
            assertEquals(2, pages.slots["library"])
            visit("home", 0)
            assertEquals(1, pages.slots["home"])
            check("search" in pages.slots && pages.slots["search"] == null)
            visit("search", 1)
            assertEquals(2, pages.slots["search"])
            check(pages.slots["library"] == null)
        } finally {
            compose.mainClock.autoAdvance = true
        }
    }

    @Test
    fun slideCarriesThePagesSideBySideAndCanReverseMidway() = checkCrossing(LayoutDirection.Ltr)

    @Test
    fun rtlSlideMirrorsTheCrossingAndReversal() = checkCrossing(LayoutDirection.Rtl)

    private fun checkCrossing(direction: LayoutDirection) {
        start(direction = direction)
        val home = center("home")
        val outward = (home - center("search")) * 0.3f
        compose.onRoot().performTouchInput { down(home) }
        // Let the label fold before testing the page crossing itself.
        move(home + outward)
        val first = center("home")
        move(first)
        val next = center("search")
        fun page(tag: String) = compose.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot
        val rest = page("home.screen")
        compose.mainClock.autoAdvance = false
        try {
            compose.onRoot().performTouchInput { moveTo(next, 32) }
            compose.mainClock.advanceTimeBy(96)
            val outgoing = page("home.screen")
            val incoming = page("search.screen")
            check(outgoing.width > rest.width * 0.1f && incoming.width > rest.width * 0.1f)
            val gap = if (direction == LayoutDirection.Ltr) incoming.left - outgoing.right else outgoing.left - incoming.right
            check(gap in -1f..(rest.width * 0.1f)) {
                "Page edges should meet across a narrow gap: $outgoing, $incoming"
            }
            compose.onRoot().performTouchInput { moveTo(first, 32) }
            compose.mainClock.advanceTimeBy(112)
            check(page("home.screen").width > outgoing.width)
            compose.onRoot().performTouchInput { up() }
        } finally {
            compose.mainClock.autoAdvance = true
        }
        compose.onNodeWithTag("navBar.home").assertIsSelected()
        compose.onNodeWithTag("search.screen").assertDoesNotExist()
        assertEquals(List(2) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun pageTracksPartialDragsAndSpringsBackFromOverswipe() {
        start()
        fun page() = compose.onNodeWithTag("home.screen").fetchSemanticsNode().boundsInRoot
        val rest = page()
        val home = center("home")
        compose.onRoot().performTouchInput { down(home) }
        move(Offset(home.x / 2, home.y))
        check(page().left > rest.left + 4f)
        val tab = center("home")
        val step = center("search").x - tab.x
        move(tab)
        assertEquals(rest.center.x, page().center.x, 3f)
        val centered = page().right
        move(tab + Offset(step * 0.36f, 0f))
        val shifted = page().right
        check(shifted < centered - 4f)
        move(tab + Offset(step * 0.18f, 0f))
        check(page().right > shifted)
        move(Offset(home.x / 2, home.y))
        check(page().left > rest.left + 4f)
        compose.onRoot().performTouchInput { up() }
        compose.waitForIdle()
        assertEquals(rest.left, page().left, 1f)
        assertEquals(rest.right, page().right, 1f)
        assertEquals(emptyList<HapticFeedbackType>(), ticks)
    }

    @Test
    fun pullingPastBothEndsKeepsTheEndPagesWithoutExtraTicks() {
        start()
        val home = center("home")
        val library = center("library")
        val left = Offset(home.x * 0.25f, home.y)
        val right = Offset(library.x + home.x * 0.5f, library.y)
        compose.onRoot().performTouchInput { down(home) }
        move(left)
        compose.onNodeWithTag("navBar.home").assertIsSelected()
        assertEquals(emptyList<HapticFeedbackType>(), ticks)
        move(center("search"))
        move(library)
        move(right)
        move(library)
        move(right)
        compose.onRoot().performTouchInput { up() }
        compose.onNodeWithTag("navBar.library").assertIsSelected()
        assertEquals(List(2) { HapticFeedbackType.SegmentTick }, ticks)
    }

    @Test
    fun standardBarIgnoresSlides() {
        start(floating = false)
        val home = center("home")
        val library = center("library")
        compose.onRoot().performTouchInput { down(home); moveTo(library, 100); up() }
        compose.onNodeWithTag("navBar.home").assertIsSelected()
        assertEquals(emptyList<HapticFeedbackType>(), ticks)
    }
}
