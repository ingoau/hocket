package app.hocket.ui.components

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TopAppBarColors
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TopAppBarScrollBehavior
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
    val alpha by animateFloatAsState(if (scrolled()) 1f else 0f, MaterialTheme.motionScheme.defaultEffectsSpec(), label = "headerScrim")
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
 * [HeaderScrim] around a Material top app bar driven by [scroll]: the scrim shows once the page has
 * scrolled under the bar (what would otherwise switch it to its scrolled colour), or [also] says so:
 * a programmatic scroll (a settings search's jump) moves the page without the bar seeing it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HeaderScrim(scroll: TopAppBarScrollBehavior, modifier: Modifier = Modifier, color: Color = MaterialTheme.colorScheme.surface, also: () -> Boolean = { false }, content: @Composable () -> Unit) {
    ExpandOnReselect(scroll)
    HeaderScrim(scrolled = { scroll.state.overlappedFraction > 0.01f || also() }, modifier, color, content)
}

/**
 * Tapping the current place's bar item scrolls its list to the top without a nested scroll
 * ([app.hocket.ui.nav.ScrollToTopOnReselect]), which a collapsing bar wouldn't see: this brings the
 * bar back out with it and forgets the content offset (the scrim's cue).
 */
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

/** A top app bar's colours with no container in either state: [HeaderScrim] draws what's behind it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun clearTopBarColors(): TopAppBarColors = TopAppBarDefaults.topAppBarColors(containerColor = Color.Transparent, scrolledContainerColor = Color.Transparent)

/** How far above the bottom of a top bar its scrim starts to fade (part of the empty space under its icons). */
private val HeaderScrimFadeStart = 12.dp

/** How long a top bar's scrim takes to fade out. */
private val HeaderScrimFade = 52.dp
