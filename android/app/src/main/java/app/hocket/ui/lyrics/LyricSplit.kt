package app.hocket.ui.lyrics

import app.hocket.core.api.LyricSyllable
import java.text.BreakIterator
import java.util.Locale
import kotlin.math.abs

/**
 * Splitting a lyric line too wide for one line into pieces that each fit, shown one after another
 * (the line being sung in the full player, which has room for a single line). Splits where the
 * line breaks naturally (after a full stop, a semicolon or a dash, then a comma, then before an
 * opening bracket or quote) and into pieces of about the same width, in as few pieces as fit.
 */
internal object LyricSplit {
    /** How much a weaker break costs against an uneven split (a share of the line's width per step). */
    private const val BREAK_WEIGHT = 0.3f

    /** Where [text] may break between lines (character offsets, between 0 and its length, exclusive). */
    fun breaks(text: String, locale: Locale = Locale.getDefault()): IntArray {
        val it = BreakIterator.getLineInstance(locale)
        it.setText(text)
        val out = ArrayList<Int>()
        var b = it.next()
        while (b != BreakIterator.DONE) {
            if (b in 1 until text.length) out += b
            b = it.next()
        }
        return out.toIntArray()
    }

    /**
     * [text] in pieces no wider than [maxWidth], as character ranges (spaces around them left out),
     * split only at [breaks]: one piece when it fits. [width] measures characters `start until end`
     * on one line. Where a stretch between two breaks is wider than [maxWidth] on its own, it is a
     * piece by itself, too wide.
     */
    fun split(text: String, breaks: IntArray, maxWidth: Float, width: (start: Int, end: Int) -> Float): List<IntRange> {
        val pts = (sequenceOf(0) + breaks.asSequence().filter { it in 1 until text.length } + sequenceOf(text.length)).distinct().sorted().toList().toIntArray()
        val k = pts.size
        val last = k - 1
        fun start(i: Int) = skipSpace(text, pts[i])
        fun end(j: Int) = trimEnd(text, pts[j])
        fun w(i: Int, j: Int) = if (end(j) <= start(i)) 0f else width(start(i), end(j))
        fun fits(i: Int, j: Int) = j == i + 1 || w(i, j) <= maxWidth
        if (fits(0, last)) return listOf(range(start(0), end(last)))

        // The fewest pieces it takes.
        val fewest = IntArray(k) { Int.MAX_VALUE }
        fewest[0] = 0
        for (j in 1..last) for (i in 0 until j) if (fewest[i] != Int.MAX_VALUE && fits(i, j)) fewest[j] = minOf(fewest[j], fewest[i] + 1)
        val n = fewest[last]

        // Of the splits into that many, the cheapest: breaks where the line pauses, pieces of even width.
        val total = w(0, last).coerceAtLeast(1f)
        val ideal = total / n
        fun cost(i: Int, j: Int) = abs(w(i, j) - ideal) / total + if (j == last) 0f else BREAK_WEIGHT * breakCost(text, pts[j])
        val inf = Float.POSITIVE_INFINITY
        var dp = FloatArray(k) { inf }.also { it[0] = 0f }
        val from = Array(n + 1) { IntArray(k) { -1 } }
        for (m in 1..n) {
            val next = FloatArray(k) { inf }
            for (j in 1..last) for (i in 0 until j) {
                if (dp[i] == inf || !fits(i, j)) continue
                val c = dp[i] + cost(i, j)
                if (c < next[j]) { next[j] = c; from[m][j] = i }
            }
            dp = next
        }
        val ends = ArrayList<Int>()
        var j = last
        for (m in n downTo 1) { ends += j; j = from[m][j] }
        ends.reverse()
        var i = 0
        return ends.map { e -> range(start(i), end(e)).also { i = e } }
    }

    /**
     * How poor a place [b] is to break [text] at: 0 after a full stop, question mark, semicolon,
     * colon or spaced dash; 1 after a comma or closing bracket or quote; 2 before an opening one; 3
     * anywhere else (between words).
     */
    fun breakCost(text: String, b: Int): Int {
        val e = trimEnd(text, b)
        val before = text.getOrNull(e - 1) ?: return 3
        if (before in STRONG || (before in DASHES && e < b)) return 0
        if (before in WEAK) return 1
        val after = text.getOrNull(skipSpace(text, b))
        if (after != null && after in OPENING) return 2
        return 3
    }

    /**
     * When each of a syllable-timed line's pieces comes up, given each piece's syllables: the first
     * at once, the next once the one before is sung, or a moment before its own first word, whichever
     * is sooner.
     */
    fun syllableStarts(syllables: List<LyricSyllable>, pieces: List<IntRange>, leadMs: Long): LongArray {
        val out = LongArray(pieces.size)
        out[0] = Long.MIN_VALUE
        for (p in 1 until pieces.size) {
            val sung = pieces[p - 1].maxOf { syllables[it].endMs.toLong() }
            val own = syllables[pieces[p].first].startMs.toLong() - leadMs
            out[p] = maxOf(out[p - 1], minOf(sung, own))
        }
        return out
    }

    /**
     * When each of a line-timed line's pieces comes up: its sung time ([startMs] until [endMs])
     * shared out by how many letters each piece has, each a moment ([leadMs]) early, but never
     * before the one before has shown for [minShowMs] (from the line's start for the first).
     */
    fun lineStarts(startMs: Long, endMs: Long, letters: IntArray, leadMs: Long, minShowMs: Long): LongArray {
        val out = LongArray(letters.size)
        out[0] = Long.MIN_VALUE
        val total = letters.sum().coerceAtLeast(1)
        val span = (endMs - startMs).coerceAtLeast(0)
        var before = 0
        var shown = startMs
        for (p in 1 until letters.size) {
            before += letters[p - 1]
            out[p] = maxOf(shown + minShowMs, startMs + span * before / total - leadMs)
            shown = out[p]
        }
        return out
    }

    /**
     * A piece of a line split after it without the comma, semicolon, colon or dash it was split at
     * (a piece reads as a line of its own); a full stop, question mark or quote stays.
     */
    fun stripBreak(piece: String): String {
        var t = piece.trimEnd()
        while (t.isNotEmpty() && t.last() in DROPPED) t = t.dropLast(1).trimEnd()
        // A dash (but a hyphen only spaced: "well-" is a word).
        if (t.isNotEmpty() && t.last() in DASHES && (t.last() != '-' || t.length == 1 || t[t.length - 2].isWhitespace())) t = t.dropLast(1).trimEnd()
        return t
    }

    /** The piece on show at [ms], given when each comes up. */
    fun pieceAt(starts: LongArray, ms: Long): Int {
        var at = 0
        for (p in starts.indices) if (starts[p] <= ms) at = p
        return at
    }

    private const val STRONG = ".!?;:…。！？；：؛؟۔"
    private const val DASHES = "—–-"
    private const val WEAK = ",)]}\"”」』、，）،"
    private const val DROPPED = ",;:、，；：،؛"
    private const val OPENING = "(\"“[{「『（"

    private fun range(start: Int, end: Int) = start until end

    private fun skipSpace(text: String, at: Int): Int {
        var i = at
        while (i < text.length && text[i].isWhitespace()) i++
        return i
    }

    private fun trimEnd(text: String, at: Int): Int {
        var i = at
        while (i > 0 && text[i - 1].isWhitespace()) i--
        return i
    }
}
