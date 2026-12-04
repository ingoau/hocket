package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.Job
import app.hocket.core.api.JobKind
import app.hocket.core.api.JobState
import app.hocket.core.api.JobWait
import app.hocket.core.api.Problem
import app.hocket.core.api.SyncProgress
import app.hocket.ui.a11y.A11yChecks
import app.hocket.ui.components.accountActivityStatus
import app.hocket.ui.nav.AccountSheetContent
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import kotlin.math.abs

/**
 * The redesigned account sheet: profile header from Settings, sync status badge opening a Sync
 * sub-page with predictive back and animated height glide, no More places or bar editor, no
 * profile header in Settings, and only the profile button on the Home top bar.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AccountSheetTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    private fun has(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()

    private fun awaitTag(tag: String) {
        compose.waitUntil(5_000) { has(tag) }
        compose.waitForIdle()
    }

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_500)
        compose.waitForIdle()
    }

    private fun startApp(): TestCore {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) {
            CompositionLocalProvider(LocalFakeCoreBanner provides false) {
                AppRoot(core.client)
            }
        }
        core.start()
        awaitTag("home.screen")
        settle()
        return core
    }

    private fun openAccountSheet() {
        compose.onAllNodesWithTag("account.button").onFirst().performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("account.sheet")
        settle()
    }

    @Test
    fun homeTopBarOnlyShowsProfileAndSettingsOmitsProfileHeader() {
        startApp()
        assertTrue(has("account.button"))
        assertFalse("Home top bar no longer has Customise button", has("home.customise"))
        assertEquals(0, compose.onAllNodes(androidx.compose.ui.test.hasContentDescription("Activity:", substring = true)).fetchSemanticsNodes().size)

        openAccountSheet()
        assertTrue(has("account.header"))
        assertTrue(has("account.sync"))
        assertTrue(has("account.stats"))
        assertTrue(has("account.devices"))
        assertTrue(has("account.offlineMode"))
        assertTrue(has("account.settings"))
        assertFalse(has("account.editBar"))
        assertFalse(has("account.place.downloads"))

        compose.onNodeWithTag("account.settings").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("settings.categories")
        assertTrue("Account & server remains a settings category row", has("settings.category.account"))
        assertFalse("Settings no longer shows the profile card sync button", has("settings.account.sync"))
        assertFalse("Settings no longer shows the profile card stats tile", has("settings.account.stats"))
        assertFalse("Settings no longer shows the profile card devices tile", has("settings.account.devices"))
    }

    @Test
    fun tappingProfileHeaderOpensAccountSettings() {
        startApp()
        openAccountSheet()
        compose.onNodeWithTag("account.header").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("setting.account.logOut")
        assertFalse(has("account.sheet"))
    }

    @Test
    fun syncSubmenuSupportsPredictiveBackAndGlidesHeight() {
        startApp()
        val sheetOverlays = setOf("navBar", "miniPlayer", "queue.controls", "account.sheet")
        openAccountSheet()
        A11yChecks.assertAccessible(compose, "account sheet main")
        assertEquals(emptyList<A11yChecks.Issue>(), A11yChecks.layoutIssues(compose, overlays = sheetOverlays))

        compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertTrue(has("account.sync.title"))
        assertTrue(has("account.sync.card"))
        A11yChecks.assertAccessible(compose, "account sheet sync submenu")
        assertEquals(emptyList<A11yChecks.Issue>(), A11yChecks.layoutIssues(compose, overlays = sheetOverlays))

        gesture(0.6f, commit = false)
        assertTrue("a cancelled gesture stays on the sync sub-page", has("account.sync.card"))

        gesture(1f, commit = true)
        assertFalse("a committed gesture returns to the main page", has("account.sync.card"))
        assertTrue(has("account.header"))

        // Back arrow returns to the main page.
        compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithTag("account.sync.back").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertFalse(has("account.sync.card"))
        assertTrue(has("account.header"))

        // Back key from Sync returns to main, then a second back closes the sheet.
        compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.runOnUiThread { dispatcher().onBackPressed() }
        settle()
        assertFalse(has("account.sync.card"))
        assertTrue(has("account.header"))

        gesture(1f, commit = true)
        assertFalse("back on the main page closes the sheet", has("account.header"))
    }

    @Test
    fun sheetGlidesHeightBetweenMainAndSyncPages() {
        val core = startApp()
        core.fake.stageSync(jobs = emptyList())
        core.fake.stageProblems(emptyList())
        compose.waitForIdle()
        openAccountSheet()
        compose.mainClock.autoAdvance = false
        fun sheetTop() = compose.onNodeWithTag("account.sheet.body", useUnmergedTree = true).fetchSemanticsNode().boundsInWindow.top
        fun midway(label: String, go: () -> Unit) {
            val from = sheetTop()
            go()
            compose.mainClock.advanceTimeBy(150)
            compose.waitForIdle()
            val mid = sheetTop()
            settle()
            val to = sheetTop()
            assertTrue("$label: the sub-page changes the sheet height ($from to $to)", abs(to - from) > 40f)
            assertTrue("$label: halfway through, the sheet is gliding ($from, $mid, $to)", mid > minOf(from, to) + 5f && mid < maxOf(from, to) - 5f)
        }
        midway("into Sync") { compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick) }
        midway("back to Main") { compose.runOnUiThread { dispatcher().onBackPressed() } }
    }

    @Test
    fun syncBadgeReflectsAllSyncAndActivityStates() {
        val core = startApp()
        core.fake.stageSync(jobs = emptyList())
        core.fake.stageProblems(emptyList())
        compose.waitForIdle()
        val now = System.currentTimeMillis().toDouble()
        openAccountSheet()
        compose.onNodeWithText("Synced 1h ago").assertExists()

        // Running tracks phase shows count.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Running, 1820u, 4357u, 0u, now - 12_000.0, now - 12_000.0, true, null)),
            progress = SyncProgress("fake-server", "tracks", 1820u, 4357u, listOf("artists", "albums"), false),
        )
        compose.waitForIdle()
        compose.onNodeWithText("Syncing tracks · 1820 of 4357").assertExists()

        // Running non-tracks phase omits track count.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Running, 12u, 4357u, 0u, now - 12_000.0, now - 12_000.0, true, null)),
            progress = SyncProgress("fake-server", "albums", 12u, 4357u, listOf("artists"), false),
        )
        compose.waitForIdle()
        compose.onNodeWithText("Syncing albums").assertExists()

        // Paused sync.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Paused, 12u, 4357u, 0u, now - 12_000.0, now - 12_000.0, true, null)),
            progress = SyncProgress("fake-server", "tracks", 12u, 4357u, emptyList(), false),
        )
        compose.waitForIdle()
        compose.onNodeWithText("Sync paused").assertExists()

        // Waiting for Wi-Fi / connection / offline mode.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Queued, 0u, null, 0u, now - 1_000.0, now - 1_000.0, true, JobWait.Metered)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("Waiting for Wi‑Fi").assertExists()

        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Queued, 0u, null, 0u, now - 1_000.0, now - 1_000.0, true, JobWait.Offline)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("Waiting for a connection").assertExists()

        core.client.dispatch(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "true"))
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.NETWORK_OFFLINE_MODE]?.value == "true" }
        compose.waitForIdle()
        compose.onNodeWithText("Paused by offline mode").assertExists()
        core.client.dispatch(Commands.setSetting(SettingKeys.NETWORK_OFFLINE_MODE, "false"))
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.NETWORK_OFFLINE_MODE]?.value == "false" }

        // Active non-sync task when sync is idle.
        core.fake.stageSync(
            jobs = listOf(Job("job-dl", JobKind.Download, "Download", JobState.Running, 3u, 10u, 0u, now - 2_000.0, now - 1_000.0, true, null)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("1 task running").assertExists()

        // Failed sync newer than lastSync.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Failed, 900u, 4357u, 0u, now - 400_000.0, now - 300_000.0, true, null)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("Sync failed 5m ago").assertExists()

        // Failed non-sync job even with no problems list shows error badge.
        core.fake.stageSync(
            jobs = listOf(Job("job-dl", JobKind.Download, "Download", JobState.Failed, 1u, 10u, 9u, now - 400_000.0, now - 300_000.0, true, null)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("1 problem").assertExists()

        // Problems-only shows problem count.
        core.fake.stageSync(jobs = emptyList(), progress = null)
        core.fake.stageProblems(listOf(Problem("p-1", null, "Cover error", null, now - 60_000.0, true)))
        compose.waitForIdle()
        compose.onNodeWithText("1 problem").assertExists()
        core.fake.stageProblems(emptyList())

        // Cancelled sync newer than lastSync.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Cancelled, 900u, 4357u, 0u, now - 400_000.0, now - 300_000.0, true, null)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("Sync cancelled 5m ago").assertExists()

        // Historical sync failure older than lastSync is ignored.
        core.fake.stageSync(
            jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Failed, 900u, 4357u, 0u, now - 7_300_000.0, now - 7_200_000.0, true, null)),
            progress = null,
        )
        compose.waitForIdle()
        compose.onNodeWithText("Synced 1h ago").assertExists()

        // Never synced.
        core.fake.stageSync(jobs = emptyList(), account = core.client.account.value!!.copy(lastSync = null, lastSyncTracks = null))
        compose.waitForIdle()
        compose.onNodeWithText("Not synced yet").assertExists()
    }

    @Test
    fun accountButtonStatusStaysConsistentWithSyncSheet() {
        val core = startApp()
        val now = System.currentTimeMillis().toDouble()
        fun buttonState() = compose.onAllNodesWithTag("account.button").onFirst().fetchSemanticsNode().config.getOrNull(SemanticsProperties.StateDescription)

        // Historical sync failure older than lastSync: no error state on AccountButton.
        core.fake.stageProblems(emptyList())
        core.fake.stageSync(jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Failed, 900u, 4357u, 0u, now - 7_300_000.0, now - 7_200_000.0, true, null)))
        compose.waitForIdle()
        assertEquals(null, buttonState())
        assertEquals(0, accountActivityStatus(core.client.account.value, core.client.jobs.value, core.client.problems.value).runningCount)
        assertFalse(accountActivityStatus(core.client.account.value, core.client.jobs.value, core.client.problems.value).hasProblems)

        // Paused job does not spin AccountButton.
        core.fake.stageSync(jobs = listOf(Job("job-dl", JobKind.Download, "Download", JobState.Paused, 1u, 10u, 0u, now - 5_000.0, now - 5_000.0, true, null)))
        compose.waitForIdle()
        assertEquals(null, buttonState())

        // Running job sets running stateDescription.
        core.fake.stageSync(jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Running, 100u, 500u, 0u, now - 5_000.0, now - 5_000.0, true, null)))
        compose.waitForIdle()
        assertEquals("Activity: 1 running", buttonState())

        // Failed job sets problem stateDescription.
        core.fake.stageSync(jobs = listOf(Job("job-dl", JobKind.Download, "Download", JobState.Failed, 1u, 10u, 9u, now - 5_000.0, now - 5_000.0, true, null)))
        compose.waitForIdle()
        assertEquals("Activity: finished with problems", buttonState())
    }

    @Test
    fun devicesTileOpensHandoffAndReopeningSheetResetsToMain() {
        startApp()
        openAccountSheet()
        compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertTrue(has("account.sync.card"))
        // Dismiss sheet by back twice (Sync -> Main -> close), then open Devices and verify HandoffSheet opens.
        compose.runOnUiThread { dispatcher().onBackPressed() }
        settle()
        compose.onNodeWithTag("account.devices").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("handoff.sheet")
        assertFalse(has("account.sheet"))

        // Close handoff, reopen account sheet: always starts on Main.
        compose.runOnUiThread { dispatcher().onBackPressed() }
        settle()
        openAccountSheet()
        assertTrue(has("account.header"))
        assertFalse(has("account.sync.card"))
    }

    @Test
    @Config(fontScale = 2.0f)
    fun accountSheetHoldsAtLargeFontScale() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) {
            AccountSheetContent(onAccount = {}, onSettings = {}, onStats = {}, onDevices = {})
        }
        core.start()
        awaitTag("account.header")
        settle()
        A11yChecks.assertAccessible(compose, "account sheet at 2.0x font")
        A11yChecks.assertLayoutHolds(compose, "account sheet at 2.0x font")
    }

    @Test
    @Config(qualifiers = "+night")
    fun screenshotsDark() = captureScreenshots("dark")

    @Test
    @Config(qualifiers = "+notnight")
    fun screenshotsLight() = captureScreenshots("light")

    private fun captureScreenshots(theme: String) {
        val dir = outDir
        assumeTrue("set HOCKET_SCREENSHOT_DIR (or -Dhocket.screenshotDir) to write screenshots", dir != null)
        dir!!.mkdirs()
        val core = startApp()
        core.fake.stageSync(jobs = emptyList())
        core.fake.stageProblems(emptyList())
        compose.waitForIdle()
        val now = System.currentTimeMillis().toDouble()

        shot(dir, "redesign-$theme-01-home")

        openAccountSheet()
        shot(dir, "redesign-$theme-02-account-sheet")

        compose.onNodeWithTag("account.sync").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        shot(dir, "redesign-$theme-03-account-sync-submenu")

        if (theme == "dark") {
            core.fake.stageSync(
                jobs = listOf(
                    Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Running, 1820u, 4357u, 0u, now - 12_000.0, now - 12_000.0, true, null),
                    Job("job-dl", JobKind.Download, "Download Abbey Road", JobState.Running, 7u, 17u, 0u, now - 30_000.0, now - 5_000.0, true, null),
                ),
                progress = SyncProgress("fake-server", "tracks", 1820u, 4357u, listOf("artists", "albums"), false),
            )
            core.fake.stageProblems(listOf(Problem("p-1", null, "Couldn't cache cover art", "HTTP 503", now - 60_000.0, true)))
            compose.waitForIdle()
            shot(dir, "redesign-$theme-04-account-sync-active")

            // Return to main page to show the live syncing badge.
            compose.onNodeWithTag("account.sync.back").performSemanticsAction(SemanticsActions.OnClick)
            settle()
            shot(dir, "redesign-$theme-05-account-sheet-syncing")

            // Show error badge state.
            core.fake.stageSync(
                jobs = listOf(Job("job-sync", JobKind.LibrarySync, "Library sync", JobState.Failed, 900u, 4357u, 0u, now - 400_000.0, now - 300_000.0, true, null)),
                progress = null,
            )
            compose.waitForIdle()
            shot(dir, "redesign-$theme-06-account-sheet-error")
        } else {
            compose.onNodeWithTag("account.sync.back").performSemanticsAction(SemanticsActions.OnClick)
            settle()
        }

        // Open Settings to verify profile header removal.
        compose.onNodeWithTag("account.settings").performSemanticsAction(SemanticsActions.OnClick)
        awaitTag("settings.categories")
        settle()
        shot(dir, "redesign-$theme-07-settings")
    }

    @Suppress("UNCHECKED_CAST")
    private fun sheetWindowView(): android.view.View {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).last { it !== compose.activity.window.decorView }
    }

    private fun dispatcher(): androidx.activity.OnBackPressedDispatcher =
        sheetWindowView().findViewTreeOnBackPressedDispatcherOwner()!!.onBackPressedDispatcher

    private fun gesture(to: Float, commit: Boolean, settleAfter: Boolean = true) {
        val d = dispatcher()
        compose.runOnUiThread { d.dispatchOnBackStarted(BackEventCompat(0f, 300f, 0f, BackEventCompat.EDGE_LEFT)) }
        for (step in 1..6) {
            val p = to * step / 6f
            compose.runOnUiThread { d.dispatchOnBackProgressed(BackEventCompat(p * 200f, 300f, p, BackEventCompat.EDGE_LEFT)) }
            compose.mainClock.advanceTimeBy(16)
        }
        compose.runOnUiThread { if (commit) d.onBackPressed() else d.dispatchOnBackCancelled() }
        if (settleAfter) settle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun shot(dir: File, name: String) {
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        val canvas = android.graphics.Canvas(bitmap)
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val views = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }.get(global) as List<android.view.View>
        for (view in views) {
            if (view === compose.activity.window.decorView || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            canvas.save(); canvas.translate(at[0].toFloat(), at[1].toFloat()); view.draw(canvas); canvas.restore()
        }
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
