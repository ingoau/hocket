package app.hocket.ui.components

import app.hocket.core.ActionIds
import app.hocket.core.MenuItemIds
import app.hocket.core.api.MenuItem
import app.hocket.core.api.MenuSection
import app.hocket.core.Commands
import app.hocket.core.api.TrackRef
import app.hocket.core.api.ActionDescriptor
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.ActionTargetAlbumsInner
import app.hocket.core.api.QueueView
import app.hocket.core.api.RepeatMode
import app.hocket.core.api.OfflineState
import app.hocket.core.api.Playlist
import app.hocket.core.api.PlaylistEntryRef
import app.hocket.core.api.PlaylistMembership
import app.hocket.share.geniusAppQuery
import app.hocket.share.geniusSearch
import app.hocket.core.api.ShareKind
import app.hocket.core.api.ShareLink
import app.hocket.core.api.ShareService
import app.hocket.share.ShareFormat
import app.hocket.share.formatShareLinks
import app.hocket.share.separatorJson
import app.hocket.share.shareChoices
import app.hocket.share.shareTarget
import app.hocket.share.ShareChoice
import app.hocket.share.service
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The menus' and the add to playlist sheet's pure rules: placement, grouping, ticks, Done's commands and words. */
class MenuLogicTest {
    private fun d(id: String, enabled: Boolean = true, destructive: Boolean = false) = ActionDescriptor(id, id, "x", "c", enabled, null, true, destructive)

    private fun playlist(id: String, name: String, songs: Int = 10, changed: Double? = null, smart: Boolean = false, mine: Boolean = true) =
        Playlist(id, "s", name, null, "me", false, songs.toUInt(), 0u, null, null, changed, smart, mine, OfflineState.None)

    /** A core menu row: [actions] its registry actions (none for an app item). */
    private fun item(id: String, section: MenuSection, folded: Boolean = false, vararg actions: ActionDescriptor) = MenuItem(id, section, folded, actions.toList())
    private fun row(id: String, section: MenuSection, folded: Boolean = false) = item(id, section, folded, d(id))

    /** One song's menu as the core lays it out in a list (`a_song_keeps_both_go_to_rows_in_the_short_list`). */
    private val song = CoreMenu(listOf(
        row(ActionIds.PLAY, MenuSection.Play), row(ActionIds.PLAY_NEXT, MenuSection.Play), row(ActionIds.PLAY_LATER, MenuSection.Play),
        item(MenuItemIds.RATING, MenuSection.Rate, false, *(5 downTo 0).map { d(ActionIds.rate(it)) }.toTypedArray()),
        item(ActionIds.LOVE, MenuSection.Rate, false, d(ActionIds.LOVE), d(ActionIds.UNLOVE)),
        row(ActionIds.ADD_TO_PLAYLIST, MenuSection.Organise), row(ActionIds.STASH, MenuSection.Organise),
        item(ActionIds.PIN_TO_LIBRARY, MenuSection.Organise, true, d(ActionIds.PIN_TO_LIBRARY), d(ActionIds.UNPIN_FROM_LIBRARY, enabled = false)),
        row(ActionIds.GO_TO_ALBUM, MenuSection.GoTo), row(ActionIds.GO_TO_ARTIST, MenuSection.GoTo),
        item(ActionIds.DOWNLOAD, MenuSection.Keep, false, d(ActionIds.DOWNLOAD), d(ActionIds.UNPIN)),
        item(MenuItemIds.SHARE, MenuSection.Keep),
        item(MenuItemIds.INFO, MenuSection.About, true), item(MenuItemIds.GENIUS, MenuSection.About, true),
        row(ActionIds.REMOVE_FROM_QUEUE, MenuSection.Danger),
    ))

