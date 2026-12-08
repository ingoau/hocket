package app.hocket.ui.components

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.lazy.LazyListLayoutInfo
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.hocket.core.api.TrackRef
import app.hocket.core.client.CoreClient
import app.hocket.core.client.Selection
import app.hocket.core.client.SelectionKind
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlin.math.abs

/**
 * Coordinates a list's press-and-hold drag-selection gesture with child rows and interactive
 * sub-controls (overflow buttons, drag handles).
 *
 * When present in [LocalDragSelectHost], rows skip their own pointer `onLongClick` timer (keeping
 * accessibility `onLongClick` semantics) so a single press-and-hold starts the list's drag-select
 * instead of racing a duplicate toggle. Controls marked with [Modifier.dragSelectIgnored] tell the
 * host to ignore gestures that start on them.
 */
internal class DragSelectHost {
    private var ignoredPointer: PointerId? = null

    /** True while a drag-selection gesture is actively held on this host's list. */
    var active: Boolean by mutableStateOf(false)
        internal set

    internal fun clearIgnored() {
        ignoredPointer = null
    }

    internal fun ignore(pointerId: PointerId) {
        ignoredPointer = pointerId
    }

    internal fun isIgnored(pointerId: PointerId): Boolean = ignoredPointer == pointerId
}

internal val LocalDragSelectHost = compositionLocalOf<DragSelectHost?> { null }

/**
 * Marks a child control inside a drag-selectable row (such as a reorder handle or overflow button)
 * so holding on it never triggers drag-selection on the enclosing list.
 */
internal fun Modifier.dragSelectIgnored(): Modifier = composed {
    val host = LocalDragSelectHost.current ?: return@composed this
    pointerInput(host) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            host.ignore(down.id)
        }
    }
}

/**
 * Provides a [DragSelectHost] for a list and its rows. When [enabled] is false, provides `null`
 * so child rows fall back to their normal long-press behaviour.
 */
@Composable
internal fun ProvideDragSelectHost(
    host: DragSelectHost = remember { DragSelectHost() },
    enabled: Boolean = true,
    content: @Composable (DragSelectHost) -> Unit,
) {
    CompositionLocalProvider(LocalDragSelectHost provides (if (enabled) host else null)) { content(host) }
}

/**
 * Callbacks for [Modifier.lazyListDragSelect]. Indices are raw [LazyColumn] item indices.
 */
internal interface DragSelectCallbacks {
    /** Whether the list item at [lazyIndex] can be targeted during drag-selection. */
    fun isSelectable(lazyIndex: Int): Boolean

    /** Called when a long-press finishes on [anchorIndex]. Return false to decline the gesture. */
    fun onStart(anchorIndex: Int): Boolean

    /** Called whenever the active drag's current target moves to [currentIndex]. */
    fun onRangeChange(anchorIndex: Int, currentIndex: Int)

    /** Whether edge auto-scroll should continue in [direction] (> 0 forward/down, < 0 backward/up). */
    fun canAutoScroll(direction: Int): Boolean = true

    /** Called when the pointer is released or cancelled after [onStart] returned true. */
    fun onEnd(cancelled: Boolean) {}
}

/** Default vertical hotzone depth from each viewport edge for drag-select auto-scrolling. */
internal val DragSelectHotZone: Dp = 76.dp

/** Default peak auto-scroll speed when holding a finger at the very edge of the list. */
internal val DragSelectMaxScrollSpeed: Dp = 1100.dp

/** Movement past the anchor point required to arm edge auto-scroll when starting inside a hotzone. */
private val AutoScrollArmSlop: Dp = 12.dp

/**
 * Maps a pointer's Y coordinate (in the [LazyColumn]'s own coordinates) to a selectable item's
 * lazy index.
 *
 * When [clampToVisible] is false (initial press), only an item whose drawn bounds directly contain
 * [pointerY] matches. When true (active drag), [pointerY] is clamped to `[topClampY, bottomClampY]`
 * and non-selectable gaps or headers snap to the nearest selectable visible item.
 */
