package app.hocket.ui.nav

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.lerp
import androidx.compose.ui.unit.offset
import kotlin.math.roundToInt
import kotlinx.coroutines.launch
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.hocket.ui.player.HeroGeometry
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.lerp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.ui.player.nowPlayingScheme
import app.hocket.ui.a11y.LocalReducedMotion

/**
 * The phone's navigation bar as a compact floating pill, centred under the mini player and only as
 * wide as its places (it never spans the screen). While something plays, the bar takes the playing
 * artwork's colours, as the mini player does ([nowPlayingScheme]); otherwise the page's.
 *
 * The selected place is a capsule holding its icon and label; the others are icons alone. On a
 * switch the new place's capsule widens first and its label fades in once there is room, while the
 * old one's label fades at once and its capsule folds away; the bar re-centres as its width changes.
 *
 * Each item is a selectable tab whose accessible name is its label (shown or not).
 */
@Composable
internal fun FloatingNavBar(
    slide: NavBarSlide,
    selected: NavItem?,
    onSelect: (NavItem) -> Unit,
    onSlide: (NavItem) -> Unit,
    modifier: Modifier = Modifier,
    stash: List<app.hocket.core.api.StashItem> = emptyList(),
    onOpenStash: (() -> Unit)?,
    alignment: Alignment = Alignment.Center,
    menuState: app.hocket.ui.components.HoldSwipeMenuState,
    menuItems: List<NavItem>,
    stashChipModifier: Modifier = Modifier,
    stashMenuEnabled: Boolean = false,
) {
    val items = slide.items
    val client = app.hocket.ui.LocalCoreClient.current
    val nowPlaying by client.nowPlaying.collectAsStateWithLifecycle()
    val colours = navBarColours(nowPlayingScheme(nowPlaying?.track?.coverArt) ?: MaterialTheme.colorScheme)
    BoxWithConstraints(
        modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(start = FloatingNavBarDefaults.SideMargin, end = FloatingNavBarDefaults.SideMargin, bottom = FloatingNavBarDefaults.BottomMargin),
        // (At the start, beside the mini player, on wide screens.)
        contentAlignment = alignment,
    ) {
        // The selected label gets whatever the icon-only places leave (ellipsized past that), so
        // five places fit on a narrow phone at a large font size.
        val others = (items.size - 1).coerceAtLeast(0)
        // The stash chip beside the pill (#150) takes its share first.
        val hasStash = stash.isNotEmpty()
        val chipRoom = if (hasStash) app.hocket.ui.stash.StashChipDefaults.BesideBarWidth + StashGap else 0.dp
        val labelMax = (maxWidth - FloatingNavBarDefaults.Padding * 2 - FloatingNavBarDefaults.ItemWidth * others - SelectedChrome - chipRoom).coerceIn(0.dp, 120.dp)
        val reduced = LocalReducedMotion.current
        // The chip scales from its side by the pill (the right one right to left).
        val pillSideX = if (androidx.compose.ui.platform.LocalLayoutDirection.current == androidx.compose.ui.unit.LayoutDirection.Rtl) 1f else 0f
        // The last non-empty stash, so the chip keeps its covers while it folds away.
        val held = remember { arrayOf(stash) }
        if (hasStash) held[0] = stash
        val shownStash = held[0]
        val dragging = slide.target != null
        TrackPillMotion(slide, menuState.isOpen, hasStash, reduced)
        val morph = rememberPillMorph(slide, selected, reduced)
        val tracking = dragging || morph != null
        // Share the space vacated by the label equally as it folds. Use the width on
        // touch slop, so starting another slide mid-animation doesn't stretch the pill.
        val cellWidth = with(LocalDensity.current) { FloatingNavBarDefaults.ItemWidth.toPx() }
        val extra = animateFloatAsState(
            if (dragging) (slide.startWidth.toFloat() / items.size - cellWidth).coerceAtLeast(0f) else 0f,
            when {
                reduced -> snap()
                morph != null && !dragging -> NavItemMotion.Grow
                else -> NavItemMotion.Fold
            },
            label = "slideCellExtra",
        )
        val stashTravel = animateFloatAsState(
            if (hasStash && slide.stashArmed) 1f else 0f,
            if (reduced) snap() else spring(dampingRatio = 0.85f, stiffness = 540f),
            label = "stashTravel",
        )
        val snapToTab = animateFloatAsState(
            if (dragging && menuState.isOpen) 1f else 0f,
            if (reduced) snap() else androidx.compose.animation.core.tween(120),
            label = "menuTabLock",
        )
        // Scale the drawing only. Changing the pointer space here would move the
        // tab boundaries and quick-menu anchors under a stationary finger.
        Row(Modifier.drawWithContent {
            val depth = if (reduced) 0f else slide.pageTracking.value.coerceIn(0f, 1f)
            scale(1f - 0.04f * depth) { this@drawWithContent.drawContent() }
        }, verticalAlignment = Alignment.CenterVertically) {
            Row(
                Modifier
                    .height(FloatingNavBarDefaults.PillHeight)
                    .shadow(FloatingNavBarDefaults.Elevation, CircleShape, ambientColor = Color.Black, spotColor = Color.Black)
                    .background(colours.container, CircleShape)
                    .padding(FloatingNavBarDefaults.Padding)
                    .selectableGroup()
                    .slideAcrossNavBar(slide, onSlide, menuState, menuItems, onOpenStash.takeIf { hasStash }, stashMenuEnabled)
                    .slideHighlight(slide, colours, morph, selected, snapToTab, stashTravel),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                items.forEachIndexed { index, item ->
                    FloatingNavItem(
                        item, item == (slide.target ?: selected), colours, labelMax,
                        iconsOnly = dragging, tracking = tracking, extraWidth = extra,
                        onClick = { onSelect(item) },
                        modifier = Modifier.navItemQuickMenuAnchor(menuState, item, item in menuItems, parentHandlesGesture = true)
                            .onSizeChanged { slide.widths[index] = it.width },
                    )
                }
            }
            // The chip grows out of the pill's end: the pair re-centres as it widens, the chip
            // scaling up from its start with a little overshoot. Unclipped, so its shadow shows
            // throughout; the room opens from the chip's starting scale, so it never overhangs much.
            AnimatedVisibility(
                visible = hasStash,
                enter = if (reduced) fadeIn() else expandHorizontally(spring(dampingRatio = 0.8f, stiffness = 380f), expandFrom = Alignment.Start, clip = false) { (it * 0.4f).toInt() } +
                    androidx.compose.animation.scaleIn(spring(dampingRatio = 0.55f, stiffness = 380f), initialScale = 0.4f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(pillSideX, 0.5f)) +
                    fadeIn(androidx.compose.animation.core.tween(120)),
                exit = if (reduced) fadeOut() else fadeOut(androidx.compose.animation.core.tween(90)) +
                    androidx.compose.animation.scaleOut(spring(stiffness = 600f), targetScale = 0.4f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(pillSideX, 0.5f)) +
                    shrinkHorizontally(spring(dampingRatio = 1f, stiffness = 600f), shrinkTowards = Alignment.Start, clip = false),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Spacer(Modifier.width(StashGap))
                    app.hocket.ui.stash.StashChip(
                        shownStash,
                        onClick = { onOpenStash?.invoke() },
                        modifier = stashChipModifier.graphicsLayer {
                            if (!reduced) {
                                val amount = stashTravel.value
                                scaleX = 1f + 0.06f * amount
                                scaleY = scaleX
                                translationX = (if (pillSideX == 0f) -1f else 1f) * 3.dp.toPx() * amount
                            }
                        },
                        height = FloatingNavBarDefaults.PillHeight,
                        container = { lerp(colours.container, colours.indicator, stashTravel.value.coerceIn(0f, 1f)) },
                        content = colours.selected,
                        elevation = FloatingNavBarDefaults.Elevation,
                    )
                }
            }
        }
    }
}

