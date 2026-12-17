package app.hocket.ui.components

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.dismiss
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import app.hocket.R
import app.hocket.core.ArtworkSizes
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.theme.Motion
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * One selectable row inside a [HoldSwipeMenuOverlay].
 *
 * Callers can supply either simple [icon] / [trailingIcon] vectors or custom [leading] / [trailing]
 * composable slots (for example, artwork thumbnails or status badges). When [leading] is set it
 * takes precedence over [icon]; likewise [trailing] takes precedence over [trailingIcon].
 */
internal data class HoldSwipeMenuItem(
    val key: String,
    val label: String,
    val icon: ImageVector? = null,
    val active: Boolean = false,
    val subtitle: String? = null,
    val trailingIcon: ImageVector? = null,
    val leading: (@Composable () -> Unit)? = null,
    val trailing: (@Composable () -> Unit)? = null,
    val contentDescription: String = label,
    val stateDescription: String? = null,
    val testTag: String? = null,
    val enabled: Boolean = true,
    val keepOpen: Boolean = false,
    val onSelect: () -> Unit,
)

/** Presentation spec for an open menu in [HoldSwipeMenuOverlay]. */
internal data class HoldSwipeMenuSpec(
    val items: List<HoldSwipeMenuItem>,
    val containerColor: Color,
    val contentColor: Color,
    val paneTitle: String,
    val closeOnTap: Boolean = true,
    val minWidth: Dp = 200.dp,
    val maxWidth: Dp = 260.dp,
    val testTag: String? = null,
)

private enum class OpenTrigger { LongPress, SwipeUp }

/**
 * Compact artwork thumbnail for a [HoldSwipeMenuItem.leading] slot, falling back to a tinted icon
 * tile when [coverArt] is absent.
 */
@Composable
internal fun HoldSwipeMenuArt(
    coverArt: String?,
    fallbackIcon: ImageVector,
    circle: Boolean = false,
) {
    val shape = if (circle) CircleShape else RoundedCornerShape(7.dp)
    if (!coverArt.isNullOrEmpty()) {
        Artwork(
            coverArt = coverArt,
            size = ArtworkSizes.THUMB,
            contentDescription = null,
            modifier = Modifier.size(LEADING_ART_SIZE),
            shape = shape,
        )
    } else {
        val tint = LocalContentColor.current
        Box(
            modifier = Modifier
                .size(LEADING_ART_SIZE)
                .clip(shape)
                .background(tint.copy(alpha = 0.12f)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = fallbackIcon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(17.dp),
            )
        }
    }
}

/**
 * Shared coordinator for hold-or-swipe-up floating menus anchored to player controls and bottom
 * navigation items.
 *
 * A control can open its menu in two ways:
 * - **Swipe up** directly from the button: the menu pops up immediately, tracks the finger across
 *   items with a gliding pill highlight and tick haptics, and activates the highlighted item on
 *   release (or dismisses if released outside the menu).
 * - **Press and hold** (when `allowLongPress` is enabled on [holdSwipeMenuAnchor]): the menu pops
 *   up after the long-press timeout. Releasing on the button leaves it open for ordinary taps;
 *   sliding up into an item and releasing activates it and closes the menu, just like a swipe-up.
 */
@Stable
internal class HoldSwipeMenuState {
    /** Identifier of the currently open menu, or null when closed. */
    var activeId by mutableStateOf<Any?>(null)
        private set

    /** True while the opening finger is still down and steering selection. */
    var dragging by mutableStateOf(false)
        private set

    /** Index of the item currently highlighted by the dragging finger, or null. */
    var hoveredIndex by mutableStateOf<Int?>(null)
        private set

    internal var overlayCoordinates: LayoutCoordinates? = null
    private val anchors = HashMap<Any, LayoutCoordinates>()
    private val itemBounds = HashMap<Int, Rect>()
    private var menuRect: Rect = Rect.Zero
    private var activeAnchorRect: Rect = Rect.Zero
    private var latestItems: List<HoldSwipeMenuItem> = emptyList()
    private var lastPointerInOverlay: Offset? = null
    private var horizontalSlopPx: Float = 0f
    private var topOverhangPx: Float = 0f

