package app.hocket.ui.screens

import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.Command
import app.hocket.core.api.FilterField
import app.hocket.core.api.FilterNode
import app.hocket.core.api.FilterOp
import app.hocket.core.api.FilterRule
import app.hocket.core.api.FilterValue
import app.hocket.core.api.FilterValueRangeInner
import app.hocket.core.api.SortOrder
import app.hocket.core.api.TrackRef
import app.hocket.core.client.Selection
import app.hocket.core.client.SelectionKind
import app.hocket.ui.screens.library.SongFilterChip
import app.hocket.ui.screens.library.SongFilters
import app.hocket.ui.screens.library.songsToolbarPlay
import app.hocket.ui.screens.library.toolbarSelectionCount
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The Songs toolbar's filters as the core's filter and as chips, and what its Play and Shuffle send. */
class SongFiltersTest {
    private fun rule(field: FilterField, op: FilterOp, value: FilterValue) = FilterNode.Rule(FilterRule(field, op, value))
    private fun range(low: Int, high: Int) = FilterValue.Range(FilterValueRangeInner(low.toDouble(), high.toDouble()))

    @Test
    fun noFiltersIsNoCoreFilter() {
        assertTrue(SongFilters().isEmpty)
        assertNull(SongFilters().toFilterNode())
        assertEquals(emptyList<SongFilterChip>(), SongFilters().chips())
    }

    @Test
    fun everyFilterOnMustMatch() {
        val filters = SongFilters(loved = true, downloaded = true, availableOffline = true, genres = listOf("Jazz", "Dub"), yearFrom = 1990, yearTo = 1999, minRating = 4)
        assertEquals(
            FilterNode.All(listOf(
                rule(FilterField.Loved, FilterOp.IsTrue, FilterValue.Bool(true)),
                rule(FilterField.Downloaded, FilterOp.IsTrue, FilterValue.Bool(true)),
                rule(FilterField.AvailableOffline, FilterOp.IsTrue, FilterValue.Bool(true)),
                rule(FilterField.Genre, FilterOp.Is, FilterValue.List(listOf("Jazz", "Dub"))),
                rule(FilterField.Year, FilterOp.InTheRange, range(1990, 1999)),
                rule(FilterField.Rating, FilterOp.InTheRange, range(4, 5)),
            )),
            filters.toFilterNode(),
        )
    }

    @Test
    fun yearRangesMayBeOpenOrTypedBackwards() {
        fun yearRule(f: SongFilters) = (f.toFilterNode() as FilterNode.All).data.single()
        assertEquals(rule(FilterField.Year, FilterOp.Gt, FilterValue.Number(1989.0)), yearRule(SongFilters(yearFrom = 1990)))
        assertEquals(rule(FilterField.Year, FilterOp.Lt, FilterValue.Number(2001.0)), yearRule(SongFilters(yearTo = 2000)))
        assertEquals(rule(FilterField.Year, FilterOp.InTheRange, range(1990, 1999)), yearRule(SongFilters(yearFrom = 1999, yearTo = 1990)))
        assertEquals(listOf(SongFilterChip.Years(1990, 1999)), SongFilters(yearFrom = 1999, yearTo = 1990).chips())
    }

    @Test
    fun eachChipTakesOnlyItsOwnFilterOff() {
        val filters = SongFilters(loved = true, genres = listOf("Jazz", "Dub"), yearFrom = 1990, minRating = 3)
        val chips = filters.chips()
        assertEquals(listOf(SongFilterChip.Loved, SongFilterChip.Rating(3), SongFilterChip.Years(1990, null), SongFilterChip.Genre("Jazz"), SongFilterChip.Genre("Dub")), chips)
        assertEquals(filters.copy(loved = false), SongFilterChip.Loved.removeFrom(filters))
        assertEquals(filters.copy(genres = listOf("Dub")), SongFilterChip.Genre("Jazz").removeFrom(filters))
        assertEquals(filters.copy(yearFrom = null), SongFilterChip.Years(1990, null).removeFrom(filters))
        assertEquals(filters.copy(minRating = null), SongFilterChip.Rating(3).removeFrom(filters))
        assertTrue(chips.fold(filters) { f, c -> c.removeFrom(f) }.isEmpty)
        assertEquals(listOf("Jazz"), SongFilters().toggleGenre("Jazz").genres)
        assertEquals(emptyList<String>(), SongFilters(genres = listOf("Jazz")).toggleGenre("Jazz").genres)
    }

    @Test
    fun theToolbarNamesTheSelectedSongsOnly() {
        assertNull(toolbarSelectionCount(Selection(), SelectionKind.Tracks))
        assertEquals(2, toolbarSelectionCount(Selection(ids = setOf("a", "b")), SelectionKind.Tracks))
        // Select all over 40 songs, 3 taken out.
        assertEquals(37, toolbarSelectionCount(Selection(inverted = true, ids = setOf("a", "b", "c"), total = 40), SelectionKind.Tracks))
        // Albums picked elsewhere aren't songs: Play still means the whole list.
        assertNull(toolbarSelectionCount(Selection(ids = setOf("al1")), SelectionKind.Albums))
    }

    @Test
    fun playActsOnTheWholeFilteredListOrOnTheSelection() {
        val filter = SongFilters(loved = true).toFilterNode()
        val list = Commands.songsList(SortOrder.DateAdded, true, filter)
        val picked = Commands.tracks(listOf(TrackRef("s", "a")))
        assertEquals(Commands.playList(list), songsToolbarPlay(list, Selection(), SelectionKind.Tracks, { picked }, shuffle = false))
        assertEquals(Commands.playList(list, shuffle = true), songsToolbarPlay(list, Selection(), SelectionKind.Tracks, { picked }, shuffle = true))
        // Picked songs: the play action on them.
        assertEquals(Commands.runAction(ActionIds.PLAY, picked), songsToolbarPlay(list, Selection(ids = setOf("a")), SelectionKind.Tracks, { picked }, shuffle = false))
        assertEquals(Commands.runAction(ActionIds.PLAY_SHUFFLED, picked), songsToolbarPlay(list, Selection(ids = setOf("a")), SelectionKind.Tracks, { picked }, shuffle = true))
        // Select all, some taken out: every row of the list but those, resolved in the core.
        val all = songsToolbarPlay(list, Selection(inverted = true, ids = setOf("x"), total = 9), SelectionKind.Tracks, { picked }, shuffle = false)
        assertEquals(Commands.runAction(ActionIds.PLAY, Commands.rows(list, exclude = listOf("x"))), all)
        assertTrue(((all as Command.RunAction).data.target) is ActionTarget.Rows)
    }
}
