package app.hocket.ui.lyrics

import android.graphics.Bitmap
import android.view.View
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.AnchoredDraggableDefaults
import androidx.compose.foundation.gestures.AnchoredDraggableState
import androidx.compose.foundation.gestures.DraggableAnchors
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.anchoredDraggable
import androidx.compose.foundation.gestures.animateTo
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import app.hocket.R
import app.hocket.core.ArtworkSizes
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.TrackSummary
import app.hocket.share.ShareImages
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.brand.Lockup
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.ChoiceRow
import app.hocket.ui.components.DragSelectCallbacks
import app.hocket.ui.components.ProvideDragSelectHost
import app.hocket.ui.components.lazyListDragSelect
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.player.artworkSeed
import app.hocket.ui.theme.Motion
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import app.hocket.ui.theme.fromArtwork

/** Lines a card can hold: past this it stops reading as a quote. */
internal const val MAX_SHARED_LINES = 6

/** A held lyric line's drawn screen bounds, for the share card to emerge from and return to. */
@Immutable
internal class SourceLine(val bounds: Rect)

/**
 * A long-press (or press-and-hold drag) on lyric [lines] (at least one, anchored at [anchorLine]).
 * [source] says where those lines sit on screen now (null once scrolled away): the card emerges
 * from there on open and returns there on close if still visible.
 */
@Immutable
internal class LyricsShareRequest(
    val lines: Set<Int>,
    val anchorLine: Int = lines.minOrNull() ?: 0,
    val source: () -> SourceLine?,
) {
    constructor(line: Int, source: () -> SourceLine?) : this(setOf(line), line, source)
}

internal enum class CardBackground { Artwork, Colour }
internal enum class CardAlign { Start, Centre }
internal enum class CardShape(val ratio: Float) { Square(1f), Tall(9f / 16f) }

/** How the card looks; the share screen's options. */
@Immutable
internal data class LyricsCardStyle(
    val background: CardBackground = CardBackground.Artwork,
    val align: CardAlign = CardAlign.Start,
    val shape: CardShape = CardShape.Square,
)

/** Where [coords] sit on screen (window bounds plus the window's origin), or null once detached. */
internal fun screenBounds(view: View, coords: LayoutCoordinates?): Rect? {
    if (coords == null || !coords.isAttached) return null
    val origin = IntArray(2).also { view.rootView.getLocationOnScreen(it) }
    return coords.boundsInWindow().translate(origin[0].toFloat(), origin[1].toFloat())
}

/**
 * Toggles lyric [index] in [selected]: never below one line, never past [MAX_SHARED_LINES]. A line
 * that would go past the cap is ignored.
 */
internal fun toggleSharedLine(selected: Set<Int>, index: Int): Set<Int> = when {
    index in selected -> if (selected.size > 1) selected - index else selected
    selected.size < MAX_SHARED_LINES -> selected + index
    else -> selected
}

/**
 * Selects a contiguous range of pickable lyric line indices from [anchorLine] toward [currentLine],
 * skipping blank (or non-pickable) lines and capping at [maxLines]. Moving [currentLine] back
 * toward [anchorLine] shrinks the range and deselects lines outside it.
 */
internal fun dragSharedLineRange(
    doc: Lyrics,
    anchorLine: Int,
    currentLine: Int,
    isPickable: (Int) -> Boolean = { i -> doc.lines.getOrNull(i)?.text?.isNotBlank() == true },
    maxLines: Int = MAX_SHARED_LINES,
): Set<Int> {
    if (anchorLine !in doc.lines.indices || !isPickable(anchorLine) || maxLines <= 0) return emptySet()
    val result = LinkedHashSet<Int>(maxLines)
    val step = if (currentLine >= anchorLine) 1 else -1
    var i = anchorLine
    while (i in doc.lines.indices) {
        if (isPickable(i)) {
            result.add(i)
            if (result.size >= maxLines) break
        }
        if (i == currentLine) break
        i += step
    }
    return result
}