internal fun itemIndexAtY(
    layoutInfo: LazyListLayoutInfo,
    pointerY: Float,
    isSelectable: (Int) -> Boolean,
    clampToVisible: Boolean,
    topClampY: Float = 0f,
    bottomClampY: Float = layoutInfo.viewportSize.height.toFloat(),
): Int? {
    val visible = layoutInfo.visibleItemsInfo
    if (visible.isEmpty()) return null
    val effectiveY = if (clampToVisible) {
        val hi = bottomClampY.coerceAtLeast(topClampY)
        pointerY.coerceIn(topClampY, hi)
    } else {
        pointerY
    }
    val contentY = effectiveY + layoutInfo.viewportStartOffset
    val direct = visible.firstOrNull { contentY >= it.offset && contentY < it.offset + it.size }
    if (!clampToVisible) {
        return direct?.index?.takeIf(isSelectable)
    }
    if (direct != null && isSelectable(direct.index)) return direct.index
    val selectable = visible.filter { isSelectable(it.index) }
    if (selectable.isEmpty()) return null
    if (contentY < selectable.first().offset) return selectable.first().index
    val last = selectable.last()
    if (contentY >= last.offset + last.size) return last.index
    return selectable.minByOrNull { abs((it.offset + it.size / 2f) - contentY) }?.index
}

/** Top hotzone boundary (pointer Y above this scrolls backward). */
internal fun topAutoScrollEdge(viewportHeight: Float, topEdgeInsetPx: Float, hotZonePx: Float): Float =
    (topEdgeInsetPx + hotZonePx).coerceAtMost(viewportHeight * 0.4f)

/** Bottom hotzone boundary (pointer Y below this scrolls forward). */
internal fun bottomAutoScrollEdge(viewportHeight: Float, bottomEdgeInsetPx: Float, hotZonePx: Float): Float =
    (viewportHeight - bottomEdgeInsetPx - hotZonePx).coerceAtLeast(viewportHeight * 0.6f)

/**
 * Signed auto-scroll speed (px/s, positive = scroll down / forward) for [pointerY] within a
 * viewport of height [viewportHeight]. Uses a gentle ease-in ramp across [hotZonePx] and clamps
 * at [maxSpeedPxPerSec] past the edge.
 */
internal fun autoScrollVelocityPxPerSec(
    pointerY: Float,
    viewportHeight: Float,
    topEdgeInsetPx: Float,
    bottomEdgeInsetPx: Float,
    hotZonePx: Float,
    maxSpeedPxPerSec: Float,
): Float {
    if (viewportHeight <= 0f || hotZonePx <= 0f || maxSpeedPxPerSec <= 0f) return 0f
    val topEnd = topAutoScrollEdge(viewportHeight, topEdgeInsetPx, hotZonePx)
    if (pointerY < topEnd) {
        val fraction = ((topEnd - pointerY) / hotZonePx).coerceIn(0f, 1f)
        val eased = 0.15f * fraction + 0.85f * fraction * fraction
        return -maxSpeedPxPerSec * eased
    }
    val bottomStart = bottomAutoScrollEdge(viewportHeight, bottomEdgeInsetPx, hotZonePx)
    if (pointerY > bottomStart) {
        val fraction = ((pointerY - bottomStart) / hotZonePx).coerceIn(0f, 1f)
        val eased = 0.15f * fraction + 0.85f * fraction * fraction
        return maxSpeedPxPerSec * eased
    }
    return 0f
}

/**
 * Adds press-and-hold drag-to-select with smooth edge auto-scrolling to a [LazyColumn].
 *
 * Normal taps, flings, horizontal swipes, and reorder handles pass through untouched. Once the
 * finger stays still for the system long-press timeout on a selectable row, this modifier claims
 * the gesture on [PointerEventPass.Initial], notifies [callbacks], and continuously auto-scrolls
 * when the finger moves into the top or bottom edge hotzones.
 *
 * [topEdgeInset] and [bottomEdgeInset] account for bars or drawers overlaying the top/bottom of
 * the list (such as the app bar and [SelectionDrawer]), so auto-scroll engages as the finger
 * approaches the visible edge of the list and selection targets stay aligned with visible rows.
 */
