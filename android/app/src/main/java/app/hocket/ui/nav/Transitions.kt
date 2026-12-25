package app.hocket.ui.nav

import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.AnimatedVisibilityScope
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.navigation.NavBackStackEntry
import kotlin.math.roundToInt

/*
 * Screen transitions for the shell's NavHost:
 *
 * - Page pushes/pops (camera pan + fade): both screens move together side-by-side along the spatial
 *   hierarchy axis separated by a narrow gap, with a light fade as each arrives or leaves. Predictive
 *   back scrubs the reverse pan in the same fixed direction (left-to-right in LTR, mirrored in RTL)
 *   regardless of which edge the swipe started from, using a responsive ease-out curve so a quick
 *   release finishes briskly instead of crawling linearly.
 * - Drawer-launched destinations (e.g. Settings or Account opened from AccountSheet): expand upward
 *   from the bottom-sheet footprint with rounded top corners over a softly recessed/dimmed page,
 *   and collapse back downward on pop or predictive back. Sub-pages pushed from inside Settings use
 *   the normal horizontal camera pan.
 * - Floating tabs carry both pages along with the capsule. The standard bar and rail use
 *   Material's shared axis (X), fading the old page out in place.
 * - With reduced motion everything is a plain short crossfade (predictive back scrubs a crossfade).
 */

/** Programmatic camera-pan push/pop curve. */
internal val PanEasing: Easing = FastOutSlowInEasing

/**
 * Predictive-back curve: quadratic ease-out (`1 - (1 - t)^2`). Starts briskly under the finger
 * during the initial 15–30% scrub range and decelerates smoothly on release without a linear crawl.
 */
internal val PanPredictiveEasing: Easing = Easing { t ->
    val inv = 1f - t.coerceIn(0f, 1f)
    1f - inv * inv
}

/**
 * Holds full opacity through the first ~40% of a predictive sheet exit (so dragging feels solid)
 * then fades cleanly to transparent as the sheet drops away.
 */
private val SheetExitFadeEasing: Easing = Easing { t ->
    ((t - 0.4f) / 0.55f).coerceIn(0f, 1f)
}

/** Programmatic camera-pan duration. */
internal const val PUSH_MS = 260
/** Predictive-back camera-pan duration (full 0..1 span; releasing at ~20% finishes in ~185 ms). */
internal const val PREDICTIVE_MS = 230
/** Sheet-launched enter duration (AccountSheet -> Settings). */
internal const val SHEET_PUSH_MS = 250
/** Sheet-launched programmatic exit duration. */
internal const val SHEET_POP_MS = 220
/** Sheet-launched predictive-back exit duration. */
internal const val SHEET_PREDICTIVE_MS = 210
private const val TAB_MS = 240
private const val TAB_EXIT_MS = 90
/** How far the incoming place slides in from the side of its tab. */
private val TAB_SHIFT = 30.dp

// Programmatic switches (e.g. app links) keep their short shift and crossfade.
private val TapShift = 76.dp
private val TapBlend = Easing { time ->
    val x = ((TapEasing.transform(time) - 0.12f) / 0.72f).coerceIn(0f, 1f)
    x * x * (3f - 2f * x)
}

private const val REDUCED_MS = 150

/** Narrow gap separating the two side-by-side pages during a camera pan. */
internal val PanGap = 16.dp
/** Gentle minimum alpha during a camera pan so incoming/outgoing pages soften cleanly. */
private const val PAN_FADE_MIN = 0.28f
/** Vertical travel fraction for sheet-launched pages (matches bottom-sheet height). */
private const val SHEET_TRAVEL = 0.28f
/** Recessed scale of the page behind a sheet-launched destination. */
private const val SHEET_COVERED_SCALE = 0.96f
/** Slight shrink applied to a sheet-launched page during predictive back collapse. */
private const val SHEET_EXIT_SCALE = 0.94f
/** Soft backdrop dim over the page covered by a sheet-launched destination. */
private const val SHEET_DIM = 0.32f
/** Rounded top corners of a sheet-launched page while expanding or collapsing. */
private val SheetCorner = 28.dp