    @Test
    fun theSongMenuFollowsTheCoresRowsAndFolds() {
        val l = sheetLayout(song, canGoToAlbum = true, canGoToArtist = true)
        assertEquals(listOf(ActionIds.PLAY, ActionIds.PLAY_NEXT, ActionIds.PLAY_LATER), l.play.map { it.id })
        assertTrue(l.love != null && l.rating)
        assertEquals(listOf(ActionIds.ADD_TO_PLAYLIST, ActionIds.STASH, ActionIds.GO_TO_ALBUM, ActionIds.GO_TO_ARTIST, "download", "share"), l.primary.map { it.key })
        assertEquals(listOf("pin", "info", "genius"), l.more.map { it.key })
        // Removing is last and never under More.
        assertEquals(listOf(ActionIds.REMOVE_FROM_QUEUE), l.danger.map { it.key })
        assertEquals(3, l.hidden)
        // Nowhere to go: no go-to rows.
        assertTrue(sheetLayout(song).primary.none { it is MenuEntry.GoTo })
    }

    @Test
    fun starsAndTheHeartOnlyWithTheirRows() {
        // Rating switched off (or hidden by the user): the core leaves the row out, and so do the stars.
        val l = sheetLayout(CoreMenu(song.items.filter { it.id != MenuItemIds.RATING && it.id != ActionIds.LOVE }))
        assertTrue(!l.rating && l.love == null)
    }

    @Test
    fun extrasTopTheListDestructiveOnesGoLastAndAppItemsSitWhereTheCorePutsThem() {
        val remove = SongMenuExtra("Remove from Late night", app.hocket.ui.icons.HocketIcons.Filled.Remove, {}, destructive = true, testTag = "rm", replaces = ActionIds.REMOVE_FROM_QUEUE)
        val sleep = SongMenuExtra("Sleep timer", app.hocket.ui.icons.HocketIcons.Filled.Bedtime, {}, testTag = "sleep")
        val timing = SongMenuExtra("Lyrics timing", app.hocket.ui.icons.HocketIcons.Filled.Tune, {}, testTag = "timing", item = MenuItemIds.LYRICS_TIMING)
        val menu = CoreMenu(song.items.dropLast(1) + item(MenuItemIds.LYRICS_TIMING, MenuSection.About, true) + song.items.takeLast(1))
        val extras = listOf(remove, sleep, timing)
        val l = sheetLayout(menu, extras, canGoToAlbum = true, canGoToArtist = true)
        assertEquals("sleep", l.primary.first().key)
        assertEquals(listOf("pin", "info", "genius", "timing"), l.more.map { it.key })
        // The extra stands in for the row it replaces.
        assertEquals(listOf("rm"), l.danger.map { it.key })
        // What the query is asked with: the extras that count, and the app items.
        assertEquals(1, menuExtraCount(extras))
        assertEquals(listOf(MenuItemIds.SHARE, MenuItemIds.INFO, MenuItemIds.GENIUS, MenuItemIds.LYRICS_TIMING), menuAppItems(MenuKind.Song, 1, hasInfo = true, extras))
        assertEquals(listOf(MenuItemIds.SHARE), menuAppItems(MenuKind.Songs, 3, hasInfo = false))
        assertEquals(listOf(MenuItemIds.SHARE), menuAppItems(MenuKind.Artist, 1, hasInfo = false))
        assertEquals(emptyList<String>(), menuAppItems(MenuKind.Other, 2, hasInfo = false))
    }

    @Test
    fun anExtraUnderMoreLeadsMoreAndLeavesTheShortListsRoom() {
        val sleep = SongMenuExtra("Sleep timer", app.hocket.ui.icons.HocketIcons.Filled.Bedtime, {}, testTag = "sleep", underMore = true)
        val l = sheetLayout(song, listOf(sleep), canGoToAlbum = true, canGoToArtist = true)
        assertTrue(l.primary.none { it.key == "sleep" })
        assertEquals("sleep", l.more.first().key)
        assertEquals(0, menuExtraCount(listOf(sleep)))
        // A menu that folds nothing keeps it in the list rather than alone under More.
        val short = sheetLayout(CoreMenu(song.items.map { it.copy(folded = false) }), listOf(sleep), canGoToAlbum = true, canGoToArtist = true)
        assertEquals("sleep", short.primary.first().key)
        assertTrue(short.more.isEmpty())
    }

