package app.hocket.ui.components

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.SpringSpec
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.isSpecified
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import app.hocket.core.ActionIds
import app.hocket.core.ref
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.SwipeOptions
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.OfflineState
import app.hocket.core.api.TrackSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.screens.settings.actionLabel
import app.hocket.ui.screens.settings.setting
import app.hocket.ui.theme.Motion
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.sign
import kotlin.math.sqrt

/** How far (of the row's width) a swipe has to travel before letting go runs its action. */
private const val SWIPE_THRESHOLD = 0.3f

/** How far (of the row's width) a non-dismissing row follows the finger. */
private const val SWIPE_MAX = 0.7f

/** Minimum fling speed (dp/s) to dismiss short of [SWIPE_THRESHOLD] or cancel a swipe back towards rest. */
private val SWIPE_FLING_VELOCITY = 500.dp

/** Minimum travel (dp) before a fast flick counts as a dismiss. */
private val SWIPE_FLING_MIN_DISTANCE = 32.dp

/** Extra travel past the row's own width so a dismissed row clears any list horizontal padding. */
private val SWIPE_EXIT_OVERSHOOT = 8.dp

/** Critically damped spring for flying a dismissed row off screen with velocity continuity. */
private val DISMISS_SPRING = spring<Float>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = 700f)

/** Critically damped spring for returning a row to rest, done within a pixel. */
private val RETURN_SPRING: SpringSpec<Float> = spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMediumLow, visibilityThreshold = 1f)

/** How long a dismissed row stays off screen waiting for the core to remove it before springing back. */
private const val DISMISS_SETTLE_MS = 600L

/** One side of a row's swipe: the action it runs and how its revealed background looks. */
@Immutable
class SwipeAction(
    /** The registry id actually run (love or unlove for "love"): a test and debugging handle. */
    val id: String,
    val label: String,
    val icon: ImageVector,
    val container: Color,
    val content: Color,
    /** The row goes away (remove from the queue or the stash): it slides out instead of springing back. */
    val dismisses: Boolean,
    val onSwipe: () -> Unit,
)

/** Which pair of swipe settings a row follows. */
enum class SwipeSurface(val startToEndKey: String, val endToStartKey: String) {
    Queue(SettingKeys.SWIPE_QUEUE_START_TO_END, SettingKeys.SWIPE_QUEUE_END_TO_START),
    List(SettingKeys.SWIPE_LIST_START_TO_END, SettingKeys.SWIPE_LIST_END_TO_START),
    Stash(SettingKeys.SWIPE_STASH_START_TO_END, SettingKeys.SWIPE_STASH_END_TO_START),
}

/** The configured action ids (start-to-end, end-to-start) for [surface]; the registry defaults until the core has sent them. */
@Composable
fun swipeActionIds(surface: SwipeSurface): Pair<String, String> {
    LocalRowEnv.current?.let { env ->
        return when (surface) {
            SwipeSurface.Queue -> env.queueSwipe
            SwipeSurface.List -> env.listSwipe
            SwipeSurface.Stash -> env.stashSwipe
        }
    }
    fun id(key: String, stored: String?) = stored ?: SwipeOptions.DEFAULTS.getValue(key)
    return id(surface.startToEndKey, setting(surface.startToEndKey).string) to id(surface.endToStartKey, setting(surface.endToStartKey).string)
}

/** How a swipe action's revealed side looks: its icon on its colours. */
@Immutable
class SwipeLook(val icon: ImageVector, val container: Color, val content: Color)

/**
 * The look of the swipe action [id] ([loved]: "love" on a loved song shows unlove), shared by the
 * rows and the settings that preview them; null for none or an id without one.
 */
