package app.hocket.ui.screens

import app.hocket.ui.screens.home.HomeSection
import app.hocket.ui.screens.home.HomeSections
import app.hocket.ui.screens.home.SectionContent
import app.hocket.ui.screens.home.SectionPref
import app.hocket.ui.screens.home.drawnSections
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.GroupEdges
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.PinTap
import app.hocket.ui.screens.library.pinGroupEdges
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Home's `home.sections` and the Library's `library.pins`: parsing, moving, pinning and the pin editor's draft. */
class HomeLibraryLogicTest {
    /**
     * The catalogue, in its default order with each section's default: the desktop's
     * `lib/home-sections.test.ts` checks the same list, so the two platforms stay in step.
     */
    @Test
    fun catalogueMatchesTheDesktops() {
        assertEquals(
            listOf(
                "spotlight:on:hero", "rediscover:on:row", "filters:on:row", "favouriteArtists:on:row", "topGenre:on:grid",
                "moreFromArtist:off:list", "onRepeat:off:row", "recentQueues:off:list", "stats:off:tile",
            ),
            HomeSection.entries.map { "${it.id}:${if (it.defaultOn) "on" else "off"}:${it.defaultStyle.id}" },
        )
    }

    @Test
    fun sectionsParseKeepingUnknownIdsAndAppendingNewOnesOff() {
        assertEquals(HomeSections.DEFAULT, HomeSections.parse("[]"))
        assertEquals(HomeSections.DEFAULT, HomeSections.parse("not json"))
        val parsed = HomeSections.parse("""[{"id":"stats","on":true},{"id":"fromTheFuture","on":true,"style":"wall"},{"id":"stats","on":false}]""")
        // Spotlight (pinned) arrives first and on; every other new section arrives off.
        assertEquals(SectionPref("spotlight", true, "hero"), parsed[0])
        assertEquals(SectionPref("stats", true, null), parsed[1])
        assertEquals(SectionPref("fromTheFuture", true, "wall"), parsed[2])
        assertEquals(HomeSection.entries.size + 1, parsed.size)
        assertEquals(listOf(false), parsed.drop(3).map { it.on }.distinct())
    }

    /** What Home draws, in order: its first entry is what keeps the page at its top as sections land. */
    @Test
    fun drawnSectionsLeaveOutEmptyOnesAndHoldPlacesUntilTheFeedIsIn() {
        val shown = listOf(HomeSection.Spotlight, HomeSection.RecentQueues, HomeSection.Rediscover, HomeSection.Stats).map { SectionPref(it.id, true, null) }
        val loaded = mapOf(HomeSection.RecentQueues to SectionContent.FromFlow, HomeSection.Rediscover to SectionContent.Albums(emptyList()))
        fun drawn(feedIn: Boolean, hasQueues: Boolean) = drawnSections(shown, loaded, feedIn, hasFilters = false, hasQueues = hasQueues).map { it.section }
        assertEquals(listOf(HomeSection.Stats), drawn(feedIn = false, hasQueues = false))
        assertEquals(emptyList<HomeSection>(), drawn(feedIn = true, hasQueues = false))
        // The first saved queue brings its section in, ahead of the rest.
        assertEquals(listOf(HomeSection.RecentQueues), drawn(feedIn = true, hasQueues = true))
    }

    /** The core's shelves are sections too, laid out as on the desktop (`lib/home-library.test.ts`). */
    @Test
    fun shelvesAreSectionsContinueListeningFirstAndTheAccountsAfterWhatIsOn() {
        fun shelf(id: String, on: Boolean) = app.hocket.core.api.HomeShelf(id, null, id, app.hocket.core.api.HomeShelfKind.Albums, emptyList(), emptyList(), emptyList(), on)
        HomeSections.shelves = listOf(shelf("hocket/continueListening", true), shelf("a/recentlyAdded", true), shelf("a/mostPlayed", false))
        try {
            val parsed = HomeSections.parse("[]")
            assertEquals(
                listOf(
                    "spotlight:on", "shelf:hocket/continueListening:on", "rediscover:on", "filters:on", "favouriteArtists:on", "topGenre:on",
                    "shelf:a/recentlyAdded:on", "shelf:a/mostPlayed:off", "moreFromArtist:off", "onRepeat:off", "recentQueues:off", "stats:off",
                ),
                parsed.map { "${it.id}:${if (it.on) "on" else "off"}" },
            )
            assertTrue(parsed.all { it.known })
            assertEquals(HomeSections.defaults(), parsed)
            // A stored list gets a new account's shelves at the end, as they default.
            val stored = HomeSections.parse("""[{"id":"rediscover","on":true}]""")
            assertEquals(true, stored.first { it.id == "shelf:a/recentlyAdded" }.on)
            assertEquals(false, stored.first { it.id == "shelf:a/mostPlayed" }.on)
            // Moved like any section.
            val moved = HomeSections.moveShown(parsed, "shelf:a/recentlyAdded", -1).map { it.id }
            assertTrue(moved.indexOf("shelf:a/recentlyAdded") < moved.indexOf("topGenre"))
        } finally {
            HomeSections.shelves = emptyList()
        }
    }