@Composable
internal fun Modifier.lazyListDragSelect(
    listState: LazyListState,
    host: DragSelectHost,
    callbacks: DragSelectCallbacks,
    enabled: Boolean = true,
    topEdgeInset: Dp = 0.dp,
    bottomEdgeInset: Dp = 0.dp,
    bottomHitInset: Dp = bottomEdgeInset,
    hotZone: Dp = DragSelectHotZone,
    maxScrollSpeed: Dp = DragSelectMaxScrollSpeed,
): Modifier {
    if (!enabled) return this
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    val currentCallbacks by rememberUpdatedState(callbacks)
    val topInsetPx by rememberUpdatedState(with(density) { topEdgeInset.toPx() })
    val bottomInsetPx by rememberUpdatedState(with(density) { bottomEdgeInset.toPx() })
    val bottomHitInsetPx by rememberUpdatedState(with(density) { bottomHitInset.toPx() })
    val hotZonePx by rememberUpdatedState(with(density) { hotZone.toPx() })
    val maxSpeedPx by rememberUpdatedState(with(density) { maxScrollSpeed.toPx() })
    val armSlopPx = with(density) { AutoScrollArmSlop.toPx() }

    return this.pointerInput(listState, host) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            host.clearIgnored()
            // Wait for the same down event's Final pass so dragSelectIgnored() children run first.
            val downFinal = awaitPointerEvent(PointerEventPass.Final)
            if (host.isIgnored(down.id)) return@awaitEachGesture
            if (downFinal.changes.any { it.id == down.id && !it.pressed }) return@awaitEachGesture

            val initialHit = itemIndexAtY(
                layoutInfo = listState.layoutInfo,
                pointerY = down.position.y,
                isSelectable = { currentCallbacks.isSelectable(it) },
                clampToVisible = false,
            ) ?: return@awaitEachGesture

            val slop = viewConfiguration.touchSlop
            val startPos = down.position
            var latestPos = startPos
            var cancelled = false
            val waitResult = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                while (true) {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val change = event.changes.firstOrNull { it.id == down.id }
                    if (change == null || !change.pressed || event.changes.count { it.pressed } > 1) {
                        cancelled = true
                        break
                    }
                    latestPos = change.position
                    if ((latestPos - startPos).getDistance() > slop) {
                        cancelled = true
                        break
                    }
                    val finalEvent = awaitPointerEvent(PointerEventPass.Final)
                    val finalChange = finalEvent.changes.firstOrNull { it.id == down.id }
                    if (finalChange == null || !finalChange.pressed || finalChange.isConsumed) {
                        cancelled = true
                        break
                    }
                }
            }
            if (cancelled || waitResult != null || host.isIgnored(down.id)) return@awaitEachGesture

            val anchorIndex = itemIndexAtY(
                layoutInfo = listState.layoutInfo,
                pointerY = latestPos.y,
                isSelectable = { currentCallbacks.isSelectable(it) },
                clampToVisible = false,
            ) ?: initialHit
            if (!currentCallbacks.isSelectable(anchorIndex)) return@awaitEachGesture

            if (!currentCallbacks.onStart(anchorIndex)) return@awaitEachGesture
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            host.active = true

            var currentY = latestPos.y
            var lastIndex = anchorIndex
            var draggedPastAnchor = false
            val initialVh = listState.layoutInfo.viewportSize.height.toFloat()
            var armedDown = latestPos.y <= bottomAutoScrollEdge(initialVh, bottomInsetPx, hotZonePx)
            var armedUp = latestPos.y >= topAutoScrollEdge(initialVh, topInsetPx, hotZonePx)

            fun updateTarget(y: Float) {
                val info = listState.layoutInfo
                val vh = info.viewportSize.height.toFloat()
                val idx = itemIndexAtY(
                    layoutInfo = info,
                    pointerY = y,
                    isSelectable = { currentCallbacks.isSelectable(it) },
                    clampToVisible = true,
                    topClampY = topInsetPx.coerceAtMost(vh),
                    bottomClampY = (vh - bottomHitInsetPx).coerceAtLeast(0f),
                )
                if (idx != null && idx != lastIndex) {
                    lastIndex = idx
                    draggedPastAnchor = true
                    currentCallbacks.onRangeChange(anchorIndex, idx)
                }
            }

            val scrollJob = scope.launch {
                var prevNanos = 0L
                while (isActive) {
                    val frameNanos = withFrameNanos { it }
                    val dt = if (prevNanos == 0L) 0f else ((frameNanos - prevNanos) / 1_000_000_000f).coerceIn(0f, 0.05f)
                    prevNanos = frameNanos
                    if (dt <= 0f) continue
                    val info = listState.layoutInfo
                    val vh = info.viewportSize.height.toFloat()
                    if (vh <= 0f) continue
                    val rawVel = autoScrollVelocityPxPerSec(
                        pointerY = currentY,
                        viewportHeight = vh,
                        topEdgeInsetPx = topInsetPx,
                        bottomEdgeInsetPx = bottomInsetPx,
                        hotZonePx = hotZonePx,
                        maxSpeedPxPerSec = maxSpeedPx,
                    )
                    val vel = when {
                        rawVel > 0f && (!armedDown || !currentCallbacks.canAutoScroll(1)) -> 0f
                        rawVel < 0f && (!armedUp || !currentCallbacks.canAutoScroll(-1)) -> 0f
                        else -> rawVel
                    }
                    if (vel != 0f) {
                        val consumed = listState.scrollBy(vel * dt)
                        if (consumed != 0f) {
                            updateTarget(currentY)
                        }
                    }
                }
            }

            var dragCancelled = false
            try {
                while (true) {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val change = event.changes.firstOrNull { it.id == down.id }
                    // Swallow every move and release so scrolling, swipes, and clicks stay suppressed.
                    event.changes.forEach { it.consume() }
                    if (change == null) {
                        dragCancelled = true
                        break
                    }
                    currentY = change.position.y
                    if (currentY > latestPos.y + armSlopPx) armedDown = true
                    if (currentY < latestPos.y - armSlopPx) armedUp = true
                    if (!change.pressed) {
                        // A genuine finger lift arrives as Release; system cancellations (focus loss,
                        // parent intercept) arrive as Unknown/synthetic unpressed events.
                        if (event.type != PointerEventType.Release) {
                            dragCancelled = true
                        } else {
                            updateTarget(currentY)
                        }
                        break
                    }
                    updateTarget(currentY)
                }
            } catch (e: CancellationException) {
                dragCancelled = true
                throw e
            } finally {
                scrollJob.cancel()
                host.active = false
                if (!dragCancelled && draggedPastAnchor) {
                    haptics.performHapticFeedback(HapticFeedbackType.GestureEnd)
                }
                currentCallbacks.onEnd(dragCancelled)
            }
        }
    }
}