    @Test
    fun theHeaderLinksTheArtistAtItsStartAndTheAlbumAtItsEnd() {
        val s = MenuSubject(MenuKind.Song, "Roygbiv", subtitle = "Boards of Canada · Music Has the Right", album = "Music Has the Right", artist = "Boards of Canada")
        val (artist, album) = headerLinkRanges(s.subtitle!!, s, artist = true, album = true)
        assertEquals(0 until 16, artist)
        assertEquals(19 until s.subtitle!!.length, album)
        assertEquals(null to null, headerLinkRanges(s.subtitle!!, s, artist = false, album = false))
        // An album's menu has no album link (its name is the title).
        val al = MenuSubject(MenuKind.Album, "Geogaddi", subtitle = "Boards of Canada · 2002", album = "Geogaddi", artist = "Boards of Canada")
        assertEquals((0 until 16) to null, headerLinkRanges(al.subtitle!!, al, artist = true, album = true))
    }

    @Test
    fun severalArtistsAreChoices() {
        val s = MenuSubject(MenuKind.Song, "Song", artistId = "a1", artist = "A & B",
            artists = listOf(app.hocket.ui.player.TrackArtist("a1", "A"), app.hocket.ui.player.TrackArtist("b1", "B"), app.hocket.ui.player.TrackArtist(null, "C")))
        assertEquals(listOf("a1" to "A", "b1" to "B"), s.artistChoices)
        assertEquals(listOf("a1" to "A & B"), MenuSubject(MenuKind.Song, "Song", artistId = "a1", artist = "A & B").artistChoices)
    }

    @Test
    fun theSavedQueuePinIsOneRowAndLibraryKeepsBothHalves() {
        val saved = CoreMenu(listOf(
            row(ActionIds.RESTORE_SAVED_QUEUE, MenuSection.Organise),
            item(ActionIds.PIN_SAVED_QUEUE, MenuSection.Organise, false, d(ActionIds.PIN_SAVED_QUEUE), d(ActionIds.UNPIN_SAVED_QUEUE)),
            item(ActionIds.ADD_TO_LIBRARY, MenuSection.Organise, false, d(ActionIds.ADD_TO_LIBRARY), d(ActionIds.REMOVE_FROM_LIBRARY)),
        ))
        assertEquals(listOf(ActionIds.RESTORE_SAVED_QUEUE, ActionIds.UNPIN_SAVED_QUEUE, ActionIds.ADD_TO_LIBRARY, ActionIds.REMOVE_FROM_LIBRARY), sheetLayout(saved, queuePinned = true).primary.map { it.key })
        assertEquals(listOf(ActionIds.RESTORE_SAVED_QUEUE, ActionIds.PIN_SAVED_QUEUE, ActionIds.ADD_TO_LIBRARY, ActionIds.REMOVE_FROM_LIBRARY), sheetLayout(saved, queuePinned = false).primary.map { it.key })
        assertEquals(listOf(ActionIds.RESTORE_SAVED_QUEUE, ActionIds.PIN_SAVED_QUEUE, ActionIds.ADD_TO_LIBRARY, ActionIds.REMOVE_FROM_LIBRARY), sheetLayout(saved).primary.map { it.key })
    }

    @Test
    fun aMenuWithNothingInTheShortListPromotesMore() {
        val l = sheetLayout(CoreMenu(listOf(row(ActionIds.RESTORE_SAVED_QUEUE, MenuSection.Organise, folded = true), row(ActionIds.DELETE_SAVED_QUEUE, MenuSection.Danger))))
        assertEquals(listOf(ActionIds.RESTORE_SAVED_QUEUE), l.primary.map { it.key })
        assertEquals(listOf(ActionIds.DELETE_SAVED_QUEUE), l.danger.map { it.key })
    }

