package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.width
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ui.components.ExpandableText
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Long text behind "More": a few rows until tapped, all of it after, gliding between; short text is just text. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ExpandableTextTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private fun node() = compose.onNodeWithTag("notes").fetchSemanticsNode()
    private fun height() = node().size.height
    private fun action() = node().config[SemanticsActions.OnClick].label

    private fun show(text: String) {
        compose.setThemedContent(TestCore()) { ExpandableText(text, Modifier.width(300.dp).testTag("notes")) }
        compose.waitForIdle()
    }

    @Test
    fun aTapOpensAndClosesIt() {
        show("Recorded over two winters with the windows open. ".repeat(12))
        val closed = height()
        assertEquals("More", action())
        compose.mainClock.autoAdvance = false
        compose.onNodeWithTag("notes").performClick()
        // The tap's state change is announced on the looper: let it land before the clock moves.
        compose.waitForIdle()
        compose.mainClock.advanceTimeBy(150)
        val mid = height()
        compose.mainClock.advanceTimeBy(1_000)
        val opened = height()
        assertTrue("opens to all its rows ($closed to $opened)", opened > closed * 2)
        assertTrue("gliding there ($closed, $mid, $opened)", mid > closed + 5 && mid < opened - 5)
        assertEquals("Less", action())
        compose.onNodeWithTag("notes").performClick()
        compose.waitForIdle()
        compose.mainClock.advanceTimeBy(1_000)
        assertEquals("and closes to where it was", closed, height())
        assertEquals("More", action())
    }

    /** "Less" sits beside the last row where there is room, on a row of its own where there is none. */
    @Test
    fun lessTakesARowOnlyWhenTheLastIsFull() {
        val row = "Windows open all winter long, one"
        fun opened(last: String): Int {
            val rows = List(5) { row } + last
            compose.runOnUiThread { text.value = rows.joinToString("\n") }
            compose.waitForIdle()
            compose.onNodeWithTag("notes").performClick()
            compose.waitForIdle()
            return height()
        }
        compose.setThemedContent(TestCore()) { ExpandableText(text.value, Modifier.width(300.dp).testTag("notes")) }
        val beside = opened("Short.")
        val under = opened("Windows open all the winter long, one take")
        assertTrue("a full last row pushes it under ($beside, $under)", under > beside)
    }

    private val text = androidx.compose.runtime.mutableStateOf("")

    @Test
    fun shortTextIsJustText() {
        show("Recorded at home.\n")
        assertTrue("nothing to tap", node().config.contains(SemanticsProperties.Disabled))
        assertFalse(node().size.height == 0)
    }
}
