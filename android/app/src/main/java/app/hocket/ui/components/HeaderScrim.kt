package app.hocket.ui.components

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TopAppBarColors
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TopAppBarScrollBehavior
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import app.hocket.ui.nav.easedScrim

/**
 * A page's top bar with the header scrim behind it: clear while the page is at its top, then, once
 * anything scrolls under the bar ([scrolled]), a scrim in [color] (the page's surface) fades in, solid
 * over the bar (status bar included) down to just above its bottom edge and easing out a little past
 * it, rather than a solid block. The bar itself should be clear ([clearTopBarColors]).
 */
@Composable
fun HeaderScrim(scrolled: () -> Boolean, modifier: Modifier = Modifier, color: Color = MaterialTheme.colorScheme.surface, content: @Composable () -> Unit) {
    // Recomposes only when the answer changes, not on every scroll frame.
    val read by rememberUpdatedState(scrolled)
    val shown by remember { derivedStateOf { read() } }
    // Coming back to a scrolled page, its list says so a frame or two late: snap to that, don't fade in over it.
    var settled by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { repeat(2) { withFrameNanos { } }; settled = true }
    val alpha by animateFloatAsState(if (shown) 1f else 0f, if (settled) MaterialTheme.motionScheme.defaultEffectsSpec() else snap(), label = "headerScrim")
    Box(modifier.headerScrim(color) { alpha }) { content() }
}

/** Draws [HeaderScrim]'s scrim behind this (the bar) at [alpha], reaching [HeaderScrimFade] past its bottom. */
fun Modifier.headerScrim(color: Color, alpha: () -> Float): Modifier = drawWithCache {
    val solidEnd = (size.height - HeaderScrimFadeStart.toPx()).coerceAtLeast(0f)
    val reach = solidEnd + HeaderScrimFade.toPx()
    val scrim = easedScrim(color, stops = 32, solid = solidEnd / reach, fromTop = true, endY = reach)
    onDrawBehind { val a = alpha(); if (a > 0f) drawRect(scrim, size = Size(size.width, reach), alpha = a) }
}

/**
 * [HeaderScrim] around a Material top app bar driven by [scroll]. The scrim shows once the page is
 * scrolled from its top: [scrolled] when the page can say so from its own scroll state (a programmatic
 * scroll, a fast-scroll thumb or a drag-select's edge scroll moves the page without the bar seeing
 * it), else once the bar has seen the page scroll under it. [expandOnReselect]: for a page whose list
 * goes back to the top when its bar item is tapped again ([app.hocket.ui.nav.ScrollToTopOnReselect]),
 * the bar comes back out with it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HeaderScrim(scroll: TopAppBarScrollBehavior, modifier: Modifier = Modifier, color: Color = MaterialTheme.colorScheme.surface, scrolled: (() -> Boolean)? = null, expandOnReselect: Boolean = false, content: @Composable () -> Unit) {
    if (expandOnReselect) ExpandOnReselect(scroll)
    HeaderScrim(scrolled = scrolled ?: { scroll.state.overlappedFraction > 0.01f }, modifier, color, content)
}

/** Brings [scroll]'s bar back out when the current place's bar item is tapped again (its list scrolls to the top without a nested scroll the bar would see). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ExpandOnReselect(scroll: TopAppBarScrollBehavior) {
    val events = app.hocket.ui.nav.LocalTabReselected.current
    LaunchedEffect(events, scroll) {
        events.collect {
            scroll.state.contentOffset = 0f
            animate(scroll.state.heightOffset, 0f) { v, _ -> scroll.state.heightOffset = v }
        }
    }
}

/**
 * Whether the main list on a page is scrolled from its top, for a header that can't see the list's
 * state (it's in the page's content, a tab of its own): the page provides one ([LocalHeaderScroll]),
 * the list reports into it ([app.hocket.ui.nav.ScrollToTopOnReselect] does, for the page's main list).
 */
@Stable
class HeaderScroll {
    var scrolled by mutableStateOf(false)
}

/** The page's [HeaderScroll], if its header listens; null elsewhere. */
val LocalHeaderScroll = staticCompositionLocalOf<HeaderScroll?> { null }

/** Reports whether [canScrollBackward] (the list is off its top) to the page's [LocalHeaderScroll]. */
@Composable
fun ReportHeaderScroll(canScrollBackward: () -> Boolean) {
    val sink = LocalHeaderScroll.current ?: return
    val read by rememberUpdatedState(canScrollBackward)
    LaunchedEffect(sink) {
        try { snapshotFlow { read() }.collect { sink.scrolled = it } } finally { sink.scrolled = false }
    }
}

/** A top app bar's colours with no container in either state: [HeaderScrim] draws what's behind it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun clearTopBarColors(): TopAppBarColors = TopAppBarDefaults.topAppBarColors(containerColor = Color.Transparent, scrolledContainerColor = Color.Transparent)

/** How far above the bottom of a top bar its scrim starts to fade (the lower half of its title row). */
private val HeaderScrimFadeStart = 28.dp

/** How long a top bar's scrim takes to fade out: long enough to read as a gradient over bright art, not a band. */
private val HeaderScrimFade = 88.dp
