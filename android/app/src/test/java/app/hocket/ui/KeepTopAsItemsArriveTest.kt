package app.hocket.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ui.screens.library.KeepTopAsItemsArrive
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** Home's Spotlight landing above sections that are already showing. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class)
class KeepTopAsItemsArriveTest {
    @get:Rule val rule = createComposeRule()

    private lateinit var list: LazyListState
    private var hero by mutableStateOf(false)
    private var sections by mutableStateOf((0 until 10).toList())

    private fun show(keepTop: Boolean) = rule.setContent {
        list = rememberLazyListState()
        // Read here, not in the list's content, as Home does: a list reading them itself could
        // measure the new items before the helper has asked for the top.
        val hero = hero
        val sections = sections
        if (keepTop) {
            KeepTopAsItemsArrive(if (hero) "spotlight" else sections.first(), { list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset == 0 }) { list.requestScrollToItem(0) }
        }
        // As Home: the bar's inset goes when Spotlight comes in under it.
        LazyColumn(Modifier.size(300.dp), list, contentPadding = PaddingValues(top = if (hero) 0.dp else 64.dp)) {
            if (hero) item(key = "spotlight") { Box(Modifier.fillMaxWidth().height(250.dp)) }
            items(sections.size, key = { "s.${sections[it]}" }) { Box(Modifier.fillMaxWidth().height(100.dp)) }
        }
    }

    private fun position() = rule.runOnIdle { list.firstVisibleItemIndex to list.firstVisibleItemScrollOffset }

    @Test fun withoutItALateSpotlightLandsOffTheTop() {
        show(keepTop = false)
        rule.runOnIdle { hero = true }
        assertEquals(1 to 0, position())
    }

    @Test fun aLateSpotlightShowsWhenTheListIsAtItsTop() {
        show(keepTop = true)
        rule.runOnIdle { hero = true }
        assertEquals(0 to 0, position())
    }

    @Test fun movingTheFirstSectionDownKeepsTheTop() {
        show(keepTop = true)
        rule.runOnIdle { sections = listOf(1, 0) + (2 until 10) }
        assertEquals(0 to 0, position())
    }

    @Test fun aLateSpotlightDoesNotMoveAListTheUserHasScrolled() {
        show(keepTop = true)
        rule.runOnIdle { runBlocking { list.scrollToItem(3) } }
        rule.runOnIdle { hero = true }
        assertEquals(4 to 0, position())
    }
}
