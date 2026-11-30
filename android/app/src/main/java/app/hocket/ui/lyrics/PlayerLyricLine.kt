package app.hocket.ui.lyrics

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.core.api.LyricLine
import app.hocket.core.api.LyricSyllable
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsTier
import app.hocket.core.has
import app.hocket.core.lyrics.LyricsCursor
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.a11y.LocalReducedMotion
import kotlin.math.abs

/**
 * The line being sung in the full player (`lyrics.playerLine`; off by default), in [textStyle] and
 * [color]: word by word where the lyrics are syllable-timed, else the whole line lit at once;
 * nothing for unsynced lyrics. It fades away between lines (an instrumental gap, the intro, the
 * end) and ticks only while [visible]. Always one line: a line a little too wide shrinks to fit,
 * and one much too wide is split (see [LyricSplit]) into pieces that come up one after another as
 * they are sung. It ends where it is placed and takes no height of its own, so nothing moves as
 * lines come and go. Tapping it while it shows calls [onClick] (the player opens the lyrics); silent
 * for accessibility, as the lyrics page reads the lyrics (and the player's Lyrics button opens it).
 */
@Composable
internal fun PlayerLyricLine(
    visible: Boolean,
    textStyle: TextStyle,
    color: Color,
    modifier: Modifier = Modifier,
    alpha: () -> Float = { 1f },
    onClick: () -> Unit = {},
) {
    val client = LocalCoreClient.current
    val saver by client.batterySaver.collectAsStateWithLifecycle()
    val lighter = saver.has(app.hocket.core.api.SaverFeature.LighterLyrics)
    val simple = saver.has(app.hocket.core.api.SaverFeature.SimpleLyrics)
    val reducedMotion = LocalReducedMotion.current || simple
    // The lyrics only while it shows (not for every song while the player is collapsed).
    val current = if (visible) rememberCurrentLyrics() else NO_LYRICS
    val doc = current.lyrics?.takeIf { d -> d.tier != LyricsTier.Unsynced && d.lines.any { it.startMs != null } }
    // Every frame for words being swept; line-timed lyrics only change at a line (or a piece of one), so less often.
    val syllables = doc?.tier == LyricsTier.Syllable
    val playhead = rememberLyricsPlayhead(visible && doc != null, LocalReducedMotion.current, lighter, simple || !syllables, current.trackId)
    val positionMs by playhead
    // The playhead for this opening and this song: until it has ticked once it still holds the last
    // one's position, whose line must not flash up.
    var fresh by remember(visible, current.trackId) { mutableStateOf(false) }
    LaunchedEffect(visible, current.trackId) { if (visible) { withFrameNanos { }; fresh = true } }
    val cursor = if (doc != null) LyricsCursor.at(doc, positionMs) else LyricsCursor.EMPTY
    val focus = if (doc != null) focusLine(doc, cursor) else -1
    val present = visible && fresh && doc != null && focus >= 0 && !cursor.inGap && doc.lines[focus].text.isNotBlank()
    val fade = animateFloatAsState(if (present) 1f else 0f, if (reducedMotion) tween(150) else tween(if (present) 320 else 500), label = "playerLyricLine")
    // The piece of a line on show (and its song's lyrics): held while it fades out, past it, into
    // another song or out of sight.
    val held = remember { arrayOfNulls<HeldLine>(1) }
    val tone = remember(color) { LyricTone(idle = color.copy(alpha = color.alpha * 0.4f), unsung = color.copy(alpha = color.alpha * 0.4f), sung = color) }
    val measurer = rememberTextMeasurer()
    val cache = remember { PiecesCache() }
    // Touchable only while a line shows: faded out (or another mode's page in its place) the taps go through.
    val tap = if (present) Modifier.clickable(interactionSource = null, indication = null, onClick = onClick) else Modifier
    Layout(
        content = {
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val w = constraints.maxWidth
                if (present) {
                    val pieces = cache.get(doc!!, focus, w, textStyle, measurer)
                    val now = HeldLine(doc, focus, LyricSplit.pieceAt(pieces.starts, cursor.effectiveMs))
                    if (held[0] != now) held[0] = now
                }
                val line = held[0]
                if (line != null) {
                    LineSwap(line, reducedMotion) { l ->
                        // Another song's (or a replaced copy's) line fading out: lit, as it was sung.
                        val live = l.doc === doc
                        val part = cache.get(l.doc, l.index, w, textStyle, measurer).parts.getOrNull(l.piece)
                        if (part != null) PieceText(part, if (live) cursor else LyricsCursor.EMPTY, tone, motion = live && !reducedMotion, modifier = tap)
                    }
                }
            }
        },
        modifier = modifier
            .graphicsLayer { this.alpha = (fade.value * alpha()).coerceIn(0f, 1f) }
            .clearAndSetSemantics { testTag = "player.lyricLine"; this[PlayerLyricLineShown] = present },
    ) { measurables, c ->
        val p = measurables.map { it.measure(Constraints(maxWidth = c.maxWidth)) }
        // No room of its own: its bottom where it is placed, zero high.
        layout(c.maxWidth, 0) { p.forEach { it.place(0, -it.height) } }
    }
}

