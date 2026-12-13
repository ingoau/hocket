package app.hocket.ui

import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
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
        // The only way on from a server that is too old: another server, back on the form. That is a
        // log out, so it asks first (an established account can drop below the floor), and Cancel keeps it.
        compose.onNodeWithTag("setup.differentServer").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("logOut.dialog") == 1 }
        compose.onNodeWithTag("confirm.cancel").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("logOut.dialog") == 0 }
        org.junit.Assert.assertNotNull(core.client.account.value)
        compose.onNodeWithTag("setup.differentServer").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("logOut.text") == 1 }
        compose.onNodeWithTag("confirm.ok").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.url") == 1 }
        org.junit.Assert.assertNull(core.client.account.value)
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
        // Personalised recommendations are opt-in: unticked, plays stay on this device.
        assertEquals(false, core.client.account.value?.features?.reportPlay)
    }

    @Test
    fun anonymousYouTubeMusicCanOptInToPersonalisedRecommendations() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm") == 1 }
        compose.onNodeWithTag("setup.ytm").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.personalise") == 1 }
        compose.onNodeWithTag("setup.ytm.personalise").assertIsOff().performClick()
        compose.onNodeWithTag("setup.ytm.personalise").assertIsOn()
        compose.onNodeWithTag("setup.ytm.anonymous").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.who") == 1 }
        assertEquals(true, core.client.account.value?.features?.reportPlay)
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
    /** Setup as AppRoot shows it for an account whose login is missing: [existing] follows the core, no summary. */
    @androidx.compose.runtime.Composable
    private fun SigningInAgain(core: TestCore) {
        val account by core.client.account.collectAsState()
        app.hocket.ui.screens.setup.ServerSetupScreen(existing = account, summary = false)
    }

    @Test
    fun aServerAccountWithoutItsLoginSignsInAgainOrLogsOutAfterAsking() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { SigningInAgain(core) }
        core.start()
        compose.waitUntil(5_000) { core.client.account.value != null }
        val account = core.client.account.value!!
        // Not "Where's your music?" (the core would refuse another account): that account's form.
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.relogin") == 1 }
        assertEquals(0, compose.onAllNodesWithTagCount("setup.start"))
        assertEquals(account.url, textOf("setup.url"))
        assertEquals(account.username, textOf("setup.username"))
        // Log out asks first, then setup starts over.
        compose.onNodeWithTag("setup.logOut").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("logOut.text") == 1 }
        org.junit.Assert.assertNotNull(core.client.account.value)
        compose.onNodeWithTag("confirm.ok").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.start") == 1 }
        org.junit.Assert.assertNull(core.client.account.value)
    }

    @Test
    fun theCoreRefusingAnotherAccountShowsItsOwnWordsNotAWrongPassword() {
        val auth = app.hocket.core.api.ErrorKind.Auth
        // Signed in to "a": an auth error about another account (or one not known yet) is "log out first".
        assertEquals(null, app.hocket.ui.screens.setup.setupFriendlyError(auth, "b", formAccount = "a", ytm = false))
        assertEquals(null, app.hocket.ui.screens.setup.setupFriendlyError(auth, null, formAccount = "a", ytm = false))
        // The account's own refusal is a wrong password, as with no account yet.
        assertEquals(app.hocket.R.string.setup_error_auth, app.hocket.ui.screens.setup.setupFriendlyError(auth, "a", formAccount = "a", ytm = false))
        assertEquals(app.hocket.R.string.setup_error_auth, app.hocket.ui.screens.setup.setupFriendlyError(auth, "b", formAccount = null, ytm = false))
        assertEquals(null, app.hocket.ui.screens.setup.setupFriendlyError(auth, "a", formAccount = "a", ytm = true))
    }

    @Test
    fun signingInToTheSameYouTubeMusicAccountAgainFinishes() {
        val core = TestCore(startWithServer = false, startPlaying = false)
        core.start()
        core.client.dispatch(app.hocket.core.Commands.addYoutubeMusic("SAPISID=abc"))
        // The Google sign-in comes straight back with cookies for the same account.
        val google = GoogleSignIn("SAPISID=abc")
        compose.setThemedContent(core) {
            androidx.compose.runtime.CompositionLocalProvider(androidx.activity.compose.LocalActivityResultRegistryOwner provides google) { SigningInAgain(core) }
        }
        compose.waitUntil(5_000) { core.client.account.value?.kind == app.hocket.core.api.AccountKind.YoutubeMusic }
        // YouTube Music's step for that account: sign in again or log out, not "without an account".
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.signIn") == 1 }
        assertEquals(1, compose.onAllNodesWithTagCount("setup.logOut"))
        assertEquals(0, compose.onAllNodesWithTagCount("setup.ytm.anonymous"))
        compose.onNodeWithTag("setup.ytm.signIn").performClick()
        compose.waitForIdle()
        assertEquals(1, google.launches)
        // The core answered with the same account: not held busy any more.
        compose.onNodeWithTag("setup.ytm.signIn").assertIsEnabled()
        compose.onNodeWithTag("setup.logOut").assertIsEnabled()
    }

    /** Stands in for YouTube Music's sign-in activity: every launch comes straight back with [cookies]. */
    private class GoogleSignIn(val cookies: String) : androidx.activity.result.ActivityResultRegistryOwner {
        var launches = 0
        override val activityResultRegistry = object : androidx.activity.result.ActivityResultRegistry() {
            override fun <I, O> onLaunch(requestCode: Int, contract: androidx.activity.result.contract.ActivityResultContract<I, O>, input: I, options: androidx.core.app.ActivityOptionsCompat?) {
                launches++
                dispatchResult(requestCode, android.app.Activity.RESULT_OK, android.content.Intent().putExtra(app.hocket.YtmSignInActivity.EXTRA_COOKIES, cookies))
            }
        }
    }

    @Test
    fun aGoogleSignInThatDoesNotGoThroughStopsWaitingAndSaysWhy() {
        val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
        // Cookies without a YouTube session: the core says so (YtmSignInFailed) and nothing is signed in.
        val core = TestCore(startWithServer = false, startPlaying = false)
        val google = GoogleSignIn("PREF=f6=8; YSC=abc")
        compose.setThemedContent(core) {
            androidx.compose.runtime.CompositionLocalProvider(androidx.activity.compose.LocalActivityResultRegistryOwner provides google) { AppRoot(core.client) }
        }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm") == 1 }
        compose.onNodeWithTag("setup.ytm").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.signIn") == 1 }
        compose.onNodeWithTag("setup.ytm.signIn").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.error") == 1 }
        assertEquals(1, google.launches)
        // On the step itself (the core's toast says it too).
        compose.onNode(androidx.compose.ui.test.hasTestTag("setup.error") and androidx.compose.ui.test.hasAnyDescendant(androidx.compose.ui.test.hasText("That Google sign-in didn't include a YouTube session. Try signing in again.")), useUnmergedTree = true).assertExists()
        compose.onNodeWithTag("setup.ytm.signIn").assertIsEnabled()
        compose.onNodeWithTag("setup.ytm.anonymous").assertIsEnabled()
        assertEquals(null, core.client.account.value)
    }

    @Test
    fun aGoogleSignInWhileAnotherAccountIsSignedInSaysLogOutFirst() {
        // The core is signed in to a server; setup (as on a device whose stored login went) tries Google.
        val core = TestCore(startPlaying = false)
        val google = GoogleSignIn("SAPISID=abc")
        compose.setThemedContent(core) {
            androidx.compose.runtime.CompositionLocalProvider(androidx.activity.compose.LocalActivityResultRegistryOwner provides google) {
                app.hocket.ui.screens.setup.ServerSetupScreen(existing = null, needsRelogin = false)
            }
        }
        core.start()
        compose.waitUntil(5_000) { core.client.account.value != null }
        compose.onNodeWithTag("setup.ytm").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.ytm.signIn") == 1 }
        compose.onNodeWithTag("setup.ytm.signIn").performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.error") == 1 }
        // On the step itself (the core's toast says it too).
        compose.onNode(androidx.compose.ui.test.hasTestTag("setup.error") and androidx.compose.ui.test.hasAnyDescendant(androidx.compose.ui.test.hasText("You're signed in to another account. Log out first.")), useUnmergedTree = true).assertExists()
        compose.onNodeWithTag("setup.ytm.signIn").assertIsEnabled()
        assertEquals(app.hocket.core.api.AccountKind.Navidrome, core.client.account.value?.kind)
    }

    @Test
    fun appRootHoldsSetupAndShowsCredentialSaveError() {
        val core = TestCore(startPlaying = false)
        val credError = kotlinx.coroutines.flow.MutableStateFlow<String?>("ProviderException: Keystore operation failed")
        compose.setThemedContent(core) { AppRoot(core.client, credentialError = credError) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.error") == 1 }
        assertEquals(0, compose.onAllNodesWithTagCount("home.screen"))
        compose.onNode(
            androidx.compose.ui.test.hasTestTag("setup.error") and
                androidx.compose.ui.test.hasAnyDescendant(androidx.compose.ui.test.hasText("ProviderException: Keystore operation failed", substring = true)),
            useUnmergedTree = true,
        ).assertExists()
        compose.onNodeWithTag("setup.connect").assertIsEnabled()
    }

    @Test
    fun reauthWhileOfflineShowsUnreachableInsteadOfStalling() {
        val context = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.content.Context>()
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { SigningInAgain(core) }
        core.start()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.relogin") == 1 }
        core.client.dispatch(
            app.hocket.core.api.Command.SetNetworkState(
                app.hocket.core.api.CommandSetNetworkStateInner(
                    app.hocket.core.api.NetworkState(app.hocket.core.api.NetworkKind.Offline, false, null),
                ),
            ),
        )
        compose.waitUntil(5_000) { core.client.network.value?.kind == app.hocket.core.api.NetworkKind.Offline }
        compose.onNodeWithTag("setup.password").performTextInput("secret")
        compose.onNodeWithTag("setup.connect").performScrollTo().performClick()
        compose.waitUntil(5_000) { compose.onAllNodesWithTagCount("setup.error") == 1 }
        compose.onNode(
            androidx.compose.ui.test.hasTestTag("setup.error") and
                androidx.compose.ui.test.hasAnyDescendant(androidx.compose.ui.test.hasText(context.getString(app.hocket.R.string.setup_error_unreachable))),
            useUnmergedTree = true,
        ).assertExists()
        compose.onNodeWithTag("setup.connect").assertIsEnabled()
    }
}

fun androidx.compose.ui.test.junit4.ComposeContentTestRule.onAllNodesWithTagCount(tag: String): Int =
    onAllNodes(androidx.compose.ui.test.hasTestTag(tag)).fetchSemanticsNodes().size