/**
 * Applies a drag-selection range over [pickableIndices] against a pre-drag [base] selection,
 * keeping the resulting set within `1..[maxLines]`.
 */
internal fun applySharedLineDragRange(
    base: Set<Int>,
    pickableIndices: List<Int>,
    anchorPos: Int,
    currentPos: Int,
    targetSelected: Boolean,
    maxLines: Int = MAX_SHARED_LINES,
): Set<Int> {
    if (anchorPos !in pickableIndices.indices || currentPos !in pickableIndices.indices) return base
    val step = if (currentPos >= anchorPos) 1 else -1
    if (targetSelected) {
        val next = LinkedHashSet(base)
        var pos = anchorPos
        while (pos in pickableIndices.indices) {
            if (next.size >= maxLines) break
            next.add(pickableIndices[pos])
            if (pos == currentPos) break
            pos += step
        }
        return next
    } else {
        val remaining = LinkedHashSet(base)
        var pos = anchorPos
        while (pos in pickableIndices.indices && remaining.size > 1) {
            val id = pickableIndices[pos]
            if (id in remaining) remaining.remove(id)
            if (pos == currentPos) break
            pos += step
        }
        return remaining
    }
}

/** The exported card's width in pixels, whatever its size on screen. */
private const val EXPORT_WIDTH_PX = 1080f

private enum class ShareSheetAt { Hidden, Open }

private enum class ShareTransition { Opening, Settled, DismissingDrawer, DismissingToLine }

/**
 * Whether closing via Close, back, or the scrim should animate the card back toward the held line
 * (rather than sliding and fading away like a plain drawer): only when motion is enabled, the held
 * line is still visibly on screen and selected, and the user has not already dragged the drawer
 * down (closing mid-open still reverses smoothly back to the line).
 */
internal fun shouldReturnToLine(
    hasSource: Boolean,
    lineSelected: Boolean,
    reducedMotion: Boolean,
    opening: Boolean,
    sheetOffset: Float,
): Boolean = !reducedMotion && hasSource && lineSelected && (opening || sheetOffset < 1f)

/**
 * The lyrics share drawer, from a long-press on a lyric line: a card (album art, title and artist
 * at the top, the chosen lines, the app's icon and name at the bottom, over the player's blurred
 * artwork) with a swipeable bottom drawer of options (which lines, background, alignment, shape)
 * and Save / Share below it.
 *
 * On open, the card emerges smoothly from the held line's position while the drawer glides up from
 * the bottom. Dragging down anywhere on the drawer, handle, or card swipes the drawer away
 * smoothly. Closing via Close, back, or the scrim returns the card toward the held line only if
 * that line is still visibly on screen and selected; if it has scrolled away, the drawer simply
 * slides and fades out instead of animating back to an old spot.
 */