/** A piece of a line of a song's lyrics, by identity (a fresh copy of the lyrics is another line). */
private class HeldLine(val doc: Lyrics, val index: Int, val piece: Int) {
    override fun equals(other: Any?) = other is HeldLine && other.doc === doc && other.index == index && other.piece == piece
    override fun hashCode() = (System.identityHashCode(doc) * 31 + index) * 31 + piece
}

private val NO_LYRICS = CurrentLyrics(null, null, loaded = false)

/** For tests: whether a line is on show (it is silent for accessibility services). */
internal val PlayerLyricLineShown = SemanticsPropertyKey<Boolean>("PlayerLyricLineShown")

/** How far a sung word rises, in ems: the room kept above and below a lit line for it. */
private const val RISE = 0.3f

/** The smallest a line a little too wide shrinks to (from its style's size) to fit; wider ones are split. */
private val SHRINK_TO: TextUnit = 18.sp

/** The smallest a piece that can't be split any further (one long word) shrinks to. */
private val MIN_SIZE: TextUnit = 12.sp

/** How long before its first word a piece of a syllable-timed line comes up. */
private const val SYLLABLE_LEAD_MS = 150L

/** How long before its share of the line a piece of a line-timed line comes up. */
private const val LINE_LEAD_MS = 250L

/** One line (or piece) to the next: the new one rising in as the old one rises away, or a crossfade with reduced motion. */
@Composable
private fun LineSwap(line: HeldLine, reducedMotion: Boolean, content: @Composable (HeldLine) -> Unit) {
    AnimatedContent(
        targetState = line,
        transitionSpec = {
            if (reducedMotion) ContentTransform(fadeIn(tween(120)), fadeOut(tween(120)), sizeTransform = SizeTransform(clip = false))
            else ContentTransform(
                fadeIn(tween(260, delayMillis = 60)) + slideInVertically(spring(dampingRatio = 0.9f, stiffness = 380f)) { it / 3 },
                fadeOut(tween(180)) + slideOutVertically(spring(dampingRatio = 0.9f, stiffness = 380f)) { -it / 3 },
                sizeTransform = SizeTransform(clip = false),
            )
        },
        contentAlignment = Alignment.BottomCenter,
        label = "playerLyricLineSwap",
    ) { i -> content(i) }
}

/** A line laid out for one line: its [parts] (one unless split) and when each comes up ([starts]). */
@Immutable
internal class Pieces(val parts: List<Part>, val starts: LongArray)

/** A piece of a line: its own [line] (its text, and its syllables where they are timed), in [style]. */
@Immutable
internal class Part(val line: LyricLine, val style: TextStyle, val syllables: Boolean)

/** The last couple of lines laid out (the one on show and the one fading out), by song's lyrics, line, width and style. */
private class PiecesCache {
    private class Key(val doc: Lyrics, val index: Int, val width: Int, val style: TextStyle) {
        override fun equals(other: Any?) = other is Key && other.doc === doc && other.index == index && other.width == width && other.style == style
        override fun hashCode() = ((System.identityHashCode(doc) * 31 + index) * 31 + width) * 31 + style.hashCode()
    }
    private val entries = ArrayDeque<Pair<Key, Pieces>>()

    fun get(doc: Lyrics, index: Int, width: Int, style: TextStyle, measurer: TextMeasurer): Pieces {
        val key = Key(doc, index, width, style)
        entries.firstOrNull { it.first == key }?.let { return it.second }
        val made = layOutPlayerLine(doc, index, width, style, measurer)
        entries.addFirst(key to made)
        while (entries.size > 3) entries.removeLast()
        return made
    }
}

/**
 * Line [index] of [doc] on one line [width] wide in [style]: whole where it fits, shrinking (to
 * [SHRINK_TO]) where it is a little too wide, else split into pieces in [style]'s size (a piece that
 * still doesn't fit shrinking further, to [MIN_SIZE]). A syllable-timed line splits only between its
 * syllables, each piece coming up as the one before is sung; a line-timed one comes up piece by
 * piece over the line's time, by length.
 */
