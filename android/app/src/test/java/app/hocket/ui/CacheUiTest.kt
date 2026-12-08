package app.hocket.ui

import androidx.compose.ui.test.assertIsSelected
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.compose.rememberNavController
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.Event
import app.hocket.core.api.EventPlayerNoticeInner
import app.hocket.core.api.NetworkKind
import app.hocket.core.api.NetworkState
import app.hocket.core.api.OfflineState
import app.hocket.core.api.PlayerNoticeCode
import app.hocket.core.toSummary
import app.hocket.ui.components.TrackRow
import app.hocket.ui.components.playsOffline
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.queue.QueuePanel
import app.hocket.ui.screens.detail.AlbumDetailScreen
import app.hocket.ui.screens.detail.PRIME_DWELL_MS
import app.hocket.ui.screens.settings.DataSettingsScreen
import app.hocket.ui.screens.settings.StorageSettingsScreen
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The stream-cache UI: the album primer, offline badges, the storage settings and "Available offline". */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class CacheUiTest {
    @get:Rule
    val compose = createComposeRule()

    private fun SemanticsNode.state() = config.getOrNull(SemanticsProperties.StateDescription)
    private fun SemanticsNode.desc() = config.getOrNull(SemanticsProperties.ContentDescription)?.joinToString(" ")

    /** The (merged) row whose label starts with [title]. */
    private fun rowOf(title: String): SemanticsNode = compose.onNode(
        SemanticsMatcher("row of $title") { n -> n.config.getOrNull(SemanticsProperties.ContentDescription)?.firstOrNull()?.startsWith("$title,") == true && n.config.contains(SemanticsActions.OnClick) },
    ).fetchSemanticsNode()

    private fun awaitTag(tag: String) {
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag(tag).assertExists() }.isSuccess }
        compose.waitForIdle()
    }

    // -- album primer ------------------------------------------------------------------------------

    @Test
    fun theAlbumPageDispatchesPrimeAlbumOnceAfterTwoSecondsOnScreen() {
        val core = TestCore(startPlaying = false)
        core.start()
        val album = core.fake.library.albums[3]
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) { AlbumDetailScreen(rememberNavController(), album.id) }
        compose.mainClock.advanceTimeBy(PRIME_DWELL_MS - 300)
        assertEquals("not before the dwell", emptyList<String>(), core.fake.primeRequests)
        compose.mainClock.advanceTimeBy(600)
        assertEquals(listOf("album:${album.id}"), core.fake.primeRequests)
        compose.mainClock.advanceTimeBy(10_000)
        assertEquals("once per visit", listOf("album:${album.id}"), core.fake.primeRequests)
    }

    @Test
    fun leavingTheResumedStateBeforeTheDwellRestartsTheWait() {
        val core = TestCore(startPlaying = false)
        core.start()
        val album = core.fake.library.albums[1]
        val owner = object : LifecycleOwner {
            val registry = LifecycleRegistry.createUnsafe(this).apply { currentState = Lifecycle.State.RESUMED }
            override val lifecycle: Lifecycle get() = registry
        }
        compose.mainClock.autoAdvance = false
        compose.setThemedContent(core) {
            CompositionLocalProvider(LocalLifecycleOwner provides owner) { AlbumDetailScreen(rememberNavController(), album.id) }
        }
        compose.mainClock.advanceTimeBy(1_500)
        compose.runOnUiThread { owner.registry.currentState = Lifecycle.State.STARTED } // another screen / app in the background
        compose.mainClock.advanceTimeBy(5_000)
        assertEquals("not while paused", emptyList<String>(), core.fake.primeRequests)
        compose.runOnUiThread { owner.registry.currentState = Lifecycle.State.RESUMED }
        compose.mainClock.advanceTimeBy(1_500)
        assertEquals("the wait starts over", emptyList<String>(), core.fake.primeRequests)
        compose.mainClock.advanceTimeBy(700)
        assertEquals(listOf("album:${album.id}"), core.fake.primeRequests)
        compose.runOnUiThread { owner.registry.currentState = Lifecycle.State.STARTED }
        compose.runOnUiThread { owner.registry.currentState = Lifecycle.State.RESUMED }
        compose.mainClock.advanceTimeBy(5_000)
        assertEquals("still once for this visit", 1, core.fake.primeRequests.size)
    }

    // -- badges ------------------------------------------------------------------------------------

    @Test
    fun trackRowsSayDownloadedOrCachedInTheirStateWithDistinctBadges() {
        val core = TestCore(startPlaying = false)
        core.start()
        val base = core.fake.library.tracks.first().toSummary()
        val downloaded = base.copy(id = "d", title = "Downloaded one", offline = OfflineState.Downloaded)
        val cached = base.copy(id = "c", title = "Cached one", offline = OfflineState.Cached)
        val none = base.copy(id = "n", title = "Streamed one", offline = OfflineState.None)
        compose.setThemedContent(core) {
            androidx.compose.foundation.layout.Column {
                TrackRow(downloaded, onClick = {}, nowPlaying = true, modifier = Modifier.testTag("row.d"))
                TrackRow(cached, onClick = {}, modifier = Modifier.testTag("row.c"))
                TrackRow(none, onClick = {}, modifier = Modifier.testTag("row.n"))
            }
        }
        val d = compose.onNodeWithTag("row.d").fetchSemanticsNode()
        assertEquals("playing, downloaded", d.state())
        assertEquals("cached, available offline", compose.onNodeWithTag("row.c").fetchSemanticsNode().state())
        assertNull(compose.onNodeWithTag("row.n").fetchSemanticsNode().state())
        // The state is not repeated in the label.
        assertTrue(d.desc()!!.startsWith("Downloaded one,") && "downloaded" !in d.desc()!!)
        // Distinct drawn-only icons; nothing for a track that needs the network.
        compose.onNodeWithTag("offlineBadge.downloaded", useUnmergedTree = true).assertExists()
        compose.onNodeWithTag("offlineBadge.cached", useUnmergedTree = true).assertExists()
        assertNull(compose.onNodeWithTag("offlineBadge.downloaded", useUnmergedTree = true).fetchSemanticsNode().desc())
        assertEquals(2, compose.onAllNodes(SemanticsMatcher("an offline badge") { it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("offlineBadge.") == true }, useUnmergedTree = true).fetchSemanticsNodes().size)
    }

    @Test
    fun queueItemsCarryTheOfflineState() {
        val core = TestCore()
        // TestCore starts playing the third track of the sixth album.
        val playing = core.fake.library.albumTracks(core.fake.library.albums[5].id)[2]
        core.fake.library.updateTrack(playing.id) { it.copy(offline = OfflineState.Cached) }
        compose.setThemedContent(core) { QueuePanel() }
        core.start()
        compose.waitUntil(5_000) { core.client.queue.value.current?.track?.id == playing.id }
        compose.waitForIdle()
        assertEquals("playing, cached, available offline", rowOf(playing.title).state())
    }

    @Test
    fun albumTrackRowsCarryTheOfflineState() {
        val core = TestCore(startPlaying = false)
        val album = core.fake.library.albums[2]
        val tracks = core.fake.library.albumTracks(album.id)
        core.fake.library.updateTrack(tracks[0].id) { it.copy(offline = OfflineState.Downloaded) }
        core.fake.library.updateTrack(tracks[1].id) { it.copy(offline = OfflineState.Cached) }
        core.start()
        compose.setThemedContent(core) { AlbumDetailScreen(rememberNavController(), album.id) }
        compose.waitUntil(5_000) { runCatching { rowOf(tracks[1].title) }.isSuccess }
        assertEquals("downloaded", rowOf(tracks[0].title).state())
        assertEquals("cached, available offline", rowOf(tracks[1].title).state())
    }

    // -- storage settings --------------------------------------------------------------------------

    @Test
    fun storageSettingsShowCacheUsageBudgetAndDataSaved() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { StorageSettingsScreen(rememberNavController()) }
        core.start()
        compose.waitUntil(5_000) { core.client.storage.value.cacheBudgetBytes != null }
        compose.waitForIdle()
        // 640 MB cache of which 96 MB partial; the automatic budget is 2 GiB.
        rowHas("storage.cacheUsage", "544.0 MB complete · 96.0 MB partial · 2.15 GB limit")
        rowHas("storage.cacheMaxBytes", "Automatic (currently 2.15 GB)")
        rowHas("storage.dataSaved", "2.70 GB")
        rowHas("storage.dataSaved", "3.10 GB played from this device · 5.20 GB fetched from the server")

        // Automatic is storage.cacheMaxBytes null; a custom size (2 GB included) sets it.
        assertEquals("null", core.client.settings.value[SettingKeys.STORAGE_CACHE_MAX_BYTES]!!.value)
        choice("4 GB").performClick()
        compose.waitUntil(5_000) { core.client.storage.value.cacheBudgetAuto == false }
        assertEquals(4e9, core.client.settings.value[SettingKeys.STORAGE_CACHE_MAX_BYTES]!!.value.toDouble(), 1.0)
        rowHas("storage.cacheMaxBytes", "Custom: 4.00 GB")
        // The dialog opens with that size picked.
        choice("4 GB").assertIsSelected()
        compose.onNodeWithTag("choice.cancel").performClick()
        compose.waitForIdle()
        choice("Automatic").performClick()
        compose.waitUntil(5_000) { core.client.storage.value.cacheBudgetAuto == true }
        assertEquals("null", core.client.settings.value[SettingKeys.STORAGE_CACHE_MAX_BYTES]!!.value)
        rowHas("storage.cacheMaxBytes", "Automatic (currently 2.15 GB)")
        choice("2 GB").performClick()
        compose.waitUntil(5_000) { core.client.storage.value.cacheBudgetAuto == false }
        assertEquals(2e9, core.client.settings.value[SettingKeys.STORAGE_CACHE_MAX_BYTES]!!.value.toDouble(), 1.0)
        rowHas("storage.cacheMaxBytes", "Custom: 2.00 GB")
    }

    @Test
    fun prefetchOnMobileDataIsADeviceLocalSwitchUnderDataAndStreaming() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { DataSettingsScreen(rememberNavController()) }
        core.start()
        // The core's settings have arrived, so the row shows the stored value and scope, not defaults.
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.STORAGE_PREFETCH_ON_MOBILE_DATA] != null }
        compose.waitForIdle()
        // Prefetch on mobile data: a device-local switch, off by default.
        val prefetch = compose.onNodeWithTag("setting.storage.prefetchOnMobileData")
        assertEquals(androidx.compose.ui.state.ToggleableState.Off, prefetch.fetchSemanticsNode().config[SemanticsProperties.ToggleableState])
        // Device-local settings carry no mark; only synced ones read ", Synced" with their title.
        assertFalse("no sync mark on a device-local setting", prefetch.fetchSemanticsNode().config[SemanticsProperties.Text].joinToString(" ") { it.text }.contains("Synced"))
        prefetch.performScrollTo().performClick()
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.STORAGE_PREFETCH_ON_MOBILE_DATA]?.value == "true" }
    }

    private fun rowHas(tag: String, text: String) =
        compose.onNode(hasAnyAncestor(hasTestTag("setting.$tag")).or(hasTestTag("setting.$tag")).and(hasText(text))).assertExists()

    /** Opens the cache size dialog and returns its option labelled [label]. */
    private fun choice(label: String): androidx.compose.ui.test.SemanticsNodeInteraction {
        compose.onNodeWithTag("setting.storage.cacheMaxBytes").performScrollTo().performClick()
        compose.waitUntil(5_000) { runCatching { compose.onNodeWithTag("choice.cancel").assertExists() }.isSuccess }
        return compose.onNode(hasText(label).and(hasClickAction()).and(hasAnyAncestor(androidx.compose.ui.test.isDialog())))
    }

    // -- available offline -------------------------------------------------------------------------

    @Test
    fun songsFilterAndDownloadsLinkShowOnlyWhatPlaysOffline() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        awaitTag("navBar.library")
        compose.onNodeWithTag("navBar.library").performClick()
        compose.onNodeWithText("Songs").performClick()
        // Songs' Filter › Available offline.
        awaitTag("songs.filter")
        compose.onNodeWithTag("songs.filter").performClick()
        awaitTag("songs.filter.availableOffline")
        compose.onNodeWithTag("songs.filter.availableOffline").performClick()
        compose.waitForIdle()
        assertEquals(true, compose.onNodeWithTag("songs.filter.availableOffline").fetchSemanticsNode().config[SemanticsProperties.Selected])
        compose.waitUntil(5_000) { songRows().isNotEmpty() && songRows().size == offlineRows().size }

        // Its chip under the toolbar takes it off again: back to all songs.
        awaitTag("songs.filterChip")
        compose.onNodeWithTag("songs.filterChip").performClick()
        compose.waitUntil(5_000) { songRows().size > offlineRows().size }
    }

    @Test
    fun offlineModeFromTheAccountSheetMarksSongsThatNeedTheNetwork() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        awaitTag("navBar.library")
        compose.onNodeWithTag("navBar.library").performClick()
        compose.onNodeWithText("Songs").performClick()
        compose.waitUntil(5_000) { songRows().size > offlineRows().size }
        assertTrue("online: nothing marked", songRows().none { "not available offline" in (it.state() ?: "") })

        // Offline mode is one tap away in the account sheet; the core then reports offline.
        compose.onAllNodesWithTag("account.button").onFirst().performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("account.offlineMode")
        compose.onNodeWithTag("account.offlineMode").performClick()
        compose.waitUntil(5_000) { core.client.network.value?.kind == NetworkKind.Offline }
        assertEquals("true", core.client.settings.value[SettingKeys.NETWORK_OFFLINE_MODE]?.value)
        awaitTag("offline.indicator")

        // Songs that need the network say so; the rest play as before. (The rows behind the sheet
        // are read and acted on through semantics.)
        compose.waitUntil(5_000) { songRows().any { "not available offline" in (it.state() ?: "") } }
        val unavailable = songRows().filter { "not available offline" in (it.state() ?: "") }
        assertEquals(songRows().size - offlineRows().size, unavailable.size)
        // A tap on one doesn't start it.
        val before = core.client.queue.value.current?.track?.id
        compose.onNode(SemanticsMatcher("an unavailable row") { it.id == unavailable.first().id }).performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
        assertEquals(before, core.client.queue.value.current?.track?.id)

        // While another device plays, this one is a remote control: the tap goes to that device
        // over the LAN, so nothing is marked.
        core.client.dispatch(Commands.handoffTo("laptop"))
        compose.waitUntil(5_000) { songRows().none { "not available offline" in (it.state() ?: "") } }

        core.client.dispatch(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "false"))
        compose.waitUntil(5_000) { songRows().none { "not available offline" in (it.state() ?: "") } }
    }

    @Test
    fun onlySongsNeitherDownloadedNorCachedNeedTheNetwork() {
        // A pending download may be fully cached already, and the core plays it offline.
        assertTrue(playsOffline(OfflineState.Downloading))
        assertTrue(playsOffline(OfflineState.Downloaded))
        assertTrue(playsOffline(OfflineState.Cached))
        assertFalse(playsOffline(OfflineState.None))
    }

    @Test
    fun downloadsOpensAvailableOffline() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        // By its action: scrolled just into view, the row sits under the mini player, which would take a tap.
        compose.onNodeWithTag("settings.category.storage").performScrollTo().performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("setting.open.downloads").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("setting.open.downloads").performClick()
        awaitTag("downloads.availableOffline")
        compose.onNodeWithTag("downloads.availableOffline").performClick()
        awaitTag("availableOffline.screen")
        compose.waitUntil(5_000) { offlineRows().isNotEmpty() }
        assertEquals("only offline songs", songRows().size, offlineRows().size)
    }

    /** Visible song rows (merged rows with a Play click). */
    private fun songRows(): List<SemanticsNode> = compose.onAllNodes(SemanticsMatcher("a song row") { it.config.getOrNull(SemanticsActions.OnClick)?.label == "Play" && it.config.contains(SemanticsProperties.ContentDescription) }).fetchSemanticsNodes()
    private fun offlineRows() = songRows().filter { n -> n.state()?.let { "downloaded" in it || "cached" in it } == true }

    // -- offline notices ---------------------------------------------------------------------------

    @Test
    fun goingOfflineMidQueueShowsTheNoticeAsASnackbar() {
        val core = TestCore()
        // Some of the queue is not available offline.
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        awaitTag("navBar.home")
        assertTrue("online: no offline indicator", compose.onAllNodesWithTag("offline.indicator").fetchSemanticsNodes().isEmpty())
        core.client.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Offline, false, null)))
        // Shown in the app's own words, matched on the notice's code. The clock is stepped by hand:
        // with the player's endless animations running, an auto-advancing clock can race through
        // the snackbar's whole lifetime between two checks.
        compose.mainClock.autoAdvance = false
        val shown = (1..100).any {
            compose.mainClock.advanceTimeByFrame()
            runCatching { compose.onNodeWithText("Offline: skipping songs that aren't downloaded or cached").assertExists() }.isSuccess ||
                runCatching { compose.onNodeWithText("Nothing in the queue is available offline").assertExists() }.isSuccess
        }
        assertTrue("the offline notice shows as a snackbar", shown)
        compose.mainClock.autoAdvance = true
        // The core's NetworkChanged drives the offline indicator, which leads to what plays.
        awaitTag("offline.indicator")
        compose.onNodeWithContentDescription("Offline. Show what's available offline").assertExists()
        compose.onNodeWithTag("offline.indicator").performClick()
        awaitTag("availableOffline.screen")
        core.client.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Wifi, false, null)))
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("offline.indicator").fetchSemanticsNodes().isEmpty() }
    }

    @Test
    fun aNoticeIsShownFromItsCodeInTheAppsWords() {
        val core = TestCore()
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        awaitTag("navBar.home")
        // The English message is not what shows: the code picks the app's string, the detail fills it in.
        core.client.onEvent(Event.PlayerNotice(EventPlayerNoticeInner("core text", PlayerNoticeCode.CouldNotPlaySkipped, "Some Song")))
        // The mini player speaks it as part of its one merged description.
        val shown = hasContentDescription("Couldn't play Some Song, skipped", substring = true).or(hasText("Couldn't play Some Song, skipped", substring = true))
        compose.waitUntil(5_000) { compose.onAllNodes(shown).fetchSemanticsNodes().isNotEmpty() }
        val english = hasContentDescription("core text", substring = true).or(hasText("core text", substring = true))
        assertTrue(compose.onAllNodes(english).fetchSemanticsNodes().isEmpty())
    }
}