/**
 * Stateful [DragSelectCallbacks] backed by [CoreClient]'s multi-selection state.
 * Call [reapply] when asynchronously loaded pages arrive mid-drag so rows that were skeletons
 * during an earlier pointer move are immediately included.
 */
internal interface CoreSelectionDragCallbacks : DragSelectCallbacks {
    fun reapply()
}

/**
 * [CoreSelectionDragCallbacks] backed by [CoreClient]'s multi-selection state.
 *
 * Holding an unselected item selects the contiguous range `[min(anchor, current)..max(anchor, current)]`
 * over a snapshot of the pre-drag selection; holding an already-selected item deselects the range.
 * Dragging back toward the anchor restores items outside the shrinking range to their pre-drag state.
 *
 * If [indexOfId] is provided, the anchor item's index is re-resolved by id on each update so rows
 * inserted or removed above (e.g. a new queue history entry) don't shift the anchor onto another song.
 * If [isTargetable] is provided, skeleton rows in a paged list can remain valid drag targets while
 * their pages finish loading.
 */
@Composable
internal fun rememberCoreSelectionDrag(
    client: CoreClient,
    kind: SelectionKind,
    total: () -> Int,
    itemIdAt: (Int) -> String?,
    trackRefAt: ((Int) -> TrackRef?)? = null,
    isTargetable: ((Int) -> Boolean)? = null,
    indexOfId: ((String) -> Int?)? = null,
    onEnsureRange: ((IntRange) -> Unit)? = null,
): CoreSelectionDragCallbacks {
    val haptics = LocalHapticFeedback.current
    val latestTotal by rememberUpdatedState(total)
    val latestItemIdAt by rememberUpdatedState(itemIdAt)
    val latestTrackRefAt by rememberUpdatedState(trackRefAt)
    val latestTargetable by rememberUpdatedState(isTargetable)
    val latestIndexOfId by rememberUpdatedState(indexOfId)
    val latestEnsureRange by rememberUpdatedState(onEnsureRange)
    return remember(client, kind, haptics) {
        object : CoreSelectionDragCallbacks {
            private var baseSelection = Selection()
            private var targetSelected = true
            private var anchorId: String? = null
            private var activeAnchorIndex = -1
            private var activeCurrentIndex = -1
            private var lastRange = IntRange.EMPTY
            private var dragging = false

            override fun isSelectable(lazyIndex: Int): Boolean =
                latestTargetable?.invoke(lazyIndex) ?: (latestItemIdAt(lazyIndex) != null)

            override fun onStart(anchorIndex: Int): Boolean {
                val id = latestItemIdAt(anchorIndex) ?: return false
                val totalNow = latestTotal()
                val current = if (client.selectionKind.value == kind) client.selection.value else Selection(total = totalNow)
                baseSelection = current.withTotal(totalNow)
                targetSelected = !baseSelection.contains(id)
                anchorId = id
                activeAnchorIndex = anchorIndex
                activeCurrentIndex = anchorIndex
                lastRange = anchorIndex..anchorIndex
                dragging = true
                applyRange(anchorIndex, anchorIndex)
                return true
            }

            override fun onRangeChange(anchorIndex: Int, currentIndex: Int) {
                if (!dragging) return
                val resolvedAnchor = resolveAnchor(anchorIndex) ?: return
                activeAnchorIndex = resolvedAnchor
                activeCurrentIndex = currentIndex
                val range = minOf(resolvedAnchor, currentIndex)..maxOf(resolvedAnchor, currentIndex)
                if (range == lastRange) return
                lastRange = range
                applyRange(resolvedAnchor, currentIndex)
                haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
            }

            override fun reapply() {
                if (!dragging || activeCurrentIndex < 0) return
                val resolvedAnchor = resolveAnchor(activeAnchorIndex) ?: return
                activeAnchorIndex = resolvedAnchor
                applyRange(resolvedAnchor, activeCurrentIndex)
            }

            override fun onEnd(cancelled: Boolean) {
                if (dragging && activeCurrentIndex >= 0) {
                    resolveAnchor(activeAnchorIndex)?.let { applyRange(it, activeCurrentIndex) }
                }
                dragging = false
                anchorId = null
                activeAnchorIndex = -1
                activeCurrentIndex = -1
                lastRange = IntRange.EMPTY
                client.publishSelectionNow()
            }

            private fun resolveAnchor(fallbackIndex: Int): Int? {
                val id = anchorId ?: return fallbackIndex
                if (latestItemIdAt(fallbackIndex) == id) return fallbackIndex
                val lookup = latestIndexOfId ?: return fallbackIndex
                return lookup(id)
            }

            private fun applyRange(anchorIndex: Int, currentIndex: Int) {
                val lo = minOf(anchorIndex, currentIndex)
                val hi = maxOf(anchorIndex, currentIndex)
                latestEnsureRange?.invoke(lo..hi)
                val ids = ArrayList<String>(hi - lo + 1)
                val refs = if (latestTrackRefAt != null) ArrayList<TrackRef>(hi - lo + 1) else emptyList()
                val mutableRefs = refs as? ArrayList<TrackRef>
                for (i in lo..hi) {
                    val id = latestItemIdAt(i) ?: continue
                    ids += id
                    mutableRefs?.let { list -> latestTrackRefAt?.invoke(i)?.let(list::add) }
                }
                val totalNow = latestTotal()
                val next = baseSelection.withTotal(totalNow).setSelected(ids, targetSelected)
                client.setSelection(kind, next, refs, publish = false)
            }
        }
    }
}