/** Which part this destination plays in the in-flight page transition. */
internal enum class PageMotion { Push, Pop, Predictive, SheetPush, SheetPop, SheetPredictive, Tab, Reduced }

internal val PageMotion.isSheet: Boolean
    get() = this == PageMotion.SheetPush || this == PageMotion.SheetPop || this == PageMotion.SheetPredictive

private const val SHEET_ORIGIN_KEY = "hocket.fromSheet"

/** Marks a back-stack entry as opened from the Account sheet; stored in SavedStateHandle so it survives save/restore and process death. */
internal fun NavBackStackEntry.markSheetOrigin() {
    savedStateHandle[SHEET_ORIGIN_KEY] = true
}

internal fun NavBackStackEntry.isSheetOrigin(): Boolean = savedStateHandle.get<Boolean>(SHEET_ORIGIN_KEY) == true

internal val LocalShellTransitions = androidx.compose.runtime.compositionLocalOf<ShellTransitionInfo?> { null }

/**
 * What the shell tells the transitions about the navigation it just made. Not snapshot state: it is
 * written right before `navigate` and read by the transition lambdas when the change is animated.
 */
internal class ShellTransitionInfo {
    /**
     * The entries a bottom-bar/rail switch left and landed on, and whether the new tab lies after
     * the previous one. Matching both ends means a later pop back to that tab's root is not
     * mistaken for the switch.
     */
    var tabFromId: String? = null
    var tabTargetId: String? = null
    var tabForward: Boolean = true
    var tabSliding: Boolean = false
    var barSlide: NavBarSlide? by mutableStateOf(null)
    var reducedMotion: Boolean = false
    var layoutDirection: LayoutDirection = LayoutDirection.Ltr
    /** Pixels per dp, for fixed-dp shifts and gaps. */
    var density: Float = 1f

    /**
     * The in-flight motion and which entries are the moving top vs the covered page, so
     * [PageTransitionLayer] can round corners on sheet transitions, dim the covered page, and
     * crossfade chrome colours.
     */
    var motion: PageMotion = PageMotion.Push
        private set

    /**
     * True from a destination change until the NavHost has settled on the new entry, i.e. while a
     * push or pop animation (or the tail of a released back gesture) is still playing. A predictive
     * back gesture must not start then: NavHost would seek its transition toward the previous entry
     * while the interrupted animation keeps running underneath, leaving both pages blended and not
     * tracking the finger (report R-20261102-yyrs). Snapshot state, so the shell's back interceptor
     * follows it.
     */
    var navigating: Boolean by mutableStateOf(false)
    var topEntryId: String? = null
        private set
    var coveredEntryId: String? = null
        private set

    private fun isTabSwitch(scope: AnimatedContentTransitionScope<NavBackStackEntry>) =
        scope.targetState.id == tabTargetId && (scope.initialState.id == tabFromId ||
            // Several tabs may be crossed before NavHost sees its next frame.
            (tabSliding && barSlide?.pages?.slots?.containsKey(scope.initialState.id) == true))

    /** +1 when "forward" (trailing-edge enter) moves content toward the start (right to left in LTR). */
    private val sign: Int get() = if (layoutDirection == LayoutDirection.Ltr) 1 else -1

    private val gapPx: Int get() = (PanGap.value * density).roundToInt()

    private fun markPush(scope: AnimatedContentTransitionScope<NavBackStackEntry>) {
        if (reducedMotion) {
            motion = PageMotion.Reduced
            topEntryId = null
            coveredEntryId = null
            return
        }
        if (isTabSwitch(scope)) {
            motion = PageMotion.Tab
            topEntryId = null
            coveredEntryId = null
            return
        }
        motion = if (scope.targetState.isSheetOrigin()) PageMotion.SheetPush else PageMotion.Push
        topEntryId = scope.targetState.id
        coveredEntryId = scope.initialState.id
    }