@Composable
internal fun LyricsShareDialog(
    doc: Lyrics,
    track: TrackSummary,
    request: LyricsShareRequest,
    onDismiss: () -> Unit,
) {
    val reducedMotion = LocalReducedMotion.current
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val density = LocalDensity.current
    val sheetState = remember { AnchoredDraggableState(ShareSheetAt.Hidden) }
    val openSpec: AnimationSpec<Float> = remember(reducedMotion) {
        if (reducedMotion) snap() else spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = 460f, visibilityThreshold = 0.5f)
    }
    val flingSpec: AnimationSpec<Float> = remember(reducedMotion) {
        if (reducedMotion) snap() else spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = 700f, visibilityThreshold = 0.5f)
    }
    // Where the card emerges from (and returns to on button/scrim close when still visible on screen).
    var from by remember { mutableStateOf(request.source()) }
    var mode by remember { mutableStateOf(ShareTransition.Opening) }
    var sheetH by remember { mutableIntStateOf(0) }
    var opened by remember { mutableStateOf(false) }
    var closing by remember { mutableStateOf(false) }
    var dismissed by remember { mutableStateOf(false) }
    var selected by remember(request) {
        val initial = request.lines.filter { it in doc.lines.indices && doc.lines[it].text.isNotBlank() }.toSet()
        mutableStateOf(initial.ifEmpty { setOf(request.anchorLine) })
    }
    var style by remember { mutableStateOf(LyricsCardStyle()) }
    var target by remember { mutableStateOf<Rect?>(null) }
    var busy by remember { mutableStateOf(false) }
    var recordingExport by remember { mutableStateOf(false) }
    // The card's recording; created in the dialog's window, recorded only when exporting.
    val layerRef = remember { arrayOfNulls<GraphicsLayer>(1) }
    val name = remember(track.title) { ShareImages.fileName(track.title) }
    val failed = stringResource(R.string.lyrics_share_failed)
    val saved = stringResource(R.string.lyrics_share_saved)
    val savedDocument = stringResource(R.string.lyrics_share_saved_document)
    val chooserTitle = stringResource(R.string.lyrics_share)
    fun toast(text: String) = Toast.makeText(context, text, Toast.LENGTH_SHORT).show()

    fun sheetOffset(): Float {
        val dist = sheetH.toFloat()
        if (dist <= 0f) return 0f
        val offset = sheetState.offset
        return if (offset.isNaN()) (if (sheetState.currentValue == ShareSheetAt.Open) 0f else dist) else offset.coerceAtLeast(0f)
    }

    fun openProgress(): Float {
        val dist = sheetH.toFloat()
        if (dist <= 0f) return 0f
        return (1f - sheetOffset() / dist).coerceIn(0f, 1f)
    }

    fun finishDismiss() {
        if (!dismissed) {
            dismissed = true
            onDismiss()
        }
    }

    val close: () -> Unit = {
        if (!closing) {
            closing = true
            val liveSource = request.source()
            val canReturnToLine = shouldReturnToLine(
                hasSource = liveSource != null,
                lineSelected = request.lines.any { it in selected },
                reducedMotion = reducedMotion,
                opening = mode == ShareTransition.Opening,
                sheetOffset = sheetOffset(),
            )
            from = if (canReturnToLine) liveSource else null
            mode = if (canReturnToLine) ShareTransition.DismissingToLine else ShareTransition.DismissingDrawer
            scope.launch {
                try {
                    if (sheetState.anchors.hasPositionFor(ShareSheetAt.Hidden)) {
                        sheetState.animateTo(ShareSheetAt.Hidden, openSpec)
                    }
                } finally {
                    finishDismiss()
                }
            }
        }
    }

    // Before Android 10 the image goes to a document the user picks (MediaStore needs a permission).
    var pending by remember { mutableStateOf<Bitmap?>(null) }
    val createDocument = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("image/png")) { uri ->
        val bitmap = pending
        pending = null
        if (uri != null && bitmap != null) scope.launch { toast(if (ShareImages.writeTo(context, uri, bitmap)) savedDocument else failed) }
    }

    fun withImage(block: suspend (Bitmap) -> Unit) {
        val layer = layerRef[0]
        if (busy || layer == null || closing || mode != ShareTransition.Settled) return
        busy = true
        scope.launch {
            try {
                recordingExport = true
                withFrameNanos { }
                withFrameNanos { }
                val bitmap = layer.toImageBitmap().asAndroidBitmap()
                recordingExport = false
                block(bitmap)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // No image, no room to write it, or no app to take it.
                toast(failed)
            } finally {
                recordingExport = false
                busy = false
            }
        }
    }

    val velocityThreshold = with(density) { 125.dp.toPx() }
    suspend fun settleDrag(velocity: Float) {
        val at = sheetState.offset
        val dist = sheetH.toFloat()
        if (at.isNaN() || dist <= 0f || sheetState.isAnimationRunning || closing || !opened) return
        if (at <= 0.5f) return
        if (at >= dist - 0.5f) {
            closing = true
            from = null
            mode = ShareTransition.DismissingDrawer
            finishDismiss()
            return
        }
        val dismiss = velocity > velocityThreshold || (velocity >= -velocityThreshold && at > dist * 0.35f)
        if (dismiss) {
            closing = true
            from = null
            mode = ShareTransition.DismissingDrawer
            try {
                sheetState.animateTo(ShareSheetAt.Hidden, flingSpec)
            } finally {
                finishDismiss()
            }
        } else {
            sheetState.animateTo(ShareSheetAt.Open, flingSpec)
        }
    }
    val followDrag = remember(sheetState) {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset =
                if (opened && !closing && source == NestedScrollSource.UserInput && available.y < 0f && !sheetState.offset.isNaN() && sheetState.offset > 0f) {
                    Offset(0f, sheetState.dispatchRawDelta(available.y))
                } else Offset.Zero

            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset =
                if (opened && !closing && source == NestedScrollSource.UserInput && available.y > 0f) {
                    Offset(0f, sheetState.dispatchRawDelta(available.y))
                } else Offset.Zero

            override suspend fun onPreFling(available: Velocity): Velocity =
                if (opened && !closing && available.y < 0f && !sheetState.offset.isNaN() && sheetState.offset > 0.5f) {
                    settleDrag(available.y); available
                } else Velocity.Zero

            override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
                if (opened && !closing) settleDrag(available.y)
                return available
            }
        }
    }
    val fling = AnchoredDraggableDefaults.flingBehavior(
        state = sheetState,
        positionalThreshold = { d -> d * 0.35f },
        animationSpec = flingSpec,
    )

    LaunchedEffect(sheetH) {
        if (sheetH <= 0) return@LaunchedEffect
        val dist = sheetH.toFloat()
        sheetState.updateAnchors(
            DraggableAnchors {
                ShareSheetAt.Open at 0f
                ShareSheetAt.Hidden at dist
            },
            sheetState.targetValue,
        )
    }

    val ready = sheetH > 0 && target != null && sheetState.anchors.hasPositionFor(ShareSheetAt.Open)
    LaunchedEffect(ready) {
        if (!ready || opened || closing) return@LaunchedEffect
        try {
            sheetState.animateTo(ShareSheetAt.Open, openSpec)
        } finally {
            if (!closing) {
                opened = true
                mode = ShareTransition.Settled
            }
        }
    }

    LaunchedEffect(sheetState) {
        snapshotFlow { sheetState.settledValue }.collect { value ->
            if (value == ShareSheetAt.Open && !closing) {
                opened = true
                mode = ShareTransition.Settled
            } else if (opened && value == ShareSheetAt.Hidden) {
                finishDismiss()
            }
        }
    }

    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        // Disable the system dialog window dim & enter/exit fade so our drawer owns every frame.
        val dialogView = LocalView.current
        SideEffect {
            (dialogView.parent as? DialogWindowProvider)?.window?.let { w ->
                w.setDimAmount(0f)
                w.setWindowAnimations(0)
            }
        }
        val layer = rememberGraphicsLayer()
        SideEffect { layerRef[0] = layer }
        val shown = Modifier.graphicsLayer { alpha = openProgress() }
        val cardInFlight = (mode == ShareTransition.Opening || mode == ShareTransition.DismissingToLine) && from != null
        Box(
            Modifier
                .fillMaxSize()
                .nestedScroll(followDrag)
                .anchoredDraggable(sheetState, Orientation.Vertical, enabled = ready && !closing, flingBehavior = fling)
                .testTag("lyrics.share"),
        ) {
            Box(
                Modifier.fillMaxSize()
                    .then(shown)
                    .background(Color.Black.copy(alpha = 0.72f))
                    // A tap outside closes; not an accessibility node (Close and back do the same).
                    .pointerInput(Unit) { detectTapGestures { close() } },
            )
            BoxWithConstraints(Modifier.fillMaxSize().statusBarsPadding()) {
                val optionsMax = maxHeight * 0.6f
                Column(Modifier.fillMaxSize()) {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 4.dp)
                            .graphicsLayer {
                                val p = openProgress()
                                alpha = ((p - 0.15f) / 0.85f).coerceIn(0f, 1f)
                                translationY = (1f - p) * -16.dp.toPx()
                            }
                            .consumeTaps(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        IconButton(onClick = close, modifier = Modifier.testTag("lyrics.share.close")) {
                            Icon(HocketIcons.Filled.Close, stringResource(R.string.lyrics_share_close), tint = Color.White)
                        }
                        Text(stringResource(R.string.lyrics_share), style = MaterialTheme.typography.titleLarge, color = Color.White, modifier = Modifier.semantics { heading() })
                    }
                    val ratio by animateFloatAsState(style.shape.ratio, if (reducedMotion) snap() else Motion.mode, label = "cardRatio")
                    Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 32.dp, vertical = 16.dp), contentAlignment = Alignment.Center) {
                        val view = LocalView.current
                        val lines = remember(doc, selected) { doc.lines.filterIndexed { i, _ -> i in selected } }
                        Box(Modifier.aspectRatio(ratio).onGloballyPositioned { target = screenBounds(view, it) }.consumeTaps()) {
                            LyricsCard(
                                track, lines, style, layer,
                                recordExport = recordingExport,
                                modifier = Modifier.fillMaxSize().graphicsLayer {
                                    val p = openProgress()
                                    val start = from?.bounds
                                    val to = target
                                    if (cardInFlight && start != null && to != null && to.width > 0f && to.height > 0f) {
                                        val s = lerp(0.72f, 1f, p)
                                        scaleX = s; scaleY = s
                                        translationX = lerp((start.center.x - to.center.x) * 0.5f, 0f, p)
                                        translationY = lerp(start.center.y - to.center.y, 0f, p)
                                        alpha = (p / 0.45f).coerceIn(0f, 1f)
                                    } else {
                                        val s = lerp(0.90f, 1f, p)
                                        scaleX = s; scaleY = s
                                        translationY = sheetOffset() * 0.45f
                                        alpha = p
                                    }
                                },
                            )
                        }
                    }
                    ShareOptions(
                        doc, selected, style,
                        onToggle = { selected = toggleSharedLine(selected, it) },
                        onSelectedChange = { selected = it },
                        onStyle = { change -> style = change(style) },
                        busy = busy,
                        onSave = {
                            withImage { bitmap ->
                                if (ShareImages.canSaveToPictures) {
                                    toast(if (ShareImages.saveToPictures(context, bitmap, name)) saved else failed)
                                } else {
                                    pending = bitmap
                                    createDocument.launch(name)
                                }
                            }
                        },
                        onShare = { withImage { ShareImages.share(context, it, name, chooserTitle) } },
                        initialLine = request.lines.minOrNull() ?: request.anchorLine,
                        modifier = Modifier
                            .heightIn(max = optionsMax)
                            .onSizeChanged { sheetH = it.height }
                            .graphicsLayer {
                                // Slides 1:1 with the anchored drawer offset (never lifting past 0).
                                translationY = if (sheetH <= 0) size.height else sheetOffset()
                            }
                            .consumeTaps(),
                    )
                }
            }
        }
    }
}

