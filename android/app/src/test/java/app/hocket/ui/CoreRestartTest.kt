package app.hocket.ui

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.CoreHandle
import app.hocket.core.CoreKind
import app.hocket.core.RestartableCore
import app.hocket.core.client.CoreClient
import app.hocket.core.fake.FakeCore
import app.hocket.ui.nav.AppRoot
import app.hocket.ui.nav.CORE_RESTART_MAX_MS
import app.hocket.ui.theme.HocketTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The app reopened after the service's idle stop: the last screen stays up while the core restarts. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class CoreRestartTest {
    @get:Rule
    val compose = createComposeRule()

    /** A native core to the UI, so readiness follows the sign-in replay as on a device. */
    private class NativeLike(private val fake: CoreHandle) : CoreHandle by fake {
        override val kind = CoreKind.Native
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val ui = RestartableCore(scope)
    private val client = CoreClient(ui, scope)
    private val replayed = MutableStateFlow(true)

    private fun core(): CoreHandle = NativeLike(FakeCore(seed = 7, timers = false, dispatcher = Dispatchers.Unconfined))

    private fun showShell() {
        core().also { ui.attach(it); ui.open(it) }
        client.requestSnapshot()
        compose.waitUntil(5_000) { client.started.value }
        val logins = MutableStateFlow(setOf(client.account.value!!.id))
        compose.setContent { HocketTheme(client = client) { AppRoot(client, credentialsReady = replayed, logins = logins) } }
        compose.waitForIdle()
        compose.onNodeWithTag("miniPlayer").assertIsDisplayed()
    }

    private fun stopCore() = compose.runOnIdle {
        ui.detach()
        client.onCoreStopped()
        replayed.value = false
    }

    @Test
    fun theShellStaysUpWhileTheCoreRestarts() {
        showShell()
        stopCore()
        compose.waitForIdle()
        compose.onNodeWithTag("loading").assertDoesNotExist()
        compose.onNodeWithTag("miniPlayer").assertIsDisplayed()

        val next = core()
        compose.runOnIdle { ui.attach(next); client.onCoreRestarted() }
        compose.waitForIdle()
        compose.onNodeWithTag("loading").assertDoesNotExist()
        compose.runOnIdle { ui.open(next); replayed.value = true }
        compose.waitForIdle()
        compose.onNodeWithTag("miniPlayer").assertIsDisplayed()
    }

    @Test
    fun aCoreThatDoesNotComeBackBringsTheLoadingScreen() {
        showShell()
        stopCore()
        compose.mainClock.advanceTimeBy(CORE_RESTART_MAX_MS + 100)
        compose.waitForIdle()
        compose.onNodeWithTag("loading").assertIsDisplayed()

        val next = core()
        compose.runOnIdle { ui.attach(next); client.onCoreRestarted(); ui.open(next); replayed.value = true }
        compose.waitForIdle()
        compose.onNodeWithTag("loading").assertDoesNotExist()
        compose.onNodeWithTag("miniPlayer").assertIsDisplayed()
    }
}
