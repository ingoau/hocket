package app.hocket.ui

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.navigation.compose.rememberNavController
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.Commands
import app.hocket.core.api.NetworkKind
import app.hocket.core.api.NetworkState
import app.hocket.core.api.PinState
import app.hocket.ui.screens.downloads.DownloadsScreen
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** The Downloads screen shows each pin's state as the core reports it (#282). */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
class DownloadsScreenTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun anUnfinishedPinSaysItWaitsForWifiOnMeteredData() {
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { DownloadsScreen(rememberNavController()) }
        core.start()
        compose.waitUntil(5_000) { core.client.pins.value.isNotEmpty() }
        assertTrue(compose.onAllNodesWithTag("downloads.waiting", useUnmergedTree = true).fetchSemanticsNodes().isEmpty())

        // Mobile data with "Wi-Fi only" (on by default): the unfinished album waits, and says why.
        core.client.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Cellular, true, null)))
        compose.waitUntil(5_000) { core.client.pins.value.any { it.state == PinState.Waiting } }
        compose.waitForIdle()
        assertEquals(1, compose.onAllNodesWithTag("downloads.waiting", useUnmergedTree = true).fetchSemanticsNodes().size)
        assertEquals(1, compose.onAllNodesWithText("Waiting for Wi‑Fi").fetchSemanticsNodes().size)

        // Back on Wi-Fi it downloads again.
        core.client.dispatch(Commands.setNetworkState(NetworkState(NetworkKind.Wifi, false, null)))
        compose.waitUntil(5_000) { core.client.pins.value.none { it.state == PinState.Waiting } }
        compose.waitForIdle()
        assertTrue(compose.onAllNodesWithTag("downloads.waiting", useUnmergedTree = true).fetchSemanticsNodes().isEmpty())
    }
}
