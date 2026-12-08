package app.hocket.ui

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.hasScrollToNodeAction
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.AppPrefs
import app.hocket.InMemoryNavBarPrefs
import app.hocket.NavBarPrefs
import app.hocket.SyncedNavBarPrefs
import app.hocket.ui.a11y.A11yChecks
import app.hocket.ui.a11y.performCustomAction
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalNavBarPrefs
import app.hocket.ui.nav.BarToggle
import app.hocket.ui.nav.NavItem
import app.hocket.ui.nav.toggledBar
import app.hocket.ui.screens.library.PinKind
import app.hocket.core.SettingKeys
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The customisable bottom bar: default, editor, bounds, migration, selection, the account sheet. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NavBarCustomisationTest {
    @get:Rule
    val compose = createComposeRule()

    @get:Rule
    val tmp = TemporaryFolder()

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()

    private fun await(tag: String) {
        compose.waitUntil(5_000) { exists(tag) }
        compose.waitForIdle()
    }

    private fun click(tag: String) {
        await(tag)
        compose.onAllNodesWithTag(tag).onFirst().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
    }

    /** The bar's item ids, left to right. */
    private fun bar(): List<String> = compose.onAllNodes(SemanticsMatcher("a bar item") { it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("navBar.") == true })
        .fetchSemanticsNodes().sortedBy { it.boundsInRoot.left }.map { it.config[SemanticsProperties.TestTag].removePrefix("navBar.") }

    private fun selected(): List<String> = compose.onAllNodes(SemanticsMatcher("a selected bar item") {
        it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("navBar.") == true && it.config.getOrNull(SemanticsProperties.Selected) == true
    }).fetchSemanticsNodes().map { it.config[SemanticsProperties.TestTag].removePrefix("navBar.") }

    private fun start(prefs: NavBarPrefs = InMemoryNavBarPrefs()): TestCore {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { CompositionLocalProvider(LocalNavBarPrefs provides prefs) { AppRoot(core.client) } }
        core.start()
        await("navBar")
        return core
    }

    /** A bar item's label, as the floating bar (the phone default at this width) gives it. */
    private fun description(tag: String): String? =
        compose.onAllNodesWithTag(tag).fetchSemanticsNodes().firstOrNull()?.config?.getOrNull(SemanticsProperties.ContentDescription)?.firstOrNull()

    private fun text(tag: String): String? =
        compose.onAllNodesWithTag(tag, useUnmergedTree = false).fetchSemanticsNodes().firstOrNull()?.config?.getOrNull(SemanticsProperties.Text)?.joinToString { it.text }

    /** The detail page's title. */
    private fun title(): String? = compose.onAllNodesWithTag("detail.title", useUnmergedTree = true).fetchSemanticsNodes().firstOrNull()
        ?.config?.getOrNull(SemanticsProperties.Text)?.joinToString { it.text }

    /** The album page's menu, its More open, down to the bottom-bar row. */
    private fun openAlbumMenuBarRow() {
        click("detail.more")
        await("itemMenu.header")
        if (!exists("itemMenu.bottomBar")) click("itemMenu.more")
        await("itemMenu.bottomBar")
    }

    /** The editor page, from Settings → Appearance → Bottom bar (holding the bar does not open it). */
    private fun openEditor() {
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.category.appearance").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
        click("setting.customise.bottomBar")
        await("customise.bottomBar.editor")
    }

    @Test
    fun theDefaultBarIsHomeSearchLibraryWithoutSettings() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        assertEquals(listOf("home", "search", "library"), bar())
        assertFalse(exists("navBar.settings"))
        assertEquals(listOf("home"), selected())
    }

    @Test
    fun storedListsAreBounded() {
        assertEquals(listOf(NavItem.Home, NavItem.Library, NavItem.Stats), NavItem.fromIds(listOf("home", "nonsense", "library", "stats")))
        assertEquals("fewer than two left: the default", NavItem.DEFAULT, NavItem.fromIds(listOf("nonsense", "home")))
        assertEquals(NavItem.DEFAULT, NavItem.fromIds(emptyList()))
        assertEquals(NavItem.DEFAULT, NavItem.fromIds(listOf("nonsense", "track:t1")))
        assertEquals("duplicates collapse", listOf(NavItem.Home, NavItem.Search), NavItem.fromIds(listOf("home", "home", "search")))
        assertEquals("capped at five", 5, NavItem.fromIds(listOf("home", "search", "library", "albums", "songs", "genres")).size)
        // And in the app: a stored order with an id this build doesn't know.
        start(InMemoryNavBarPrefs(listOf("downloads", "nonsense", "home", "filters")))
        compose.waitUntil(5_000) { bar() == listOf("downloads", "home", "filters") }
    }

    @Test
    fun pinsAndTheNewPlacesAreStoredAsIds() {
        assertEquals(
            listOf(NavItem.Devices, NavItem.Settings, NavItem.Pinned(PinKind.Album, "al3"), NavItem.Pinned(PinKind.Genre, "Drum & Bass: Live")),
            NavItem.fromIds(listOf("devices", "settings", "album:al3", "genre:Drum & Bass: Live")),
        )
        assertEquals("album:al3", NavItem.Pinned(PinKind.Album, "al3").id)
        assertEquals("filter:f1", NavItem.Pinned(PinKind.Filter, "f1").id)
        // A song has no page; an empty id or a bare kind is nothing; the same pin twice is once.
        assertEquals(
            listOf(NavItem.Home, NavItem.Pinned(PinKind.Playlist, "pl1"), NavItem.Search),
            NavItem.fromIds(listOf("home", "track:t1", "playlist:pl1", "album:", "playlist", "playlist:pl1", "search")),
        )
        // None of the defaults changed.
        assertEquals(listOf(NavItem.Home, NavItem.Search, NavItem.Library), NavItem.DEFAULT)
    }

    @Test
    fun togglingAnItemKeepsTheBarBetweenTwoAndFive() {
        val pin = NavItem.Pinned(PinKind.Artist, "ar1")
        assertEquals(BarToggle.Saved(listOf(NavItem.Home, NavItem.Search, pin)), toggledBar(listOf(NavItem.Home, NavItem.Search), pin))
        assertEquals(BarToggle.Saved(listOf(NavItem.Home, NavItem.Search)), toggledBar(listOf(NavItem.Home, pin, NavItem.Search), pin))
        assertEquals(BarToggle.Minimum, toggledBar(listOf(NavItem.Home, pin), pin))
        assertEquals(BarToggle.Full, toggledBar(listOf(NavItem.Home, NavItem.Search, NavItem.Library, NavItem.Albums, NavItem.Songs), pin))
    }

    @Test
    fun aPinnedAlbumOpensItsOwnPageAndIsSelected() {
        val core = start(InMemoryNavBarPrefs(listOf("home", "album:al3", "album:al1")))
        compose.waitUntil(5_000) { bar() == listOf("home", "album:al3", "album:al1") }
        val lib = core.fake.library
        val (third, first) = lib.album("al3")!!.name to lib.album("al1")!!.name
        // Its label is the album's name.
        compose.waitUntil(5_000) { description("navBar.album:al3") == third }
        click("navBar.album:al3")
        compose.waitUntil(5_000) { title() == third }
        assertEquals(listOf("album:al3"), selected())
        // Another pinned album opens its own page, not the first one's.
        click("navBar.album:al1")
        compose.waitUntil(5_000) { title() == first }
        assertEquals(listOf("album:al1"), selected())
        click("navBar.home")
        compose.waitUntil(5_000) { selected() == listOf("home") }
        click("navBar.album:al3")
        compose.waitUntil(5_000) { title() == third }
        assertEquals(listOf("album:al3"), selected())
    }

    @Test
    fun settingsAndDevicesCanBeInTheBar() {
        start(InMemoryNavBarPrefs(listOf("home", "settings", "devices")))
        compose.waitUntil(5_000) { bar() == listOf("home", "settings", "devices") }
        click("navBar.settings")
        await("settings.categories")
        assertEquals(listOf("settings"), selected())
        click("settings.category.audio")
        await("settings.screen")
        assertEquals(listOf("settings"), selected())
        click("navBar.home")
        compose.waitUntil(5_000) { !exists("settings.screen") && selected() == listOf("home") }
        // The account sheet's Settings switches to the bar's Settings.
        click("account.button")
        await("account.sheet")
        assertFalse(exists("account.editBar"))
        click("account.settings")
        await("settings.categories")
        assertEquals(listOf("settings"), selected())
        // Devices opens the devices sheet over the place showing.
        click("navBar.devices")
        await("handoff.sheet")
        assertEquals(listOf("settings"), selected())
    }

    @Test
    fun anAlbumsMenuAddsItToTheBarAndTakesItOut() {
        start()
        compose.waitUntil(5_000) { bar() == listOf("home", "search", "library") }
        click("navBar.library")
        compose.waitUntil(5_000) { exists("library.album") }
        click("library.album")
        openAlbumMenuBarRow()
        assertTrue(text("itemMenu.bottomBar").orEmpty().contains("Add to bottom bar"))
        click("itemMenu.bottomBar")
        compose.waitUntil(5_000) { bar().size == 4 }
        val pinned = bar().last()
        assertTrue(pinned, pinned.startsWith("album:"))
        assertEquals(listOf("home", "search", "library"), bar().dropLast(1))
        // Opened from the Library, the album's page keeps the Library selected.
        assertEquals(listOf("library"), selected())
        openAlbumMenuBarRow()
        assertTrue(text("itemMenu.bottomBar").orEmpty().contains("Remove from bottom bar"))
        click("itemMenu.bottomBar")
        compose.waitUntil(5_000) { bar() == listOf("home", "search", "library") }
    }

    @Test
    fun aFullBarSaysSoInsteadOfAddingFromTheMenu() {
        start(InMemoryNavBarPrefs(listOf("home", "search", "library", "albums", "songs")))
        compose.waitUntil(5_000) { bar().size == 5 }
        click("navBar.library")
        compose.waitUntil(5_000) { exists("library.album") }
        click("library.album")
        openAlbumMenuBarRow()
        click("itemMenu.bottomBar")
        compose.waitUntil(5_000) { compose.onAllNodesWithText("at most 5", substring = true).fetchSemanticsNodes().isNotEmpty() }
        assertEquals(listOf("home", "search", "library", "albums", "songs"), bar())
    }

    @Test
    fun theEditorOffersTheLibrarysPins() {
        val core = start()
        core.client.dispatch(app.hocket.core.Commands.setSetting(SettingKeys.LIBRARY_PINS, """[{"kind":"genre","id":"Jazz","tap":"open"},{"kind":"track","id":"t1","tap":"play"}]"""))
        compose.waitUntil(5_000) { bar().size == 3 }
        openEditor()
        click("bottomBar.add")
        await("bottomBar.addItem.genre:Jazz")
        assertFalse("a song has no page to open", exists("bottomBar.addItem.track:t1"))
        click("bottomBar.addItem.genre:Jazz")
        compose.waitUntil(5_000) { bar() == listOf("home", "search", "library", "genre:Jazz") }
    }

    @Test
    fun aPinnedGenreOpensItsPage() {
        start(InMemoryNavBarPrefs(listOf("home", "genre:Jazz")))
        compose.waitUntil(5_000) { bar() == listOf("home", "genre:Jazz") }
        assertEquals("Jazz", description("navBar.genre:Jazz"))
        click("navBar.genre:Jazz")
        compose.waitUntil(5_000) { title() == "Jazz" }
        assertEquals(listOf("genre:Jazz"), selected())
    }

    @Test
    fun reselectingAPinFromADeeperPageGoesBackToIt() {
        val core = TestCore(startPlaying = false)
        val lib = core.fake.library
        // An album whose artist has others, so its page links to another album.
        val album = lib.albums.first { a -> a.artistId != null && lib.albums.count { it.artistId == a.artistId } > 1 }
        start(InMemoryNavBarPrefs(listOf("home", "album:${album.id}")))
        compose.waitUntil(5_000) { bar() == listOf("home", "album:${album.id}") }
        click("navBar.album:${album.id}")
        compose.waitUntil(5_000) { title() == album.name }
        // The artist's other albums, at the foot of the page.
        compose.onAllNodes(hasScrollToNodeAction()).onFirst().performScrollToNode(hasTestTag("detail.release"))
        click("detail.release")
        compose.waitUntil(5_000) { title() != null && title() != album.name }
        assertEquals(listOf("album:${album.id}"), selected())
        click("navBar.album:${album.id}")
        compose.waitUntil(5_000) { title() == album.name }
        assertEquals(listOf("album:${album.id}"), selected())
    }

    @Test
    fun aPlacesStackComesBackAfterVisitingAPin() {
        val core = start(InMemoryNavBarPrefs(listOf("home", "library", "album:al3")))
        compose.waitUntil(5_000) { bar() == listOf("home", "library", "album:al3") }
        click("navBar.library")
        compose.waitUntil(5_000) { exists("library.album") }
        click("library.album")
        compose.waitUntil(5_000) { title() != null }
        val opened = title()
        click("navBar.album:al3")
        compose.waitUntil(5_000) { title() == core.fake.library.album("al3")!!.name }
        click("navBar.library")
        compose.waitUntil(5_000) { title() == opened }
        assertEquals(listOf("library"), selected())
    }

    @Test
    fun theMenuWontLeaveTheBarShort() {
        start(InMemoryNavBarPrefs(listOf("home", "album:al3")))
        compose.waitUntil(5_000) { bar() == listOf("home", "album:al3") }
        click("navBar.album:al3")
        openAlbumMenuBarRow()
        assertTrue(text("itemMenu.bottomBar").orEmpty().contains("Remove from bottom bar"))
        click("itemMenu.bottomBar")
        compose.waitUntil(5_000) { compose.onAllNodesWithText("at least 2", substring = true).fetchSemanticsNodes().isNotEmpty() }
        assertEquals(listOf("home", "album:al3"), bar())
    }

    @Test
    fun addReorderAndRemovePersistAcrossRecreation() {
        val core = TestCore(startPlaying = false)
        var prefs by mutableStateOf<NavBarPrefs>(SyncedNavBarPrefs(core.client))
        var generation by mutableIntStateOf(0)
        compose.setThemedContent(core) {
            key(generation) { CompositionLocalProvider(LocalNavBarPrefs provides prefs) { AppRoot(core.client) } }
        }
        core.start()
        await("navBar")
        openEditor()
        // Add Albums, move it up once (the TalkBack action), remove Search.
        click("bottomBar.add")
        click("bottomBar.addItem.albums")
        compose.waitUntil(5_000) { exists("bottomBar.item.albums") }
        compose.onNodeWithTag("bottomBar.item.albums").performScrollTo().performCustomAction(compose, "Move up")
        compose.waitUntil(5_000) { bar() == listOf("home", "search", "albums", "library") }
        click("bottomBar.remove.search")
        compose.waitUntil(5_000) { bar() == listOf("home", "albums", "library") }
        // Saved as the synced phone bar; the desktop sidebar's order is left alone.
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.NAV_MOBILE_BAR]?.value == """["home","albums","library"]""" }
        assertEquals("[]", core.client.settings.value[SettingKeys.ACTIONS_ORDER_SIDEBAR]?.value)

        // Recreate: a fresh store over the same core (another phone on the account), a fresh composition.
        compose.runOnUiThread { prefs = SyncedNavBarPrefs(core.client); generation++ }
        await("navBar")
        compose.waitUntil(5_000) { bar() == listOf("home", "albums", "library") }
    }

    @Test
    fun aDeviceLocalBarIsAdoptedOnce() = runBlocking {
        val file = tmp.newFile("bar.preferences_pb").also { it.delete() }
        val local = AppPrefs(PreferenceDataStoreFactory.create(scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)) { file })
        local.setNavItems(listOf("downloads", "home", "filters"))
        val core = TestCore(startPlaying = false)
        core.start()
        val synced = SyncedNavBarPrefs(core.client)
        synced.adoptLocal(local)
        assertEquals(listOf("downloads", "home", "filters"), synced.navItems.first { it.isNotEmpty() })
        assertEquals(emptyList<String>(), local.navItems.first())
        // An account that already has a bar keeps it.
        local.setNavItems(listOf("home", "stats"))
        synced.adoptLocal(local)
        assertEquals(listOf("downloads", "home", "filters"), synced.navItems.first())
        assertEquals(emptyList<String>(), local.navItems.first())
    }

    @Test
    fun theBarHoldsTwoToFiveItemsAndSaysWhy() {
        start(InMemoryNavBarPrefs(listOf("home", "search", "library", "albums", "songs")))
        compose.waitUntil(5_000) { bar().size == 5 }
        openEditor()
        click("bottomBar.add")
        await("bottomBar.message")
        assertTrue(compose.onNodeWithTag("bottomBar.message").fetchSemanticsNode().config[SemanticsProperties.Text].joinToString { it.text }.contains("at most 5"))
        assertFalse("no picker past five", exists("bottomBar.addItem.genres"))
        assertEquals(5, bar().size)
    }

    @Test
    fun removingBelowTwoIsRefusedWithAMessage() {
        start(InMemoryNavBarPrefs(listOf("home", "search")))
        compose.waitUntil(5_000) { bar() == listOf("home", "search") }
        openEditor()
        click("bottomBar.remove.home")
        await("bottomBar.message")
        assertTrue(compose.onNodeWithTag("bottomBar.message").fetchSemanticsNode().config[SemanticsProperties.Text].joinToString { it.text }.contains("at least 2"))
        assertEquals(listOf("home", "search"), bar())
        // Reset brings the default back.
        click("bottomBar.reset")
        compose.waitUntil(5_000) { bar() == listOf("home", "search", "library") }
    }

    @Test
    fun theSelectedTabIsTheOneWhoseStackIsShowing() {
        start(InMemoryNavBarPrefs(listOf("home", "albums", "library")))
        compose.waitUntil(5_000) { bar() == listOf("home", "albums", "library") }
        // An album opened from Library keeps Library selected.
        click("navBar.library")
        compose.waitUntil(5_000) { exists("library.album") }
        click("library.album")
        await("detail.header")
        assertEquals(listOf("library"), selected())
        // The same from the Albums place keeps Albums.
        click("navBar.albums")
        await("libraryList.albums")
        compose.waitUntil(5_000) { exists("library.album") }
        click("library.album")
        await("detail.header")
        assertEquals(listOf("albums"), selected())
        click("navBar.home")
        assertEquals(listOf("home"), selected())
        // Back to Library: its stack (the album) is restored, and Library is selected.
        click("navBar.library")
        await("detail.header")
        assertEquals(listOf("library"), selected())
    }

    @Test
    fun queuesOpensAsADrawerOverThePlaceShowing() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        // From the Library's link: a drawer over the Library, which stays selected.
        click("navBar.library")
        click("library.link.recentQueues")
        await("queueSwitcher.sheet")
        await("queues.playing")
        assertEquals(listOf("library"), selected())
    }

    @Test
    fun placesAndSettingsOpenedInsideAStackKeepItsTab() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        click("navBar.library")
        // Settings and its sub-screens, pushed from the account button, keep the place they were opened over.
        compose.openSettingsFromAccount()
        assertEquals(listOf("library"), selected())
        click("settings.category.audio")
        await("settings.screen")
        assertEquals(listOf("library"), selected())
        // Listening stats from the account sheet becomes the current stack (no bar item selected).
        click("navBar.home")
        click("account.button")
        click("account.stats")
        await("stats.period.30")
        assertEquals(emptyList<String>(), selected())
    }

    @Test
    fun switchingPlacesClosesSettings() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        // Over Home: Library then Home is Home itself, not Settings brought back with Home's stack.
        compose.openSettingsFromAccount()
        click("navBar.library")
        await("library.links")
        click("navBar.home")
        compose.waitUntil(5_000) { !exists("settings.categories") && !exists("library.links") }
        assertEquals(listOf("home"), selected())
        // Over Library, a sub-screen deep: Home closes it, and Library comes back at its own screen.
        click("navBar.library")
        await("library.links")
        compose.openSettingsFromAccount()
        click("settings.category.audio")
        await("settings.screen")
        click("navBar.home")
        compose.waitUntil(5_000) { !exists("settings.screen") && !exists("library.links") }
        assertEquals(listOf("home"), selected())
        click("navBar.library")
        await("library.links")
        assertFalse(exists("settings.screen") || exists("settings.categories"))
        assertEquals(listOf("library"), selected())
        // Re-tapping the selected place over Settings pops back to its root.
        compose.openSettingsFromAccount()
        click("navBar.library")
        compose.waitUntil(5_000) { !exists("settings.categories") }
        await("library.links")
    }

    @Test
    fun theAccountButtonOpensTheSheetAndSettings() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        val button = compose.onAllNodesWithTag("account.button").onFirst().fetchSemanticsNode()
        assertEquals("Account and settings", button.config[SemanticsProperties.ContentDescription].single())
        click("account.button")
        await("account.sheet")
        // Redesigned sheet: profile header, sync badge, stats, devices, offline mode, settings — no More places or bar editor.
        assertTrue(exists("account.header"))
        assertTrue(exists("account.sync"))
        assertTrue(exists("account.stats"))
        assertTrue(exists("account.devices"))
        assertTrue(exists("account.offlineMode"))
        assertTrue(exists("account.settings"))
        assertFalse(exists("account.editBar"))
        assertFalse(exists("account.place.downloads"))
        A11yChecks.assertAccessible(compose, "account sheet")
        click("account.settings")
        await("settings.categories")
        assertFalse(exists("account.sheet"))
    }

    @Test
    fun theEditorPassesTheAccessibilityChecks() {
        start()
        openEditor()
        A11yChecks.assertAccessible(compose, "bottom bar editor")
    }

    @Test
    fun holdingTheBarDoesNotOpenTheEditor() {
        start()
        compose.waitUntil(5_000) { bar().size == 3 }
        compose.onNodeWithTag("navBar").performTouchInput { longClick(center) }
        compose.waitForIdle()
        assertFalse(exists("bottomBar.editor"))
        // Nor does an item offer an "edit" accessibility action any more.
        val actions = compose.onNodeWithTag("navBar.home").fetchSemanticsNode().config.getOrNull(SemanticsActions.CustomActions).orEmpty()
        assertTrue(actions.none { it.label == "Customise bottom bar" })
    }
}
