package app.hocket.ui

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.core.view.captureToBitmapAsync
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Queries
import app.hocket.core.api.PublicShare
import app.hocket.core.api.QueryResult
import app.hocket.core.api.ShareContents
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.LocalFakeCoreBanner
import app.hocket.ui.screens.shares.daysUntil
import app.hocket.ui.screens.shares.extendedExpiry
import app.hocket.ui.screens.shares.isExpired
import app.hocket.ui.screens.shares.splitShares
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.io.File

/**
 * Shared links (Settings › Library): the account's public links, live ones first and the expired
 * apart; a new description and a later expiry; revoking after a confirmation. With
 * `HOCKET_SCREENSHOT_DIR` it also saves the page, its row menu and the revoke confirmation.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h915dp-night-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SharesScreenTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val outDir: File? = (System.getProperty("hocket.screenshotDir") ?: System.getenv("HOCKET_SCREENSHOT_DIR"))
        ?.takeIf { it.isNotBlank() }?.let(::File)

    @Test
    fun listsDescribesExtendsAndRevokesTheAccountsLinks() {
        val core = TestCore()
        compose.setThemedContent(core) { CompositionLocalProvider(LocalFakeCoreBanner provides false) { AppRoot(core.client) } }
        core.start()
        compose.waitUntil(5_000) { core.client.started.value }
        val before = shares(core)
        val (live, gone) = splitShares(before, System.currentTimeMillis().toDouble())
        assertTrue("the fake has live and expired links", live.isNotEmpty() && gone.isNotEmpty())

        // Settings › Library › Shared links.
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.category.library").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("setting.open.shares").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("setting.open.shares").performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitUntil(5_000) { compose.onAllNodesWithTag("shares.list").fetchSemanticsNodes().isNotEmpty() }
        settle()
        compose.onNodeWithTag("shares.row.${live.first().id}").assertIsDisplayed()
        compose.onNodeWithText("For Sam's road trip").assertIsDisplayed()
        compose.onNodeWithTag("shares.list").performScrollToNode(hasTestTag("shares.expiredHeader"))
        compose.onNodeWithTag("shares.expiredHeader").assertIsDisplayed()
        compose.onNodeWithTag("shares.list").performScrollToNode(hasTestTag("shares.row.${live.first().id}"))
        settle()
        compose.onNodeWithTag("shares.list").performScrollToNode(hasTestTag("shares.revokeUnopened"))
        settle()
        shot("shares-list")

        // A month on from its current expiry, from the row's menu.
        val target = live[1]
        val expires = target.expires!!
        compose.onNodeWithTag("shares.more.${target.id}").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        shot("shares-menu")
        compose.onNodeWithTag("shares.extend.30").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        val extended = shares(core).first { it.id == target.id }.expires!!
        assertEquals(expires + 30 * 86_400_000.0, extended, 60_000.0)

        // A description shows as the row's name. (Typing needs an idle test, which a dialog's
        // focused field never gives here, so it is set through the core and the page refreshed;
        // desktop's e2e types it.)
        runBlocking { core.client.query(Queries.updateShare(target.id, "Mixtape for Jo")) }
        compose.onNodeWithTag("shares.refresh").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithText("Mixtape for Jo").assertIsDisplayed()

        // Revoking asks first, then the link is gone.
        compose.onNodeWithTag("shares.more.${target.id}").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        compose.onNodeWithTag("shares.revoke").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        shot("shares-revoke")
        compose.onNodeWithTag("confirm.ok").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertFalse(shares(core).any { it.id == target.id })
        assertTrue(compose.onAllNodesWithTag("shares.row.${target.id}").fetchSemanticsNodes().isEmpty())

        val remaining = shares(core)
        compose.onNodeWithTag("shares.list").performScrollToNode(hasTestTag("shares.revokeUnopened"))
        compose.onNodeWithTag("shares.revokeUnopened").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        shot("shares-revoke-unopened")
        assertEquals(remaining, shares(core))
        compose.onNodeWithTag("confirm.ok").performSemanticsAction(SemanticsActions.OnClick)
        settle()
        assertEquals(remaining.filter { it.visitCount > 0u }, shares(core))
        assertTrue(compose.onAllNodesWithTag("shares.revokeUnopened").fetchSemanticsNodes().isEmpty())
    }

    @Test
    fun extendingStartsFromTheExpiryOrFromNowAndExpiryCountsCalendarDays() {
        val now = 1_800_000_000_000.0
        val day = 86_400_000.0
        fun share(expires: Double?) = PublicShare(id = "s", url = "u", description = "", contents = ShareContents.Song, title = "t", others = 0u, songCount = 1u, expires = expires, visitCount = 0u)
        assertEquals(now + 8 * day, extendedExpiry(now + day, 7, now), 0.0)
        assertEquals(now + 7 * day, extendedExpiry(now - day, 7, now), 0.0)
        assertTrue(isExpired(share(now - 1), now))
        assertFalse(isExpired(share(null), now))
        // Late tonight, tomorrow morning is tomorrow and the night after is two days off.
        val zone = java.time.ZoneId.of("Australia/Sydney")
        fun at(d: Int, h: Int) = java.time.LocalDateTime.of(2026, 12, d, h, 0).atZone(zone).toInstant().toEpochMilli().toDouble()
        assertEquals(1L, daysUntil(at(14, 9), at(13, 23), zone))
        assertEquals(2L, daysUntil(at(15, 1), at(13, 23), zone))
        assertEquals(0L, daysUntil(at(13, 23), at(13, 1), zone))
    }

    private fun shares(core: TestCore): List<PublicShare> =
        runBlocking { (core.client.query(Queries.shares) as QueryResult.Shares).data }

    private fun settle() {
        compose.mainClock.advanceTimeBy(1_200)
        compose.waitForIdle()
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<android.view.View> {
        val global = Class.forName("android.view.WindowManagerGlobal").getMethod("getInstance").invoke(null)
        val field = global.javaClass.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global) as List<android.view.View>).toList()
    }

    /** The activity's window with every other window (menus, dialogs) drawn over it; only with an output directory. */
    private fun shot(name: String) {
        val dir = outDir ?: return
        dir.mkdirs()
        settle()
        val bitmap = compose.onAllNodes(isRoot())[0].captureToImage().asAndroidBitmap().copy(Bitmap.Config.ARGB_8888, true)
        val canvas = android.graphics.Canvas(bitmap)
        val activityDecor = compose.activity.window.decorView
        for (view in rootViews()) {
            if (view === activityDecor || view.width == 0) continue
            val at = IntArray(2).also { view.getLocationOnScreen(it) }
            var drawn: Bitmap? = null
            compose.runOnUiThread {
                val future = view.captureToBitmapAsync(null)
                while (!future.isDone) ShadowLooper.idleMainLooper()
                drawn = future.get()
            }
            canvas.drawBitmap(drawn!!, at[0].toFloat(), at[1].toFloat(), null)
        }
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