    @Test
    fun shareOffersLinksForEveryKindAndTheFileOnlyForOneSong() {
        assertTrue(shareChoices(MenuKind.Song).file && shareChoices(MenuKind.Song).songLink)
        assertTrue(!shareChoices(MenuKind.Songs).file && shareChoices(MenuKind.Songs).songLink && shareChoices(MenuKind.Songs).navidrome)
        assertTrue(!shareChoices(MenuKind.Song, count = 3).file && shareChoices(MenuKind.Song, count = 3).songLink)
        assertTrue(shareChoices(MenuKind.Album).songLink && !shareChoices(MenuKind.Album).file)
        assertTrue(shareChoices(MenuKind.Artist).navidrome && !shareChoices(MenuKind.Artist).songLink)
        assertTrue(shareChoices(MenuKind.Playlist).navidrome && !shareChoices(MenuKind.Playlist).songLink)
        assertTrue(!shareChoices(MenuKind.Other).any)
        assertEquals(ShareService.Squigly, ShareChoice.SongLink.service())
        assertEquals(ShareService.Navidrome, ShareChoice.Navidrome.service())
        assertEquals("https://genius.com/search?q=%22Roygbiv%22%20%22Boards%20of%20Canada%22", geniusSearch("Roygbiv", "Boards of Canada"))
        assertNull(geniusSearch("  ", "Boards of Canada"))
        assertEquals("Roygbiv Boards of Canada", geniusAppQuery(" Roygbiv ", "Boards of Canada"))
        assertEquals("Roygbiv", geniusAppQuery("Roygbiv", " "))
        assertNull(geniusAppQuery("", "Boards of Canada"))
        val links = listOf(
            ShareLink(ShareKind.Song, "t1", "Roygbiv – Boards of Canada", "https://n.example/a"),
            ShareLink(ShareKind.Album, "al1", "", "https://n.example/b"),
            ShareLink(ShareKind.Song, "t2", "Gone", null),
            ShareLink(ShareKind.Artist, "ar1", " Burial ", "https://n.example/c"),
        )
        assertEquals("https://n.example/a\nhttps://n.example/b\nhttps://n.example/c", formatShareLinks(links, ShareFormat()))
        assertEquals("https://n.example/a https://n.example/b https://n.example/c", formatShareLinks(links, ShareFormat(oneLine = true)))
        // A link the library can't name stays bare; one that wasn't made is left out.
        assertEquals("Roygbiv – Boards of Canada: https://n.example/a\nhttps://n.example/b\nBurial: https://n.example/c", formatShareLinks(links, ShareFormat(labels = true)))
        assertEquals(ShareFormat(oneLine = true, labels = true), ShareFormat.of("\"space\"", "true"))
        assertEquals(ShareFormat(), ShareFormat.of(null, "1"))
        assertEquals("\"space\"", ShareFormat(oneLine = true).separatorJson())
        // The player's menu names no target: its song is shared.
        val ref = app.hocket.core.api.TrackRef("s", "t1")
        assertEquals(ActionTarget.Tracks(app.hocket.core.api.ActionTargetTracksInner(listOf(ref))), shareTarget(MenuSubject(MenuKind.Song, "Roygbiv", trackId = "t1", trackSource = "s"), ActionTarget.None))
        assertEquals(ActionTarget.Albums(ActionTargetAlbumsInner(listOf("al1"))), shareTarget(MenuSubject(MenuKind.Album, "Geogaddi", albumId = "al1"), ActionTarget.None))
    }

