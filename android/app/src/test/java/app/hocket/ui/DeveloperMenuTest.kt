package app.hocket.ui

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.SettingKeys
import app.hocket.diagnostics.DeveloperTriggers
import app.hocket.profiles.DeveloperMenu
import app.hocket.profiles.DeveloperProfiles
import app.hocket.profiles.ProfileStore
import app.hocket.ui.nav.AppRoot
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import java.io.File

/**
 * The developer menu: a shake opens it over any screen (loading included) while developer mode is
 * on; a profile's actions open under it and a profile is deleted from it; a profile other than the default is named above
 * the app; and the core's developer mode follows the global one.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = android.app.Application::class, qualifiers = "w411dp-h891dp-xxhdpi")
class DeveloperMenuTest {
    @get:Rule val compose = createComposeRule()
    @get:Rule val tmp = TemporaryFolder()

    private lateinit var data: File

    @Before
    fun setUp() {
        data = tmp.newFolder("data")
        DeveloperProfiles.installForTests(data)
        DeveloperMenu.open.value = false
    }

    @org.junit.After
    fun tearDown() {
        DeveloperProfiles.resetForTests()
        DeveloperMenu.open.value = false
        DeveloperMenu.error.value = null
    }

    private fun awaitTag(tag: String) {
        compose.waitUntil(5_000) { compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty() }
        compose.waitForIdle()
    }

    private fun gone(tag: String) = compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty()

    @Test
    fun aShakeOpensTheMenuEvenWhileLoading() {
        compose.setContent { app.hocket.ui.theme.HocketTheme(client = null) { AppRoot(client = null) } }
        DeveloperTriggers.request()
        compose.waitForIdle()
        assertTrue(gone("devMenu"))

        runBlocking { DeveloperProfiles.setDeveloperMode(true) }
        compose.waitForIdle()
        DeveloperTriggers.request()
        awaitTag("devMenu")
        compose.onNodeWithTag("devMenu.profile.default").assertExists()
        compose.onNodeWithTag("devMenu.restart").assertExists()
        // No core yet: nothing to export, no diagnostics page to open.
        assertTrue(gone("devMenu.export"))
        assertTrue(gone("devMenu.diagnostics"))
    }

    @Test
    fun aProfilesActionsOpenUnderIt() {
        val other = ProfileStore(data).create("Scratch")
        DeveloperProfiles.installForTests(data)
        compose.setContent { app.hocket.ui.theme.HocketTheme(client = null) { AppRoot(client = null) } }
        DeveloperMenu.show()
        awaitTag("devMenu")
        // The running default cannot be deleted.
        compose.onNodeWithTag("devMenu.profile.default.more").performClick()
        awaitTag("devMenu.rename")
        compose.onNodeWithTag("devMenu.duplicate").assertExists()
        compose.onNodeWithTag("devMenu.reset").assertExists()
        assertTrue(gone("devMenu.delete"))
        // Another profile can be; one profile's actions show at a time.
        compose.onNodeWithTag("devMenu.profile.${other.id}.more").performScrollTo().performClick()
        awaitTag("devMenu.delete")
        assertEquals(1, compose.onAllNodesWithTag("devMenu.rename").fetchSemanticsNodes().size)
    }

    @Test
    fun aProfileIsDeletedFromTheMenu() {
        val other = ProfileStore(data).create("Scratch")
        DeveloperProfiles.installForTests(data)
        compose.setContent { app.hocket.ui.theme.HocketTheme(client = null) { AppRoot(client = null) } }
        DeveloperMenu.show()
        awaitTag("devMenu")
        compose.onNodeWithTag("devMenu.profile.${other.id}.more").performScrollTo().performClick()
        awaitTag("devMenu.delete")
        compose.onNodeWithTag("devMenu.delete").performClick()
        awaitTag("confirm.ok")
        compose.onNodeWithTag("confirm.ok").performClick()
        compose.waitUntil(5_000) { DeveloperProfiles.registry.value.profile(other.id) == null }
        // The menu comes back without it.
        awaitTag("devMenu")
        assertTrue(gone("devMenu.profile.${other.id}"))
    }

    @Test
    fun aTestProfileIsNamedAboveTheAppAndTheCoreFollowsGlobalDeveloperMode() {
        val store = ProfileStore(data)
        val test = store.create("Test server")
        store.select(test.id)
        store.applyPending()
        store.setDeveloperMode(true)
        DeveloperProfiles.installForTests(data)
        val core = TestCore(startPlaying = false)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        awaitTag("devMenu.banner")
        compose.onNodeWithText("Profile: Test server").assertExists()
        // A fresh profile's core starts with developer mode off; the global switch turns it on.
        compose.waitUntil(5_000) { core.client.settings.value[SettingKeys.DEVELOPER_MODE]?.value == "true" }
        DeveloperMenu.show()
        awaitTag("devMenu")
        compose.onNodeWithTag("devMenu.export").assertExists()
    }

    @Test
    fun theFirstRunAdoptsTheCoresDeveloperMode() {
        val core = TestCore(startPlaying = false)
        core.fake.dispatch(app.hocket.core.Commands.setSetting(SettingKeys.DEVELOPER_MODE, "true"))
        assertNull(DeveloperProfiles.registry.value.developerMode)
        compose.setThemedContent(core) { AppRoot(core.client) }
        core.start()
        compose.waitUntil(5_000) { DeveloperProfiles.registry.value.developerMode == true }
        assertEquals("true", core.client.settings.value[SettingKeys.DEVELOPER_MODE]?.value)
    }
}
