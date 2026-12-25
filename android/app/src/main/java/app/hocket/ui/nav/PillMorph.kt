package app.hocket.ui.nav

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlinx.coroutines.launch

private const val GlideMillis = 185
internal const val TapMillis = 320
internal val TapEasing = CubicBezierEasing(0.22f, 0f, 0.12f, 1f)

/** One highlight through taps, pickup, tracking and release. Crossing tabs doesn't restart pickup. */
@Composable
internal fun rememberPillMorph(slide: NavBarSlide, selected: NavItem?, reduced: Boolean): PillMorph? {
    if (reduced) return null
    DisposableEffect(slide) {
        onDispose { slide.lastHighlight = null }
    }
    val dragging = slide.target != null
    val previous = remember(slide) { arrayOf(selected) }
    SideEffect {
        previous[0] = selected
        // Switching to a hidden place can cancel the release before it clears the
        // last drawn rectangle. There is no capsule to continue from in that case.
        if (!dragging && selected == null) slide.lastHighlight = null
    }
    val motion = remember(slide, dragging, if (dragging) null else selected) {
        val fromIndex = slide.items.indexOf(previous[0])
        when {
            dragging -> PillMorph(slide.startIndex, slide.lastHighlight)
            selected == null -> null
            fromIndex >= 0 && previous[0] != selected -> PillMorph(fromIndex, slide.lastHighlight, tap = true)
            slide.lastHighlight != null -> PillMorph(fromIndex, slide.lastHighlight)
            else -> null
        }
    } ?: return null
    LaunchedEffect(motion) {
        motion.progress.animateTo(1f, if (motion.tap) tween(TapMillis, easing = TapEasing) else tween(GlideMillis))
        if (!dragging) slide.lastHighlight = null
    }
    val finished by remember(motion) { derivedStateOf { motion.progress.value == 1f } }
    return if (!dragging && finished) null else motion
}

internal class PillMorph(
    private val fromIndex: Int,
    private var from: Rect?,
    val tap: Boolean = false,
) {
    val progress = Animatable(0f)

    fun bounds(slide: NavBarSlide, selected: NavItem?, finger: Rect, width: Float, rtl: Boolean): Rect {
        fun cell(index: Int): Rect {
            if (index < 0) return finger
            var start = 0f
            for (i in 0 until index) start += slide.widths[i]
            val end = start + slide.widths[index]
            return if (rtl) Rect(width - end, 0f, width - start, finger.height)
            else Rect(start, 0f, end, finger.height)
        }
        // Freeze the starting edge once, but track the destination label as it opens.
        val initial = from ?: cell(fromIndex).also { from = it }
        val target = if (slide.target != null) finger else cell(slide.items.indexOf(selected))
        val t = progress.value
        val rect = lerp(initial, target, t)
        // Let the leading edge travel slightly ahead of the trailing edge on a tap.
        val stretch = if (tap) abs(target.center.x - initial.center.x) * 0.28f * t * (1f - t) else 0f
        val result = if (stretch == 0f) rect else Rect(rect.left - stretch, rect.top, rect.right + stretch, rect.bottom)
        slide.lastHighlight = result
        return result
    }
}

/** Past the end centres, match Glide's slope near the icon and resist longer pulls. */
internal fun overswipeDistance(x: Float, width: Float, count: Int, limit: Float): Float {
    if (count == 0 || width <= 0f || limit <= 0f) return 0f
    val inset = width / (2 * count)
    val beyond = x - x.coerceIn(inset, width - inset)
    return limit * beyond / (2.5f * limit + abs(beyond))
}

/** The page and the clipped highlight share the same resisted pull and release spring. */
@Composable
internal fun TrackPillMotion(
    slide: NavBarSlide,
    menuOpen: Boolean,
    hasStash: Boolean,
    reduced: Boolean,
) {
    if (reduced) return
    val pull = slide.overswipe
    val pages = slide.pages
    LaunchedEffect(pages) { pages.follow() }
    val active = slide.target != null && !menuOpen
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val limit = with(LocalDensity.current) { 38.dp.toPx() }
    LaunchedEffect(slide, active, rtl, limit, hasStash) {
        if (active) {
            launch { slide.pageTracking.animateTo(1f, tween(GlideMillis)) }
            val width = slide.startWidth.toFloat()
            snapshotFlow {
                val x = slide.fingerX
                val towardStash = hasStash && (x > width / 2) != rtl
                val room = if (towardStash) limit / 3 else limit
                overswipeDistance(x, width, slide.items.size, minOf(room, width / slide.items.size * 0.55f))
            }.collect { pull.snapTo(it) }
        } else {
            val settle = spring<Float>(dampingRatio = 0.85f, stiffness = 480f)
            launch { slide.pageTracking.animateTo(0f, settle) }
            pull.animateTo(0f, settle)
        }
    }
}
