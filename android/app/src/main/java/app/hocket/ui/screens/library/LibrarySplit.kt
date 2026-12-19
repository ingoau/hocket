package app.hocket.ui.screens.library

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.systemGestureExclusion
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.components.ListPaneWidth
import app.hocket.ui.nav.LocalChromeAway
import app.hocket.ui.theme.Motion
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** When the list is tucked away, its handle moves into the detail toolbar's navigation slot. */
internal val LocalLibraryListButton = compositionLocalOf<(@Composable () -> Unit)?> { null }

/** Slide a fixed-width list out of the way without losing its scroll position or reflowing its grid. */
@Composable
internal fun LibrarySplit(
    enabled: Boolean,
    canHide: Boolean,
    list: @Composable () -> Unit,
    detail: @Composable () -> Unit,
) {
    val resizable = enabled && canHide
    val width = with(LocalDensity.current) { ListPaneWidth.roundToPx() }
    val split = rememberSaveable(saver = AnchoredDraggableState.Saver<Boolean>()) { AnchoredDraggableState(true) }
    // Leaving two-pane mode promotes the selection to a page. A later pick starts with the
    // list visible. A recreation with the same detail keeps the saved anchor from first layout.
    val anchors = remember(width, resizable) {
        DraggableAnchors {
            if (resizable) false at 0f
            true at width.toFloat()
        }
    }
    SideEffect {
        if (split.anchors != anchors) split.updateAnchors(anchors, !resizable || split.settledValue)
    }
    val preview = LocalChromeAway.current.active
    val spec = if (LocalReducedMotion.current) snap<Float>() else Motion.sheet
    val reveal = animateFloatAsState(if (preview) 0f else 1f, spec, label = "libraryPreview")
    val scope = rememberCoroutineScope()
    val expanded = !resizable || split.settledValue
    fun toggle() { scope.launch { split.animateTo(!expanded, spec) } }
    BackHandler(!expanded && !preview) { toggle() }
    fun fraction(): Float {
        val progress = when {
            !resizable -> 1f
            split.offset.isNaN() -> if (expanded) 1f else 0f
            else -> (split.offset / width).coerceIn(0f, 1f)
        }
        return progress * reveal.value
    }
    // Clip and slide the fixed-width contents as a unit. Unplaced children cannot keep
    // keyboard focus while hidden, and their remembered scroll position survives.
    fun Modifier.revealWidth(px: Int): Modifier = clipToBounds().layout { measurable, constraints ->
        val child = measurable.measure(constraints.copy(minWidth = px, maxWidth = px))
        val shown = (px * fraction()).roundToInt()
        layout(shown, child.height) { if (shown > 0) child.placeRelative(shown - px, 0) }
    }
    val drag = Modifier.anchoredDraggable(
        split, Orientation.Horizontal,
        flingBehavior = AnchoredDraggableDefaults.flingBehavior(split, animationSpec = spec),
    ).testTag("library.divider")
    Row(Modifier.fillMaxSize()) {
        val hidden = enabled && (preview || !expanded)
        Box(
            if (!enabled) Modifier.fillMaxSize() else Modifier.revealWidth(width)
                .then(if (hidden) Modifier.clearAndSetSemantics {}
                    .focusProperties { onEnter = { cancelFocusChange() } }.focusGroup() else Modifier),
        ) { list() }
        if (enabled) {
            // Reserve the whole hit target between panes so it never steals row or overflow taps.
            val colors = MaterialTheme.colorScheme
            val dividerWidth = with(LocalDensity.current) { (if (resizable) 48.dp else 1.dp).roundToPx() }
            Box(
                Modifier.fillMaxHeight().revealWidth(dividerWidth),
                contentAlignment = Alignment.Center,
            ) {
                Box(Modifier.width(1.dp).fillMaxHeight().background(colors.outlineVariant))
                if (resizable && expanded && !preview) {
                    val label = stringResource(R.string.library_hide_list)
                    Box(
                        Modifier.size(48.dp, 96.dp).then(drag)
                            .clickable(role = Role.Button, onClick = ::toggle)
                            .semantics { contentDescription = label },
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(Modifier.size(12.dp, 72.dp).background(colors.surfaceContainerHighest, CircleShape), contentAlignment = Alignment.Center) {
                            Box(Modifier.size(4.dp, 48.dp).background(colors.onSurfaceVariant, CircleShape))
                        }
                    }
                }
            }
            val restore: (@Composable () -> Unit)? = if (expanded || preview) null else ({
                app.hocket.ui.screens.detail.DetailBarButton(
                    app.hocket.ui.icons.HocketIcons.Filled.Menu,
                    stringResource(R.string.library_show_list),
                    onClick = ::toggle,
                    modifier = Modifier.systemGestureExclusion().then(drag),
                )
            })
            Box(Modifier.weight(1f).fillMaxHeight().clipToBounds()) {
                CompositionLocalProvider(LocalLibraryListButton provides restore) { detail() }
            }
        }
    }
}
