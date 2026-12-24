package app.hocket.ui.nav

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlinx.coroutines.launch

private const val GlideMillis = 185

/** One highlight through pickup, tracking and release. Changing pages doesn't restart pickup. */
@Composable
internal fun rememberPillMorph(slide: NavBarSlide, reduced: Boolean): PillMorph? {
    if (reduced) return null
    DisposableEffect(slide) {
        onDispose { slide.lastHighlight = null }
    }
    val dragging = slide.target != null
    val motion = remember(slide, dragging) {
        if (!dragging && slide.lastHighlight == null) null
        else PillMorph(dragging, slide.lastHighlight)
    } ?: return null
    LaunchedEffect(motion) {
        motion.progress.animateTo(1f, tween(GlideMillis))
        if (!dragging) slide.lastHighlight = null
    }
    val finished by remember(motion) { derivedStateOf { motion.progress.value == 1f } }
    return if (!dragging && finished) null else motion
}

internal class PillMorph(
    private val dragging: Boolean,
    private var from: Rect?,
) {
    val progress = Animatable(0f)

    fun bounds(slide: NavBarSlide, selected: NavItem?, finger: Rect, width: Float, rtl: Boolean): Rect {
        // At pickup use the previous page, even if the first move already crossed a
        // boundary. On release follow the destination as its label takes up space.
        val index = if (dragging) slide.startIndex else slide.items.indexOf(selected)
        val cell = if (index < 0) finger else {
            var start = 0f
            for (i in 0 until index) start += slide.widths[i]
            val end = start + slide.widths[index]
            if (rtl) Rect(width - end, 0f, width - start, finger.height)
            else Rect(start, 0f, end, finger.height)
        }
        val initial = from ?: cell.also { from = it }
        val target = if (dragging) finger else cell
        val result = lerp(initial, target, progress.value)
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

/** Stretch only the drawing. The pointer, menu anchors and cell boundaries stay put. */
@Composable
internal fun Modifier.pillOverswipe(
    slide: NavBarSlide,
    menuOpen: Boolean,
    hasStash: Boolean,
    reduced: Boolean,
): Modifier {
    if (reduced) return this
    val pull = slide.overswipe
    val active = slide.target != null && !menuOpen
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val limit = with(LocalDensity.current) { 16.dp.toPx() }
    LaunchedEffect(slide, active, rtl, limit, hasStash) {
        if (active) {
            launch { slide.pageTracking.animateTo(1f, tween(GlideMillis)) }
            val width = slide.startWidth.toFloat()
            snapshotFlow {
                val x = slide.fingerX
                val towardStash = hasStash && (x > width / 2) != rtl
                val room = if (towardStash) limit / 3 else limit
                overswipeDistance(x, width, slide.items.size, minOf(room, width * 0.08f))
            }.collect { pull.snapTo(it) }
        } else {
            val settle = spring<Float>(dampingRatio = 0.85f, stiffness = 480f)
            launch { slide.pageTracking.animateTo(0f, settle) }
            pull.animateTo(0f, settle)
        }
    }
    return drawWithContent {
        val distance = pull.value
        if (distance == 0f || size.width == 0f) {
            drawContent()
        } else {
            val pivot = if (distance > 0f) Offset.Zero else Offset(size.width, 0f)
            scale(1f + abs(distance) / size.width, 1f, pivot) { this@drawWithContent.drawContent() }
        }
    }
}