internal fun layOutPlayerLine(doc: Lyrics, index: Int, width: Int, style: TextStyle, measurer: TextMeasurer): Pieces {
    val line = doc.lines[index]
    fun at(s: Float) = style.copy(fontSize = s.sp, lineHeight = (s * 1.18f).sp)
    fun wide(text: String, s: Float) = measurer.measure(text, at(s), softWrap = false, maxLines = 1).size.width
    fun fitted(text: String, floor: Float): TextStyle {
        var size = style.fontSize.value
        while (size > floor && wide(text, size) > width) size -= 1f
        return at(size)
    }
    val timed = doc.tier == LyricsTier.Syllable && line.syllables.isNotEmpty()
    // The text as it is drawn: a syllable-timed line's from its syllables.
    val model = if (timed) SyllableModel(line) else null
    val text = model?.text ?: line.text
    val base = style.fontSize.value
    if (wide(text, SHRINK_TO.value.coerceAtMost(base)) <= width) return Pieces(listOf(Part(line, fitted(text, SHRINK_TO.value), timed)), longArrayOf(Long.MIN_VALUE))

    val all = LyricSplit.breaks(text)
    val breaks = if (model == null) all else {
        // Only between syllables: where one starts.
        val starts = model.sylStart.toHashSet()
        all.filter { it in starts }.toIntArray()
    }
    val laid = measurer.measure(text, at(base), softWrap = false, maxLines = 1)
    val ranges = LyricSplit.split(text, breaks, width.toFloat()) { a, b -> abs(laid.getHorizontalPosition(b, true) - laid.getHorizontalPosition(a, true)) }
    if (model == null) {
        val parts = ranges.mapIndexed { p, r -> val t = text.substring(r.first, r.last + 1).let { if (p < ranges.lastIndex) LyricSplit.stripBreak(it).ifEmpty { it } else it }; Part(line.copy(text = t, syllables = emptyList()), fitted(t, MIN_SIZE.value), false) }
        val end = LyricsCursor.lineEnd(doc.lines, index)
        val starts = LyricSplit.lineStarts(line.startMs?.toLong() ?: 0L, end, IntArray(ranges.size) { p -> parts[p].line.text.count(Char::isLetterOrDigit) }, LINE_LEAD_MS)
        return Pieces(parts, starts)
    }
    // Each piece's syllables: those starting inside it.
    val groups = ranges.map { r -> model.sylStart.indices.filter { model.sylStart[it] in r.first..r.last } }.filter { it.isNotEmpty() }.map { it.first()..it.last() }
    val parts = groups.mapIndexed { p, g ->
        val sub = line.syllables.subList(g.first, g.last + 1).let { if (p < groups.lastIndex) stripBreak(it) else it }
        val t = SyllableModel(line.copy(syllables = sub)).text
        Part(line.copy(text = t, syllables = sub), fitted(t, MIN_SIZE.value), true)
    }
    return Pieces(parts, LyricSplit.syllableStarts(line.syllables, groups, SYLLABLE_LEAD_MS))
}

/** [syllables] (a piece of a line, split after them) without the comma or dash it was split at: a syllable that was only that dropped. */
private fun stripBreak(syllables: List<LyricSyllable>): List<LyricSyllable> {
    val last = syllables.last()
    val text = LyricSplit.stripBreak(last.text)
    return when {
        text == last.text -> syllables
        text.isNotEmpty() -> syllables.dropLast(1) + last.copy(text = text)
        syllables.size > 1 -> stripBreak(syllables.dropLast(1))
        else -> syllables
    }
}

/** A piece of a line in its style, its words lighting up as they are sung where they are timed ([motion]: sweeping through each). */
@Composable
private fun PieceText(part: Part, cursor: LyricsCursor, tone: LyricTone, motion: Boolean, modifier: Modifier = Modifier) {
    val line = part.line
    val sweep = when {
        !part.syllables -> emptyList()
        !motion -> List(line.syllables.size) { 1f }
        else -> LyricsCursor.sweep(line, cursor.effectiveMs)
    }
    val rise = with(LocalDensity.current) { (part.style.fontSize * RISE).toDp() }
    val m = modifier.fillMaxWidth().padding(vertical = rise)
    if (part.syllables) SyllableLineText(line, part.style, tone, sweep, cursor.effectiveMs, bright = { 1f }, motion = motion, background = false, near = motion, modifier = m)
    else BasicText(line.text, style = part.style, color = { tone.sung }, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = m)
}
