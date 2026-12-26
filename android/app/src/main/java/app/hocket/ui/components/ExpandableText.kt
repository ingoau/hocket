package app.hocket.ui.components

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.ResolvedTextDirection
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import app.hocket.R
import kotlin.math.ceil
import kotlin.math.roundToInt

/**
 * A card's worth of long text (an album's notes, an artist's biography), under an optional [title]:
 * its first [lines] rows, the last fading out under "More" at its end, and the rest once tapped,
 * with "Less" beside the last row (or under it, where that row is full). Tapping anywhere on it
 * toggles, so give it the whole card, with the card's [padding]. Text that fits is just text.
 *
 * Accessibility: the title is a heading of its own, the text one item whose click says "More" or "Less".
 */
@Composable
fun ExpandableText(
    text: String,
    modifier: Modifier = Modifier,
    title: String? = null,
    padding: PaddingValues = PaddingValues(0.dp),
    lines: Int = 3,
    style: TextStyle = MaterialTheme.typography.bodyMedium,
    color: Color = MaterialTheme.colorScheme.onSurfaceVariant,
) {
    val words = remember(text) { text.trim() }
    // Which text was opened, not only that one was: another in its place (the next song's album) starts closed.
    var openedText by rememberSaveable { mutableStateOf<Int?>(null) }
    val expanded = openedText == words.hashCode()
    var overflows by remember(words) { mutableStateOf(false) }
    val open = key(words) { animateFloatAsState(if (expanded) 1f else 0f, tween(PAGE_MS, easing = FastOutSlowInEasing), label = "expandableText") }
    val toggle = stringResource(if (expanded) R.string.detail_notes_less else R.string.detail_notes_more)
    val tap = if (overflows) Modifier.clickable(onClickLabel = toggle) { openedText = if (expanded) null else words.hashCode() } else Modifier.semantics(mergeDescendants = true) { }
    Column(modifier.fillMaxWidth().then(tap).padding(padding)) {
        // Merging on its own keeps it out of the card's item, where a heading can't be found.
        if (title != null) Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(bottom = 8.dp).semantics(mergeDescendants = true) { heading() })
        ClampedText(words, lines, style = style, color = color, open = { open.value }, onOverflow = { overflows = it })
    }
}

/**
 * [text] cut after its first [lines] rows, "More" at the end of the last one with the text fading
 * out under it, and opening to all of it as [open] goes from 0 to 1 ("More" becoming "Less"). The
 * whole text is laid out throughout and only uncovered, so no row moves or wraps anew on the way.
 *
 * Says whether there is more than shows ([onOverflow]); without more there is no label, unless
 * [always] (the text stands for something longer). [fadeDown] fades the rows out toward the last.
 * The labels are for the eye only: whoever makes this tappable says what a tap does. The text reads
 * the way its own words do, whatever the app's language, and the labels go where its rows end.
 */
