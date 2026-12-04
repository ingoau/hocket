package app.hocket.ui

import org.junit.Assert.assertTrue
import app.hocket.ui.screens.settings.SettingsPageScreen
import androidx.compose.ui.test.assertIsSelected
import app.hocket.core.groupEntries
import app.hocket.core.historyEntries
import app.hocket.core.restEntries
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import app.hocket.ui.components.SwipeAction
import app.hocket.ui.components.SwipeActionBox
import app.hocket.ui.icons.HocketIcons
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.test.filterToOne
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.onChildren
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.swipeRight
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.SwipeOptions
import app.hocket.core.toSummary
import app.hocket.ui.components.TrackRow
import app.hocket.ui.queue.QueuePanel
import app.hocket.ui.screens.settings.CustomiseSettingsScreen
import androidx.navigation.compose.rememberNavController
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Swipe actions on song rows: the queue's and every other list's, as set in Customise. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SwipeActionsTest {
    @get:Rule
    val compose = createComposeRule()

    private fun TestCore.set(key: String, id: String) {
        client.dispatch(Commands.setSetting(key, "\"$id\""))
        compose.waitUntil(5_000) { client.settings.value[key]?.value == "\"$id\"" }
    }

    @Test
    fun songRowsSwipeToPlayNextAndLaterByDefault() {
        val core = TestCore()
        val (a, b) = core.fake.library.tracks.takeLast(2)
        compose.setThemedContent(core) {
            Column {
                TrackRow(a.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row.a"))
                TrackRow(b.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row.b"))
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.onNodeWithTag("row.a").performTouchInput { swipeRight() }
        compose.waitUntil(5_000) { core.client.queue.value.groupEntries.firstOrNull()?.track?.id == a.id }
        compose.onNodeWithTag("row.b").performTouchInput { swipeLeft() }
        // Play later: the end of the whole list.
        compose.waitUntil(5_000) { core.client.queue.value.entries.lastOrNull()?.track?.id == b.id }
    }

    @Test
    fun addToQueueSwipesToTheQueuesEndAndPlaysLaterWithoutTheSection() {
        val core = TestCore()
        val (a, b, c) = core.fake.library.tracks.takeLast(3)
        compose.setThemedContent(core) {
            Column {
                TrackRow(a.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row.a"))
                TrackRow(b.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row.b"))
                TrackRow(c.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row.c"))
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.onNodeWithTag("row.a").performTouchInput { swipeRight() }
        compose.waitUntil(5_000) { core.client.queue.value.groupEntries.firstOrNull()?.track?.id == a.id }
        // Add to queue: after what is already queued, not first.
        core.set(SettingKeys.SWIPE_LIST_START_TO_END, ActionIds.ADD_TO_QUEUE)
        compose.onNodeWithTag("row.b").performTouchInput { swipeRight() }
        compose.waitUntil(5_000) {
            val ids = core.client.queue.value.groupEntries.map { it.track.id }
            ids.firstOrNull() == a.id && ids.lastOrNull() == b.id
        }
        // Queue section off: the same swipe plays later, at the end of the whole list.
        core.client.dispatch(Commands.setSetting(SettingKeys.QUEUE_SECTION, "false"))
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.QUEUE_SECTION]?.value == "false" }
        compose.onNodeWithTag("row.c").performTouchInput { swipeRight() }
        compose.waitUntil(5_000) { core.client.queue.value.entries.lastOrNull()?.track?.id == c.id }
    }

    @Test
    fun aSegmentedRowSlidesOpaqueOverTheActionsBackground() {
        // An album's tracks are segments; mid-swipe, the action's colour must show only beside the
        // sliding row, never through it (it read "Play next" through the title).
        val core = TestCore()
        val track = core.fake.library.tracks.first()
        var actionColour = androidx.compose.ui.graphics.Color.Unspecified
        compose.setThemedContent(core) {
            actionColour = androidx.compose.material3.MaterialTheme.colorScheme.primaryContainer
            TrackRow(track.toSummary(), onClick = {}, onMore = {}, segment = 0 to 1, showArtwork = false, modifier = Modifier.testTag("row"))
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.onNodeWithTag("row").performTouchInput { down(centerLeft + androidx.compose.ui.geometry.Offset(10f, 0f)); moveBy(androidx.compose.ui.geometry.Offset(width * 0.2f, 0f)); moveBy(androidx.compose.ui.geometry.Offset(width * 0.2f, 0f)) }
        compose.waitForIdle()
        val image = compose.onNodeWithTag("row").captureToImage().toPixelMap()
        val action = actionColour.toArgb()
        // Beside the row (in the background's padding, clear of its icon): the revealed action. On the
        // slid row's middle: not the action's colour.
        assertEquals(action, image[4, image.height / 2].toArgb())
        assertFalse(image[image.width * 3 / 4, image.height / 2].toArgb() == action)
        compose.onNodeWithTag("row").performTouchInput { cancel() }
    }

    @Test
    fun aShortSwipeOrNoneDoesNothingAndLoveToggles() {
        val core = TestCore()
        val track = core.fake.library.tracks.first { !it.loved }
        compose.setThemedContent(core) {
            TrackRow(track.toSummary(), onClick = {}, onMore = {}, modifier = Modifier.testTag("row"))
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        val next0 = core.client.queue.value.groupEntries.size
        // Short of the threshold: springs back, nothing runs.
        compose.onNodeWithTag("row").performTouchInput { swipeRight(startX = left + 10f, endX = left + width * 0.15f) }
        compose.waitForIdle()
        assertEquals(next0, core.client.queue.value.groupEntries.size)
        // "None" on a side: that side does not move at all.
        core.set(SettingKeys.SWIPE_LIST_START_TO_END, SwipeOptions.NONE)
        compose.onNodeWithTag("row").performTouchInput { swipeRight() }
        compose.waitForIdle()
        assertEquals(next0, core.client.queue.value.groupEntries.size)
        // Love through the registry.
        core.set(SettingKeys.SWIPE_LIST_END_TO_START, ActionIds.LOVE)
        compose.onNodeWithTag("row").performTouchInput { swipeLeft() }
        compose.waitUntil(5_000) { core.fake.library.track(track.id)!!.loved }
        assertEquals(next0, core.client.queue.value.groupEntries.size)
    }

    @Test
    fun queueRowsSwipeToRemoveByDefaultAndFollowTheirOwnSetting() {
        val core = TestCore()
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitForIdle()
        val gone = core.client.queue.value.restEntries.first()
        compose.onNodeWithTag("queue.list").performScrollToNode(hasTestTag("queue.row.${gone.item.key}"))
        compose.onNodeWithTag("queue.row.${gone.item.key}").performTouchInput { swipeLeft() }
        compose.waitUntil(5_000) { core.client.queue.value.restEntries.none { it.item.key == gone.item.key } }
        // The queue's own setting: swiping right now loves, and the list's setting does not apply here.
        core.set(SettingKeys.SWIPE_QUEUE_START_TO_END, ActionIds.LOVE)
        core.set(SettingKeys.SWIPE_LIST_START_TO_END, ActionIds.PLAY_NEXT)
        compose.waitForIdle()
        val loved = core.client.queue.value.restEntries.first { !it.track.loved }
        val count = core.client.queue.value.let { it.groupEntries.size + it.restEntries.size }
        compose.onNodeWithTag("queue.list").performScrollToNode(hasTestTag("queue.row.${loved.item.key}"))
        compose.onNodeWithTag("queue.row.${loved.item.key}").performTouchInput { swipeRight() }
        compose.waitUntil(5_000) { core.fake.library.track(loved.track.id)!!.loved }
        assertEquals(count, core.client.queue.value.let { it.groupEntries.size + it.restEntries.size })
    }

    @Test
    fun theCurrentTrackIsNeverSwipedAway() {
        val core = TestCore()
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitForIdle()
        val current = core.client.queue.value.current!!
        compose.onNodeWithTag("queue.row.${current.item.key}").performTouchInput { swipeLeft() }
        compose.waitForIdle()
        assertEquals(current.item.key, core.client.queue.value.current?.item?.key)
    }

    @Test
    fun customiseSetsEachDirectionPerSurface() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { SettingsPageScreen(rememberNavController(), "customise.swipe") }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.onNodeWithText("Swipe actions").assertExists()
        fun open(key: String) {
            compose.onNodeWithTag("setting.customise.$key").performScrollTo().performClick()
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("choice.cancel").assertExists() }.isSuccess }
        }
        fun option(key: String, id: String) = compose.onNodeWithTag("customise.$key.option.$id")
        // Lists never offer "Remove from queue"; the queue does.
        open(SettingKeys.SWIPE_LIST_END_TO_START)
        assertTrue(compose.onAllNodes(hasTestTag("customise.${SettingKeys.SWIPE_LIST_END_TO_START}.option.${ActionIds.REMOVE_FROM_QUEUE}")).fetchSemanticsNodes().isEmpty())
        option(SettingKeys.SWIPE_LIST_END_TO_START, ActionIds.ADD_TO_PLAYLIST).performClick()
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.SWIPE_LIST_END_TO_START]?.value == "\"${ActionIds.ADD_TO_PLAYLIST}\"" }
        open(SettingKeys.SWIPE_QUEUE_END_TO_START)
        option(SettingKeys.SWIPE_QUEUE_END_TO_START, ActionIds.REMOVE_FROM_QUEUE).assertIsSelected()
        compose.onNodeWithTag("choice.cancel").performClick()
        open(SettingKeys.SWIPE_QUEUE_START_TO_END)
        option(SettingKeys.SWIPE_QUEUE_START_TO_END, SwipeOptions.NONE).performClick()
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.SWIPE_QUEUE_START_TO_END]?.value == "\"${SwipeOptions.NONE}\"" }
    }

    @Test
    fun customiseSetsThePlayersSwipeUp() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { CustomiseSettingsScreen(rememberNavController()) }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        // The player's swipe up: the queue by default, any of the four choosable.
        val playerUp = "customise.${SettingKeys.SWIPE_PLAYER_UP}"
        compose.onNodeWithTag("$playerUp.${SwipeOptions.PLAYER_UP_QUEUE}").performScrollTo().assertIsSelected()
        compose.onNodeWithTag("$playerUp.${SwipeOptions.PLAYER_UP_CONNECT}").performClick()
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.SWIPE_PLAYER_UP]?.value == "\"${SwipeOptions.PLAYER_UP_CONNECT}\"" }
        compose.onNodeWithTag("$playerUp.${SwipeOptions.PLAYER_UP_MENU}").performClick()
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.SWIPE_PLAYER_UP]?.value == "\"${SwipeOptions.PLAYER_UP_MENU}\"" }
    }

    @Test
    fun dismissingQueueRowContinuesSwipingOffScreenBeforeRemoving() {
        val core = TestCore()
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitForIdle()
        val gone = core.client.queue.value.restEntries.first()
        val tag = "queue.row.${gone.item.key}"
        compose.onNodeWithTag("queue.list").performScrollToNode(hasTestTag(tag))
        compose.waitForIdle()

        compose.mainClock.autoAdvance = false
        // Drag past the 30% threshold to ~45% of the row width, pause briefly, and release.
        compose.onNodeWithTag(tag).performTouchInput {
            val start = Offset(width * 0.75f, centerY)
            down(start)
            val steps = 6
            val dx = -(width * 0.45f) / steps
            repeat(steps) { moveBy(Offset(dx, 0f), delayMillis = 16L) }
            up()
        }
        compose.mainClock.advanceTimeByFrame()
        // Still in the queue while it finishes gliding off screen (removal hasn't cut the swipe short).
        assertTrue("row should still be in queue right after release", core.client.queue.value.restEntries.any { it.item.key == gone.item.key })
        val xAfterRelease = compose.onNodeWithTag(tag).fetchSemanticsNode().positionInRoot.x
        assertTrue("row should already be shifted left ($xAfterRelease)", xAfterRelease < -100f)

        repeat(2) { compose.mainClock.advanceTimeByFrame() }
        val xLater = compose.onNodeWithTag(tag).fetchSemanticsNode().positionInRoot.x
        assertTrue("row should continue moving off screen ($xLater < $xAfterRelease)", xLater < xAfterRelease - 20f)

        compose.mainClock.autoAdvance = true
        compose.waitUntil(5_000) { core.client.queue.value.restEntries.none { it.item.key == gone.item.key } }
    }

    @Test
    fun briskFlickDismissesQueueRowEvenShortOfThreshold() {
        val core = TestCore()
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitForIdle()
        val gone = core.client.queue.value.restEntries.first()
        val tag = "queue.row.${gone.item.key}"
        compose.onNodeWithTag("queue.list").performScrollToNode(hasTestTag(tag))
        compose.waitForIdle()

        // Short distance (~20% < 30% threshold), but high velocity (> 500 dp/s).
        compose.onNodeWithTag(tag).performTouchInput {
            swipeLeft(startX = width * 0.7f, endX = width * 0.5f, durationMillis = 40L)
        }
        compose.waitUntil(5_000) { core.client.queue.value.restEntries.none { it.item.key == gone.item.key } }
    }

    @Test
    fun reverseFlickPastThresholdCancelsDismiss() {
        val core = TestCore()
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitForIdle()
        val stays = core.client.queue.value.restEntries.first()
        val tag = "queue.row.${stays.item.key}"
        compose.onNodeWithTag("queue.list").performScrollToNode(hasTestTag(tag))
        compose.waitForIdle()

        // Drag left past 30%, then flick sharply back right towards rest.
        compose.onNodeWithTag(tag).performTouchInput {
            down(Offset(width * 0.8f, centerY))
            repeat(8) { moveBy(Offset(-width * 0.06f, 0f), delayMillis = 16L) }
            repeat(3) { moveBy(Offset(width * 0.06f, 0f), delayMillis = 10L) }
            up()
        }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        assertTrue("reverse flick should keep row in queue", core.client.queue.value.restEntries.any { it.item.key == stays.item.key })
        val left = compose.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot.left
        assertTrue("row should settle back near rest ($left)", kotlin.math.abs(left) < 5f)
    }

    @Test
    fun refusedDismissStaysOffScreenUntilSettleTimeoutThenReturns() {
        val core = TestCore(startPlaying = false)
        var fired = 0
        compose.setThemedContent(core) {
            SwipeActionBox(
                startToEnd = null,
                endToStart = SwipeAction("remove", "Remove", HocketIcons.Filled.Delete, Color.Red, Color.White, dismisses = true) { fired++ },
                modifier = Modifier.fillMaxWidth().testTag("box"),
            ) {
                Box(Modifier.fillMaxWidth().height(64.dp).testTag("inner"))
            }
        }

        compose.mainClock.autoAdvance = false
        compose.onNodeWithTag("box").performTouchInput {
            swipeLeft(startX = width * 0.8f, endX = width * 0.3f, durationMillis = 120L)
        }
        // Let the exit glide complete (~150 ms) and fire the action, without hitting the 600 ms fallback.
        compose.mainClock.advanceTimeBy(300L)
        assertEquals(1, fired)
        val offRight = compose.onNodeWithTag("inner").fetchSemanticsNode().boundsInRoot.right
        assertTrue("row must stay off screen while waiting for removal (right=$offRight)", offRight <= 0f)

        // Core didn't remove it: after the settle grace period it springs back to rest.
        compose.mainClock.autoAdvance = true
        compose.mainClock.advanceTimeBy(1_500L)
        compose.waitForIdle()
        val backLeft = compose.onNodeWithTag("inner").fetchSemanticsNode().boundsInRoot.left
        assertTrue("row should return to rest if not removed (left=$backLeft)", kotlin.math.abs(backLeft) < 5f)
    }
}