@Composable
fun swipeLook(id: String, loved: Boolean = false): SwipeLook? {
    val scheme = MaterialTheme.colorScheme
    return when (id) {
        ActionIds.REMOVE_FROM_QUEUE -> SwipeLook(HocketIcons.Filled.Delete, scheme.errorContainer, scheme.onErrorContainer)
        ActionIds.REMOVE_FROM_STASH -> SwipeLook(HocketIcons.Filled.RemoveCircleOutline, scheme.errorContainer, scheme.onErrorContainer)
        ActionIds.PLAY_NEXT -> SwipeLook(HocketIcons.AutoMirrored.Filled.PlaylistPlay, scheme.primaryContainer, scheme.onPrimaryContainer)
        ActionIds.PLAY_LATER -> SwipeLook(HocketIcons.AutoMirrored.Filled.QueueMusic, scheme.secondaryContainer, scheme.onSecondaryContainer)
        ActionIds.ADD_TO_QUEUE -> SwipeLook(HocketIcons.AutoMirrored.Filled.QueueMusic, scheme.primaryContainer, scheme.onPrimaryContainer)
        ActionIds.LOVE, ActionIds.UNLOVE -> SwipeLook(if (loved || id == ActionIds.UNLOVE) HocketIcons.Filled.FavoriteBorder else HocketIcons.Filled.Favorite, scheme.tertiaryContainer, scheme.onTertiaryContainer)
        ActionIds.ADD_TO_PLAYLIST -> SwipeLook(HocketIcons.AutoMirrored.Filled.PlaylistAdd, scheme.secondaryContainer, scheme.onSecondaryContainer)
        ActionIds.STASH -> SwipeLook(HocketIcons.Filled.Inventory2, scheme.tertiaryContainer, scheme.onTertiaryContainer)
        ActionIds.PREVIEW -> SwipeLook(HocketIcons.Filled.Headphones, scheme.primaryContainer, scheme.onPrimaryContainer)
        ActionIds.DOWNLOAD -> SwipeLook(HocketIcons.Filled.Download, scheme.primaryContainer, scheme.onPrimaryContainer)
        else -> null
    }
}

/**
 * The [SwipeAction] a swipe setting's [id] means for one song row, or null (none, or nothing to do:
 * "download" on a row that is already downloaded). Everything runs through the core's action
 * registry on [target]; "love" runs love or unlove by the row's state, "addToQueue" runs play later
 * while the queue section is off, "addToPlaylist" (handled by
 * the platform) calls [onAddToPlaylist] to open the picker.
 */
@Composable
fun trackSwipeAction(id: String, track: TrackSummary, target: ActionTarget, onAddToPlaylist: () -> Unit): SwipeAction? {
    val client = LocalCoreClient.current
    val run = { action: String -> { client.dispatch(Commands.runAction(action, target)) } }
    // The row's action for [id], in its shared look.
    @Composable fun action(id: String, dismisses: Boolean = false, run: () -> Unit): SwipeAction {
        val look = swipeLook(id)!!
        return SwipeAction(id, actionLabel(id), look.icon, look.container, look.content, dismisses, run)
    }
    return when (id) {
        ActionIds.REMOVE_FROM_QUEUE -> action(id, dismisses = true, run = run(id))
        // The core's toast offers Undo.
        ActionIds.REMOVE_FROM_STASH -> action(id, dismisses = true, run = run(id))
        ActionIds.PLAY_NEXT -> action(id, run = run(id))
        ActionIds.PLAY_LATER -> action(id, run = run(id))
        // Without the queue section there is no queue to add to: the song goes to the end, as play later.
        ActionIds.ADD_TO_QUEUE -> if (!queueSectionOn()) trackSwipeAction(ActionIds.PLAY_LATER, track, target, onAddToPlaylist)
            else action(id, run = run(id))
        ActionIds.LOVE -> {
            val which = if (track.loved) ActionIds.UNLOVE else ActionIds.LOVE
            action(which, run = run(which))
        }
        ActionIds.ADD_TO_PLAYLIST -> action(id, run = onAddToPlaylist)
        ActionIds.STASH -> action(id, run = run(id))
        ActionIds.PREVIEW -> {
            val menu = LocalSongMenu.current
            action(id) {
                // The preview stops when that menu closes. Don't start one
                // there is no menu to show it in.
                if (menu?.open(track, target) == true) client.dispatch(Commands.previewStart(track.ref, clip = true))
            }
        }
        ActionIds.DOWNLOAD -> if (track.offline == OfflineState.Downloaded) null
            else action(id, run = run(id))
        else -> null
    }
}