    private fun markPop(scope: AnimatedContentTransitionScope<NavBackStackEntry>, predictive: Boolean) {
        if (reducedMotion) {
            motion = PageMotion.Reduced
            topEntryId = null
            coveredEntryId = null
            return
        }
        if (isTabSwitch(scope)) {
            motion = PageMotion.Tab
            topEntryId = null
            coveredEntryId = null
            return
        }
        val fromSheet = scope.initialState.isSheetOrigin()
        motion = when {
            fromSheet && predictive -> PageMotion.SheetPredictive
            fromSheet -> PageMotion.SheetPop
            predictive -> PageMotion.Predictive
            else -> PageMotion.Pop
        }
        // The page being left is the top; the one revealed underneath is covered.
        topEntryId = scope.initialState.id
        coveredEntryId = scope.targetState.id
    }

    fun enter(scope: AnimatedContentTransitionScope<NavBackStackEntry>): EnterTransition {
        markPush(scope)
        return when (motion) {
            PageMotion.Reduced -> fadeIn(tween(REDUCED_MS))
            PageMotion.Tab -> tabEnter()
            PageMotion.SheetPush ->
                // Start mostly opaque so the handoff from the closing AccountSheet doesn't flash the screen underneath.
                slideInVertically(tween(SHEET_PUSH_MS, easing = FastOutSlowInEasing)) { h -> (h * SHEET_TRAVEL).roundToInt() } +
                    fadeIn(tween(SHEET_PUSH_MS / 2, easing = LinearOutSlowInEasing), initialAlpha = 0.65f)
            else ->
                slideInHorizontally(tween(PUSH_MS, easing = PanEasing)) { w -> sign * (w + gapPx) } +
                    fadeIn(tween(PUSH_MS, easing = PanEasing), initialAlpha = PAN_FADE_MIN)
        }
    }

    fun exit(scope: AnimatedContentTransitionScope<NavBackStackEntry>): ExitTransition {
        markPush(scope)
        return when (motion) {
            PageMotion.Reduced -> fadeOut(tween(REDUCED_MS))
            PageMotion.Tab -> tabExit()
            PageMotion.SheetPush ->
                scaleOut(tween(SHEET_PUSH_MS, easing = FastOutSlowInEasing), targetScale = SHEET_COVERED_SCALE)
            else ->
                slideOutHorizontally(tween(PUSH_MS, easing = PanEasing)) { w -> -sign * (w + gapPx) } +
                    fadeOut(tween(PUSH_MS, easing = PanEasing), targetAlpha = PAN_FADE_MIN)
        }
    }

    fun popEnter(scope: AnimatedContentTransitionScope<NavBackStackEntry>): EnterTransition {
        markPop(scope, predictive = false)
        return when (motion) {
            PageMotion.Reduced -> fadeIn(tween(REDUCED_MS))
            PageMotion.Tab -> tabEnter()
            PageMotion.SheetPop ->
                scaleIn(tween(SHEET_POP_MS, easing = FastOutSlowInEasing), initialScale = SHEET_COVERED_SCALE)
            else ->
                slideInHorizontally(tween(PUSH_MS, easing = PanEasing)) { w -> -sign * (w + gapPx) } +
                    fadeIn(tween(PUSH_MS, easing = PanEasing), initialAlpha = PAN_FADE_MIN)
        }
    }

    fun popExit(scope: AnimatedContentTransitionScope<NavBackStackEntry>): ExitTransition {
        markPop(scope, predictive = false)
        return when (motion) {
            PageMotion.Reduced -> fadeOut(tween(REDUCED_MS))
            PageMotion.Tab -> tabExit()
            PageMotion.SheetPop ->
                slideOutVertically(tween(SHEET_POP_MS, easing = FastOutSlowInEasing)) { h -> (h * SHEET_TRAVEL).roundToInt() } +
                    scaleOut(tween(SHEET_POP_MS, easing = FastOutSlowInEasing), targetScale = SHEET_EXIT_SCALE) +
                    fadeOut(tween(SHEET_POP_MS, easing = SheetExitFadeEasing))
            else ->
                slideOutHorizontally(tween(PUSH_MS, easing = PanEasing)) { w -> sign * (w + gapPx) } +
                    fadeOut(tween(PUSH_MS, easing = PanEasing), targetAlpha = PAN_FADE_MIN)
        }
    }

