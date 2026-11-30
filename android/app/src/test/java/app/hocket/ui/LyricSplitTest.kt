package app.hocket.ui

import app.hocket.core.api.LyricSyllable
import app.hocket.ui.lyrics.LyricSplit
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.Locale

/** Splitting a lyric line too wide for the player's one line: where, into how many, and when each piece comes up. */
class LyricSplitTest {
    /** Splits [text] measuring a character as one unit wide. */
    private fun split(text: String, max: Int): List<String> =
        LyricSplit.split(text, LyricSplit.breaks(text, Locale.ENGLISH), max.toFloat()) { a, b -> (b - a).toFloat() }.map { text.substring(it.first, it.last + 1) }

    @Test
    fun aLineThatFitsStaysWhole() {
        assertEquals(listOf("Hold me closer"), split("Hold me closer", 20))
        assertEquals(listOf("Hold me closer"), split("  Hold me closer ", 20))
    }

    @Test
    fun splitsAtACommaOverAnEvenerPlainBreak() {
        // Exactly even would be "...waiting all | night, for...": the comma, a little off centre, wins.
        assertEquals(listOf("I've been waiting all night,", "for you to call me back"), split("I've been waiting all night, for you to call me back", 30))
    }

    @Test
    fun aFullStopBeatsAComma() {
        assertEquals(listOf("Stay with me, darling.", "Don't you go now"), split("Stay with me, darling. Don't you go now", 30))
        assertEquals(0, LyricSplit.breakCost("darling. Don't", 9))
        assertEquals(1, LyricSplit.breakCost("me, darling", 4))
        assertEquals(2, LyricSplit.breakCost("said (oh)", 5))
        assertEquals(3, LyricSplit.breakCost("said oh", 5))
        assertEquals(0, LyricSplit.breakCost("run — run", 6))
        assertEquals(3, LyricSplit.breakCost("well-known", 5))
    }

    @Test
    fun thePieceLosesTheCommaOrDashItWasSplitAtButKeepsAFullStop() {
        assertEquals("all night long", LyricSplit.stripBreak("all night long,"))
        assertEquals("all night long", LyricSplit.stripBreak("all night long ; "))
        assertEquals("run", LyricSplit.stripBreak("run —"))
        assertEquals("", LyricSplit.stripBreak("–"))
        assertEquals("well-", LyricSplit.stripBreak("well-"))
        assertEquals("I want", LyricSplit.stripBreak("I want—"))
        assertEquals("مرحبا", LyricSplit.stripBreak("مرحبا،"))
        assertEquals("Don't you go?", LyricSplit.stripBreak("Don't you go?"))
        assertEquals("darling.", LyricSplit.stripBreak("darling."))
        assertEquals("夜空に光る", LyricSplit.stripBreak("夜空に光る、"))
    }

    @Test
    fun aCommaRightAtTheStartLosesToAnEvenSplit() {
        // "Oh," alone would leave a piece nearly as wide as the line: a break in the middle instead.
        val pieces = split("Oh, I can see the light coming through the window now", 52)
        assertEquals(2, pieces.size)
        assertEquals("pieces about even: $pieces", true, pieces.all { it.length in 20..32 })
    }

    @Test
    fun aVeryLongLineTakesAsFewPiecesAsFit() {
        val text = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen"
        val pieces = split(text, 30)
        assertEquals(3, pieces.size)
        assertEquals(text, pieces.joinToString(" "))
        assertEquals(true, pieces.all { it.length <= 30 })
    }

    @Test
    fun aWordTooWideAloneIsAPieceOfItsOwn() {
        assertEquals(listOf("a", "supercalifragilistic", "b"), split("a supercalifragilistic b", 10))
    }

    @Test
    fun splitsTextWithoutSpaces() {
        val pieces = split("夜空に光る星を見上げて君を想う", 8)
        assertEquals(2, pieces.size)
        assertEquals("夜空に光る星を見上げて君を想う", pieces.joinToString(""))
    }

    @Test
    fun syllablePiecesComeUpAsTheOneBeforeIsSungOrJustBeforeTheirOwn() {
        fun s(start: Long, end: Long) = LyricSyllable("x", start.toUInt(), end.toUInt(), false)
        val syllables = listOf(s(0, 400), s(400, 900), s(2_000, 2_500), s(2_500, 3_000), s(3_000, 3_400), s(3_400, 4_000))
        // A pause before the second piece: up once the first is sung. None before the third: just before its own first word.
        val starts = LyricSplit.syllableStarts(syllables, listOf(0..1, 2..3, 4..5), leadMs = 150)
        assertArrayEquals(longArrayOf(Long.MIN_VALUE, 900, 2_850), starts)
        assertEquals(0, LyricSplit.pieceAt(starts, 899))
        assertEquals(1, LyricSplit.pieceAt(starts, 900))
        assertEquals(2, LyricSplit.pieceAt(starts, 3_000))
    }

    @Test
    fun linePiecesShareTheLineByLength() {
        val starts = LyricSplit.lineStarts(10_000, 14_000, intArrayOf(10, 30), leadMs = 250, minShowMs = 600)
        assertArrayEquals(longArrayOf(Long.MIN_VALUE, 10_750), starts)
        assertEquals(0, LyricSplit.pieceAt(starts, 10_000))
        assertEquals(1, LyricSplit.pieceAt(starts, 11_000))
        // A short line (or a first piece with no letters): each piece still shows for a moment.
        assertArrayEquals(longArrayOf(Long.MIN_VALUE, 10_600, 11_200), LyricSplit.lineStarts(10_000, 10_600, intArrayOf(0, 5, 5), leadMs = 250, minShowMs = 600))
    }
}
