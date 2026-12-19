package app.hocket.ui.screens.library

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.AnchoredDraggableDefaults
import androidx.compose.foundation.gestures.AnchoredDraggableState
import androidx.compose.foundation.gestures.DraggableAnchors
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.anchoredDraggable
import androidx.compose.foundation.gestures.animateTo
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.components.ListPaneWidth
import app.hocket.ui.nav.LocalChromeAway
import app.hocket.ui.theme.Motion
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** Slide a fixed-width list out of the way without losing its scroll position or reflowing its grid. */
@Composable
internal fun LibrarySplit(
    enabled: Boolean,
    canHide: Boolean,
    list: @Composable () -> Unit,
    detail: @Composable () -> Unit,
) {
    val width = with(LocalDensity.current) { ListPaneWidth.roundToPx() }
    val split = rememberSaveable(saver = AnchoredDraggableState.Saver<Boolean>()) { AnchoredDraggableState(true) }
    val anchors = remember(width) { DraggableAnchors { false at 0f; true at width.toFloat() } }
    LaunchedEffect(anchors) { split.updateAnchors(anchors, split.settledValue) }
    val preview = LocalChromeAway.current.active
    val spec = if (LocalReducedMotion.current) snap<Float>() else Motion.sheet
    val reveal = animateFloatAsState(if (preview) 0f else 1f, spec, label = "libraryPreview")
    val scope = rememberCoroutineScope()
    val expanded = split.settledValue
    fun toggle() { scope.launch { split.animateTo(!expanded, spec) } }
    BackHandler(enabled && canHide && !expanded && !preview) { toggle() }
    fun visibleWidth(): Int {
        val w = if (canHide && !split.offset.isNaN()) split.offset else width.toFloat()
        return (w * reveal.value).roundToInt().coerceIn(0, width)
    }
    Box(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxSize()) {
            val hidden = enabled && (preview || canHide && !expanded)
            Box(
                Modifier.clipToBounds()
                    .then(if (hidden) Modifier.clearAndSetSemantics {} else Modifier)
                    .layout { measurable, constraints ->
                        val w = if (enabled) width else constraints.maxWidth
                        val child = measurable.measure(constraints.copy(minWidth = w, maxWidth = w))
                        val shown = if (enabled) visibleWidth() else w
                        layout(shown, child.height) { child.placeRelative(shown - w, 0) }
                    },
            ) { list() }
            if (enabled) Box(Modifier.weight(1f).fillMaxHeight().clipToBounds()) { detail() }
        }
        if (enabled && !preview) {
            val colors = MaterialTheme.colorScheme
            Box(Modifier.offset { IntOffset(visibleWidth() - 1.dp.roundToPx(), 0) }.width(1.dp).fillMaxHeight().background(colors.outlineVariant))
            if (canHide) {
                val label = stringResource(if (expanded) R.string.library_hide_list else R.string.library_show_list)
                Box(
                    Modifier.align(Alignment.CenterStart)
                        .offset { IntOffset((visibleWidth() - 24.dp.roundToPx()).coerceAtLeast(0), 0) }
                        .size(48.dp, 96.dp)
                        .anchoredDraggable(split, Orientation.Horizontal, flingBehavior = AnchoredDraggableDefaults.flingBehavior(split, animationSpec = spec))
                        .clickable(role = Role.Button, onClick = ::toggle)
                        .semantics { contentDescription = label }
                        .testTag("library.divider"),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(12.dp, 72.dp).background(colors.surfaceContainerHighest, CircleShape), contentAlignment = Alignment.Center) {
                        Box(Modifier.size(4.dp, 48.dp).background(colors.onSurfaceVariant, CircleShape))
                    }
                }
            }
        }
    }
}