    /**
     * Predictive back always follows the spatial direction regardless of the swipe edge:
     * - Normal pages pan left-to-right (in LTR) side-by-side with a gentle fade.
     * - Sheet-launched destinations collapse downward with rounded top corners.
     */
    fun predictivePopEnter(scope: AnimatedContentTransitionScope<NavBackStackEntry>, @Suppress("UNUSED_PARAMETER") swipeEdge: Int): EnterTransition {
        markPop(scope, predictive = true)
        return when (motion) {
            PageMotion.Reduced -> fadeIn(tween(PREDICTIVE_MS, easing = LinearEasing))
            PageMotion.SheetPredictive ->
                scaleIn(tween(SHEET_PREDICTIVE_MS, easing = PanPredictiveEasing), initialScale = SHEET_COVERED_SCALE)
            else ->
                slideInHorizontally(tween(PREDICTIVE_MS, easing = PanPredictiveEasing)) { w -> -sign * (w + gapPx) } +
                    fadeIn(tween(PREDICTIVE_MS, easing = PanPredictiveEasing), initialAlpha = PAN_FADE_MIN)
        }
    }

    fun predictivePopExit(scope: AnimatedContentTransitionScope<NavBackStackEntry>, @Suppress("UNUSED_PARAMETER") swipeEdge: Int): ExitTransition {
        markPop(scope, predictive = true)
        return when (motion) {
            PageMotion.Reduced -> fadeOut(tween(PREDICTIVE_MS, easing = LinearEasing))
            PageMotion.SheetPredictive ->
                slideOutVertically(tween(SHEET_PREDICTIVE_MS, easing = PanPredictiveEasing)) { h -> (h * SHEET_TRAVEL).roundToInt() } +
                    scaleOut(tween(SHEET_PREDICTIVE_MS, easing = PanPredictiveEasing), targetScale = SHEET_EXIT_SCALE) +
                    fadeOut(tween(SHEET_PREDICTIVE_MS, easing = SheetExitFadeEasing))
            else ->
                slideOutHorizontally(tween(PREDICTIVE_MS, easing = PanPredictiveEasing)) { w -> sign * (w + gapPx) } +
                    fadeOut(tween(PREDICTIVE_MS, easing = PanPredictiveEasing), targetAlpha = PAN_FADE_MIN)
        }
    }

    private val tabDirection get() = if (tabForward) sign else -sign

    private fun tabEnter(): EnterTransition {
        val dir = tabDirection
        if (barSlide != null) {
            if (tabSliding) return EnterTransition.None
            val distance = dir * (TapShift.value * density).roundToInt()
            return fadeIn(tween(TapMillis, easing = TapBlend)) +
                slideInHorizontally(tween(TapMillis, easing = TapEasing)) { distance }
        }
        return fadeIn(tween(TAB_MS, delayMillis = TAB_EXIT_MS / 2, easing = LinearOutSlowInEasing)) +
            slideInHorizontally(tween(TAB_MS + 40, easing = FastOutSlowInEasing)) { dir * (TAB_SHIFT.value * density).roundToInt() }
    }

    private fun tabExit(): ExitTransition {
        if (barSlide == null) return fadeOut(tween(TAB_EXIT_MS, easing = FastOutLinearInEasing))
        if (tabSliding) return ExitTransition.None
        val distance = -tabDirection * (TapShift.value * density).roundToInt()
        return fadeOut(tween(TapMillis, easing = TapBlend)) +
            slideOutHorizontally(tween(TapMillis, easing = TapEasing)) { distance }
    }
}

/**
 * Wraps every screen in the NavHost. Tracks transition progress for [LocalPageChrome] color
 * crossfading, keeps every page opaque over the theme background, and applies rounded top corners
 * and a soft backdrop scrim during vertical sheet-launched transitions.
 */