/**
 * A row that can be swiped sideways. Past [SWIPE_THRESHOLD] of its width (a haptic tick says so),
 * or on a brisk flick towards a dismissing side, letting go runs the side's action: one that
 * [SwipeAction.dismisses] carries its momentum all the way off screen before running [SwipeAction.onSwipe]
 * (so the list's removal animation never cuts the swipe short), anything else springs back. A side
 * without an action does not move; with neither, the box takes no gestures at all (so a pager
 * around it keeps its swipes).
 *
 * Horizontal only: vertical drags stay with the list, and a drag handle inside wins the drags that
 * start on it. The revealed background (and [swipeSurface] under the content, for rows that are
 * transparent at rest, like the queue over the player's artwork) is drawn only while the row is
 * off its rest position. The swipe is a shortcut: every action is also in the row's menu and its
 * accessibility actions, so the background is decorative.
 */
@Composable
fun SwipeActionBox(
    startToEnd: SwipeAction?,
    endToStart: SwipeAction?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    swipeSurface: Color = Color.Unspecified,
    /** The outline [swipeSurface] is drawn in (a segment's rounded corners). */
    swipeShape: Shape = RectangleShape,
    content: @Composable () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val density = LocalDensity.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val flingVelocity = with(density) { SWIPE_FLING_VELOCITY.toPx() }
    val flingMinDistance = with(density) { SWIPE_FLING_MIN_DISTANCE.toPx() }
    val exitOvershoot = with(density) { SWIPE_EXIT_OVERSHOOT.toPx() }
    // In reading-direction terms: positive is towards the end of the line.
    val settle = remember { Animatable(0f) }
    var follow by remember { mutableFloatStateOf(0f) }
    var following by remember { mutableStateOf(false) }
    val offset by remember { derivedStateOf { if (following) follow else settle.value } }
    var width by remember { mutableIntStateOf(0) }
    var armed by remember { mutableStateOf(false) }
    var dismissing by remember { mutableStateOf(false) }
    var dismissFrom by remember { mutableFloatStateOf(0f) }
    var settleJob by remember { mutableStateOf<Job?>(null) }
    val start by rememberUpdatedState(startToEnd)
    val end by rememberUpdatedState(endToStart)
    val side by remember { derivedStateOf { sign(offset) } }
    val active = enabled && !dismissing && (startToEnd != null || endToStart != null)
    val drag = rememberDraggableState { delta ->
        val max = start?.let { if (it.dismisses) width.toFloat() else width * SWIPE_MAX } ?: 0f
        val min = end?.let { if (it.dismisses) -width.toFloat() else -width * SWIPE_MAX } ?: 0f
        follow = (follow + delta).coerceIn(min, max)
        val nowArmed = width > 0 && abs(follow) >= width * SWIPE_THRESHOLD
        if (nowArmed != armed) {
            armed = nowArmed
            haptics.performHapticFeedback(if (nowArmed) HapticFeedbackType.GestureThresholdActivate else HapticFeedbackType.SegmentTick)
        }
    }
    Box(
        modifier
            .onSizeChanged { width = it.width }
            .draggable(
                state = drag,
                orientation = Orientation.Horizontal,
                enabled = active,
                reverseDirection = rtl,
                onDragStarted = {
                    settleJob?.cancel()
                    settleJob = null
                    follow = settle.value
                    following = true
                    armed = width > 0 && abs(follow) >= width * SWIPE_THRESHOLD
                },
                onDragStopped = { velocity ->
                    val from = follow
                    val dir = sign(from)
                    val candidate = if (from > 0f) start else if (from < 0f) end else null
                    val reversedFling = dir != 0f && sign(velocity) == -dir && abs(velocity) >= flingVelocity
                    val flungDismiss = candidate != null && candidate.dismisses && width > 0 &&
                        abs(from) >= flingMinDistance && sign(velocity) == dir && abs(velocity) >= flingVelocity
                    val action = candidate?.takeIf { (armed && !reversedFling) || flungDismiss }
                    if (action != null && action.dismisses) {
                        dismissing = true
                        dismissFrom = from
                        armed = true
                    } else {
                        armed = false
                    }
                    settleJob?.cancel()
                    settleJob = scope.launch(start = CoroutineStart.UNDISPATCHED) {
                        settle.updateBounds(null, null)
                        settle.snapTo(from)
                        following = false
                        if (action != null) {
                            haptics.performHapticFeedback(HapticFeedbackType.Confirm)
                            if (action.dismisses) {
                                val exit = width + exitOvershoot
                                var ran = false
                                try {
                                    if (width > 0 && abs(from) < exit) {
                                        // Aim slightly past [exit] while clamping at [exit], so the row
                                        // glides cleanly off screen with the finger's momentum instead of
                                        // braking at the edge or overshooting and bouncing back.
                                        val target = dir * (exit * 1.15f)
                                        val initialV = if (sign(velocity) == dir) velocity else 0f
                                        settle.updateBounds(lowerBound = -exit, upperBound = exit)
                                        settle.animateTo(target, animationSpec = DISMISS_SPRING, initialVelocity = initialV)
                                        settle.updateBounds(null, null)
                                    }
                                } finally {
                                    // Also when the row leaves composition mid-glide (scrolled away, the
                                    // sheet closed): the user saw it go. But only while this side still
                                    // offers the same action: the row may have become the playing one.
                                    val now = if (dir > 0f) start else end
                                    if (now != null && now.id == action.id) {
                                        now.onSwipe()
                                        ran = true
                                    }
                                }
                                // Stay off screen until the core removes the row; only return if
                                // the row is still composed (e.g. the core refused the edit).
                                if (ran) delay(DISMISS_SETTLE_MS)
                                dismissing = false
                                armed = false
                                settle.animateTo(0f, animationSpec = RETURN_SPRING)
                                return@launch
                            }
                            action.onSwipe()
                        }
                        // Back to rest, keeping only momentum that heads there, and at most what a
                        // critically damped spring absorbs without crossing it: no push off rest from
                        // a side without an action, no overshoot past a capped side, no flash of the
                        // other side's background.
                        val towardRest = if (dir != 0f && sign(velocity) == -dir) velocity else 0f
                        val maxReturnV = sqrt(RETURN_SPRING.stiffness) * abs(from)
                        settle.animateTo(0f, animationSpec = RETURN_SPRING, initialVelocity = towardRest.coerceIn(-maxReturnV, maxReturnV))
                    }
                },
            ),
    ) {
        if (side != 0f) {
            val action = if (side > 0f) startToEnd else endToStart
            if (action != null) {
                SwipeBackground(
                    action = action,
                    fromStart = side > 0f,
                    armed = armed,
                    modifier = Modifier
                        .matchParentSize()
                        .graphicsLayer {
                            if (dismissing && width > 0) {
                                val exit = width + exitOvershoot
                                val remaining = (exit - abs(dismissFrom)).coerceAtLeast(1f)
                                val progress = ((abs(offset) - abs(dismissFrom)) / remaining).coerceIn(0f, 1f)
                                // Keep the revealed action solid through the first part of the exit,
                                // then fade it away so the vacated slot is clear before rows slide up.
                                alpha = 1f - ((progress - 0.55f) / 0.45f).coerceIn(0f, 1f)
                            }
                        },
                )
            }
        }
        Box(
            Modifier
                .graphicsLayer { translationX = if (rtl) -offset else offset }
                .drawBehind { if (offset != 0f && swipeSurface.isSpecified) drawOutline(swipeShape.createOutline(size, layoutDirection, this), swipeSurface) },
        ) { content() }
        if (dismissing) {
            // Swallow stray taps or handle drags while the dismissed row is gliding off screen.
            Box(Modifier.matchParentSize().pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent().changes.forEach { it.consume() } } })
        }
    }
}

/** The revealed side: the action's colour, icon and label at the edge the row moved away from. */
@Composable
private fun SwipeBackground(action: SwipeAction, fromStart: Boolean, armed: Boolean, modifier: Modifier) {
    val iconScale by animateFloatAsState(if (armed) 1.2f else 1f, Motion.press, label = "swipeIconScale")
    Box(
        modifier.clearAndSetSemantics { }.background(action.container).padding(horizontal = 24.dp).testTag("swipe.background"),
        contentAlignment = if (fromStart) Alignment.CenterStart else Alignment.CenterEnd,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.Start) {
            if (!fromStart) Text(action.label, style = MaterialTheme.typography.labelLarge, color = action.content, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!fromStart) Spacer(Modifier.width(12.dp))
            Icon(action.icon, null, tint = action.content, modifier = Modifier.scale(iconScale))
            if (fromStart) Spacer(Modifier.width(12.dp))
            if (fromStart) Text(action.label, style = MaterialTheme.typography.labelLarge, color = action.content, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}
