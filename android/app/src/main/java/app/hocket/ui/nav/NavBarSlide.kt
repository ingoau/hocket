package app.hocket.ui.nav

import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import app.hocket.ui.components.HoldSwipeMenuState
import app.hocket.ui.components.isMenuSwipe
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.abs

internal class NavBarSlide(
    val items: List<NavItem>,
    private val currentEntryId: () -> String?,
    val currentPlace: () -> NavItem?,
) {
    val widths = IntArray(items.size)
    var target by mutableStateOf<NavItem?>(null)
    var stashArmed by mutableStateOf(false)
    var fingerX by mutableFloatStateOf(0f)
    var startWidth = 0
    var startIndex = -1
    // Pill-local geometry of the last shared highlight, including interrupted folds.
    var lastHighlight: Rect? = null

    // Both pages can be on screen during a crossing. Keep their own tab centres
    // until the gesture ends, including when the finger reverses mid-transition.
    val pageSlots = mutableStateMapOf<String, Int>()

    fun begin(width: Int, page: NavItem?) {
        startWidth = width
        startIndex = items.indexOf(page)
        pageSlots.clear()
        currentEntryId()?.let { pageSlots[it] = startIndex }
    }

    val pageTracking = Animatable(0f)
    val overswipe = Animatable(0f)

    /** Physical position in cells, with the same soft pull to each icon as the highlight. */
    fun position(width: Float): Float {
        if (width <= 0f || items.isEmpty()) return 0f
        val x = (fingerX * items.size / width - 0.5f).coerceIn(0f, items.lastIndex.toFloat())
        return x - 0.095f * kotlin.math.sin(x * 2f * kotlin.math.PI.toFloat())
    }

    fun pageOffset(entryId: String, rtl: Boolean, spacing: Float): Float {
        val weight = pageTracking.value
        val pull = overswipe.value
        if (weight == 0f && pull == 0f) return 0f
        val index = pageSlots[entryId] ?: return 0f
        if (index < 0) return 0f
        val center = if (rtl) items.lastIndex - index else index
        val delta = (center - position(startWidth.toFloat())).coerceIn(-0.65f, 0.65f)
        // The viewport moves toward the finger, so the page travels the other way.
        return delta * spacing * weight - pull
    }

    // Only the initial press uses the measured cells. Once dragging, the highlight,
    // page motion and selection all use equal slots even while the label folds.
    fun origin(x: Float): NavItem {
        var edge = 0
        for (i in widths.indices) {
            edge += widths[i]
            if (x < edge) return items[i]
        }
        return items.last()
    }

    fun hit(x: Float, width: Int, previous: Int, margin: Float): Int {
        val cell = width.toFloat() / items.size
        if (previous >= 0 && x in (previous * cell - margin)..((previous + 1) * cell + margin)) return previous
        return (x / cell).toInt().coerceIn(0, items.lastIndex)
    }
}

// The menu is anchored to a tab, but the finger remains in the pill's coordinate
// system even while the individual tabs are resizing.
private object PillAnchor