    @Test
    fun groupsArePinnedRecentThenAllByNameAndOneMatchesGroupWhileSearching() {
        val lists = listOf(
            playlist("late", "Late night", changed = 1.0), playlist("drives", "Songs for long drives", changed = 2.0),
            playlist("run", "Run club", changed = 9.0), playlist("sunday", "Sunday slow", changed = 8.0),
            playlist("focus", "Focus", changed = 7.0), playlist("morning", "Morning coffee", changed = 3.0), playlist("road", "Road trip", changed = null),
            playlist("smart", "Smart", smart = true), playlist("theirs", "Theirs", mine = false),
        )
        val addable = addablePlaylists(lists)
        assertTrue(addable.none { it.id == "smart" || it.id == "theirs" })
        val sections = pickerSections(addable, listOf("late", "gone", "drives"), "")
        assertEquals(listOf(PickerGroup.Pinned, PickerGroup.Recent, PickerGroup.All), sections.map { it.group })
        assertEquals(listOf("late", "drives"), sections[0].playlists.map { it.id })
        assertEquals(listOf("run", "sunday", "focus"), sections[1].playlists.map { it.id })
        assertEquals(listOf("morning", "road"), sections[2].playlists.map { it.id })
        val matches = pickerSections(addable, listOf("late"), " DRIVE ")
        assertEquals(listOf(PickerGroup.Matches), matches.map { it.group })
        assertEquals(listOf("drives"), matches.single().playlists.map { it.id })
        assertEquals(emptyList<PickerSection>(), pickerSections(addable, emptyList(), "zzz"))
    }

    @Test
    fun withPlaylistFoldersAllLeadsWithFoldersThatOpenInPlace() {
        val lists = listOf(
            playlist("grunge", "Rock/90s/Grunge"), playlist("classics", "Rock/Classics"), playlist("late", "Chill/Late night", changed = 5.0),
            playlist("acdc", "AC\\/DC"), playlist("plain", "Plain"),
        )
        val on = app.hocket.core.PlaylistNamer(true)
        val root = pickerSections(lists, emptyList(), "", on)
        assertEquals(listOf(PickerGroup.Recent, PickerGroup.All), root.map { it.group })
        // Recent mixes folders; All holds the root's folders, then its playlists by shown name.
        assertEquals(listOf("late"), root[0].playlists.map { it.id })
        assertEquals(listOf("Chill", "Rock"), root[1].folders.map { it.name })
        assertEquals(listOf("acdc", "plain"), root[1].playlists.map { it.id })
        val rock = pickerSections(lists, emptyList(), "", on, listOf("Rock")).single()
        assertEquals(PickerGroup.Folder, rock.group)
        assertEquals(listOf("90s"), rock.folders.map { it.name })
        assertEquals(listOf("classics"), rock.playlists.map { it.id })
        // Searching is flat, and matches a folder's name; never the slash.
        assertEquals(listOf("classics", "grunge"), pickerSections(lists, emptyList(), "rock", on).single().playlists.map { it.id })
        assertEquals(emptyList<PickerSection>(), pickerSections(lists, emptyList(), "k/c", on))
        // Off, nothing changes: no folders, raw names.
        assertTrue(pickerSections(lists, emptyList(), "").all { it.folders.isEmpty() })
        assertEquals(listOf("classics"), pickerSections(lists, emptyList(), "k/c").single().playlists.map { it.id })
    }

    private fun membership(vararg entries: Pair<String, List<Pair<String, Int>>>) =
        entries.map { (id, refs) -> PlaylistMembership(id, refs.map { (t, i) -> PlaylistEntryRef(t, i.toUInt()) }, true) }

    @Test
    fun oneSongTicksBadgesAndDone() {
        val late = playlist("late", "Late night", 38)
        val sunday = playlist("sunday", "Sunday slow", 19)
        val run = playlist("run", "Run club", 52)
        var e = PickerEdits.of(listOf("t"), membership("late" to listOf("t" to 4), "sunday" to listOf("t" to 2, "t" to 7), "run" to emptyList()))
        assertEquals(PickerRow(Tick.On, null, PickerNote.None, 38), e.row(late))
        assertEquals(PickerRow(Tick.On, 2, PickerNote.None, 19), e.row(sunday))
        assertEquals(PickerRow(Tick.Off, null, PickerNote.None, 52), e.row(run))
        // Unticking a playlist holding it twice asks; "Remove one" drops the last copy.
        assertEquals(PickerTap.AskWhichCopies, e.tap("sunday"))
        e = e.removeOne("sunday")
        assertEquals(PickerRow(Tick.On, null, PickerNote.Removing, 18), e.row(sunday))
        e = (e.tap("run") as PickerTap.Changed).edits
        assertEquals(PickerRow(Tick.On, null, PickerNote.Adding, 53), e.row(run))
        e = e.addCopy("run")
        assertEquals(PickerRow(Tick.On, 2, PickerNote.Adding, 54), e.row(run))
        val ids = listOf("late", "sunday", "run")
        assertEquals(1 to 1, e.pending(ids))
        assertEquals(3, e.inCount(ids))
        assertEquals(listOf(Commands.playlistAdd("run", (listOf("t", "t")).map { TrackRef("", it) }), Commands.playlistRemove("sunday", listOf(7))), e.commands())
        assertEquals(PickerOutcome.AddedAndRemoved(1, 1), e.outcome(mapOf()))
        // Ticking again after unticking puts back what was there: no change.
        val untouched = PickerEdits.of(listOf("t"), membership("late" to listOf("t" to 4)))
        val back = ((untouched.tap("late") as PickerTap.Changed).edits.tap("late") as PickerTap.Changed).edits
        assertEquals(emptyList<Any>(), back.commands())
        assertNull(back.outcome(mapOf()))
    }

