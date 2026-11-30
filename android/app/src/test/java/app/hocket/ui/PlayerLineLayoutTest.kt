package app.hocket.ui

import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.sp
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.api.LyricLine
import app.hocket.core.api.LyricSyllable
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsSource
import app.hocket.core.api.LyricsTier
import app.hocket.ui.lyrics.Pieces
import app.hocket.ui.lyrics.SyllableModel
import app.hocket.ui.lyrics.layOutPlayerLine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * The line being sung in the full player, laid out on its one line: whole where it fits, a little
 * smaller where it is only just too wide, else in pieces that each fit, in order and in time.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PlayerLineLayoutTest {
    private val context = ApplicationProvider.getApplicationContext<android.content.Context>()
    private val density = Density(context)
    private val measurer = TextMeasurer(createFontFamilyResolver(context), density, LayoutDirection.Ltr)
    private val style = TextStyle(fontSize = 20.sp, lineHeight = 25.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
    /** The player's width less its margins, as on a typical phone. */
    private val width = with(density) { 371f * this.density }.toInt()

    private val long = "I've been waiting here all night long, for you to call me back again tonight, my love"

    private fun lineDoc(vararg texts: String) = Lyrics("t", LyricsTier.Line, "en", null, null, emptyList(),
        texts.mapIndexed { i, t -> LyricLine((10_000 + i * 8_000).toUInt(), null, t, emptyList(), null, false, null) }, LyricsSource.Server, 0)

    /** Each word a syllable (a long one two, joined), sung one after another from 10 s; each word after the first starting with a space where [spaced]. */
    private fun syllableDoc(text: String, spaced: Boolean = false): Lyrics {
        val syllables = ArrayList<LyricSyllable>()
        var at = 10_000
        for ((wi, word) in text.split(' ').withIndex()) {
            val parts = (if (word.length > 5) listOf(word.substring(0, word.length / 2), word.substring(word.length / 2)) else listOf(word))
                .mapIndexed { i, part -> if (spaced && wi > 0 && i == 0) " $part" else part }
            parts.forEachIndexed { i, p -> syllables += LyricSyllable(p, at.toUInt(), (at + 250).toUInt(), joined = i < parts.lastIndex); at += 250 }
        }
        return Lyrics("t", LyricsTier.Syllable, "en", null, null, emptyList(),
            listOf(LyricLine(10_000u, at.toUInt(), text, syllables, null, false, null)), LyricsSource.Server, 0)
    }

    private fun lay(doc: Lyrics) = layOutPlayerLine(doc, 0, width, style, measurer)

    private fun assertEachFitsOneLine(p: Pieces) {
        for (part in p.parts) {
            val m = measurer.measure(part.line.text, part.style, constraints = Constraints(maxWidth = width))
            assertEquals("one line: '${part.line.text}'", 1, m.lineCount)
        }
    }

    @Test
    fun aShortLineIsWholeAtItsSize() {
        val p = lay(lineDoc("Hold me closer"))
        assertEquals(1, p.parts.size)
        assertEquals("Hold me closer", p.parts[0].line.text)
        assertEquals(20f, p.parts[0].style.fontSize.value)
    }

    @Test
    fun aLineOnlyJustTooWideShrinksALittle() {
        val words = long.split(' ')
        fun wide(t: String, size: Float) = measurer.measure(t, style.copy(fontSize = size.sp), softWrap = false, maxLines = 1).size.width
        val text = (1..words.size).map { words.take(it).joinToString(" ") }.first { wide(it, 20f) > width }
        assertTrue("fits a little smaller: '$text'", wide(text, 18f) <= width)
        val p = lay(lineDoc(text))
        assertEquals(1, p.parts.size)
        assertTrue(p.parts[0].style.fontSize.value in 18f..19f)
        assertEachFitsOneLine(p)
    }

    @Test
    fun aLongLineTimedByLineSplitsAtItsCommasAndComesUpInTurn() {
        val p = lay(lineDoc(long, "next"))
        assertTrue("split: ${p.parts.map { it.line.text }}", p.parts.size >= 2)
        // At its commas, which go.
        assertEquals(listOf("I've been waiting here all night long", "for you to call me back again tonight", "my love"), p.parts.map { it.line.text })
        p.parts.forEach { assertEquals(20f, it.style.fontSize.value) }
        assertEachFitsOneLine(p)
        // In turn over the line's time (10 s until the next line at 18 s).
        assertEquals(Long.MIN_VALUE, p.starts[0])
        for (i in 1 until p.starts.size) assertTrue("in turn: ${p.starts.toList()}", p.starts[i] > p.starts[i - 1] && p.starts[i] in 10_000L..18_000L)
    }

    @Test
    fun aLongLineTimedBySyllableSplitsBetweenItsSyllables() {
        val doc = syllableDoc(long)
        val p = lay(doc)
        assertTrue("split: ${p.parts.map { it.line.text }}", p.parts.size >= 2)
        assertEquals("every syllable, once, in order", doc.lines[0].syllables.map { it.startMs }, p.parts.flatMap { it.line.syllables }.map { it.startMs })
        // Split at its commas, which go (from the syllables, as drawn, too).
        assertEquals(long.replace(",", ""), p.parts.joinToString(" ") { it.line.text })
        assertEquals(long.replace(",", ""), p.parts.joinToString(" ") { SyllableModel(it.line).text })
        assertTrue(p.parts.all { it.syllables })
        assertEachFitsOneLine(p)
        // Each piece up by the time its first word is sung.
        for (i in 1 until p.parts.size) assertTrue(p.starts[i] <= p.parts[i].line.syllables.first().startMs.toLong())
    }

    /** Syllables that start with a space (as some lyrics come): split all the same, every word kept. */
    @Test
    fun syllablesStartingWithASpaceSplitWithoutLosingWords() {
        val doc = syllableDoc(long, spaced = true)
        val p = lay(doc)
        assertTrue("split: ${p.parts.map { it.line.text }}", p.parts.size >= 2)
        assertEquals(doc.lines[0].syllables.map { it.startMs }, p.parts.flatMap { it.line.syllables }.map { it.startMs })
        assertTrue("no piece starts with a space: ${p.parts.map { it.line.text }}", p.parts.none { it.line.text.first().isWhitespace() })
        assertEquals(long.replace(",", "").split(' '), p.parts.flatMap { SyllableModel(it.line).text.split(Regex("\\s+")) })
        assertTrue(p.parts.all { it.syllables })
        assertEachFitsOneLine(p)
    }
}