    val isOpen: Boolean get() = activeId != null

    fun isOpen(id: Any): Boolean = activeId == id

    fun registerAnchor(id: Any, coordinates: LayoutCoordinates) {
        anchors[id] = coordinates
    }

    fun anchorBounds(id: Any): Rect {
        val overlay = overlayCoordinates ?: return Rect.Zero
        val anchor = anchors[id] ?: return Rect.Zero
        if (!overlay.isAttached || !anchor.isAttached) return Rect.Zero
        return overlay.localBoundingBoxOf(anchor, clipBounds = false)
    }

    internal fun setHitSlop(horizontalPx: Float, topOverhangPx: Float) {
        this.horizontalSlopPx = horizontalPx
        this.topOverhangPx = topOverhangPx
    }

    internal fun syncItems(items: List<HoldSwipeMenuItem>) {
        latestItems = items
        itemBounds.keys.retainAll(items.indices)
    }

    internal fun updateMenuRect(rect: Rect, anchorRect: Rect) {
        menuRect = rect
        activeAnchorRect = anchorRect
        if (dragging) recheckPointer()
    }

    internal fun updateItemBounds(index: Int, rect: Rect) {
        itemBounds[index] = rect
        if (dragging) recheckPointer()
    }

    internal fun clearItemBounds() {
        itemBounds.clear()
        menuRect = Rect.Zero
        activeAnchorRect = Rect.Zero
    }

    fun openFromGesture(id: Any) {
        itemBounds.clear()
        menuRect = Rect.Zero
        hoveredIndex = null
        lastPointerInOverlay = null
        dragging = true
        activeId = id
    }

    /** Opens the menu directly into tap mode (e.g. from TalkBack's long-click action). */
    fun openForTap(id: Any) {
        itemBounds.clear()
        menuRect = Rect.Zero
        hoveredIndex = null
        lastPointerInOverlay = null
        dragging = false
        activeId = id
    }

    /** Keeps an open menu on screen after a press-and-hold release with no drag selection. */
    fun settleOpen() {
        dragging = false
        hoveredIndex = null
        lastPointerInOverlay = null
    }

    fun close() {
        activeId = null
        dragging = false
        hoveredIndex = null
        lastPointerInOverlay = null
    }

    internal fun itemAt(index: Int): HoldSwipeMenuItem? = latestItems.getOrNull(index)

    internal fun updatePointer(anchorId: Any, localPosition: Offset): Int? {
        val overlay = overlayCoordinates ?: return null
        val anchor = anchors[anchorId] ?: return null
        if (!overlay.isAttached || !anchor.isAttached) return null
        val pos = overlay.localPositionOf(anchor, localPosition)
        lastPointerInOverlay = pos
        return hitTest(pos).also { hoveredIndex = it }
    }

    private fun recheckPointer() {
        val pos = lastPointerInOverlay ?: return
        hoveredIndex = hitTest(pos)
    }

    private fun hitTest(pos: Offset): Int? {
        if (itemBounds.isEmpty() || menuRect == Rect.Zero) return null
        // Never highlight a row while the finger is still inside the anchor button itself (guards
        // short landscape screens where the menu may overlap the button).
        if (activeAnchorRect != Rect.Zero && activeAnchorRect.contains(pos)) return null
        if (pos.x < menuRect.left - horizontalSlopPx || pos.x > menuRect.right + horizontalSlopPx) return null
        if (pos.y > menuRect.bottom || pos.y < menuRect.top - topOverhangPx) return null
        // Exact row match first.
        for ((index, rect) in itemBounds) {
            if (pos.y >= rect.top && pos.y <= rect.bottom) return index.takeIf { itemAt(it)?.enabled == true }
        }
        // Within the menu's padded frame (or small top overhang): snap to the closest row so
        // there are no dead bands between the outer padding and the rows.
        return itemBounds.minByOrNull { (_, rect) -> abs(pos.y - rect.center.y) }?.key
            ?.takeIf { itemAt(it)?.enabled == true }
    }
}