private fun Modifier.slideHighlight(
    slide: NavBarSlide,
    colours: NavBarColours,
    morph: PillMorph?,
    selected: NavItem?,
    snapToTab: androidx.compose.runtime.State<Float>,
    stashTravel: androidx.compose.runtime.State<Float>,
): Modifier {
    if (slide.target == null && morph == null) return this
    val items = slide.items
    // Isolate the icons so the moving capsule tints only the part of each glyph
    // it covers. Pinned artwork always keeps its own colours.
    return graphicsLayer {
        compositingStrategy = CompositingStrategy.Offscreen
        shape = CircleShape
        clip = true
    }.drawWithContent {
        val cell = size.width / items.size
        val rtl = layoutDirection == LayoutDirection.Rtl
        val index = items.indexOf(slide.target)
        val slot = if (rtl) items.lastIndex - index else index
        val position = slide.position(size.width)
        val pull = if (morph == null) 0f else slide.overswipe.value * (1f - snapToTab.value)
        val left = (position + (slot - position) * snapToTab.value) * cell + pull
        // Hand the highlight to the chip through the gap. On release the morph
        // picks up this very rectangle and travels back to the original page.
        val stashEdge = if (rtl) 0f else size.width
        val finger = androidx.compose.ui.geometry.lerp(
            Rect(left, 0f, left + cell, size.height),
            Rect(stashEdge, 0f, stashEdge, size.height),
            stashTravel.value.coerceIn(0f, 1f),
        )
        val rect = morph?.bounds(slide, selected, finger, size.width, rtl) ?: finger
        val radius = CornerRadius(rect.height / 2)
        drawContent()
        var edge = 0f
        items.forEachIndexed { i, item ->
            val next = edge + slide.widths[i]
            if (item !is NavItem.Pinned) {
                val l = if (rtl) size.width - next else edge
                val r = if (rtl) size.width - edge else next
                clipRect(left = l, right = r) {
                    drawRoundRect(colours.selected, rect.topLeft, rect.size, radius, blendMode = BlendMode.SrcAtop)
                }
            }
            edge = next
        }
        drawRoundRect(colours.indicator, rect.topLeft, rect.size, radius, blendMode = BlendMode.DstOver)
    }
}

