package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ListSortPrefs
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.TrackRef
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * The Library's lists on the fake core: the sort chip and sheet (an order applies at once, the
 * direction toggles, both are remembered per list on this device), Artists as a grid in the core's
 * order, the Pinned and Recent groups above the full list, and the Library's Recently added
 * heading without its old "Newest first".
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LibraryListsTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private lateinit var core: TestCore

    private fun exists(tag: String, unmerged: Boolean = false) =
        compose.onAllNodesWithTag(tag, useUnmergedTree = unmerged).fetchSemanticsNodes().isNotEmpty()

    private fun await(tag: String) {
        compose.waitUntil(5_000) { exists(tag) }
        compose.waitForIdle()
    }

    private fun click(tag: String, index: Int = 0) {
        await(tag)
        compose.onAllNodesWithTag(tag)[index].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
    }

    private fun start(pins: List<PinEntry> = emptyList()) {
        core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        await("navBar")
        if (pins.isNotEmpty()) core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, LibraryPins.encode(pins)))
        click("navBar.library")
        await("library.grid")
    }

    /** Opens a list from the Library's Browse tiles. */
    private fun openList(list: String) {
        compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.$list"))
        click("library.browse.$list")
        await("libraryList.$list")
        await("library.sort")
    }

    /** Back to the Library from a list. */
    private fun back() {
        compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }
        await("library.grid")
    }

    private fun chip(): String = compose.onNodeWithTag("library.sort").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].first()

    private fun selected(tag: String): Boolean = compose.onNodeWithTag(tag).fetchSemanticsNode().config.getOrNull(SemanticsProperties.Selected) == true

    @Suppress("UNCHECKED_CAST")
    private fun closeSheet() {
        // The sheet is a window of its own: back goes to it, as a user's would.
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val views = (global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }.get(global) as List<android.view.View>).toList()
        views.lastOrNull { it !== compose.activity.window.decorView }?.let { v ->
            compose.runOnUiThread {
                v.dispatchKeyEvent(android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BACK))
                v.dispatchKeyEvent(android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BACK))
            }
        }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitUntil(5_000) { !exists("library.sortSheet") && !exists("songs.filterSheet") }
    }

    @Test
    fun theSortSheetAppliesAtOnceAndTheListRemembersIt() {
        start()
        openList("albums")
        assertEquals("Sort: Title, A–Z", chip())
        click("library.sort")
        await("library.sortSheet")
        assertTrue(selected("library.sort.option.title"))
        assertTrue(selected("library.sort.ascending"))
        app.hocket.ui.a11y.A11yChecks.assertAccessible(compose, "sort sheet")

        // Choosing an order applies it in its usual direction; the sheet stays for the direction.
        click("library.sort.option.dateAdded")
        assertEquals("Sort: Recently added, Newest", chip())
        assertTrue(selected("library.sort.option.dateAdded"))
        assertFalse(selected("library.sort.option.title"))
        assertTrue(selected("library.sort.descending"))
        click("library.sort.ascending")
        assertEquals("Sort: Recently added, Oldest", chip())
        assertTrue(selected("library.sort.ascending"))
        closeSheet()

        // Stored for this list only, on this device.
        assertEquals("dateAdded:asc", ListSortPrefs(compose.activity).get("sort.albums"))

        // Leave and come back: the list opens as it was left; another list keeps its own.
        back()
        openList("songs")
        assertEquals("Sort: Title, A–Z", chip())
        back()
        openList("albums")
        assertEquals("Sort: Recently added, Oldest", chip())
    }

    @Test
    fun artistsAreAGridInTheCoresOrder() {
        start()
        openList("artists")
        val inGrid = hasTestTag("library.artist")
        fun gridArtists() = compose.onAllNodes(inGrid).fetchSemanticsNodes()
        compose.waitUntil(5_000) { gridArtists().size >= 2 }
        // Two columns: the first two cards side by side.
        val (first, second) = gridArtists()
        assertEquals(first.boundsInRoot.top, second.boundsInRoot.top, 1f)
        assertTrue(second.boundsInRoot.left > first.boundsInRoot.right - 1f)
        val lib = core.fake.library
        fun firstName() = gridArtists().first().config[SemanticsProperties.ContentDescription].first()
        assertEquals("Artist ${lib.artists.minBy { it.name.lowercase() }.name}", firstName().substringBefore(","))

        app.hocket.ui.a11y.A11yChecks.assertAccessible(compose, "artists grid")
        click("library.sort")
        await("library.sortSheet")
        click("library.sort.option.albumCount")
        assertEquals("Sort: Albums, Most", chip())
        compose.waitUntil(5_000) { firstName().endsWith("${lib.artists.maxOf { it.albumCount }} albums") }
        click("library.sort.ascending")
        compose.waitUntil(5_000) { firstName().endsWith("${lib.artists.minOf { it.albumCount }} albums") }
        assertEquals("Sort: Albums, Fewest", chip())
        closeSheet()
    }

    @Test
    fun pinsComeFirstThenTheRestOfTheList() {
        val lib0 = TestCore(startPlaying = false).fake.library
        val pinned = listOf(lib0.playlists[3], lib0.playlists[0])
        start(pinned.map { PinEntry("playlist", it.id) } + PinEntry("album", lib0.albums[0].id))
        openList("playlists")
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("row.pinned", useUnmergedTree = true).fetchSemanticsNodes().size == 2 }
        // No Pinned or Recent groups any more: the count and sort, then the pins in pin order, marked.
        assertFalse(exists("library.group.pinned"))
        assertFalse(exists("library.group.recent"))
        val lib = core.fake.library
        val names = compose.onAllNodesWithTag("library.playlist").fetchSemanticsNodes().map { it.config[SemanticsProperties.ContentDescription].first().substringBefore(",") }
        assertEquals(pinned.map { "Playlist ${it.name}" }, names.take(2))
        // Then the rest by name, each once: the pins aren't listed again.
        val rest = lib.playlists.filter { it.id !in pinned.map { p -> p.id } }.sortedBy { it.name.lowercase() }
        assertEquals("Playlist ${rest.first().name}", names[2])
        assertEquals(names.size, names.toSet().size)
        assertTrue(compose.onNodeWithTag("library.sortBar").fetchSemanticsNode().boundsInRoot.top < compose.onAllNodesWithTag("library.playlist").fetchSemanticsNodes().first().boundsInRoot.top)

        // Albums: the pinned album is the first card, marked, and also in its place further on.
        back()
        openList("albums")
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("row.pinned", useUnmergedTree = true).fetchSemanticsNodes().size == 1 }
        val first = compose.onAllNodesWithTag("library.album").fetchSemanticsNodes().first()
        assertTrue(first.config[SemanticsProperties.ContentDescription].first().startsWith("Album ${lib.albums[0].name}"))
    }

    @Test
    fun songsToolbarPlaysTheFilteredListAndItsChipsRemoveFilters() {
        start()
        openList("songs")
        await("songs.toolbar")
        val lib = core.fake.library
        fun songRows() = compose.onAllNodesWithTag("library.songs").fetchSemanticsNodes().firstOrNull()?.children.orEmpty()
            .filter { it.config.getOrNull(SemanticsProperties.ContentDescription) != null && it.config.getOrNull(SemanticsActions.OnClick)?.label == "Play" }

        // Play: the whole list in its sort, none of it needing to be loaded.
        click("songs.play")
        compose.waitUntil(5_000) { core.client.queue.value.total.toInt() == lib.tracks.size }

        // Filter › Loved: the list narrows, the button counts it, a chip shows it.
        click("songs.filter")
        await("songs.filterSheet")
        click("songs.filter.loved")
        closeSheet()
        await("songs.filterChip")
        assertEquals("Filter, 1 on", compose.onNodeWithTag("songs.filter").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].first())
        val loved = lib.tracks.count { it.loved }
        compose.waitUntil(5_000) { songRows().isNotEmpty() && songRows().all { "loved" in it.config[SemanticsProperties.ContentDescription].first() } }
        // Shuffle now plays just the loved songs.
        click("songs.shuffle")
        compose.waitUntil(5_000) { core.client.queue.value.total.toInt() == loved }

        // The chip takes the filter off again.
        click("songs.filterChip")
        compose.waitUntil(5_000) { !exists("songs.filterChip") }
        assertEquals("Filter", compose.onNodeWithTag("songs.filter").fetchSemanticsNode().config[SemanticsProperties.ContentDescription].first())
    }

    @Test
    fun playlistFoldersGroupTheListAndOpenAsPages() {
        start()
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "true"))
        val songs = core.fake.library.tracks.take(3).map { TrackRef(it.serverId, it.id) }
        for (name in listOf("Rock/90s/Grunge", "Rock/90s/Britpop", "Rock / Classics", "Chill/Late night", "AC\\/DC essentials")) core.client.dispatch(Commands.createPlaylist(name, songs))
        openList("playlists")
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("library.playlistFolder").fetchSemanticsNodes().size == 2 }
        fun labels(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().map { it.config[SemanticsProperties.ContentDescription].first() }
        // Folders by name, each counting what is in it all the way down; then the root's playlists.
        assertEquals(listOf("Folder Chill, 1 playlist", "Folder Rock, 3 playlists"), labels("library.playlistFolder"))
        val root = labels("library.playlist").map { it.substringBefore(",") }
        assertTrue(root.contains("Playlist AC/DC essentials"))
        assertTrue(root.none { it.contains("Grunge") || it.contains("Classics") || it.contains("/90s") })
        compose.onAllNodesWithTag("library.playlistFolder")[1].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithText("Rock").fetchSemanticsNodes().isNotEmpty() && labels("library.playlistFolder") == listOf("Folder 90s, 2 playlists") }
        assertEquals(listOf("Playlist Classics"), labels("library.playlist").map { it.substringBefore(",") })
        compose.onAllNodesWithTag("library.playlistFolder")[0].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { labels("library.playlist").map { it.substringBefore(",") }.toSet() == setOf("Playlist Grunge", "Playlist Britpop") }
        // Folders turned off elsewhere: the folder pages leave, back to the whole list under raw names.
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PLAYLIST_FOLDERS, "false"))
        compose.mainClock.advanceTimeBy(2_000)
        compose.waitUntil(5_000) {
            compose.onAllNodesWithText("90s").fetchSemanticsNodes().isEmpty() && compose.onAllNodesWithText("Rock").fetchSemanticsNodes().isEmpty() && exists("library.sortBar")
        }
        assertFalse(exists("library.playlistFolder"))
        assertTrue(compose.onAllNodesWithText("Playlists").fetchSemanticsNodes().isNotEmpty())
    }

    @Test
    fun albumsTileFansRecentCovers() {
        start()
        compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.albums"))
        compose.waitUntil(5_000) { exists("library.browse.albums.fan.0", unmerged = true) }
        assertTrue(exists("library.browse.albums.fan", unmerged = true))
        assertTrue(exists("library.browse.albums.fan.0", unmerged = true))
        openList("albums")
        await("library.sortBar")
        assertFalse(exists("library.group.recent"))
    }

    @Test
    fun recentlyAddedHasNoNewestFirstNote() {
        start()
        compose.onNodeWithTag("library.grid").performScrollToNode(hasText("Recently added"))
        compose.waitForIdle()
        assertTrue(compose.onAllNodesWithText("Recently added").fetchSemanticsNodes().isNotEmpty())
        assertTrue(compose.onAllNodesWithText("Newest first").fetchSemanticsNodes().isEmpty())
    }
}