@Composable
internal fun rememberHoldSwipeMenuState(): HoldSwipeMenuState = remember { HoldSwipeMenuState() }

/**
 * Attaches the hold-or-swipe-up menu gesture to an anchor control and records its bounds for menu
 * placement. Runs on [PointerEventPass.Initial] so upward drags (and holds when [allowLongPress]
 * is true) claim the stream before the button's own `clickable` and before parent `verticalScroll`
 * / `anchoredDraggable` sheets, while ordinary taps, downward drags (sheet collapse) and horizontal
 * drags pass through untouched.
 *
 * When [allowLongPress] is false (used on buttons whose tap already opens a menu/sheet), holding
 * past `longPressTimeoutMillis` hands control back without consuming any event so the control's
 * own long-press handler (e.g. pulling playback back to this phone) still runs untouched.
 */
@Composable
internal fun Modifier.holdSwipeMenuAnchor(
    state: HoldSwipeMenuState,
    id: Any,
    enabled: Boolean = true,
    allowLongPress: Boolean = true,
): Modifier {
    val haptics = LocalHapticFeedback.current
    val latestEnabled by rememberUpdatedState(enabled)
    val latestAllowLongPress by rememberUpdatedState(allowLongPress)
    return this
        .onGloballyPositioned { state.registerAnchor(id, it) }
        .pointerInput(state, id) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                if (!latestEnabled || state.isOpen) return@awaitEachGesture

                val touchSlop = viewConfiguration.touchSlop
                // Slightly under touchSlop so upward drags claim the gesture before an ancestor's
                // drag detector (sheet overscroll / scroll) hits its own slop.
                val swipeUpSlop = touchSlop * 0.85f
                val downPos = down.position
                var trigger: OpenTrigger? = null
                var triggerPos = downPos

                val completedBeforeTimeout = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val change = event.changes.firstOrNull { it.id == down.id } ?: return@withTimeoutOrNull Unit
                        if (!change.pressed || change.isConsumed) return@withTimeoutOrNull Unit
                        val delta = change.position - downPos
                        val distance = delta.getDistance()
                        if (distance > swipeUpSlop && -delta.y > abs(delta.x)) {
                            trigger = OpenTrigger.SwipeUp
                            triggerPos = change.position
                            change.consume()
                            return@withTimeoutOrNull Unit
                        }
                        if (distance > touchSlop) {
                            // Downward or horizontal drag: let the parent handle it.
                            return@withTimeoutOrNull Unit
                        }
                    }
                }
                if (completedBeforeTimeout == null && latestAllowLongPress) {
                    trigger = OpenTrigger.LongPress
                }
                val openTrigger = trigger ?: return@awaitEachGesture

                haptics.performHapticFeedback(
                    if (openTrigger == OpenTrigger.LongPress) HapticFeedbackType.LongPress
                    else HapticFeedbackType.GestureThresholdActivate,
                )
                state.openFromGesture(id)
                var finished = false
                try {
                    var movedIntoMenu = false
                    if (openTrigger == OpenTrigger.SwipeUp) {
                        if (state.updatePointer(id, triggerPos) != null) movedIntoMenu = true
                    }

                    // Consume the rest of the gesture so the anchor button's click never fires.
                    var liftedCleanly = false
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val change = event.changes.firstOrNull { it.id == down.id }
                        // A genuine finger lift is unconsumed on Initial; a synthetic/cancelled
                        // release arrives already consumed (or missing).
                        val cleanUp = change != null && change.changedToUp()
                        event.changes.forEach { it.consume() }
                        if (change == null || !change.pressed) {
                            liftedCleanly = cleanUp
                            break
                        }
                        val prevHover = state.hoveredIndex
                        val newHover = state.updatePointer(id, change.position)
                        if (newHover != null) movedIntoMenu = true
                        if (newHover != prevHover && newHover != null) {
                            haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                        }
                    }

                    finished = true
                    if (!liftedCleanly) {
                        state.close()
                    } else {
                        val selected = state.hoveredIndex
                        if (selected != null) {
                            val item = state.itemAt(selected)
                            if (item?.keepOpen == true) state.settleOpen() else state.close()
                            if (item?.enabled == true) {
                                haptics.performHapticFeedback(HapticFeedbackType.Confirm)
                                item.onSelect()
                            }
                        } else if (openTrigger == OpenTrigger.LongPress && !movedIntoMenu) {
                            state.settleOpen()
                        } else {
                            state.close()
                        }
                    }
                } finally {
                    // If the pointer coroutine is cancelled mid-drag (ACTION_CANCEL, composition
                    // removal, or window focus loss), never leave the menu stuck in dragging state.
                    if (!finished && state.dragging && state.isOpen(id)) {
                        state.close()
                    }
                }
            }
        }
}