    @Test
    fun spotlightStaysFirstAndNeverMoves() {
        // Stored anywhere (an older device, say), it's read back first; switched off, it stays off.
        val parsed = HomeSections.parse("""[{"id":"stats","on":true},{"id":"spotlight","on":false}]""")
        assertEquals(SectionPref("spotlight", false, null), parsed[0])
        val prefs = listOf(SectionPref("spotlight", true, null), SectionPref("rediscover", true, null), SectionPref("filters", true, null))
        assertEquals(prefs, HomeSections.moveShown(prefs, "spotlight", 1))
        assertEquals(prefs, HomeSections.moveShown(prefs, "rediscover", -1))
        assertEquals(prefs, HomeSections.move(prefs, 1, 0))
        assertEquals(listOf("spotlight", "filters", "rediscover"), HomeSections.moveShown(prefs, "rediscover", 1).map { it.id })
    }

    @Test
    fun movingASectionSkipsHiddenOnes() {
        val prefs = listOf(SectionPref("rediscover", true, null), SectionPref("stats", false, null), SectionPref("unknown", true, null), SectionPref("filters", true, null))
        assertEquals(listOf("stats", "unknown", "filters", "rediscover"), HomeSections.moveShown(prefs, "rediscover", 1).map { it.id })
        assertEquals(prefs, HomeSections.moveShown(prefs, "rediscover", -1))
    }

    @Test
    fun pinsKeepFieldsAndKindsThisBuildDoesntKnow() {
        val raw = """[{"kind":"station","id":"s1","tap":"playNext","serverId":"srv"},{"kind":"album","id":"a1"},{"kind":"album","id":"a1"}]"""
        val pins = LibraryPins.parse(raw)
        assertEquals(2, pins.size)
        assertEquals(null, pins[0].pinKind)
        assertEquals("""[{"serverId":"srv","kind":"station","id":"s1","tap":"playNext"},{"kind":"album","id":"a1","tap":"open"}]""", LibraryPins.encode(pins))
    }

    @Test
    fun pinningIsRefusedWhenTheLibraryIsFullButUnpinningIsNot() {
        val full = (0 until LibraryPins.MAX).map { PinEntry("album", "a$it") }
        assertEquals(full, LibraryPins.toggled(full, PinKind.Genre, "Folk"))
        assertEquals(LibraryPins.MAX - 1, LibraryPins.toggled(full, PinKind.Album, "a3").size)
        assertEquals(PinEntry("track", "t1", "play"), LibraryPins.toggled(emptyList(), PinKind.Track, "t1").single())
    }

    @Test
    fun movingAPinSkipsOnesThatArentShown() {
        val a = PinEntry("album", "a")
        val gone = PinEntry("album", "gone")
        val b = PinEntry("playlist", "b")
        val pins = listOf(a, gone, b)
        val shown = listOf(a, b)
        assertEquals(listOf(gone, b, a), LibraryPins.moved(pins, a, 1, shown))
        assertEquals(listOf(b, a, gone), LibraryPins.moved(pins, b, -1, shown))
        assertEquals(null, LibraryPins.shownNeighbour(shown, a, -1))
        assertEquals(pins, LibraryPins.moved(pins, a, -1, shown))
    }

    @Test
    fun undoPutsAPinBackWithoutUndoingLaterEdits() {
        val a = PinEntry("album", "a")
        val b = PinEntry("album", "b")
        val c = PinEntry("album", "c")
        // b was unpinned from index 1, then c was pinned.
        assertEquals(listOf(a, b, c), LibraryPins.restored(listOf(a, c), b, 1))
    }

    @Test
    fun draggingAPinPutsItBeforeOrAfterTheOneItLandsOn() {
        val a = PinEntry("album", "a")
        val gone = PinEntry("album", "gone")
        val b = PinEntry("playlist", "b")
        val c = PinEntry("genre", "c")
        val pins = listOf(a, gone, b, c)
        assertEquals(listOf(gone, b, c, a), LibraryPins.movedPast(pins, a, c, later = true))
        assertEquals(listOf(c, a, gone, b), LibraryPins.movedPast(pins, c, a, later = false))
        assertEquals(listOf(a, gone, c, b), LibraryPins.movedPast(pins, c, b, later = false))
        assertEquals(pins, LibraryPins.movedPast(pins, a, a, later = true))
        assertEquals(pins, LibraryPins.movedPast(pins, PinEntry("album", "nope"), a, later = true))
    }

    @Test
    fun unpinningInTheDraftCanBeUndoneInPlace() {
        val a = PinEntry("album", "a")
        val b = PinEntry("artist", "b", "shuffle")
        val c = PinEntry("filter", "c")
        val (without, at) = LibraryPins.unpinned(listOf(a, b, c), b)
        assertEquals(listOf(a, c), without)
        assertEquals(1, at)
        assertEquals(listOf(a, b, c), LibraryPins.restored(without, b, at))
        assertEquals(listOf(a, c) to -1, LibraryPins.unpinned(without, b))
        // The last pin out leaves an empty draft (Done then saves "[]").
        assertEquals(emptyList<PinEntry>() to 0, LibraryPins.unpinned(listOf(a), a))
        assertEquals("[]", LibraryPins.encode(emptyList()))
    }

