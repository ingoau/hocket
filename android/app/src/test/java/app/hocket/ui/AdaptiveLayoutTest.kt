package app.hocket.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import androidx.compose.ui.geometry.Offset
import androidx.navigation.compose.rememberNavController
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.ui.screens.home.HomeScreen
import app.hocket.ui.screens.home.HomeSections
import app.hocket.ui.screens.home.SectionPref
import app.hocket.ui.screens.library.LibraryList
import app.hocket.ui.screens.library.LibraryListScreen
import app.hocket.ui.screens.library.LibrarySplit
import app.hocket.ui.screens.settings.SettingsScreen
import app.hocket.ui.theme.HocketTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Content screens on tablet-sized and landscape content areas (the screens on their own, so the
 * content area is the whole window): the library lists and Settings as list and detail side by
 * side from 840 dp, one pane below it, and Home's grids fitting more columns as they widen while a
 * phone keeps two.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w1280dp-h800dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AdaptiveLayoutTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val context get() = ApplicationProvider.getApplicationContext<android.content.Context>()

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()

    private fun await(tag: String) {
        compose.waitUntil(5_000) { exists(tag) }
        compose.waitForIdle()
    }

    private fun click(tag: String, index: Int = 0) {
        await(tag)
        compose.onAllNodesWithTag(tag)[index].performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
    }

    // --- Library ---

    private fun startLibrary(core: TestCore) {
        core.start()
        compose.setThemedContent(core) { LibraryListScreen(rememberNavController(), LibraryList.Albums) }
        await("libraryList.albums")
    }

    /** The album the pane's header names, among the fake library's. */
    private fun paneAlbum(core: TestCore): String? = core.fake.library.albums.map { it.name }.firstOrNull { name ->
        compose.onAllNodes(hasText(name) and hasAnyAncestor(hasTestTag("detail.header")) and hasAnyAncestor(hasTestTag("library.pane")), useUnmergedTree = true)
            .fetchSemanticsNodes().isNotEmpty()
    }

    private fun awaitPaneAlbum(core: TestCore, not: String? = null): String {
        compose.waitUntil(5_000) { paneAlbum(core).let { it != null && it != not } }
        compose.waitForIdle()
        return paneAlbum(core)!!
    }

    @Test
    fun wideLibraryShowsTheListAndPicksOpenInThePaneBesideIt() {
        val core = TestCore(startPlaying = false)
        startLibrary(core)
        // Nothing picked yet: the pane says so, beside the list.
        await("library.pane.empty")
        val list = compose.onNodeWithTag("libraryList.albums").fetchSemanticsNode().boundsInRoot
        val pane = compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot
        assertTrue("the pane is to the list's right", pane.left >= list.right - 1f)
        assertTrue("the list is a phone's width", list.width < pane.width)

        click("library.album", 0)
        val first = awaitPaneAlbum(core)
        assertFalse(exists("library.pane.empty"))
        assertTrue("the list stays", exists("libraryList.albums"))
        // A detail page in the pane has no back arrow of its own: Back is the list's.
        click("library.album", 1)
        val second = awaitPaneAlbum(core, not = first)
        assertNotEquals(first, second)
    }

    @Test
    fun dividerExpandsAndRestoresTheSameAlbum() {
        val core = TestCore(startPlaying = false)
        startLibrary(core)
        click("library.album")
        val picked = awaitPaneAlbum(core)
        val handle = compose.onNodeWithTag("library.divider").fetchSemanticsNode().boundsInRoot
        assertTrue(handle.left >= compose.onNodeWithTag("libraryList.albums").fetchSemanticsNode().boundsInRoot.right - 1f)
        assertTrue(handle.right <= compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left + 1f)
        compose.onNodeWithTag("library.divider").performTouchInput {
            swipe(center, center - Offset(310f * density, 0f), durationMillis = 500)
        }
        compose.mainClock.advanceTimeBy(1_000)
        assertTrue(compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left < 1f)
        click("library.divider")
        compose.mainClock.advanceTimeBy(1_000)
        assertTrue(compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left > 100f)
        assertEquals(picked, paneAlbum(core))
    }

    @Test
    fun albumPreviewTemporarilyHidesTheList() {
        val core = TestCore(startPlaying = false)
        startLibrary(core)
        click("library.album")
        val picked = awaitPaneAlbum(core)
        compose.onNodeWithTag("library.pane").performTouchInput {
            val from = Offset(centerX, height * 0.3f)
            swipe(from, from + Offset(0f, 230f * density), durationMillis = 500)
        }
        compose.mainClock.advanceTimeBy(1_000)
        await("albumPreview.pager")
        assertFalse(exists("library.divider"))
        assertTrue(compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left < 1f)
        click("albumPreview.close")
        compose.mainClock.advanceTimeBy(1_000)
        await("library.divider")
        assertTrue(compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left > 100f)
        assertEquals(picked, paneAlbum(core))
    }

    @Test
    fun wideLibraryHasAnIndependentRecentlyAddedGrid() {
        val core = TestCore(startPlaying = false)
        core.start()
        compose.setThemedContent(core) { app.hocket.ui.screens.library.LibraryScreen(rememberNavController()) }
        await("library.recent")
        val list = compose.onNodeWithTag("library.grid").fetchSemanticsNode().boundsInRoot
        val recent = compose.onNodeWithTag("library.recent").fetchSemanticsNode().boundsInRoot
        assertTrue(recent.left >= list.right - 1f && recent.width > list.width)
    }

    @Test
    fun theLibraryPaneKeepsItsPickAcrossRecreation() {
        val core = TestCore(startPlaying = false)
        core.start()
        val restore = StateRestorationTester(compose)
        restore.setContent {
            HocketTheme(client = core.client) {
                CompositionLocalProvider(LocalCoreClient provides core.client) { LibraryListScreen(rememberNavController(), LibraryList.Albums) }
            }
        }
        click("library.album", 1)
        val picked = awaitPaneAlbum(core)
        click("library.divider")
        compose.mainClock.advanceTimeBy(1_000)
        restore.emulateSavedInstanceStateRestore()
        assertEquals(picked, awaitPaneAlbum(core))
        assertTrue(compose.onNodeWithTag("library.pane").fetchSemanticsNode().boundsInRoot.left < 1f)
        click("library.divider")
        compose.mainClock.advanceTimeBy(1_000)
        assertTrue(exists("library.album"))
    }

    @Test
    fun aNewSelectionAfterLeavingSplitModeShowsTheListAgain() {
        val wide = mutableStateOf(true)
        val picked = mutableStateOf(true)
        compose.setContent {
            LibrarySplit(enabled = wide.value, canHide = picked.value, list = {
                Box(Modifier.fillMaxSize().testTag("list"))
            }) { Box(Modifier.fillMaxSize().testTag("detail")) }
        }
        click("library.divider")
        compose.mainClock.advanceTimeBy(1_000)
        assertTrue(compose.onNodeWithTag("detail").fetchSemanticsNode().boundsInRoot.left < 1f)
        compose.runOnIdle { wide.value = false }
        compose.waitForIdle()
        assertFalse(exists("library.divider"))
        assertFalse(exists("detail"))
        compose.runOnIdle { picked.value = false; wide.value = true }
        compose.waitForIdle()
        compose.runOnIdle { picked.value = true }
        await("library.divider")
        assertTrue(compose.onNodeWithTag("detail").fetchSemanticsNode().boundsInRoot.left > 100f)
    }

    @Test
    fun sortTrayFromLibraryListIsAtTheWindowEnd() {
        startLibrary(TestCore(startPlaying = false))
        click("library.sort")
        await("library.sortSheet")
        val tray = compose.onNodeWithTag("library.sortSheet").fetchSemanticsNode().boundsInRoot
        assertTrue(tray.center.x > compose.activity.resources.displayMetrics.widthPixels * 0.65f)
    }

    @Test
    @Config(qualifiers = "w891dp-h411dp")
    fun aLandscapePhoneWideEnoughGetsBothPanes() {
        val core = TestCore(startPlaying = false)
        startLibrary(core)
        await("library.pane.empty")
        click("library.album", 0)
        awaitPaneAlbum(core)
    }

    @Test
    @Config(qualifiers = "w800dp-h1280dp")
    fun aPortraitTabletKeepsOnePane() {
        val core = TestCore(startPlaying = false)
        startLibrary(core)
        await("library.album")
        assertFalse(exists("library.pane"))
        assertFalse(exists("library.divider"))
        val list = compose.onNodeWithTag("libraryList.albums").fetchSemanticsNode().boundsInRoot
        assertEquals(compose.activity.resources.displayMetrics.widthPixels.toFloat(), list.width, 1f)
    }

    // --- Settings ---

    private fun startSettings() {
        val core = TestCore(startPlaying = false)
        core.start()
        compose.setThemedContent(core) { SettingsScreen(rememberNavController()) }
        await("settings.categories")
    }

    private fun paneTitle(): String {
        val node = compose.onAllNodes(hasTestTag("settings.title") and hasAnyAncestor(hasTestTag("settings.pane")))
            .fetchSemanticsNodes().single()
        return node.config[SemanticsProperties.Text].joinToString("") { it.text }
    }

    private fun awaitPaneTitle(res: Int) {
        val want = context.getString(res)
        compose.waitUntil(5_000) { runCatching { paneTitle() == want }.getOrDefault(false) }
        compose.waitForIdle()
    }

    @Test
    fun wideSettingsShowTheCategoryBesideTheList() {
        startSettings()
        await("settings.pane")
        // Account until another is picked; nothing to go back to in the pane.
        awaitPaneTitle(R.string.settings_category_account)
        assertFalse(exists("settings.back"))
        click("settings.category.appearance")
        awaitPaneTitle(R.string.settings_section_appearance)
        assertTrue(exists("settings.categories"))
        val row = compose.onNodeWithTag("settings.category.appearance").fetchSemanticsNode()
        assertEquals(true, row.config.getOrNull(SemanticsProperties.Selected))
    }

    @Test
    fun wideSettingsSearchOpensTheHitInThePane() {
        startSettings()
        compose.onNodeWithTag("settings.search").performTextInput("cache size")
        compose.waitForIdle()
        click("settings.hit.storage.cacheMaxBytes")
        awaitPaneTitle(R.string.settings_category_storage)
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        assertNotNull(compose.onAllNodes(hasTestTag("setting.storage.cacheMaxBytes") and hasAnyAncestor(hasTestTag("settings.pane"))).fetchSemanticsNodes().singleOrNull())
        // The results stay in the list, for the next pick.
        assertTrue(exists("settings.search.results"))
    }

    @Test
    @Config(qualifiers = "w800dp-h1280dp")
    fun narrowerSettingsKeepOnePane() {
        startSettings()
        await("settings.category.appearance")
        assertFalse(exists("settings.pane"))
    }

    // --- Home ---

    /** Home with only the account's Recently added shelf (Continue listening off too), as a grid; how many cells its first row holds. */
    private fun homeGridColumns(): Int {
        val core = TestCore(startPlaying = false)
        core.start()
        val shelf = "shelf:${core.client.account.value!!.id}/recentlyAdded"
        core.client.dispatch(Commands.setSetting(SettingKeys.HOME_SECTIONS, HomeSections.encode(listOf(SectionPref("spotlight", false, "hero"), SectionPref(shelf, true, "grid")) + HomeSections.DEFAULT.filter { it.id != "spotlight" }.map { it.copy(on = false) })))
        compose.setThemedContent(core) { HomeScreen(rememberNavController()) }
        val inGrid: SemanticsMatcher = hasTestTag("home.item") and hasAnyAncestor(hasTestTag("home.grid"))
        compose.waitUntil(5_000) { compose.onAllNodes(inGrid).fetchSemanticsNodes().isNotEmpty() }
        compose.waitForIdle()
        val cells = compose.onAllNodes(inGrid).fetchSemanticsNodes()
        val rows = cells.groupBy { it.boundsInRoot.top.toInt() }
        assertTrue("three rows at most", rows.size <= 3)
        return rows.values.maxOf { it.size }
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp")
    fun aPhoneHomeGridKeepsTwoColumns() = assertEquals(2, homeGridColumns())

    @Test
    @Config(qualifiers = "w800dp-h1280dp")
    fun aPortraitTabletHomeGridHasFourColumns() = assertEquals(4, homeGridColumns())

    @Test
    @Config(qualifiers = "w891dp-h411dp")
    fun aLandscapePhoneHomeGridHasFiveColumns() = assertEquals(5, homeGridColumns())

    @Test
    fun aLandscapeTabletHomeGridStopsAtSix() = assertEquals(6, homeGridColumns())
}