/**
 * The widest the pill of [places] gets: every place but the selected one an icon, the selected one's
 * label at its longest (120 dp). What the shell leaves for it beside the mini player on wide screens.
 */
internal fun floatingPillMaxWidth(places: Int): Dp =
    FloatingNavBarDefaults.Padding * 2 + FloatingNavBarDefaults.ItemWidth * (places - 1).coerceAtLeast(0) + SelectedChrome + 120.dp

/** The gap between the pill and the stash chip. */
internal val StashGap = 8.dp

/**
 * Whether the stash chip fits beside a pill of [places] in [width] (the screen's) with room for a
 * short label, at [fontScale] (its count and the label grow with it). When it doesn't, the shell
 * floats the chip above the mini player instead.
 */
internal fun stashFitsBesideBar(width: Dp, places: Int, fontScale: Float): Boolean {
    val pill = FloatingNavBarDefaults.Padding * 2 + FloatingNavBarDefaults.ItemWidth * (places - 1).coerceAtLeast(0) + SelectedChrome + 40.dp * fontScale
    val chip = app.hocket.ui.stash.StashChipDefaults.BesideBarWidth + 14.dp * (fontScale - 1f).coerceAtLeast(0f) * 3f
    return pill + StashGap + chip <= width - FloatingNavBarDefaults.SideMargin * 2
}

/** The selected capsule's room besides its label: side padding, the icon and the gap. */
private val SelectedChrome = 16.dp + 24.dp + 8.dp + 16.dp

