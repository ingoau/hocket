package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.InMemoryNavBarPrefs
import app.hocket.RecentSearchPrefs
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.Command
import app.hocket.core.api.CommandStashAddInner
import app.hocket.core.api.QueryResult
import app.hocket.core.ref
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalNavBarPrefs
import app.hocket.ui.screens.library.LibraryPins
import app.hocket.ui.screens.library.PinEntry
import app.hocket.ui.screens.library.PinKind
import app.hocket.ui.screens.library.PinTap
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Covers the swipe-up / hold quick menus across the full player, bottom navigation bar, and stash
 * chip, including swipe-only menu buttons (`allowLongPress = false`) and the global
 * `swipe.quickMenus` setting.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class QuickMenusTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private lateinit var core: TestCore

    private val dp: Float get() = compose.activity.resources.displayMetrics.density

    private fun exists(tag: String): Boolean =
        compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    private fun bounds(tag: String) =
        compose.onNodeWithTag(tag, useUnmergedTree = true).fetchSemanticsNode().boundsInRoot

    private fun startShell(
        navIds: List<String> = emptyList(),
        startPlaying: Boolean = true,
    ) {
        core = TestCore(startPlaying = startPlaying)
        val navPrefs = InMemoryNavBarPrefs(navIds)
        compose.setThemedContent(core) {
            CompositionLocalProvider(LocalNavBarPrefs provides navPrefs) {
                AppRoot(core.client)
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        compose.waitUntil(5_000) { exists("navBar") }
        compose.waitForIdle()
    }


    private fun expandPlayer() {
        compose.waitUntil(5_000) { exists("miniPlayer.info") }
        compose.onNodeWithTag("miniPlayer.info").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("player.playPause") }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
    }

    private fun swipeUpAndSelect(anchorTag: String, itemTag: String) {
        val anchorBounds = bounds(anchorTag)
        compose.onNodeWithTag(anchorTag).performTouchInput {
            down(center)
            moveBy(Offset(0f, -32f * dp), delayMillis = 32)
        }
        compose.waitUntil(5_000) { exists(itemTag) }
        compose.mainClock.advanceTimeBy(400)
        compose.waitForIdle()
        val itemBounds = bounds(itemTag)
        val localTarget = Offset(itemBounds.center.x - anchorBounds.left, itemBounds.center.y - anchorBounds.top)
        compose.onNodeWithTag(anchorTag).performTouchInput {
            moveTo(localTarget, delayMillis = 32)
            up()
        }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
    }

    private fun searchText(): String? =
        if (!exists("search.input")) null
        else compose.onNodeWithTag("search.input", useUnmergedTree = true).fetchSemanticsNode()
            .config.getOrNull(SemanticsProperties.EditableText)?.text

    /** Presses and holds [tag] past the long-press timeout, then asserts no [menuTag] opened. */
    private fun assertHoldOpensNoMenu(tag: String, menuTag: String) {
        compose.onNodeWithTag(tag).performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("hold on $tag does not open $menuTag", exists(menuTag))
    }

    @After
    fun clearRecentSearches() {
        RecentSearchPrefs(compose.activity).clear()
    }

    /**
     * Player device output switcher (`player.connect`): swipe-up switches device immediately;
     * tap-and-hold does NOT open the quick menu and preserves pulling playback back to this phone.
     */
    @Test
    fun playerDeviceSwitcherSwipesUpToSwitchAndKeepsLongPressTakeover() {
        startShell()
        expandPlayer()
        val laptop = core.client.devices.value.first { it.id == "laptop" }
        val self = core.client.devices.value.first { it.isSelf }

        // Swipe up on player.connect and select the laptop to hand off playback.
        swipeUpAndSelect("player.connect", "player.connect.menu.device.${laptop.id}")
        compose.waitUntil(5_000) { core.client.devices.value.first { it.id == laptop.id }.playing && !core.client.ownsTransport.value }
        compose.waitForIdle()
        // The "Now playing on Laptop" snackbar shows at the top over the full player, so it
        // doesn't sit over player.connect during the next touch.
        compose.waitUntil(2_000) { exists("shell.snackbar") && compose.onNodeWithTag("shell.snackbar").fetchSemanticsNode().children.isNotEmpty() }
        val snackTop = compose.onNodeWithTag("shell.snackbar").fetchSemanticsNode().boundsInRoot.top
        val connectTop = compose.onNodeWithTag("player.connect").fetchSemanticsNode().boundsInRoot.top
        assertTrue("snackbar is above the player controls", snackTop < connectTop / 2)
        assertFalse("menu closes after release", exists("player.connect.menu"))

        // Tap-and-hold on player.connect must NOT open the quick menu; it pulls playback back here.
        compose.onNodeWithTag("player.connect").performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("long-press does not open device quick menu", exists("player.connect.menu"))
        compose.waitUntil(5_000) { core.client.devices.value.first { it.id == self.id }.playing }
    }

    /**
     * Player More (`player.more`): swipe-up offers the top always-shown song menu items (e.g. Love)
     * and executes them on release; tap-and-hold does NOT open the quick menu.
     */
    @Test
    fun playerMoreMenuSwipesUpForAlwaysShownItemsAndIgnoresLongPress() {
        startShell()
        expandPlayer()
        val initiallyLoved = core.client.nowPlaying.value!!.track.loved

        // Hold does not open the quick menu on menu-opening buttons.
        compose.onNodeWithTag("player.more").performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("long-press does not open quick menu on player.more", exists("player.more.menu"))

        // Swipe up on player.more and select Love/Unlove.
        swipeUpAndSelect("player.more", "player.more.menu.love")
        compose.waitUntil(5_000) { core.client.nowPlaying.value?.track?.loved == !initiallyLoved }
        assertFalse("menu closes after release", exists("player.more.menu"))
    }

    /**
     * Player Add to playlist (`player.addToPlaylist`): swipe-up toggles membership in a playlist
     * (adds on first flick, removes on second flick); tap-and-hold does NOT open the quick menu.
     */
    @Test
    fun playerAddToPlaylistSwipesUpToToggleMembership() {
        startShell()
        expandPlayer()
        val track = core.client.nowPlaying.value!!.track
        val playlist = runBlocking {
            val all = (core.client.query(Queries.playlists("")) as QueryResult.Playlists).data
            all.first { !it.isSmart && it.isMine }
        }
        fun isInPlaylist(): Boolean = runBlocking {
            val mem = (core.client.query(Queries.playlistMembership("", listOf(track.ref))) as QueryResult.Membership).data
            mem.firstOrNull { it.playlistId == playlist.id }?.entries?.any { it.trackId == track.id } == true
        }
        val wasIn = isInPlaylist()

        // Hold does not open the quick menu on player.addToPlaylist.
        compose.onNodeWithTag("player.addToPlaylist").performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("long-press does not open quick menu on player.addToPlaylist", exists("player.addToPlaylist.menu"))

        // 1st swipe-up flick toggles membership.
        swipeUpAndSelect("player.addToPlaylist", "player.addToPlaylist.menu.${playlist.id}")
        compose.waitUntil(5_000) { isInPlaylist() == !wasIn }
        assertFalse("menu closes after release", exists("player.addToPlaylist.menu"))

        // 2nd swipe-up flick toggles membership back.
        swipeUpAndSelect("player.addToPlaylist", "player.addToPlaylist.menu.${playlist.id}")
        compose.waitUntil(5_000) { isInPlaylist() == wasIn }
    }

    /**
     * Library bottom-bar tab: swiping up or holding shows pinned items with their tap actions
     * (Play / Shuffle / Open) and executes `performPin` on selection.
     */
    @Test
    fun libraryTabQuickMenuShowsPinnedItemsAndExecutesTapAction() {
        startShell()
        val album = core.fake.library.albums[1]
        val pinsJson = LibraryPins.encode(listOf(PinEntry(PinKind.Album.id, album.id, PinTap.Play.id)))
        core.client.dispatch(Commands.setSetting(SettingKeys.LIBRARY_PINS, pinsJson))
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.LIBRARY_PINS]?.value == pinsJson }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()

        swipeUpAndSelect("navBar.library", "navBar.library.menu.${PinKind.Album.id}.${album.id}")
        compose.waitUntil(5_000) { core.client.queue.value.contextLabel == album.name }
        assertFalse("shell quick menu closes after selection", exists("navBar.library.menu"))
    }

    /**
     * Search bottom-bar tab: holding or swiping up shows recent searches and opens Search with
     * the chosen query.
     */
    @Test
    fun searchTabQuickMenuRunsRecentSearch() {
        RecentSearchPrefs(compose.activity).remember("ambient")
        startShell()

        swipeUpAndSelect("navBar.search", "navBar.search.menu.0")
        compose.waitUntil(5_000) { searchText() == "ambient" }
    }

    private fun moveFinger(to: Offset) {
        compose.onRoot().performTouchInput { moveTo(to, delayMillis = 32) }
        compose.mainClock.advanceTimeBy(400)
        compose.waitForIdle()
    }

    @Test
    fun holdingThenDriftingDownWithinTheBarKeepsTheMenuForTaps() {
        startShell(startPlaying = false)
        val home = bounds("navBar.home")
        compose.onRoot().performTouchInput { down(home.center) }
        compose.mainClock.advanceTimeBy(800)
        assertTrue(exists("navBar.home.menu"))
        moveFinger(home.center + Offset(0f, 12f * dp))
        compose.onRoot().performTouchInput { up() }
        compose.waitForIdle()
        assertTrue(exists("navBar.home.menu"))
        assertEquals(home.width, bounds("navBar.home").width, 1f)
    }

    @Test
    fun shortUpwardFlickAndWobbleInsideTheButtonDoesNotStartSliding() {
        startShell(startPlaying = false)
        val home = bounds("navBar.home")
        compose.onRoot().performTouchInput { down(home.center) }
        moveFinger(home.center - Offset(0f, 12f * dp))
        assertTrue(exists("navBar.home.menu"))
        moveFinger(home.center)
        assertTrue(exists("navBar.home.menu"))
        assertEquals(home.width, bounds("navBar.home").width, 1f)
        compose.onRoot().performTouchInput { up() }
    }

    @Test
    fun straightUpKeepsTheLabelUntilReturningToSlide() {
        startShell(startPlaying = false)
        val home = bounds("navBar.home")
        val library = bounds("navBar.library")
        compose.onRoot().performTouchInput { down(home.center) }
        moveFinger(home.center + Offset(4f * dp, -36f * dp))
        assertTrue(exists("navBar.home.menu"))
        assertEquals(home.width, bounds("navBar.home").width, 1f)
        moveFinger(bounds("navBar.home.menu.settings").center)
        moveFinger(home.center)
        assertFalse(exists("navBar.home.menu"))
        assertTrue(bounds("navBar.home").width < home.width)
        moveFinger(library.center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { exists("library.grid") }
        assertFalse(exists("settings.categories"))
    }

    @Test
    fun oneContactCanSlideThroughPagesSteerTwoMenusAndReleaseOnAnAction() {
        RecentSearchPrefs(compose.activity).remember("ambient")
        startShell(startPlaying = false)
        val home = bounds("navBar.home").center
        val library = bounds("navBar.library").center
        compose.onRoot().performTouchInput { down(home) }
        moveFinger(library)
        assertTrue(exists("library.grid"))
        moveFinger(bounds("navBar.home").center)
        val inset = bounds("home.screen").top
        moveFinger(home - Offset(0f, 48f * dp))
        assertTrue(exists("navBar.home.menu"))
        assertTrue(bounds("home.screen").top < inset)
        moveFinger(bounds("navBar.home.menu.settings").center)
        moveFinger(home)
        assertFalse(exists("navBar.home.menu"))
        assertEquals(inset, bounds("home.screen").top, 1f)
        val search = bounds("navBar.search").center
        moveFinger(search)
        assertTrue(exists("search.screen"))
        moveFinger(search - Offset(0f, 48f * dp))
        assertTrue(exists("navBar.search.menu"))
        moveFinger(bounds("navBar.search.menu.0").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { searchText() == "ambient" }
        assertFalse(exists("navBar.search.menu"))
    }

    @Test
    fun smallDriftAcrossARowEdgeKeepsThePreviousSelection() {
        RecentSearchPrefs(compose.activity).apply {
            remember("ambient")
            remember("jazz")
        }
        startShell(startPlaying = false)
        val search = bounds("navBar.search").center
        compose.onRoot().performTouchInput { down(search) }
        moveFinger(search - Offset(0f, 48f * dp))
        val first = bounds("navBar.search.menu.0")
        val second = bounds("navBar.search.menu.1")
        moveFinger(second.center)
        moveFinger(first.center)
        // Cross two dp into the second row, inside the four dp tolerance.
        moveFinger(Offset(second.center.x, second.top + 2f * dp))
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { searchText() == "jazz" }
    }

    @Test
    fun cancellingInAMenuAfterSlidingDoesNotRunItsAction() {
        startShell(startPlaying = false)
        val home = bounds("navBar.home").center
        val library = bounds("navBar.library").center
        compose.onRoot().performTouchInput { down(library) }
        moveFinger(home)
        moveFinger(home - Offset(0f, 48f * dp))
        moveFinger(bounds("navBar.home.menu.settings").center)
        compose.onRoot().performTouchInput { cancel() }
        compose.mainClock.advanceTimeBy(500)
        assertFalse(exists("navBar.home.menu"))
        assertFalse(exists("settings.categories"))
        assertTrue(exists("home.screen"))
    }

    @Test
    fun homeSwipeIgnoresDisabledRedoAndSettlesAfterUndo() {
        startShell()
        val initial = core.client.queue.value.shuffle
        core.client.dispatch(Commands.setShuffle(!initial))
        compose.waitUntil(5_000) { core.client.undo.value.canUndo }
        swipeUpAndSelect("navBar.home", "navBar.home.menu.redo")
        assertFalse(exists("navBar.home.menu"))
        swipeUpAndSelect("navBar.home", "navBar.home.menu.undo")
        compose.waitUntil(5_000) { core.client.queue.value.shuffle == initial }
        compose.onNodeWithTag("navBar.home.menu.redo").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { core.client.queue.value.shuffle == !initial }
    }

    @Test
    fun homeHistoryStaysOpenAcrossUndoAndRedo() {
        startShell()
        val initial = core.client.queue.value.shuffle
        core.client.dispatch(Commands.setShuffle(!initial))
        core.client.dispatch(Commands.setShuffle(initial))
        compose.waitUntil(5_000) { core.client.undo.value.history.size >= 2 }
        compose.onNodeWithTag("navBar.home").performTouchInput { longClick() }
        val undo = compose.onNodeWithTag("navBar.home.menu.undo")
        val redo = compose.onNodeWithTag("navBar.home.menu.redo")
        redo.assertIsNotEnabled()
        for (button in listOf(undo, redo)) {
            for (expected in listOf(!initial, initial)) {
                button.performSemanticsAction(SemanticsActions.OnClick)
                compose.waitUntil(5_000) { core.client.queue.value.shuffle == expected }
            }
        }
        redo.assertIsNotEnabled()
    }

    /**
     * Home bottom-bar tab: shows quick jumps to places not already on the bottom bar (e.g. Settings)
     * and navigates there on selection.
     */
    @Test
    fun homeTabQuickMenuJumpsToOffBarDestination() {
        startShell()

        swipeUpAndSelect("navBar.home", "navBar.home.menu.settings")
        compose.waitUntil(5_000) { exists("settings.categories") }
    }

    @Test
    fun drawerSlideRestoresHomeBeforeOpeningRecentQueues() {
        startShell(navIds = listOf("home", "recentQueues", "library"), startPlaying = false)
        val home = bounds("navBar.home").center
        compose.onRoot().performTouchInput { down(home) }
        moveFinger(bounds("navBar.library").center)
        assertTrue(exists("library.grid"))
        moveFinger(bounds("navBar.recentQueues").center)
        assertFalse(exists("queueSwitcher.sheet"))
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { exists("queueSwitcher.sheet") }
        compose.waitForIdle()
        assertTrue(exists("home.screen"))
        assertFalse(exists("library.grid"))
    }

    @Test
    fun drawerSlideRestoresTheStartingTabsNestedScreen() {
        startShell(navIds = listOf("home", "devices", "library"), startPlaying = false)
        compose.onNodeWithTag("navBar.library").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("library.grid") }
        compose.onNodeWithTag("library.grid").performScrollToNode(hasTestTag("library.browse.albums"))
        compose.onNodeWithTag("library.browse.albums").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("libraryList.albums") }
        val library = bounds("navBar.library").center
        compose.onRoot().performTouchInput { down(library) }
        moveFinger(bounds("navBar.home").center)
        assertTrue(exists("home.screen"))
        moveFinger(bounds("navBar.devices").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { exists("handoff.sheet") }
        compose.waitForIdle()
        assertTrue("Expected Albums behind Devices. Home visible: " + exists("home.screen") +
            ", Library root visible: " + exists("library.grid"), exists("libraryList.albums"))
        compose.onNode(hasAnyAncestor(hasTestTag("handoff.sheet")) and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss), useUnmergedTree = true)
            .performSemanticsAction(SemanticsActions.Dismiss)
        compose.waitUntil(5_000) { !exists("handoff.sheet") }
        assertTrue(exists("libraryList.albums"))
    }

    @Test
    fun drawerSlideRestoresAPlaceOutsideTheBar() {
        startShell(navIds = listOf("home", "devices", "library"), startPlaying = false)
        compose.onNodeWithTag("account.button").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("account.stats") }
        compose.onNodeWithTag("account.stats").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("stats.period.30") }
        val home = bounds("navBar.home").center
        compose.onRoot().performTouchInput { down(home) }
        moveFinger(bounds("navBar.library").center)
        assertTrue(exists("library.grid"))
        moveFinger(bounds("navBar.devices").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { exists("handoff.sheet") }
        compose.waitForIdle()
        assertTrue(exists("stats.period.30"))
    }

    @Test
    fun releasingAStashMenuActionReturnsToTheStartingPage() {
        startShell(startPlaying = false)
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(listOf(core.fake.library.tracks.first().ref))))
        compose.waitUntil(5_000) { exists("stash.chip") }
        compose.mainClock.advanceTimeBy(500)
        val home = bounds("navBar.home").center
        compose.onRoot().performTouchInput { down(home) }
        moveFinger(bounds("navBar.library").center)
        assertTrue(exists("library.grid"))
        moveFinger(bounds("stash.chip").center)
        moveFinger(bounds("stash.chip").center - Offset(0f, 48f * dp))
        moveFinger(bounds("stash.chip.menu.clear").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { core.client.stash.value.isEmpty() }
        compose.waitForIdle()
        assertTrue(exists("home.screen"))
        assertFalse(exists("stash.sheet"))
    }

    @Test
    fun stashSlideResistsTheGapAndCanSteerItsMenuOrOpenOverTheStartingPage() {
        startShell(startPlaying = false)
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(listOf(core.fake.library.tracks.first().ref))))
        compose.waitUntil(5_000) { exists("stash.chip") }
        compose.mainClock.advanceTimeBy(500)
        val home = bounds("navBar.home").center
        val chip = bounds("stash.chip")
        compose.onRoot().performTouchInput { down(home) }
        moveFinger(Offset(chip.left, home.y))
        assertTrue(exists("library.grid"))
        compose.onRoot().performTouchInput { up() }
        compose.waitForIdle()
        assertFalse(exists("stash.sheet"))
        val library = bounds("navBar.library").center
        compose.onRoot().performTouchInput { down(library) }
        moveFinger(bounds("navBar.home").center)
        moveFinger(bounds("stash.chip").center)
        assertFalse(exists("stash.sheet"))
        moveFinger(bounds("stash.chip").center - Offset(0f, 48f * dp))
        assertTrue(exists("stash.chip.menu"))
        moveFinger(bounds("stash.chip.menu.playNext").center)
        moveFinger(bounds("stash.chip").center)
        assertFalse(exists("stash.chip.menu"))
        moveFinger(bounds("navBar.home").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitForIdle()
        assertFalse(exists("stash.sheet"))
        assertTrue(exists("home.screen"))
        val start = bounds("navBar.home").center
        compose.onRoot().performTouchInput { down(start) }
        moveFinger(bounds("navBar.library").center)
        moveFinger(bounds("stash.chip").center)
        compose.onRoot().performTouchInput { up() }
        compose.waitUntil(5_000) { exists("stash.sheet") }
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
        compose.waitUntil(5_000) { !exists("stash.sheet") && exists("home.screen") }
    }

    /**
     * Stash chip: swipe-up offers Play stash, Play next, Add all to playlist, and Clear stash;
     * tap-and-hold does NOT open the quick menu (chip opens StashSheet on tap).
     */
    @Test
    fun stashChipQuickMenuClearsStashOnSwipeUpAndIgnoresLongPress() {
        startShell()
        val track = core.fake.library.tracks.first()
        core.client.dispatch(Command.StashAdd(CommandStashAddInner(listOf(track.ref))))
        compose.waitUntil(5_000) { core.client.stash.value.isNotEmpty() && exists("stash.chip") }
        compose.mainClock.advanceTimeBy(400)
        compose.waitForIdle()

        // Tap-and-hold does not open quick menu on StashChip (plain clickable falls through to StashSheet).
        compose.onNodeWithTag("stash.chip").performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("long-press does not open quick menu on stash chip", exists("stash.chip.menu"))
        // The chip's own click still opens the stash sheet.
        compose.waitUntil(5_000) { exists("stash.sheet") }
        compose.activityRule.scenario.onActivity { it.onBackPressedDispatcher.onBackPressed() }
        compose.waitUntil(5_000) { !exists("stash.sheet") }
        compose.mainClock.advanceTimeBy(400)
        compose.waitForIdle()

        // Swipe up and clear stash.
        swipeUpAndSelect("stash.chip", "stash.chip.menu.clear")
        compose.waitUntil(5_000) { core.client.stash.value.isEmpty() }
    }

    /**
     * Custom bottom-bar tabs (`devices`, `downloads`) expose their own quick menus when placed at
     * the bottom of the screen; tabs whose tap opens a sheet (`devices`, `recentQueues`) ignore hold.
     */
    @Test
    fun customBottomBarTabsExposeQuickMenus() {
        startShell(navIds = listOf("home", "devices", "recentQueues", "downloads", "settings"))
        val laptop = core.client.devices.value.first { it.id == "laptop" }

        // Devices tab (swipe-up only) hands off playback.
        swipeUpAndSelect("navBar.devices", "navBar.devices.menu.device.${laptop.id}")
        compose.waitUntil(5_000) { core.client.devices.value.first { it.id == laptop.id }.playing }

        // Downloads tab toggles offline mode.
        assertFalse(core.client.settings.value[SettingKeys.NETWORK_OFFLINE_MODE]?.value == "true")
        swipeUpAndSelect("navBar.downloads", "navBar.downloads.menu.offlineMode")
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.NETWORK_OFFLINE_MODE]?.value == "true" }

        // Devices' tap opens a sheet: hold opens no quick menu, and its tap still opens the sheet.
        assertHoldOpensNoMenu("navBar.devices", "navBar.devices.menu")
        compose.waitUntil(5_000) { exists("handoff.sheet") }
    }

    /** Recent Queues' tap opens a sheet: hold opens no quick menu, and its tap still opens the sheet. */
    @Test
    fun recentQueuesTabHoldKeepsTapBehaviour() {
        startShell(navIds = listOf("home", "recentQueues", "library"))
        assertHoldOpensNoMenu("navBar.recentQueues", "navBar.recentQueues.menu")
        compose.waitUntil(5_000) { exists("queueSwitcher.sheet") }
    }

    /**
     * Turning off the global `swipe.quickMenus` setting disables quick menus in both the bottom bar
     * and the full player.
     */
    @Test
    fun disablingGlobalQuickMenusSettingTurnsOffShellAndPlayerMenus() {
        startShell()
        core.client.dispatch(Commands.setSetting(SettingKeys.SWIPE_QUICK_MENUS, "false"))
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.SWIPE_QUICK_MENUS]?.value == "false" }
        compose.waitForIdle()

        // Home tab quick menu does not open when disabled.
        assertHoldOpensNoMenu("navBar.home", "navBar.home.menu")

        // Swipe-up on a bar item opens nothing, and a tap still navigates.
        RecentSearchPrefs(compose.activity).remember("ambient")
        compose.onNodeWithTag("navBar.search").performTouchInput {
            down(center)
            moveBy(Offset(0f, -32f * dp), delayMillis = 32)
            up()
        }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("search quick menu disabled", exists("navBar.search.menu"))
        compose.onNodeWithTag("navBar.search").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { exists("search.input") }

        // Player Play/Pause and More quick menus do not open when disabled.
        expandPlayer()
        compose.onNodeWithTag("player.playPause").performTouchInput { longClick() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("play/pause quick menu disabled", exists("player.playPause.menu"))

        compose.onNodeWithTag("player.more").performTouchInput {
            down(center)
            moveBy(Offset(0f, -32f * dp), delayMillis = 32)
            up()
        }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        assertFalse("player.more quick menu disabled", exists("player.more.menu"))
    }
}