/** Blocks taps from reaching the sibling scrim behind this node without stealing drags from [anchoredDraggable]. */
private fun Modifier.consumeTaps(): Modifier = pointerInput(Unit) { }

/**
 * The shareable card. Every size is relative to the card's width (a 320 dp reference, 250 dp when
 * tall), so the exported image looks the same at any card size and ignores the font scale. Also
 * recorded into [layer] at [EXPORT_WIDTH_PX] wide (and drawn from it, scaled down): what Save and
 * Share export.
 */
@Composable
internal fun LyricsCard(
    track: TrackSummary,
    lines: List<LyricLine>,
    style: LyricsCardStyle,
    layer: GraphicsLayer?,
    modifier: Modifier = Modifier,
    recordExport: Boolean = false,
) {
    val cardLabel = stringResource(R.string.lyrics_share_card_a11y, lines.joinToString(" ") { it.text })
    BoxWithConstraints(
        modifier
            .let { m ->
                if (layer == null || !recordExport) m else m.drawWithContent {
                    val k = (EXPORT_WIDTH_PX / size.width).coerceAtLeast(1f)
                    layer.record(size = IntSize(kotlin.math.ceil(size.width * k).toInt(), kotlin.math.ceil(size.height * k).toInt())) {
                        scale(k, k, pivot = Offset.Zero) { this@drawWithContent.drawContent() }
                    }
                    scale(1f / k, 1f / k, pivot = Offset.Zero) { drawLayer(layer) }
                }
            }
            .clip(RoundedCornerShape(percent = 7))
            .testTag("lyrics.share.card")
            // One node: the lines once, not the description and then each line again.
            .clearAndSetSemantics { contentDescription = cardLabel },
    ) {
        // The tall card is narrower for its height: sized against a narrower reference, so its
        // content is not lost in the space (the lines still shrink to fit).
        val unit = maxWidth / if (style.shape == CardShape.Tall) 250.dp else 320.dp
        val density = LocalDensity.current
        fun textSize(dp: Dp) = with(density) { (dp * unit).toSp() }
        fun d(dp: Dp) = dp * unit

        when (style.background) {
            CardBackground.Artwork -> {
                Box(Modifier.matchParentSize().background(Color.Black))
                LyricsBackground(track.coverArt, animated = false, visible = false, modifier = Modifier.matchParentSize(), tag = "lyrics.share.background")
            }
            CardBackground.Colour -> {
                val seed = artworkSeed(track.coverArt).value.fromArtwork ?: Color.DarkGray
                Box(Modifier.matchParentSize().background(Brush.verticalGradient(0f to seed, 1f to lerp(seed, Color.Black, 0.55f))))
                // The lyrics scrim's rule: enough black for white text over the brightest part (the top).
                val scrim = remember(seed) { LyricsContrast.scrimAlpha(seed) }
                Box(Modifier.matchParentSize().background(Color.Black.copy(alpha = scrim)))
            }
        }

        val centred = style.align == CardAlign.Centre
        val textAlign = if (centred) TextAlign.Center else TextAlign.Start
        // The lines at the largest size (up to 1x) that fits between the header and the footer.
        val measurer = rememberTextMeasurer()
        val widthPx = constraints.maxWidth - with(density) { d(48.dp).roundToPx() }
        val roomPx = constraints.maxHeight - with(density) { d(48.dp + 52.dp + 22.dp + 32.dp).roundToPx() }
        fun lineStyle(line: LyricLine, fit: Float): TextStyle {
            val base = if (line.background) 18.dp else 26.dp
            return TextStyle(fontSize = textSize(base * fit), lineHeight = textSize(base * fit * 1.2f), fontWeight = if (line.background) FontWeight.Medium else FontWeight.Bold, textAlign = textAlign)
        }
        val fit = remember(lines, widthPx, roomPx, textAlign, unit) {
            if (widthPx <= 0 || roomPx <= 0) return@remember 0.4f
            val gap = with(density) { d(8.dp).roundToPx() }
            var f = 1f
            while (f > 0.4f) {
                val height = lines.sumOf { measurer.measure(it.text, lineStyle(it, f), constraints = Constraints(maxWidth = widthPx)).size.height } + gap * (lines.size - 1)
                if (height <= roomPx) break
                f -= 0.05f
            }
            f
        }
        Column(Modifier.matchParentSize().padding(d(24.dp)), horizontalAlignment = if (centred) Alignment.CenterHorizontally else Alignment.Start) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Artwork(track.coverArt, ArtworkSizes.GRID, null, Modifier.size(d(52.dp)), RoundedCornerShape(d(10.dp)))
                Spacer(Modifier.width(d(12.dp)))
                Column(Modifier.weight(1f, fill = false)) {
                    Text(track.title, style = TextStyle(fontSize = textSize(17.dp), fontWeight = FontWeight.Bold, lineHeight = textSize(21.dp)), color = Color.White, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    track.artist?.let { Text(it, style = TextStyle(fontSize = textSize(14.dp), lineHeight = textSize(18.dp)), color = LyricsContrast.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                }
            }
            Column(
                Modifier.weight(1f).fillMaxWidth().padding(vertical = d(16.dp)),
                verticalArrangement = Arrangement.spacedBy(d(8.dp), Alignment.CenterVertically),
                horizontalAlignment = if (centred) Alignment.CenterHorizontally else Alignment.Start,
            ) {
                lines.forEach { line ->
                    val lineStyle = lineStyle(line, fit)
                    val color = if (line.background) LyricsContrast.secondary else Color.White
                    Text(line.text, style = lineStyle, color = color, modifier = Modifier.fillMaxWidth())
                }
            }
            // The brand's lockup in white (docs/brand.md): the bare wave and the word mark.
            Lockup(fontSize = d(15.dp))
        }
    }
}


/** What goes on the card and the Save / Share buttons. */
@Composable
private fun ShareOptions(
    doc: Lyrics,
    selected: Set<Int>,
    style: LyricsCardStyle,
    onToggle: (Int) -> Unit,
    onSelectedChange: (Set<Int>) -> Unit,
    onStyle: ((LyricsCardStyle) -> LyricsCardStyle) -> Unit,
    busy: Boolean,
    onSave: () -> Unit,
    onShare: () -> Unit,
    initialLine: Int,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier.fillMaxWidth().testTag("lyrics.share.drawer"),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shadowElevation = 8.dp,
    ) {
        Column(Modifier.fillMaxWidth()) {
            // Proper drawer handle outside the scroll container so dragging it always moves the drawer.
            Box(Modifier.fillMaxWidth().height(28.dp).testTag("lyrics.share.handle"), contentAlignment = Alignment.Center) {
                Box(Modifier.size(width = 32.dp, height = 4.dp).clip(RoundedCornerShape(2.dp)).background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)))
            }
            Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(top = 4.dp, bottom = 12.dp).testTag("lyrics.share.options")) {
            Text(stringResource(R.string.lyrics_share_lines, MAX_SHARED_LINES), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 24.dp))
            val pickable = remember(doc) { doc.lines.withIndex().filter { it.value.text.isNotBlank() } }
            val pickableIndices = remember(pickable) { pickable.map { it.index } }
            val start = remember(doc, initialLine) { (pickable.indexOfFirst { it.index == initialLine } - 1).coerceAtLeast(0) }
            val listState = rememberLazyListState(initialFirstVisibleItemIndex = start)
            val haptics = LocalHapticFeedback.current
            val latestSelected by androidx.compose.runtime.rememberUpdatedState(selected)
            val latestOnSelectedChange by androidx.compose.runtime.rememberUpdatedState(onSelectedChange)
            val shareDragSelect = remember(pickableIndices, haptics) {
                object : DragSelectCallbacks {
                    private var base = emptySet<Int>()
                    private var targetSelected = true
                    private var lastApplied = emptySet<Int>()

                    override fun isSelectable(lazyIndex: Int): Boolean = lazyIndex in pickableIndices.indices

                    override fun onStart(anchorIndex: Int): Boolean {
                        val lineIdx = pickableIndices.getOrNull(anchorIndex) ?: return false
                        base = latestSelected
                        targetSelected = lineIdx !in base
                        // Decline a no-op drag when already at the cap or holding the sole selected line.
                        if (targetSelected && base.size >= MAX_SHARED_LINES) return false
                        if (!targetSelected && base.size <= 1) return false
                        val next = applySharedLineDragRange(base, pickableIndices, anchorIndex, anchorIndex, targetSelected)
                        if (next == base) return false
                        lastApplied = next
                        latestOnSelectedChange(next)
                        return true
                    }

                    override fun onRangeChange(anchorIndex: Int, currentIndex: Int) {
                        val next = applySharedLineDragRange(base, pickableIndices, anchorIndex, currentIndex, targetSelected)
                        if (next != lastApplied) {
                            lastApplied = next
                            latestOnSelectedChange(next)
                            haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
                        }
                    }

                    override fun onEnd(cancelled: Boolean) {
                        lastApplied = emptySet()
                    }
                }
            }
            ProvideDragSelectHost { dragHost ->
                LazyColumn(
                    Modifier.fillMaxWidth().heightIn(max = 168.dp)
                        .lazyListDragSelect(
                            listState = listState,
                            host = dragHost,
                            callbacks = shareDragSelect,
                            hotZone = 40.dp,
                            maxScrollSpeed = 600.dp,
                        )
                        .testTag("lyrics.share.lines"),
                    state = listState,
                ) {
                    items(pickable, key = { it.index }) { (i, line) ->
                        val on = i in selected
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                .toggleable(value = on, role = Role.Checkbox, onValueChange = {
                                    val next = toggleSharedLine(selected, i)
                                    val feedback = when {
                                        next == selected -> HapticFeedbackType.Reject
                                        on -> HapticFeedbackType.ToggleOff
                                        else -> HapticFeedbackType.ToggleOn
                                    }
                                    haptics.performHapticFeedback(feedback)
                                    onToggle(i)
                                })
                                .padding(horizontal = 24.dp, vertical = 8.dp)
                                .testTag("lyrics.share.line.$i"),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                                if (on) Icon(HocketIcons.Filled.Check, null, tint = MaterialTheme.colorScheme.primary)
                            }
                            Spacer(Modifier.width(12.dp))
                            Text(line.text, style = MaterialTheme.typography.bodyLarge, color = if (on) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
            Column(Modifier.padding(horizontal = 24.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OptionRow(stringResource(R.string.lyrics_share_background)) {
                    ChoiceRow(
                        listOf(CardBackground.Artwork to stringResource(R.string.lyrics_share_background_artwork), CardBackground.Colour to stringResource(R.string.lyrics_share_background_colour)),
                        isSelected = { it == style.background }, onSelect = { v -> onStyle { it.copy(background = v) } },
                    )
                }
                OptionRow(stringResource(R.string.lyrics_share_align)) {
                    ChoiceRow(
                        listOf(CardAlign.Start to stringResource(R.string.lyrics_share_align_start), CardAlign.Centre to stringResource(R.string.lyrics_share_align_centre)),
                        isSelected = { it == style.align }, onSelect = { v -> onStyle { it.copy(align = v) } },
                    )
                }
                OptionRow(stringResource(R.string.lyrics_share_shape)) {
                    ChoiceRow(
                        listOf(CardShape.Square to stringResource(R.string.lyrics_share_shape_square), CardShape.Tall to stringResource(R.string.lyrics_share_shape_tall)),
                        isSelected = { it == style.shape }, onSelect = { v -> onStyle { it.copy(shape = v) } },
                    )
                }
            }
            Row(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                FilledTonalButton(onClick = onSave, enabled = !busy, modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("lyrics.share.save")) {
                    Icon(HocketIcons.Filled.Download, null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.lyrics_share_save))
                }
                Button(onClick = onShare, enabled = !busy, modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("lyrics.share.send")) {
                    Icon(HocketIcons.Filled.Share, null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.lyrics_share_send))
                }
            }
            }
        }
    }
}

/** A labelled option: the label above its choices. */
@Composable
private fun OptionRow(label: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        content()
    }
}