@Composable
private fun FloatingNavItem(
    item: NavItem,
    selected: Boolean,
    colours: NavBarColours,
    labelMax: Dp,
    iconsOnly: Boolean,
    tracking: Boolean,
    extraWidth: androidx.compose.runtime.State<Float>,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val reduced = LocalReducedMotion.current
    val label = item.barLabel()
    // How open the place is (0, an icon-only cell; 1, the capsule round its label). It drives the
    // layout without overshoot, so the bar's own width never bulges past where it lands; the
    // capsule's drawn width follows [bounce], which overshoots, and so it alone springs.
    val open = remember { androidx.compose.animation.core.Animatable(if (selected) 1f else 0f) }
    val expanded = selected && !iconsOnly
    // The tracking capsule moves with the finger. A spring here would leave a light
    // icon on the bare bar for several frames after the capsule has passed it.
    val highlight by animateFloatAsState(
        if (selected) 1f else 0f,
        if (reduced || tracking) snap() else if (selected) NavItemMotion.Grow else NavItemMotion.Fold,
        label = "navItemHighlight",
    )
    val content = when {
        tracking && item !is NavItem.Pinned -> colours.unselected
        tracking -> if (selected) colours.selected else colours.unselected
        else -> lerp(colours.unselected, colours.selected, highlight)
    }
    val bounce = remember { androidx.compose.animation.core.Animatable(if (selected) 1f else 0f) }
    val interactions = remember { MutableInteractionSource() }
    val press = app.hocket.ui.theme.rememberPressScale(interactions, app.hocket.ui.theme.PressScale.CONTROL)
    // The icon pops (dips, then springs past full size) as its place becomes the selected one.
    val iconPop = remember { androidx.compose.animation.core.Animatable(1f) }
    val wasSelected = remember { arrayOf(selected) }
    androidx.compose.runtime.LaunchedEffect(selected, expanded, reduced) {
        val became = selected && !wasSelected[0]
        wasSelected[0] = selected
        val target = if (expanded) 1f else 0f
        if (reduced) {
            open.snapTo(target); bounce.snapTo(target); iconPop.snapTo(1f)
            return@LaunchedEffect
        }
        launch { open.animateTo(target, if (expanded) NavItemMotion.Grow else NavItemMotion.Fold) }
        launch {
            // Leave the shared shape exactly at the measured cell when the label reopens.
            val motion = when {
                !expanded -> NavItemMotion.Fold
                tracking -> NavItemMotion.Grow
                else -> NavItemMotion.Bounce
            }
            bounce.animateTo(target, motion)
        }
        if (became) {
            iconPop.snapTo(NavItemMotion.POP_FROM)
            iconPop.animateTo(1f, NavItemMotion.Pop)
        } else if (iconPop.value != 1f) {
            // Deselected mid-pop (a quick second tap): settle rather than freeze at the cut-off scale.
            iconPop.animateTo(1f, NavItemMotion.Fold)
        }
    }
    val labelAlpha by androidx.compose.animation.core.animateFloatAsState(
        if (expanded) 1f else 0f,
        if (reduced) snap() else if (expanded) androidx.compose.animation.core.tween(160, delayMillis = 90) else androidx.compose.animation.core.tween(70),
        label = "navItemLabel",
    )
    // Read in composition only through here, so the place recomposes when the label comes or goes,
    // not on every frame of the animation.
    val showLabel by remember { androidx.compose.runtime.derivedStateOf { open.value > 0f || labelAlpha > 0f } }
    val cellPadding = (FloatingNavBarDefaults.ItemWidth - 24.dp) / 2
    // The label's room (gap and text) at full width, measured as it lays out.
    val labelRoomPx = remember { floatArrayOf(0f) }
    Row(
        modifier
            .fillMaxHeight()
            // The capsule, drawn unclipped: wider than the place by the bounce's lead on the layout
            // (spread to both sides, at most the bar's padding each way so it never pokes past the
            // bar's ends), so it overshoots and settles while the place does not.
            .drawBehind {
                val frac = highlight.coerceIn(0f, 1f)
                if (!tracking && frac > 0f) {
                    val most = FloatingNavBarDefaults.Padding.toPx() * 2
                    val extra = ((bounce.value - open.value) * (labelRoomPx[0] + 2 * (16.dp - cellPadding).toPx())).coerceIn(-most, most)
                    drawRoundRect(
                        colours.indicator.copy(alpha = colours.indicator.alpha * frac),
                        topLeft = Offset(-extra / 2f, 0f),
                        size = Size(size.width + extra, size.height),
                        cornerRadius = CornerRadius(size.height / 2f),
                    )
                }
            }
            .clip(CircleShape)
            .selectable(selected = selected, onClick = onClick, role = Role.Tab, interactionSource = interactions, indication = ripple())
            .semantics { contentDescription = label }
            .testTag("navBar." + item.id)
            .layout { measurable, constraints ->
                // Side padding from the cell's to the capsule's as the place opens.
                val pad = (lerp(cellPadding, 16.dp, open.value).toPx() + extraWidth.value / 2).roundToInt()
                val placeable = measurable.measure(constraints.offset(horizontal = -pad * 2))
                layout(placeable.width + pad * 2, placeable.height) { placeable.place(pad, 0) }
            },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // The press dips the icon and label, never the capsule: its height stays put and only its
        // width springs.
        Row(Modifier.graphicsLayer { val s = press.value; scaleX = s; scaleY = s }, verticalAlignment = Alignment.CenterVertically) {
            NavItemIcon(item, selected, tint = content, modifier = Modifier.size(24.dp).graphicsLayer { val s = iconPop.value; scaleX = s; scaleY = s })
            if (expanded || showLabel) {
                Row(
                    Modifier
                        .clipToBounds()
                        .layout { measurable, constraints ->
                            // Laid out at full width, shown as much as the place is open (from the
                            // icon's side, so mirrored in RTL).
                            val placeable = measurable.measure(constraints.copy(minWidth = 0))
                            labelRoomPx[0] = placeable.width.toFloat()
                            val shown = (placeable.width * open.value.coerceIn(0f, 1f)).roundToInt()
                            layout(shown, placeable.height) { placeable.placeRelative(0, 0) }
                        }
                        .graphicsLayer { alpha = labelAlpha },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Spacer(Modifier.width(8.dp))
                    Text(
                        label,
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = content,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = labelMax).clearAndSetSemantics { },
                    )
                }
            }
        }
    }
}