@Composable
internal fun Modifier.slideAcrossNavBar(
    slide: NavBarSlide,
    onSelect: (NavItem) -> Unit,
    menus: HoldSwipeMenuState,
    menuItems: List<NavItem>,
    onOpenStash: (() -> Unit)?,
    stashMenuEnabled: Boolean,
): Modifier {
    val select by rememberUpdatedState(onSelect)
    val available by rememberUpdatedState(menuItems)
    val openStash by rememberUpdatedState(onOpenStash)
    val canOpenStashMenu by rememberUpdatedState(stashMenuEnabled)
    val layoutDirection = LocalLayoutDirection.current
    val haptics = LocalHapticFeedback.current
    return onGloballyPositioned { menus.registerAnchor(PillAnchor, it) }.pointerInput(slide, layoutDirection, menus) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            val items = slide.items
            if (items.isEmpty() || menus.isOpen) return@awaitEachGesture
            fun logicalX(x: Float) = if (layoutDirection == LayoutDirection.Rtl) size.width - x else x
            val origin = slide.origin(logicalX(down.position.x))
            val slop = viewConfiguration.touchSlop
            // Cross the gap and pull a little way onto the chip. Returning through the
            // gap unarms it, so hovering on the threshold doesn't chatter.
            val chipEdge = (FloatingNavBarDefaults.Padding + StashGap).toPx()
            fun reachesStash(x: Float, y: Float): Boolean {
                val threshold = chipEdge + if (slide.stashArmed) -6.dp.toPx() else 12.dp.toPx()
                return openStash != null && x >= size.width + threshold && y in -slop..(size.height + slop)
            }
            val start = slide.currentPlace()
            var page = start
            var index = -1
            fun restoreStart() {
                if (start != null && page != start) {
                    slide.target = start
                    select(start)
                }
            }
            var menu: ShellQuickMenu? = null
            var held = false
            var highest = down.position.y
            var holdRemaining = viewConfiguration.longPressTimeoutMillis
            try {
                while (true) {
                    // Only the untouched initial press can trigger a long hold. As soon as
                    // we start sliding, pausing on an icon must not summon its menu.
                    val event = if (index < 0 && menu == null && origin in available && !origin.opensMenuOnTap()) {
                        withTimeoutOrNull(holdRemaining) { awaitPointerEvent(PointerEventPass.Initial) }
                    } else awaitPointerEvent(PointerEventPass.Initial)
                    if (event == null) {
                        held = true
                        menu = ShellQuickMenu.Nav(origin)
                        menus.beginDrag(menu, true, haptics, 4.dp.toPx())
                        continue
                    }
                    val change = event.changes.singleOrNull() ?: break
                    if (change.id != down.id || change.isConsumed) break
                    val active = menu
                    if (active != null && (!menus.dragging || !menus.isOpen(active))) break
                    if (!change.pressed) {
                        if ((active != null || index >= 0) && change.changedToUp()) {
                            change.consume()
                            // Page menus belong to the preview. Drawers and Stash
                            // actions belong over the stack where the slide began.
                            when {
                                active != null -> {
                                    if (active == ShellQuickMenu.Stash) restoreStart()
                                    menus.releaseDrag(held, haptics)
                                }
                                slide.stashArmed -> {
                                    if (reachesStash(logicalX(change.position.x), change.position.y)) {
                                        restoreStart()
                                        openStash?.invoke()
                                    }
                                }
                                items[index].route() == null -> {
                                    restoreStart()
                                    select(items[index])
                                }
                            }
                        }
                        break
                    }
                    val pos = change.position
                    if (active != null) {
                        change.consume()
                        highest = minOf(highest, pos.y)
                        // A hold or short upward flick can open the menu without ever
                        // leaving the row. A wobble there isn't a return from the menu.
                        if (highest >= 0f || pos.y < size.height * 0.25f || pos.y - highest < slop) {
                            menus.steer(PillAnchor, pos, haptics)
                            continue
                        }
                        menus.close()
                        menu = null
                        held = false
                    } else {
                        val delta = pos - down.position
                        val up = if (index < 0) delta.isMenuSwipe(slop) else pos.y < -slop * 0.5f
                        if (up) {
                            val item = if (index < 0) origin else items[index]
                            val quickMenu = when {
                                slide.stashArmed -> ShellQuickMenu.Stash.takeIf { canOpenStashMenu && openStash != null }
                                item in available -> ShellQuickMenu.Nav(item)
                                else -> null
                            }
                            if (quickMenu != null) {
                                change.consume()
                                menu = quickMenu
                                highest = pos.y
                                menus.beginDrag(menu, false, haptics, 4.dp.toPx())
                                menus.steer(PillAnchor, pos, haptics)
                                continue
                            }
                            if (index < 0) break
                        }
                        if (index < 0) {
                            holdRemaining = viewConfiguration.longPressTimeoutMillis - (change.uptimeMillis - down.uptimeMillis)
                            if (delta.getDistance() <= slop) continue
                            if (abs(delta.x) <= abs(delta.y)) break
                        }
                    }

                    if (index < 0) slide.begin(size.width, page)
                    change.consume()
                    slide.fingerX = pos.x
                    val x = logicalX(pos.x)
                    val next = slide.hit(x, size.width, index, 3.dp.toPx())
                    val stash = reachesStash(x, pos.y)
                    if (next == index && stash == slide.stashArmed) continue
                    slide.stashArmed = stash
                    val item = items[next]
                    // Tab crossings tick once, even for sheets that only open on lift.
                    if (stash || index >= 0 || item != page) {
                        haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                    }
                    index = next
                    slide.target = item
                    if (item != page && item.route() != null) {
                        page = item
                        select(item)
                    }
                }
            } finally {
                slide.stashArmed = false
                if (menu != null && menus.dragging && menus.isOpen(menu)) menus.close()
                slide.target = null
            }
        }
    }
}