    @Test
    fun theChipStepsOpenPlayShuffleAndOnlyTheOnePinChanges() {
        assertEquals(listOf(PinTap.Play, PinTap.Shuffle, PinTap.Open), PinTap.entries.map { it.next })
        val a = PinEntry("genre", "Folk")
        val b = PinEntry("album", "b", "play", mapOf("serverId" to kotlinx.serialization.json.JsonPrimitive("s")))
        val pins = listOf(a, b)
        val cycled = LibraryPins.withTap(pins, b, b.pinTap.next)
        assertEquals(listOf(a, b.copy(tap = "shuffle")), cycled)
        assertEquals(b.extra, cycled[1].extra)
    }

    @Test
    fun everythingButSongsChoosesItsTap() {
        assertEquals(listOf(PinKind.Track), PinKind.entries.filterNot { it.choosesTap })
    }

    @Test
    fun theDraftIsChangedOnlyWhenItDiffers() {
        val a = PinEntry("album", "a")
        val b = PinEntry("album", "b")
        val saved = listOf(a, b)
        assertFalse(LibraryPins.changed(saved, LibraryPins.parse(LibraryPins.encode(saved))))
        assertTrue(LibraryPins.changed(saved, listOf(b, a)))
        assertTrue(LibraryPins.changed(saved, listOf(a)))
        assertTrue(LibraryPins.changed(saved, LibraryPins.withTap(saved, a, PinTap.Play)))
        // Moved away and back again is no change.
        assertFalse(LibraryPins.changed(saved, LibraryPins.moved(LibraryPins.moved(saved, a, 1), a, -1)))
    }

    @Test
    fun theGroupsCornersFollowTheDraft() {
        fun edges(n: Int) = (0 until n).map { pinGroupEdges(it, n) }
        val lone = GroupEdges(top = true, bottom = true, start = true, end = true)
        assertEquals(listOf(lone), edges(1))
        // Three: the second pin has nothing under it, so it takes the bottom-end corner; the lone last one both bottom corners.
        assertEquals(
            listOf(
                GroupEdges(top = true, bottom = false, start = true, end = false),
                GroupEdges(top = true, bottom = true, start = false, end = true),
                GroupEdges(top = false, bottom = true, start = true, end = true),
            ),
            edges(3),
        )
        // Four: an even last row, outer corners at the four ends only.
        assertEquals(listOf(true, true, false, false), edges(4).map { it.top })
        assertEquals(listOf(false, false, true, true), edges(4).map { it.bottom })
        assertEquals(listOf(false, true, false, true), edges(4).map { it.end })
    }

    @Test
    fun doneKeepsPinsUnpinnedElsewhereUnpinned() {
        val a = PinEntry("album", "a")
        val b = PinEntry("album", "b")
        val c = PinEntry("album", "c")
        // Reordered here; b unpinned on another device meanwhile.
        assertEquals(listOf(c, a), LibraryPins.merged(listOf(a, b, c), listOf(c, b, a), listOf(a, c)))
    }

    @Test
    fun donePutsPinsAddedElsewhereAtTheEnd() {
        val a = PinEntry("album", "a")
        val b = PinEntry("album", "b")
        val n = PinEntry("playlist", "new", "play")
        // b unpinned here, n pinned elsewhere.
        assertEquals(listOf(a, n), LibraryPins.merged(listOf(a, b), listOf(a), listOf(n, a, b)))
        // Pinned elsewhere and also back here (Undo) only once.
        assertEquals(listOf(a, b), LibraryPins.merged(listOf(a), listOf(a, b), listOf(a, b)))
    }

    @Test
    fun doneKeepsATapChangedElsewhereUnlessTheDraftChangedIt() {
        val a = PinEntry("album", "a", "open")
        val b = PinEntry("artist", "b", "open")
        val draft = listOf(b, a.copy(tap = "play"))
        val current = listOf(a.copy(tap = "shuffle"), b.copy(tap = "shuffle"))
        // a's tap was changed here, so the draft's wins; b's wasn't, so the other device's does.
        assertEquals(listOf(b.copy(tap = "shuffle"), a.copy(tap = "play")), LibraryPins.merged(listOf(a, b), draft, current))
    }

    @Test
    fun doneKeepsUnknownKindsAndTheirFields() {
        val station = LibraryPins.parse("""[{"kind":"station","id":"x","tap":"open","future":1}]""").single()
        val a = PinEntry("album", "a")
        val b = PinEntry("album", "b")
        val original = listOf(station, a, b)
        val merged = LibraryPins.merged(original, listOf(station, b, a), original)
        assertEquals(listOf(station, b, a), merged)
        assertEquals("""[{"future":1,"kind":"station","id":"x","tap":"open"},{"kind":"album","id":"b","tap":"open"},{"kind":"album","id":"a","tap":"open"}]""", LibraryPins.encode(merged))
    }
}