/** The floating bar's springs: the selected capsule's bounce (the press dip is [app.hocket.ui.theme.PressScale]). */
private object NavItemMotion {
    const val POP_FROM = 0.84f
    val Pop = spring<Float>(dampingRatio = 0.42f, stiffness = 380f)
    /** The place opening round its label: critically damped, so the bar never grows past its width. */
    val Grow = spring<Float>(dampingRatio = 1f, stiffness = 420f)
    /** The capsule's drawn width as it opens: underdamped, so it overshoots and settles. */
    val Bounce = spring<Float>(dampingRatio = 0.6f, stiffness = 420f)
    val Fold = spring<Float>(dampingRatio = 1f, stiffness = 600f)
}

/** The bar's colours: its pill, the selected capsule, and the selected and other places' content. */
@androidx.compose.runtime.Immutable
internal data class NavBarColours(val container: Color, val indicator: Color, val selected: Color, val unselected: Color)

private const val NAV_BAR_CROSSFADE_STEPS = 5

/**
 * The bar in [scheme]'s colours, crossfading in [NAV_BAR_CROSSFADE_STEPS] quantized steps over
 * [Motion.COLOUR_MS] instead of recomposing every frame (60-120 fps) on every track skip.
 */
@Composable
private fun navBarColours(scheme: ColorScheme): NavBarColours {
    val dark = app.hocket.ui.theme.LocalDarkTheme.current
    val reduced = LocalReducedMotion.current
    val target = remember(scheme, dark) {
        NavBarColours(
            container = lerp(if (dark) scheme.surfaceContainer else scheme.surfaceContainerHigh, scheme.primaryContainer, if (dark) 0.3f else 0.2f),
            indicator = if (dark) app.hocket.ui.player.miniContainer(scheme, dark) else scheme.primaryContainer,
            selected = if (dark) scheme.primary else scheme.onPrimaryContainer,
            unselected = scheme.onSurfaceVariant,
        )
    }
    var from by remember { androidx.compose.runtime.mutableStateOf(target) }
    var to by remember { androidx.compose.runtime.mutableStateOf(target) }
    val progress = remember { androidx.compose.animation.core.Animatable(1f) }
    androidx.compose.runtime.LaunchedEffect(target, reduced) {
        if (target == to) return@LaunchedEffect
        val cur = lerpNavBarColours(from, to, progress.value)
        if (reduced) {
            from = target; to = target; progress.snapTo(1f)
            return@LaunchedEffect
        }
        from = cur; to = target
        progress.snapTo(0f)
        progress.animateTo(1f, androidx.compose.animation.core.tween(app.hocket.ui.theme.Motion.COLOUR_MS))
        from = target
    }
    val step by remember {
        androidx.compose.runtime.derivedStateOf {
            (progress.value * NAV_BAR_CROSSFADE_STEPS).roundToInt().coerceIn(0, NAV_BAR_CROSSFADE_STEPS)
        }
    }
    return remember(from, to, step) {
        when (step) {
            0 -> from
            NAV_BAR_CROSSFADE_STEPS -> to
            else -> lerpNavBarColours(from, to, step / NAV_BAR_CROSSFADE_STEPS.toFloat())
        }
    }
}

private fun lerpNavBarColours(a: NavBarColours, b: NavBarColours, t: Float): NavBarColours = NavBarColours(
    container = lerp(a.container, b.container, t),
    indicator = lerp(a.indicator, b.indicator, t),
    selected = lerp(a.selected, b.selected, t),
    unselected = lerp(a.unselected, b.unselected, t),
)

internal object FloatingNavBarDefaults {
    val PillHeight: Dp = 56.dp
    /** Room around the places inside the pill. */
    val Padding: Dp = 4.dp
    /** An unselected place's width (the pill's inner height, 48 dp, is every place's height). */
    val ItemWidth: Dp = 48.dp
    val SideMargin: Dp = HeroGeometry.MINI_MARGIN
    val BottomMargin: Dp = 8.dp
    val Elevation: Dp = 8.dp
    /** The bar's height above the system navigation bar: the pill and its bottom margin. */
    val Height: Dp = PillHeight + BottomMargin
}