@Composable
internal fun AnimatedVisibilityScope.PageTransitionLayer(transitions: ShellTransitionInfo, entryId: String, content: @Composable () -> Unit) {
    // Retain the departing page while the spring carries it off screen. A
    // NavHost fade (even a delayed snap) can restart as a fade on interruption.
    // Only the shared scroll position should change a sliding page's opacity.
    transition.animateFloat(transitionSpec = { snap(delayMillis = 320) }, label = "retainSlidingPage") { state ->
        if (state == EnterExitState.PostExit && transitions.motion == PageMotion.Tab && transitions.tabSliding) 1f else 0f
    }
    val progress by transition.animateFloat(
        transitionSpec = {
            when (transitions.motion) {
                PageMotion.Predictive -> tween(PREDICTIVE_MS, easing = PanPredictiveEasing)
                PageMotion.Push, PageMotion.Pop -> tween(PUSH_MS, easing = PanEasing)
                PageMotion.SheetPush -> tween(SHEET_PUSH_MS, easing = FastOutSlowInEasing)
                PageMotion.SheetPop -> tween(SHEET_POP_MS, easing = FastOutSlowInEasing)
                PageMotion.SheetPredictive -> tween(SHEET_PREDICTIVE_MS, easing = PanPredictiveEasing)
                else -> snap()
            }
        },
        label = "pageTransition",
    ) { state ->
        val involved = entryId == transitions.topEntryId || entryId == transitions.coveredEntryId
        if (!involved || transitions.motion == PageMotion.Tab || transitions.motion == PageMotion.Reduced) 0f
        else if (state == EnterExitState.Visible) 0f else 1f
    }
    // The bottom bar crossfades between the moving pages' colours with this progress ([PageChrome]).
    val chrome = LocalPageChrome.current
    androidx.compose.runtime.LaunchedEffect(chrome, entryId) {
        androidx.compose.runtime.snapshotFlow { progress }.collect { chrome.reportProgress(entryId, it, transitions.topEntryId, transitions.coveredEntryId) }
    }
    androidx.compose.runtime.DisposableEffect(chrome, entryId) { onDispose { chrome.clearProgress(entryId) } }
    val exiting = transition.targetState == EnterExitState.PostExit
    Box(
        Modifier
            .fillMaxSize()
            .graphicsLayer {
                // Give the moving page the same inset as the page under the player.
                // Keep the chrome and gesture coordinates outside this transform.
                val slide = transitions.barSlide
                val depth = if (slide == null || slide.tapping) 0f else slide.pageTracking.value.coerceIn(0f, 1f)
                val page = slide?.pages?.slots?.get(entryId)
                val sliding = transitions.motion == PageMotion.Tab && transitions.tabSliding
                if (sliding && exiting && page == null) {
                    // A new slide or a jump back from a drawer can displace a retained page.
                    alpha = 0f
                } else if (page != null && (depth > 0f || sliding)) {
                    if (depth > 0f) {
                        scaleX = 1f - RecedeScale * depth
                        scaleY = scaleX
                        shape = RoundedCornerShape(RecedeCorner * depth)
                        clip = true
                    }
                    alpha = slide.pages.opacity(page)
                    // Dragging already creates a gutter by scaling the pages down.
                    val stride = if (slide.tapping) size.width + 8.dp.toPx() else size.width
                    translationX = slide.pageOffset(page, transitions.layoutDirection == LayoutDirection.Rtl, stride, depth)
                }
                val f = progress
                if (f > 0f && transitions.motion.isSheet && entryId == transitions.topEntryId) {
                    val r = SheetCorner * f
                    shape = RoundedCornerShape(topStart = r, topEnd = r)
                    clip = true
                    shadowElevation = 12.dp.toPx() * f
                }
            }
            .drawWithContent {
                drawContent()
                val f = progress
                if (f > 0f && transitions.motion.isSheet && entryId == transitions.coveredEntryId) {
                    drawRect(Color.Black.copy(alpha = SHEET_DIM * f))
                }
            }
            // Every page is opaque, whether or not it has its own Scaffold: during a push, pop or
            // predictive back both pages are drawn at once, and a see-through page (Search is a plain
            // Column) would show the one underneath straight through it.
            .background(MaterialTheme.colorScheme.background),
    ) { content() }
}