    @Test
    fun removingEveryCopyRemovesEveryIndexHighestFirst() {
        val e = PickerEdits.of(listOf("t"), membership("sunday" to listOf("t" to 2, "t" to 7, "t" to 5))).removeAll("sunday")
        assertEquals(listOf(Commands.playlistRemove("sunday", listOf(7, 5, 2))), e.commands())
        assertEquals(PickerOutcome.RemovedFrom("Sunday slow"), e.outcome(mapOf("sunday" to "Sunday slow")))
        assertEquals(PickerOutcome.RemovedSome(1, "Sunday slow"), PickerEdits.of(listOf("t"), membership("sunday" to listOf("t" to 2, "t" to 7))).removeOne("sunday").outcome(mapOf("sunday" to "Sunday slow")))
    }

    @Test
    fun outcomesNameTheOnePlaylistOrCountThem() {
        val base = PickerEdits.of(listOf("t"), membership("a" to emptyList(), "b" to emptyList(), "c" to listOf("t" to 0)))
        val names = mapOf("a" to "Run club", "c" to "Late night")
        assertEquals(PickerOutcome.AddedTo("Run club"), base.addCopy("a").outcome(names))
        assertEquals(PickerOutcome.AddedAgain("Late night"), base.addCopy("c").outcome(names))
        assertEquals(PickerOutcome.AddedToMany(2), base.addCopy("a").addCopy("b").outcome(names))
    }

    @Test
    fun severalSongsShowMixedAndTickingAddsTheMissingOnes() {
        val p = playlist("p", "Mix", 20)
        var e = PickerEdits.of(listOf("a", "b", "c"), membership("p" to listOf("a" to 3, "c" to 9)))
        assertEquals(Tick.Mixed, e.row(p).tick)
        e = (e.tap("p") as PickerTap.Changed).edits
        assertEquals(PickerRow(Tick.On, null, PickerNote.Adding, 21), e.row(p))
        assertEquals(listOf(Commands.playlistAdd("p", (listOf("b")).map { TrackRef("", it) })), e.commands())
        // On -> off removes every copy of the songs; off -> back to what it held.
        e = (e.tap("p") as PickerTap.Changed).edits
        assertEquals(Tick.Off, e.row(p).tick)
        assertEquals(listOf(Commands.playlistRemove("p", listOf(9, 3))), e.commands())
        e = (e.tap("p") as PickerTap.Changed).edits
        assertEquals(Tick.Mixed, e.row(p).tick)
        assertEquals(emptyList<Any>(), e.commands())
        // Another copy of each (a and c: a second copy; b: its first), in one add.
        assertEquals(listOf(Commands.playlistAdd("p", (listOf("a", "b", "c")).map { TrackRef("", it) })), e.addCopy("p").commands())
        // Two more of each: the copies go in rounds.
        assertEquals(listOf(Commands.playlistAdd("p", (listOf("a", "b", "c", "a", "b", "c")).map { TrackRef("", it) })), e.addCopy("p").addCopy("p").commands())
    }
}
