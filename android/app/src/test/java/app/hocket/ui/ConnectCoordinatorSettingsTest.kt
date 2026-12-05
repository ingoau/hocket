package app.hocket.ui

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.onNodeWithText
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.R
import app.hocket.core.api.Command
import app.hocket.ui.nav.AppRoot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Settings → Connect's Coordinator section: the address (saved by hand), the connection with
 * Disconnect / Reconnect once there is one, the join key's status with Forget, and Paste join link,
 * which takes a hocket://coordinator link and refuses anything else. The settings search lands on it.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ConnectCoordinatorSettingsTest {
    @get:Rule
    val compose = createComposeRule()

    private val context = ApplicationProvider.getApplicationContext<android.content.Context>()

    private fun exists(tag: String) = compose.onAllNodesWithTag(tag, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    private fun await(tag: String) {
        compose.waitUntil(5_000) { exists(tag) }
        compose.waitForIdle()
    }

    private fun click(tag: String) {
        await(tag)
        compose.onAllNodesWithTag(tag).onFirst().performScrollTo().performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
    }

    private fun openConnect(): TestCore {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        click("settings.category.connect")
        await("settings.screen")
        return core
    }

    private val key = "0123456789abcdef".repeat(4)

    @Test
    fun withNoCoordinatorItOffersTheAddressAndJoinLinksButNoConnection() {
        openConnect()
        await("setting.connect.coordinator")
        for (tag in listOf("coordinator.url", "setting.coordinator.joinKey", "coordinator.paste")) assertTrue("$tag shown", exists(tag))
        assertFalse(exists("coordinator.status"))
        assertFalse(exists("coordinator.forgetKey"))
        compose.onNodeWithText(context.getString(R.string.coordinator_join_key_none_body), useUnmergedTree = true).assertExists()
    }

    @Test
    fun aSavedAddressShowsItsConnectionAndClearingItForgetsIt() {
        val core = openConnect()
        await("coordinator.url")
        compose.onNodeWithTag("coordinator.url").performScrollTo().performTextInput("wss://coordinator.example/ws")
        click("coordinator.save")
        await("coordinator.status")
        assertEquals("wss://coordinator.example/ws", core.client.connection.value.coordinatorUrl)
        // Not connected yet: Reconnect, then Disconnect.
        core.client.dispatch(Command.DisconnectCoordinator)
        click("coordinator.reconnect")
        await("coordinator.disconnect")
        assertTrue(core.client.connection.value.connected)
        click("coordinator.disconnect")
        await("coordinator.reconnect")
        assertFalse(core.client.connection.value.connected)
        // An empty address forgets it.
        compose.onNodeWithTag("coordinator.url").performScrollTo().performTextClearance()
        click("coordinator.save")
        compose.waitUntil(5_000) { !exists("coordinator.status") }
        assertEquals(null, core.client.connection.value.coordinatorUrl)
    }

    @Test
    fun aPastedJoinLinkSetsTheCoordinatorAndKeyAndForgetKeepsTheAddress() {
        val core = openConnect()
        click("coordinator.paste")
        await("coordinator.pasteField")
        compose.onNodeWithTag("coordinator.pasteField").performScrollTo().performTextInput("hocket://claim?code=ABCD")
        click("coordinator.pasteUse")
        // Not a join link: said so, and nothing changes.
        compose.onNodeWithText(context.getString(R.string.coordinator_join_invalid), useUnmergedTree = true).assertExists()
        assertEquals(null, core.client.connection.value.coordinatorUrl)
        compose.onNodeWithTag("coordinator.pasteField").performTextClearance()
        compose.onNodeWithTag("coordinator.pasteField").performScrollTo().performTextInput("hocket://coordinator?key=$key&url=wss%3A%2F%2Fc.example%2Fws")
        click("coordinator.pasteUse")
        compose.waitUntil(5_000) { !exists("coordinator.pasteField") }
        compose.waitUntil(5_000) { core.client.connection.value.joinKey == true }
        assertEquals("wss://c.example/ws", core.client.connection.value.coordinatorUrl)
        await("coordinator.forgetKey")
        compose.onNodeWithText(context.getString(R.string.coordinator_join_key_set), useUnmergedTree = true).assertExists()
        // The field shows the link's address.
        assertEquals("wss://c.example/ws", compose.onNodeWithTag("coordinator.url").fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
        click("coordinator.forgetKey")
        compose.waitUntil(5_000) { core.client.connection.value.joinKey == false }
        assertEquals("wss://c.example/ws", core.client.connection.value.coordinatorUrl)
        compose.waitUntil(5_000) { !exists("coordinator.forgetKey") }
    }

    private fun paste(link: String) {
        click("coordinator.paste")
        await("coordinator.pasteField")
        compose.onNodeWithTag("coordinator.pasteField").performScrollTo().performTextInput(link)
        click("coordinator.pasteUse")
        compose.waitUntil(5_000) { !exists("coordinator.pasteField") }
    }

    private fun shown(text: String) = compose.onAllNodes(androidx.compose.ui.test.hasText(text, substring = true), useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    @Test
    fun aJoinLinkTheCoreRefusesNeverSaysCoordinatorSet() {
        val core = openConnect()
        val set = context.getString(R.string.coordinator_join_set)
        // Plain ws:// to a public host: the core refuses it and says why (its toast), and nothing claims success.
        paste("hocket://coordinator?url=ws%3A%2F%2Fmusic.example.com%2Fws&key=$key")
        compose.waitUntil(5_000) { shown("That coordinator address can't be used") }
        assertFalse(shown(set))
        compose.mainClock.advanceTimeBy(6_000)
        compose.waitForIdle()
        assertFalse(shown(set))
        assertEquals(null, core.client.connection.value.coordinatorUrl)
        // A private ws:// one is taken only with connect.allowInsecureCoordinator on, and then it says so.
        core.client.dispatch(app.hocket.core.Commands.setSetting(app.hocket.core.SettingKeys.CONNECT_ALLOW_INSECURE_COORDINATOR, "true"))
        paste("hocket://coordinator?url=ws%3A%2F%2F192.168.1.5%3A7600%2Fws&key=$key")
        compose.waitUntil(5_000) { shown(set) }
        assertEquals("ws://192.168.1.5:7600/ws", core.client.connection.value.coordinatorUrl)
        assertEquals(true, core.client.connection.value.joinKey)
    }

    @Test
    fun aDifferentAddressForgetsTheJoinKey() {
        val core = TestCore(startPlaying = false)
        core.client.dispatch(app.hocket.ui.screens.settings.JoinLink("wss://c.example/ws", key).command())
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        click("settings.category.connect")
        await("coordinator.forgetKey")
        compose.onNodeWithTag("coordinator.url").performScrollTo().performTextClearance()
        compose.onNodeWithTag("coordinator.url").performTextInput("wss://other.example/ws")
        // Warned before saving.
        compose.onNodeWithText(context.getString(R.string.coordinator_url_forgets_key), useUnmergedTree = true).assertExists()
        click("coordinator.save")
        compose.waitUntil(5_000) { core.client.connection.value.coordinatorUrl == "wss://other.example/ws" }
        assertEquals(false, core.client.connection.value.joinKey)
        compose.waitUntil(5_000) { !exists("coordinator.forgetKey") }
    }

    @Test
    fun theSearchLandsOnTheCoordinatorSection() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.openSettingsFromAccount()
        compose.onNodeWithTag("settings.search").performTextInput("coordinator")
        compose.waitForIdle()
        click("settings.hit.connect.coordinator")
        await("settings.screen")
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        val title = compose.onNodeWithTag("settings.title").fetchSemanticsNode().config[SemanticsProperties.Text].joinToString("") { it.text }
        assertEquals(context.getString(R.string.settings_category_connect), title)
        compose.onNodeWithTag("setting.connect.coordinator").assertIsDisplayed()
    }

    @Test
    fun savingACoordinatorAddressKeepsPasteJoinLinkInput() {
        openConnect()
        click("coordinator.paste")
        await("coordinator.pasteField")
        compose.onNodeWithTag("coordinator.pasteField").performScrollTo().performTextInput("hocket://coordinator?partial")
        compose.onNodeWithTag("coordinator.url").performScrollTo().performTextInput("wss://coordinator.example/ws")
        click("coordinator.save")
        await("coordinator.status")
        assertEquals(
            "hocket://coordinator?partial",
            compose.onNodeWithTag("coordinator.pasteField").fetchSemanticsNode().config[SemanticsProperties.EditableText].text,
        )
    }
}