@Composable
internal fun ClampedText(
    text: String,
    lines: Int,
    modifier: Modifier = Modifier,
    style: TextStyle = LocalTextStyle.current,
    color: Color = Color.Unspecified,
    open: () -> Float = { 0f },
    always: Boolean = false,
    fadeDown: Boolean = false,
    onOverflow: (Boolean) -> Unit = {},
) {
    var rows by remember { mutableStateOf<TextLayoutResult?>(null) }
    var cut by remember { mutableStateOf<Cut?>(null) }
    val overflow by rememberUpdatedState(onOverflow)
    val label = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.primary)
    Layout(
        modifier = modifier.clipToBounds(),
        content = {
            Text(text, style = style.copy(textDirection = TextDirection.Content), color = color, onTextLayout = { rows = it; overflow(it.lineCount > lines) }, modifier = Modifier.drawWithContent { drawCut(cut, fadeDown) })
            Text(stringResource(R.string.detail_notes_more), style = label, maxLines = 1, modifier = Modifier.clearAndSetSemantics { }.graphicsLayer { alpha = (1f - 2f * open()).coerceIn(0f, 1f) })
            Text(stringResource(R.string.detail_notes_less), style = label, maxLines = 1, modifier = Modifier.clearAndSetSemantics { }.graphicsLayer { alpha = (2f * open() - 1f).coerceIn(0f, 1f) })
        },
    ) { (bodyM, moreM, lessM), constraints ->
        val width = constraints.maxWidth
        val body = bodyM.measure(Constraints(minWidth = width, maxWidth = width))
        // Set by measuring the text, just above.
        val r = rows
        if (r == null || (!always && r.lineCount <= lines)) {
            cut = null
            return@Layout layout(width, body.height) { body.place(0, 0) }
        }
        val more = moreM.measure(Constraints())
        val less = lessM.measure(Constraints())
        val gap = 12.dp.roundToPx()
        val lastShown = minOf(lines, r.lineCount) - 1
        val rtl = r.getParagraphDirection(r.getLineStart(lastShown)) == ResolvedTextDirection.Rtl
        val last = r.lineCount - 1
        val beside = (if (rtl) r.getLineLeft(last) else width - r.getLineRight(last)) >= less.width + gap
        val moreY = (r.getLineBaseline(lastShown) - more[FirstBaseline]).roundToInt()
        val lessY = if (beside) (r.getLineBaseline(last) - less[FirstBaseline]).roundToInt() else body.height
        val closed = maxOf(ceil(r.getLineBottom(lastShown)).toInt(), moreY + more.height)
        val opened = maxOf(body.height, lessY + less.height)
        val p = open().coerceIn(0f, 1f)
        val height = lerp(closed, opened, p)
        val y = lerp(moreY, lessY, p)
        val row = closed - r.getLineTop(lastShown).toInt()
        cut = if (p >= 1f) null else Cut(top = height - row, bottom = height, label = more.width + gap / 2, fade = FADE.roundToPx(), rtl = rtl, strength = 1f - p)
        layout(width, height) {
            body.place(0, 0)
            more.place(if (rtl) 0 else width - more.width, y)
            less.place(if (rtl) 0 else width - less.width, y)
        }
    }
}

/** The last row in view ([top] to [bottom]) giving way to a [label] this wide at its end, over [fade] px before it, by [strength]. */
private data class Cut(val top: Int, val bottom: Int, val label: Int, val fade: Int, val rtl: Boolean, val strength: Float)

/** How far before the label the text starts to fade. */
private val FADE = 56.dp

/** How much of the last row is left with `fadeDown`. */
private const val FADED = 0.2f

private fun ContentDrawScope.drawCut(cut: Cut?, fadeDown: Boolean) {
    if (cut == null) { drawContent(); return }
    val top = cut.top.toFloat()
    val bottom = cut.bottom.toFloat()
    // Only what fades goes through a layer: the last row, or all the rows in view.
    val from = if (fadeDown) 0f else top
    if (from > 0f) clipRect(bottom = from) { this@drawCut.drawContent() }
    val clear = Color.Black.copy(alpha = 1f - cut.strength)
    drawIntoCanvas { canvas ->
        canvas.saveLayer(Rect(0f, from, size.width, bottom), Paint())
        clipRect(top = from, bottom = bottom) { this@drawCut.drawContent() }
        val edge = if (cut.rtl) cut.label.toFloat() else size.width - cut.label
        val start = if (cut.rtl) edge + cut.fade else edge - cut.fade
        drawRect(
            if (cut.rtl) Brush.horizontalGradient(listOf(clear, Color.Black), startX = edge, endX = start)
            else Brush.horizontalGradient(listOf(Color.Black, clear), startX = start, endX = edge),
            topLeft = Offset(0f, top), size = Size(size.width, bottom - top), blendMode = BlendMode.DstIn,
        )
        if (fadeDown) drawRect(
            Brush.verticalGradient(listOf(Color.Black, Color.Black.copy(alpha = 1f - cut.strength * (1f - FADED))), startY = 0f, endY = bottom),
            topLeft = Offset.Zero, size = Size(size.width, bottom), blendMode = BlendMode.DstIn,
        )
        canvas.restore()
    }
}
