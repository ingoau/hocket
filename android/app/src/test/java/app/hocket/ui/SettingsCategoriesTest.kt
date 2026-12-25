package app.hocket.ui

import app.hocket.core.SettingKeys
import androidx.compose.ui.test.onLast
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ui.components.ArtworkPathCache
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.screens.settings.SETTINGS_INDEX
import app.hocket.ui.screens.settings.SettingsCategory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import androidx.compose.ui.test.onAllNodesWithTag
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Settings are a list of categories, each on its own screen. Walks every category and checks its
 * rows, and that together they hold exactly the rows of the old single settings page (plus the
 * settings that page never showed), each in one place only.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SettingsCategoriesTest {
    @get:Rule
    val compose = createComposeRule()

    /**
     * Every row of the old single page, by id. Rows that opened a sub-screen are `open.<screen>`;
     * those screens are now categories of their own (audio, data & streaming, connect, gestures &
     * controls, about)
     * or rows inside one (downloads, filters, stats).
     */
    private val oldPage = setOf(
        "sync.master", "server.info", "server.syncNow", "server.fullSync", "account.logOut",
        "display.theme", "display.accent", "display.artworkColour", "display.animatedBackground",
        "open.audio", "open.transcoding", "open.connect",
        "queue.savedCap", "queue.autoplay",
        "open.downloads", "storage.clearCache", "storage.warnThreshold",
        "battery.level", "battery.autoEngage",
        "lyrics.external",
        "ratings.loveThreshold",
        "open.customise", "open.filters", "open.stats",
        "backup.includeSecrets", "backup.export", "backup.import", "backup.diagnostics",
        "open.about",
    )

    /** The Pebble watch submenu under Connect & devices. */
    private val pebbleRows = setOf(
        "pebble.watchapp", "pebble.touchNavigation", "pebble.buttonsOnly", "pebble.gesture.up", "pebble.gesture.down", "pebble.gesture.left",
        "pebble.gesture.right", "pebble.gesture.hold", "pebble.menu", "pebble.actions", "pebble.library", "pebble.menuTimeoutSeconds",
        "pebble.showVolumeControls", "pebble.showProgressBar", "pebble.showAlbumArt", "pebble.autoOpen",
        "pebble.closeWhenPausedMinutes",
    )

    /** The Advanced category: all new. */
    private val advancedRows = setOf("server.refresh", "developer.mode", "developer.tools", "developer.open")

    /** Registry settings the old page did not show, now in their category. */
    private val added = setOf("queue.section", "playback.resumeAlbums", "downloads.wifiOnly", "lyrics.defaultOffsetMs", "lyrics.playerLine",
        "media.externalControl", "storage.cacheUsage", "storage.cacheMaxBytes", "storage.clearLyricsCache", "storage.prefetchOnMobileData", "storage.dataSaved", "display.immersiveArtwork", "display.playerRating", "display.floatingNavBar", "display.albumTrackArtists", "battery.customise", "battery.autoLevel", "server.section",
        "network.offlineMode", "network.dataSaver", "library.syncIntervalMinutes", "library.fullReconcileDays", "search.includeServer", "library.playlistFolders",
        // The bottom bar's editor, once only inside Customise (open.customise), now under Appearance.
        "customise.bottomBar",
        // Shared links (Settings › Library).
        "open.shares") + advancedRows

    /** Categories that open one of the older sub-screens: the old page's row for it. */
    private val screenCategories = mapOf(
        SettingsCategory.Audio to "open.audio", SettingsCategory.Data to "open.transcoding", SettingsCategory.Connect to "open.connect",
        SettingsCategory.Controls to "open.customise", SettingsCategory.About to "open.about",
    )

    /** Settings that moved onto one of the older sub-screens, beside what that screen always held. */
    private val movedOnto = mapOf(
        SettingsCategory.Data to setOf("network.offlineMode", "network.dataSaver", "downloads.wifiOnly", "storage.prefetchOnMobileData"),
        SettingsCategory.Connect to setOf("media.externalControl"),
    )

    private val expected = mapOf(
        SettingsCategory.Account to setOf("sync.master", "server.section", "server.info", "server.syncNow", "server.fullSync", "account.logOut", "library.syncIntervalMinutes", "library.fullReconcileDays", "search.includeServer"),
        SettingsCategory.Appearance to setOf("display.theme", "display.accent", "display.artworkColour", "display.animatedBackground", "display.immersiveArtwork", "display.playerRating", "customise.bottomBar", "display.floatingNavBar", "display.albumTrackArtists", "library.playlistFolders"),
        SettingsCategory.Playback to setOf("queue.section", "queue.savedCap", "queue.autoplay", "playback.resumeAlbums"),
        SettingsCategory.Storage to setOf("open.downloads", "storage.clearCache", "storage.clearLyricsCache", "storage.warnThreshold", "storage.cacheUsage", "storage.cacheMaxBytes", "storage.dataSaved"),
        SettingsCategory.Lyrics to setOf("lyrics.external", "lyrics.playerLine", "lyrics.defaultOffsetMs"),
        SettingsCategory.Library to setOf("ratings.loveThreshold", "open.filters", "open.stats", "open.shares"),
        SettingsCategory.Battery to setOf("battery.level", "battery.customise", "battery.autoEngage", "battery.autoLevel"),
        SettingsCategory.Backup to setOf("backup.includeSecrets", "backup.export", "backup.import", "backup.diagnostics"),
        SettingsCategory.Advanced to advancedRows,
    )

    private val settingRow = SemanticsMatcher("a settings row") { node ->
        node.config.getOrElseNullable(SemanticsProperties.TestTag) { null }?.startsWith("setting.") == true
    }

    private fun rowsOnScreen(): List<String> =
        compose.onAllNodes(settingRow).fetchSemanticsNodes().map { it.config[SemanticsProperties.TestTag].removePrefix("setting.") }

    @Test
    fun everyCategoryOpensItsScreenAndTogetherTheyHoldEveryOldSetting() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()

        val seen = ArrayList<String>()
        for (category in SettingsCategory.entries) {
            compose.onNodeWithTag("settings.category.${category.id}").performScrollTo().assertIsDisplayed().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("settings.screen").assertExists() }.isSuccess }
            val rows = rowsOnScreen()
            val old = screenCategories[category]
            if (old != null) {
                // Its rows are only the settings search's jump targets on it, not page rows of the old list.
                val anchors = SETTINGS_INDEX.filter { it.category == category }.map { it.tag }.toSet()
                assertTrue("${category.id} is one of the older sub-screens; its only tagged rows are search targets: $rows", anchors.containsAll(rows))
                val moved = movedOnto[category].orEmpty()
                assertTrue("${category.id} shows what moved onto it: $rows", rows.containsAll(moved))
                seen += old
                seen += moved
            } else {
                assertEquals("rows of ${category.id}", expected.getValue(category), rows.toSet())
                assertEquals("no row twice on ${category.id}", rows.size, rows.toSet().size)
                seen += rows
            }
            compose.onNodeWithTag("settings.back").performClick()
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("settings.categories").assertExists() }.isSuccess }
        }
        assertEquals("each setting is in exactly one category", seen.size, seen.toSet().size)
        assertEquals("nothing from the old page is dropped", emptySet<String>(), oldPage - seen.toSet())
        assertEquals("nothing unexpected is added", added, seen.toSet() - oldPage)
    }

    @Test
    fun loggingOutAsksFirstSaysWhatIsLostAndReturnsToSetup() {
        val core = TestCore(startPlaying = false)
        core.fake.unsentChanges = 2
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.category.account").performClick()
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("setting.account.logOut").assertExists() }.isSuccess }
        compose.onNodeWithTag("setting.account.logOut").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        // The confirmation names the unsent changes once the core has said what would be lost, and
        // the account is still there.
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("logOut.unsent").assertExists() }.isSuccess }
        compose.onNodeWithText("2 changes haven't reached the server yet and will be lost.").assertIsDisplayed()
        org.junit.Assert.assertNotNull(core.client.account.value)
        compose.onNodeWithTag("confirm.ok").assertIsEnabled().performClick()
        // Logged out: back at "Where's your music?".
        compose.waitUntil(5_000) { compose.onAllNodes(hasTestTag("setup.start")).fetchSemanticsNodes().size == 1 }
        org.junit.Assert.assertNull(core.client.account.value)
    }

    @Test
    fun whenTheCoreCannotSayWhatIsLostLoggingOutStillWarnsAboutDownloadsAndUnsentChanges() {
        val core = TestCore(startPlaying = false)
        core.fake.signOutPreviewFails = true
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.category.account").performClick()
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("setting.account.logOut").assertExists() }.isSuccess }
        compose.onNodeWithTag("setting.account.logOut").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        // Not zeros (which would say nothing): the worst case, in words.
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("logOut.unknown").assertExists() }.isSuccess }
        val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
        compose.onNodeWithText(context.getString(app.hocket.R.string.settings_log_out_unknown)).assertIsDisplayed()
        compose.onNodeWithTag("confirm.ok").assertIsEnabled()
        compose.onNodeWithTag("confirm.cancel").performClick()
        org.junit.Assert.assertNotNull(core.client.account.value)
    }

    private fun openSettings(core: TestCore) {
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
    }

    private fun open(category: SettingsCategory) {
        compose.onNodeWithTag("settings.category.${category.id}").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("settings.screen").assertExists() }.isSuccess }
        compose.waitForIdle()
    }

    @Test
    fun autoMixExplainsEachStyleAndRestoresTheSelectionAfterCrossfade() {
        openSettings(TestCore(startPlaying = false))
        open(SettingsCategory.Audio)
        fun choose(tag: String) = compose.onNodeWithTag(tag).performScrollTo()
            .performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        val row = "setting.audio.transitions.style"
        compose.onNodeWithTag(row).assertDoesNotExist()
        choose("audio.transitions.choices.AutoMix")
        choose(row)
        compose.onNodeWithTag("audio.transitions.style.option.Seamless").assertIsSelected()
        compose.onNodeWithText("DJ (experimental)").assertExists()
        compose.onNodeWithText("Try beat loops", substring = true).assertExists()
        choose("audio.transitions.style.option.Dj")
        choose("audio.transitions.choices.Crossfade")
        compose.onNodeWithTag(row).assertDoesNotExist()
        choose("audio.transitions.choices.AutoMix")
        choose(row)
        compose.onNodeWithTag("audio.transitions.style.option.Dj").assertIsSelected()
    }

    @Test
    fun refreshIsSelectiveAndNeverPreselectsAudio() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Advanced)
        compose.onNodeWithTag("setting.server.refresh").performScrollTo().performClick()
        compose.onNodeWithText("Downloaded audio").assertIsOff()
        for (label in listOf("Library metadata", "Lyrics", "Artist information and recommendations", "Album and artist artwork")) {
            compose.onNodeWithText(label).assertIsOn().performClick()
        }
        compose.onNodeWithTag("refresh.submit").assertIsNotEnabled()
        compose.onNodeWithText("Album and artist artwork").performClick()
        val key = ArtworkPathCache.key("stale-cover", 160)
        ArtworkPathCache.put(key, "/stale-cover_160.img")
        val generation = core.client.artworkGeneration.value
        compose.onNodeWithTag("refresh.submit").assertIsEnabled().performClick()
        compose.waitUntil(5_000) { core.client.artworkGeneration.value > generation && ArtworkPathCache.get(key) == null }
        assertEquals(app.hocket.core.api.RefreshOptions(false, true, false, false, false), core.fake.lastRefresh)
        compose.onNodeWithTag("refresh.submit").assertDoesNotExist()
    }

    private fun back() {
        compose.onNodeWithTag("settings.back").performClick()
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("settings.categories").assertExists() }.isSuccess }
    }

    private fun heading(): String = compose.onAllNodes(SemanticsMatcher("page title") { it.config.getOrNull(SemanticsProperties.TestTag) == "settings.title" }).fetchSemanticsNodes()
        .first().config[SemanticsProperties.Text].joinToString("") { it.text }

    @Test
    fun everyPageIsTitledLikeItsCategoryAndSummariesUseSpacedDots() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        for (category in SettingsCategory.entries) {
            val row = compose.onNodeWithTag("settings.category.${category.id}").performScrollTo().fetchSemanticsNode()
            val texts = row.config[SemanticsProperties.Text].map { it.text }
            val title = texts.first()
            texts.drop(1).forEach { summary ->
                assertTrue("'${category.id}' summary uses ' · ' separators: $summary", Regex("\\S·|·\\S").find(summary) == null)
                assertTrue("'${category.id}' summary has no comma lists: $summary", !summary.contains(", "))
            }
            open(category)
            assertEquals("page title of ${category.id}", title, heading())
            back()
        }
    }

    @Test
    fun accentChoicesAreRealSwatchesSpokenByName() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Appearance)
        val teal = compose.onNodeWithTag("accent.#1B6B5E")
        val node = teal.fetchSemanticsNode()
        assertEquals("Teal", node.config[SemanticsProperties.ContentDescription].single())
        assertEquals(androidx.compose.ui.semantics.Role.RadioButton, node.config[SemanticsProperties.Role])
        assertEquals(false, node.config[SemanticsProperties.Selected])
        teal.performClick()
        compose.waitUntil(5_000) { core.client.settings.value["display.accent"]?.value == "\"#1B6B5E\"" }
        compose.waitForIdle()
        assertEquals(true, compose.onNodeWithTag("accent.#1B6B5E").fetchSemanticsNode().config[SemanticsProperties.Selected])
        // No symbol stands in for a colour.
        assertTrue(compose.onAllNodes(SemanticsMatcher("a dot label") { n -> n.config.getOrNull(SemanticsProperties.Text)?.any { it.text == "●" } == true }).fetchSemanticsNodes().isEmpty())
    }

    @Test
    fun customiseEditorsOpenAsPagesWithHumanLabelsAndHideAndShowItems() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Controls)
        fun textOf(tag: String) = compose.onNodeWithTag(tag).performScrollTo().fetchSemanticsNode().config[SemanticsProperties.Text].joinToString("") { it.text }
        fun page(row: String, list: String) {
            compose.onNodeWithTag("setting.$row").performScrollTo().performClick()
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag(list).assertExists() }.isSuccess }
            compose.waitForIdle()
        }
        fun pageBack() {
            compose.onAllNodes(hasTestTag("settings.back")).onLast().performClick()
            compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("setting.customise.itemMenuSection").assertExists() }.isSuccess }
        }
        page("customise.itemMenuSection", "customise.itemMenu")
        // Each row takes only its own tiers: Rating is shown or hidden, never under More.
        compose.onNodeWithTag("customise.itemMenu.rating.hidden").performScrollTo().assertExists()
        assertTrue(compose.onAllNodesWithTag("customise.itemMenu.rating.more").fetchSemanticsNodes().isEmpty())
        // Choosing a tier saves it; Reset clears every choice.
        compose.onNodeWithTag("customise.itemMenu.genius.shown").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.MENU_OVERRIDES]?.value?.contains("\"genius\":\"shown\"") == true }
        compose.onNodeWithTag("customise.itemMenu.reset").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.MENU_OVERRIDES]?.value?.trim() == "{}" }
        pageBack()
        page("customise.mediaSessionSection", "customise.mediaSession")
        assertEquals("Shuffle", textOf("customise.mediaSession.shuffle"))
        // Play/pause is always on the notification, so it isn't offered.
        assertTrue(compose.onAllNodes(SemanticsMatcher("play/pause row") { it.config.getOrNull(SemanticsProperties.TestTag) == "customise.mediaSession.togglePlay" }).fetchSemanticsNodes().isEmpty())
        // Moving is a row action too (TalkBack's alternative to the drag handle).
        val actions = compose.onNodeWithTag("customise.mediaSession.next").fetchSemanticsNode().config[androidx.compose.ui.semantics.SemanticsActions.CustomActions].map { it.label }
        assertEquals(listOf("Move up", "Move down"), actions)
    }

    @Test
    fun onlySyncedSettingsCarryTheSyncMark() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Account)
        // The account's rows end with Log out; the sync switch follows, then library sync.
        assertEquals(listOf("account.logOut", "sync.master", "library.syncIntervalMinutes", "library.fullReconcileDays", "search.includeServer"), rowsOnScreen().takeLast(5))
        // Device-local rows: no mark, nothing extra read out.
        for (tag in listOf("sync.master", "server.info")) {
            assertTrue(compose.onAllNodes(hasAnyAncestor(hasTestTag("setting.$tag")).or(hasTestTag("setting.$tag")).and(hasText("Synced", substring = true))).fetchSemanticsNodes().isEmpty())
        }
        back()
        open(SettingsCategory.Appearance)
        // A synced row reads ", Synced" after its title, and the page explains the mark once at its foot.
        compose.onNode(hasTestTag("setting.display.playerRating").and(hasText("Synced", substring = true))).assertExists()
        compose.onNodeWithTag("settings.syncedLegend").performScrollTo().assertExists()
    }

    @Test
    fun theDebugBannerNeverCoversTheTopAppBar() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Account)
        val banner = compose.onNodeWithTag("debug.fakeCoreBanner").fetchSemanticsNode().boundsInRoot
        val backButton = compose.onNodeWithTag("settings.back").fetchSemanticsNode().boundsInRoot
        assertTrue("banner $banner ends above the back arrow $backButton", banner.bottom <= backButton.top + 0.5f)
    }

    @Test
    fun pebbleWatchLivesUnderConnectAndDevices() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Connect)
        compose.onNodeWithTag("setting.connect.pebble").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("setting.pebble.watchapp").assertExists() }.isSuccess }
        compose.waitForIdle()
        val rows = rowsOnScreen()
        assertEquals("rows of pebble submenu", pebbleRows, rows.toSet())
        assertEquals("no row twice on pebble submenu", rows.size, rows.toSet().size)
        compose.onAllNodesWithTag("settings.back").onLast().performClick()
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("setting.connect.pebble").assertExists() }.isSuccess }
    }

    @Test
    fun theRecentQueuesSliderIsContinuousToTheEyeButSnapsForTalkBack() {
        val core = TestCore(startPlaying = false)
        openSettings(core)
        open(SettingsCategory.Playback)
        val slot = compose.onNodeWithTag("queue.savedCap.slider").fetchSemanticsNode()
        assertEquals(49, slot.config[SemanticsProperties.ProgressBarRangeInfo].steps)
    }
}