/**
 * Overlay hosting whichever hold-or-swipe-up menu is active. Placed at the top of the enclosing
 * container (`FullPlayer` or `MainShell`) so menus never clip against transport or nav rows, stay
 * in the same pointer tree as the opening gesture, and dismiss cleanly on outside tap or Back.
 */
@Composable
internal fun HoldSwipeMenuOverlay(
    state: HoldSwipeMenuState,
    modifier: Modifier = Modifier,
    edgePadding: Dp = 16.dp,
    scrimTestTag: String = "player.quickMenu.scrim",
    specFor: @Composable (Any) -> HoldSwipeMenuSpec?,
) {
    val density = LocalDensity.current
    val reduced = LocalReducedMotion.current
    val haptics = LocalHapticFeedback.current
    val horizontalSlopPx = with(density) { HORIZONTAL_HIT_SLOP.toPx() }
    val topOverhangPx = with(density) { TOP_HIT_OVERHANG.toPx() }
    SideEffect { state.setHitSlop(horizontalSlopPx, topOverhangPx) }

    // Keep the last shown menu composed while its exit animation finishes.
    var renderedId by remember { mutableStateOf<Any?>(null) }
    var lastSpec by remember { mutableStateOf<HoldSwipeMenuSpec?>(null) }
    var lastAnchor by remember { mutableStateOf(Rect.Zero) }
    val activeId = state.activeId
    if (activeId != null) {
        renderedId = activeId
        val bounds = state.anchorBounds(activeId)
        if (bounds != Rect.Zero) lastAnchor = bounds
    }
    val liveSpec = activeId?.let { specFor(it) }
    if (liveSpec != null) {
        lastSpec = liveSpec
        SideEffect { state.syncItems(liveSpec.items) }
    } else if (activeId != null) {
        // Items disappeared while open (e.g. saved queues cleared): close.
        LaunchedEffect(activeId) { state.close() }
    }

    val reveal = remember { Animatable(0f) }
    LaunchedEffect(activeId, reduced) {
        val target = if (activeId != null) 1f else 0f
        if (reduced) {
            reveal.snapTo(target)
        } else {
            reveal.animateTo(target, if (activeId != null) Motion.morph else Motion.quick)
        }
        if (state.activeId == null) {
            renderedId = null
            lastSpec = null
            state.clearItemBounds()
        }
    }

    BackHandler(enabled = activeId != null) { state.close() }

    val closeLabel = stringResource(R.string.player_dismiss_menu)

    Box(
        modifier
            .fillMaxSize()
            .onGloballyPositioned { state.overlayCoordinates = it },
    ) {
        // Outside-tap scrim: active only once settled in tap mode so it never interferes with an
        // in-progress drag from the anchor button. Swallows all pointer events (including drags so
        // sheet collapse / swipe-up gestures never trigger underneath) and dismisses on release.
        // Hidden from TalkBack so screen-reader focus lands directly on the menu card, which
        // exposes a Dismiss action instead.
        if (activeId != null && !state.dragging) {
            Box(
                Modifier
                    .fillMaxSize()
                    .testTag(scrimTestTag)
                    .clearAndSetSemantics { }
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            down.consume()
                            do {
                                val event = awaitPointerEvent()
                                event.changes.forEach { it.consume() }
                            } while (event.changes.any { it.pressed })
                            state.close()
                        }
                    },
            )
        }

        val showId = renderedId
        val spec = liveSpec ?: lastSpec
        if (showId != null && spec != null && (activeId != null || reveal.value > 0.01f)) {
            val fallbackAnchor = state.anchorBounds(showId).takeIf { it != Rect.Zero } ?: lastAnchor
            if (fallbackAnchor != Rect.Zero) {
                key(showId) {
                    HoldSwipeMenuCard(
                        state = state,
                        menuId = showId,
                        spec = spec,
                        fallbackAnchor = fallbackAnchor,
                        closeLabel = closeLabel,
                        reveal = { reveal.value },
                        isOpen = activeId != null,
                        edgePadding = edgePadding,
                        onDismiss = { state.close() },
                        onTapItem = { item ->
                            haptics.performHapticFeedback(HapticFeedbackType.Confirm)
                            item.onSelect()
                            if (spec.closeOnTap && !item.keepOpen) state.close()
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun HoldSwipeMenuCard(
    state: HoldSwipeMenuState,
    menuId: Any,
    spec: HoldSwipeMenuSpec,
    fallbackAnchor: Rect,
    closeLabel: String,
    reveal: () -> Float,
    isOpen: Boolean,
    edgePadding: Dp,
    onDismiss: () -> Unit,
    onTapItem: (HoldSwipeMenuItem) -> Unit,
) {
    val density = LocalDensity.current
    val reduced = LocalReducedMotion.current
    val edgePx = with(density) { edgePadding.toPx().roundToInt() }
    val gapPx = with(density) { MENU_GAP.toPx().roundToInt() }
    val topMarginPx = with(density) { MENU_TOP_MARGIN.toPx().roundToInt() }
    val minWidthPx = with(density) { spec.minWidth.toPx().roundToInt() }
    val maxWidthPx = with(density) { spec.maxWidth.toPx().roundToInt() }
    val innerPadPx = with(density) { MENU_INNER_PADDING.toPx() }
    val risePx = with(density) { MENU_RISE.toPx() }

    var menuLeft by remember { mutableFloatStateOf(0f) }
    var menuTop by remember { mutableFloatStateOf(0f) }
    var menuWidth by remember { mutableFloatStateOf(0f) }
    var pivotX by remember { mutableFloatStateOf(0.5f) }
    var placedBelow by remember { mutableStateOf(false) }

    val rowTops = remember { mutableStateMapOf<Int, Float>() }
    val rowHeights = remember { mutableStateMapOf<Int, Float>() }

    // Smooth gliding pill behind whichever item the dragging finger hovers over.
    val hovered = state.hoveredIndex
    val pillTop = remember { Animatable(0f) }
    val pillHeight = remember { Animatable(0f) }
    val pillAlpha = remember { Animatable(0f) }
    var hadHover by remember { mutableStateOf(false) }
    LaunchedEffect(hovered, rowTops[hovered], rowHeights[hovered], reduced) {
        val targetTop = hovered?.let { rowTops[it] }
        val targetHeight = hovered?.let { rowHeights[it] }
        if (targetTop != null && targetHeight != null) {
            if (!hadHover || reduced) {
                pillTop.snapTo(targetTop)
                pillHeight.snapTo(targetHeight)
                if (reduced) pillAlpha.snapTo(1f) else pillAlpha.animateTo(1f, Motion.quick)
            } else {
                launch { pillTop.animateTo(targetTop, Motion.quick) }
                launch { pillHeight.animateTo(targetHeight, Motion.quick) }
                launch { pillAlpha.animateTo(1f, Motion.quick) }
            }
            hadHover = true
        } else {
            hadHover = false
            if (reduced) pillAlpha.snapTo(0f) else pillAlpha.animateTo(0f, Motion.quick)
        }
    }

    val hasCustomLeading = remember(spec.items) { spec.items.any { it.leading != null } }

    Layout(
        content = {
            // Always solid: a translucent container (the light player's tonal chips are 12% dark)
            // would let the controls under the menu, and its own shadow, show through it.
            val container = spec.containerColor.let { if (it.alpha < 1f) it.compositeOver(MaterialTheme.colorScheme.surface).copy(alpha = 1f) else it }
            Surface(
                color = container,
                contentColor = spec.contentColor,
                shape = RoundedCornerShape(MENU_CORNER),
                shadowElevation = MENU_ELEVATION,
                modifier = Modifier
                    .then(if (spec.testTag != null) Modifier.testTag(spec.testTag) else Modifier)
                    .then(
                        if (!isOpen) Modifier.clearAndSetSemantics { }
                        else Modifier.semantics {
                            paneTitle = spec.paneTitle
                            isTraversalGroup = true
                            dismiss(closeLabel) { onDismiss(); true }
                        },
                    )
                    .graphicsLayer {
                        val p = reveal().coerceIn(0f, 1.15f)
                        transformOrigin = TransformOrigin(pivotX, if (placedBelow) 0f else 1f)
                        scaleX = lerp(0.84f, 1f, p)
                        scaleY = lerp(0.72f, 1f, p)
                        val startShift = if (placedBelow) -risePx else risePx
                        translationY = lerp(startShift, 0f, p.coerceIn(0f, 1f))
                        alpha = (p * 1.4f).coerceIn(0f, 1f)
                    },
            ) {
                Box(Modifier.padding(MENU_INNER_PADDING)) {
                    // Gliding hover pill behind the rows.
                    if (pillAlpha.value > 0.01f && pillHeight.value > 0f) {
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .height(with(density) { pillHeight.value.toDp() })
                                .graphicsLayer {
                                    translationY = pillTop.value
                                    alpha = pillAlpha.value
                                }
                                .background(spec.contentColor.copy(alpha = 0.14f), RoundedCornerShape(ITEM_CORNER)),
                        )
                    }
                    Column(Modifier.fillMaxWidth()) {
                        spec.items.forEachIndexed { index, item ->
                            val rowHovered = hovered == index
                            val itemAlpha = when {
                                !item.enabled -> 0.38f
                                item.active || rowHovered || spec.closeOnTap -> 1f
                                else -> 0.82f
                            }
                            val rowColor = spec.contentColor.copy(alpha = itemAlpha)
                            val interactionSource = remember(item.key) { MutableInteractionSource() }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = ITEM_MIN_HEIGHT)
                                    .onPlaced { coords ->
                                        val top = coords.positionInParent().y
                                        val height = coords.size.height.toFloat()
                                        rowTops[index] = top
                                        rowHeights[index] = height
                                        if (menuWidth > 0f) {
                                            state.updateItemBounds(
                                                index,
                                                Rect(
                                                    left = menuLeft,
                                                    top = menuTop + innerPadPx + top,
                                                    right = menuLeft + menuWidth,
                                                    bottom = menuTop + innerPadPx + top + height,
                                                ),
                                            )
                                        }
                                    }
                                    .clip(RoundedCornerShape(ITEM_CORNER))
                                    .clickable(
                                        enabled = item.enabled && isOpen && !state.dragging,
                                        interactionSource = interactionSource,
                                        indication = ripple(color = spec.contentColor),
                                        role = Role.Button,
                                        onClick = { onTapItem(item) },
                                    )
                                    .then(if (item.testTag != null) Modifier.testTag(item.testTag) else Modifier)
                                    .semantics(mergeDescendants = true) {
                                        contentDescription = item.contentDescription
                                        if (item.stateDescription != null) stateDescription = item.stateDescription
                                    }
                                    .padding(horizontal = 14.dp, vertical = 10.dp),
                            ) {
                                if (hasCustomLeading) {
                                    Box(
                                        modifier = Modifier.size(LEADING_ART_SIZE),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        CompositionLocalProvider(LocalContentColor provides rowColor) {
                                            if (item.leading != null) {
                                                item.leading.invoke()
                                            } else if (item.icon != null) {
                                                Icon(
                                                    imageVector = item.icon,
                                                    contentDescription = null,
                                                    tint = rowColor,
                                                    modifier = Modifier.size(22.dp),
                                                )
                                            }
                                        }
                                    }
                                    Spacer(Modifier.width(12.dp))
                                } else if (item.icon != null) {
                                    Icon(
                                        imageVector = item.icon,
                                        contentDescription = null,
                                        tint = rowColor,
                                        modifier = Modifier.size(22.dp),
                                    )
                                    Spacer(Modifier.width(12.dp))
                                }
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(1.dp),
                                ) {
                                    Text(
                                        text = item.label,
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = if (item.active) FontWeight.Bold else FontWeight.Medium,
                                        color = rowColor,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    if (item.subtitle != null) {
                                        Text(
                                            text = item.subtitle,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = spec.contentColor.copy(alpha = 0.78f),
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                                if (item.trailing != null) {
                                    Spacer(Modifier.width(8.dp))
                                    CompositionLocalProvider(LocalContentColor provides rowColor) {
                                        item.trailing.invoke()
                                    }
                                } else if (item.trailingIcon != null) {
                                    Spacer(Modifier.width(8.dp))
                                    Icon(
                                        imageVector = item.trailingIcon,
                                        contentDescription = null,
                                        tint = rowColor,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        },
        modifier = Modifier.fillMaxSize(),
    ) { measurables, constraints ->
        val availableWidth = (constraints.maxWidth - 2 * edgePx).coerceAtLeast(0)
        val clampedMaxWidth = maxWidthPx.coerceAtMost(availableWidth)
        val clampedMinWidth = minWidthPx.coerceAtMost(clampedMaxWidth)
        val placeable = measurables.single().measure(
            constraints.copy(
                minWidth = clampedMinWidth,
                maxWidth = clampedMaxWidth,
                minHeight = 0,
            ),
        )
        val anchor = state.anchorBounds(menuId).takeIf { it != Rect.Zero } ?: fallbackAnchor
        val maxX = (constraints.maxWidth - edgePx - placeable.width).coerceAtLeast(edgePx)
        val x = (anchor.center.x - placeable.width / 2f).roundToInt().coerceIn(edgePx, maxX)
        val maxY = (constraints.maxHeight - placeable.height).coerceAtLeast(0)
        val aboveY = (anchor.top - gapPx - placeable.height).roundToInt()
        val belowY = (anchor.bottom + gapPx).roundToInt()
        val fitsAbove = aboveY >= topMarginPx
        val fitsBelow = belowY + placeable.height <= constraints.maxHeight - edgePx
        val useBelow = !fitsAbove && fitsBelow
        val y = (if (useBelow) belowY else aboveY).coerceIn(topMarginPx.coerceAtMost(maxY), maxY)

        menuLeft = x.toFloat()
        menuTop = y.toFloat()
        menuWidth = placeable.width.toFloat()
        placedBelow = useBelow
        pivotX = ((anchor.center.x - x) / placeable.width.coerceAtLeast(1).toFloat()).coerceIn(0.15f, 0.85f)
        state.updateMenuRect(
            Rect(menuLeft, menuTop, menuLeft + menuWidth, menuTop + placeable.height.toFloat()),
            anchor,
        )
        // Keep previously placed rows synced if the menu shifted (e.g. item count changed).
        for ((index, top) in rowTops) {
            val height = rowHeights[index] ?: continue
            state.updateItemBounds(
                index,
                Rect(
                    left = menuLeft,
                    top = menuTop + innerPadPx + top,
                    right = menuLeft + menuWidth,
                    bottom = menuTop + innerPadPx + top + height,
                ),
            )
        }

        layout(constraints.maxWidth, constraints.maxHeight) {
            // Physical left-to-right coordinates matching LayoutCoordinates.localBoundingBoxOf.
            placeable.place(x, y)
        }
    }
}

private val MENU_CORNER = 24.dp
private val MENU_INNER_PADDING = 6.dp
private val ITEM_CORNER = 18.dp
private val ITEM_MIN_HEIGHT = 48.dp
private val LEADING_ART_SIZE = 28.dp
private val MENU_GAP = 10.dp
private val MENU_TOP_MARGIN = 12.dp
private val MENU_RISE = 16.dp
private val MENU_ELEVATION = 12.dp
private val HORIZONTAL_HIT_SLOP = 24.dp
private val TOP_HIT_OVERHANG = 24.dp
