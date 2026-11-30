package app.hocket.ui

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.ui.nav.AppRoot
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ServerSetupFlowTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun setupIsTheWholeFirstScreenAndConnectsToAGoodServer() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        compose.onNodeWithTag("setup.start").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        compose.onNodeWithTag("setup.url").assertIsDisplayed()
        compose.onNodeWithTag("setup.connect").performScrollTo().assertIsDisplayed()
        compose.onNodeWithTag("setup.url").performTextInput("https://music.example.net")
        compose.onNodeWithTag("setup.username").performTextInput("ada")
        compose.onNodeWithTag("setup.password").performTextInput("secret")
        compose.onNodeWithTag("setup.connect").performScrollTo().performClick()
        // A server that meets the floor shows its summary, then Continue takes us into the shell: Home appears.
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 0 }
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.continue") == 1 }
        compose.onNodeWithTag("setup.continue").performScrollTo().performClick()
        // One source per install: Continue goes straight into the app.
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("home.screen") == 1 }
        compose.onNodeWithTag("home.screen").assertIsDisplayed()
    }

    @Test
    fun aJoinLinkOpenedDuringSetupSetsTheCoordinatorAndSetupHasNoPairing() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        // No "I use Hocket on another device" card any more.
        assertEquals(0, compose.onAllNodesWithTagCount("setup.device"))
        try {
            // A link from outside asks first; Cancel leaves the coordinator alone.
            app.hocket.AppLinks.openCoordinator(app.hocket.ui.screens.settings.JoinLink("wss://evil.example/ws", "cd".repeat(32)))
            compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("coordinator.joinDialog") == 1 }
            compose.onNodeWithTag("coordinator.joinCancel").performClick()
            compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("coordinator.joinDialog") == 0 }
            assertEquals(null, app.hocket.AppLinks.coordinator.value)
            assertEquals(null, core.client.connection.value.coordinatorUrl)
            // Use coordinator applies it.
            app.hocket.AppLinks.openCoordinator(app.hocket.ui.screens.settings.JoinLink("wss://c.example/ws", "ab".repeat(32)))
            compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("coordinator.joinDialog") == 1 }
            compose.onNodeWithTag("coordinator.joinConfirm").performClick()
            compose.waitUntil(5_000) { core.client.connection.value.joinKey == true }
            assertEquals("wss://c.example/ws", core.client.connection.value.coordinatorUrl)
            assertEquals(null, app.hocket.AppLinks.coordinator.value)
            // Setup carries on where it was.
            compose.onNodeWithTag("setup.start").assertIsDisplayed()
        } finally {
            app.hocket.AppLinks.coordinator.value?.let(app.hocket.AppLinks::consumeCoordinator)
        }
    }

    @Test
    fun serverBelowTheFloorShowsAClearError() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        compose.onNodeWithTag("setup.start").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        compose.onNodeWithTag("setup.url").performTextInput("https://old.example.net")
        compose.onNodeWithTag("setup.username").performTextInput("ada")
        compose.onNodeWithTag("setup.password").performTextInput("secret")
        compose.onNodeWithTag("setup.connect").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.tooOld") == 1 }
        compose.onNodeWithTag("setup.tooOld").performScrollTo().assertIsDisplayed()
        // The only way on from a server that is too old: another server, back on the form.
        compose.onNodeWithTag("setup.differentServer").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        // Still on setup: the URL field is there, not the shell.
        compose.onNodeWithTag("setup.url").performScrollTo().assertIsDisplayed()
    }

    @Test
    fun wrongPasswordStaysOnSetupWithTheError() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        compose.onNodeWithTag("setup.start").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        compose.onNodeWithTag("setup.url").performTextInput("https://music.example.net")
        compose.onNodeWithTag("setup.username").performTextInput("ada")
        compose.onNodeWithTag("setup.password").performTextInput("wrong")
        compose.onNodeWithTag("setup.connect").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.error") == 1 }
        compose.onNodeWithTag("setup.url").performScrollTo().assertIsDisplayed()
    }

    @Test
    fun whereIsYourMusicOffersNavidromeOrYouTubeMusicAndAnonymousEndsOnItsSummary() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm") == 1 }
        compose.onNodeWithTag("setup.start").assertIsDisplayed()
        // YouTube Music: its sign-in step; its Cancel comes back to the choice.
        compose.onNodeWithTag("setup.ytm").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.signIn") == 1 }
        compose.onNodeWithTag("setup.ytm.back").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        compose.onNodeWithTag("setup.ytm").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.anonymous") == 1 }
        compose.onNodeWithTag("setup.ytm.anonymous").performClick()
        // Its summary (who is signed in: nobody), then straight into the app: no second source.
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.who") == 1 }
        compose.onNodeWithTag("setup.continue").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("home.screen") == 1 }
        assertEquals(app.hocket.core.api.AccountKind.YoutubeMusic, core.client.account.value?.kind)
    }

    private fun textOf(tag: String): String =
        compose.onNodeWithTag(tag).fetchSemanticsNode().config.getOrElseNullable(androidx.compose.ui.semantics.SemanticsProperties.EditableText) { null }?.text ?: ""

    @Test
    fun thePasswordNeverGoesIntoTheSavedInstanceState() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        val restore = androidx.compose.ui.test.junit4.StateRestorationTester(compose)
        restore.setContent {
            app.hocket.ui.theme.HocketTheme(client = core.client) {
                androidx.compose.runtime.CompositionLocalProvider(LocalCoreClient provides core.client) {
                    app.hocket.ui.screens.setup.ServerSetupScreen(existing = null, needsRelogin = false)
                }
            }
        }
        compose.onNodeWithTag("setup.start").performClick()
        compose.onNodeWithTag("setup.url").performTextInput("https://music.example.net")
        compose.onNodeWithTag("setup.username").performTextInput("ada")
        compose.onNodeWithTag("setup.password").performTextInput("secret")
        assertEquals(6, textOf("setup.password").length)
        // Activity recreation / process death: the Bundle keeps the address and user, never the password.
        restore.emulateSavedInstanceStateRestore()
        assertEquals("https://music.example.net", textOf("setup.url"))
        assertEquals("ada", textOf("setup.username"))
        assertEquals("", textOf("setup.password"))
    }

    @Test
    fun onlyAPlainHttpAddressShowsTheCleartextWarning() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        compose.onNodeWithTag("setup.start").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        compose.onNodeWithTag("setup.url").performTextInput("https://music.example.net")
        assertEquals(0, compose.onAllNodesWithTagCount("setup.cleartextWarning"))
        compose.onNodeWithTag("setup.url").performTextClearance()
        compose.onNodeWithTag("setup.url").performTextInput("http://192.168.1.20:4533")
        compose.onNodeWithTag("setup.cleartextWarning").performScrollTo().assertIsDisplayed()
    }
}

fun androidx.compose.ui.test.junit4.ComposeContentTestRule.onAllNodesWithTagCount(tag: String): Int =
    onAllNodes(androidx.compose.ui.test.hasTestTag(tag)).fetchSemanticsNodes().size
