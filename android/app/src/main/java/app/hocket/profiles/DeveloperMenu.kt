package app.hocket.profiles

import app.hocket.ui.components.trayPlacement
import androidx.compose.foundation.background
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.material3.Surface
import androidx.compose.ui.input.pointer.pointerInput
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.SettingKeys
import app.hocket.core.Commands
import app.hocket.core.client.CoreClient
import app.hocket.diagnostics.DeveloperTriggerEffect
import app.hocket.diagnostics.DiagnosticsBundle
import app.hocket.ui.components.ConfirmDialog
import app.hocket.ui.icons.HocketIcons
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/**
 * The developer menu (a sheet over whatever shows, setup, loading and the fatal screen included):
 * profiles, log export, diagnostics and a restart. Opened by a shake or Ctrl+Shift+D while developer
 * mode is on, or from Settings › Advanced.
 */
object DeveloperMenu {
    val open = MutableStateFlow(false)

    /** Set by the main shell while it can show the diagnostics page; null on setup and loading. */
    val openErrata = MutableStateFlow<(() -> Unit)?>(null)
    val openDiagnostics = MutableStateFlow<(() -> Unit)?>(null)

    /** The last action's failure, shown under the profiles until the next action. */
    val error = MutableStateFlow<String?>(null)

    /**
     * Actions run here, not in a composition's scope: the sheet leaves the screen as a restart
     * begins, and that must not cancel the restart.
     */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    fun show() {
        open.value = true
    }

    fun launch(failed: String, block: suspend () -> Unit) {
        error.value = null
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error.value = failed.replace("%s", e.message ?: e.javaClass.simpleName)
            }
        }
    }
}

/**
 * Hosts the developer menu above the whole app: the shake and keyboard triggers (while developer
 * mode is on), the sheet, and the blocking screen while a profile is copied or the app restarts.
 * [client] is null before the core is up (and the log export with it).
 */
@Composable
fun DeveloperMenuHost(client: CoreClient?) {
    val registry by DeveloperProfiles.registry.collectAsStateWithLifecycle()
    val open by DeveloperMenu.open.collectAsStateWithLifecycle()
    val busy by DeveloperProfiles.busy.collectAsStateWithLifecycle()
    DeveloperTriggerEffect(registry.developerMode == true) { DeveloperMenu.show() }
    // Here rather than in the sheet: a dialog takes the sheet's place (one window over the app at a
    // time), and the menu comes back when it is cancelled.
    var dialog by remember { mutableStateOf<MenuDialog?>(null) }
    if (open && busy == null && dialog == null) DeveloperMenuSheet(registry, client, onDialog = { dialog = it }, onDismiss = { DeveloperMenu.open.value = false })
    if (busy == null) dialog?.let { MenuDialogs(it, registry, onDismiss = { dialog = null }) }
    busy?.let { BusyScreen(it) }
}

@Composable
private fun BusyScreen(reason: DeveloperProfiles.Busy) {
    // Nothing behind it may be touched, and Back must not leave the screen under a restart.
    BackHandler {}
    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.scrim.copy(alpha = 0.6f)).pointerInput(Unit) {}.testTag("devMenu.busy"),
        contentAlignment = Alignment.Center,
    ) {
        Surface(shape = MaterialTheme.shapes.large, color = MaterialTheme.colorScheme.surfaceContainerHigh) {
            Column(Modifier.padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp)) {
                CircularProgressIndicator()
                Text(
                    stringResource(if (reason == DeveloperProfiles.Busy.Copying) R.string.dev_menu_copying else R.string.dev_menu_restarting),
                    style = MaterialTheme.typography.bodyLarge,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}

/** What a dialog over the sheet is asking about. */
private sealed interface MenuDialog {
    data object Create : MenuDialog
    data class Switch(val profile: Profile) : MenuDialog
    data class Rename(val profile: Profile) : MenuDialog
    data class Duplicate(val profile: Profile) : MenuDialog
    data class Reset(val profile: Profile) : MenuDialog
    data class Delete(val profile: Profile) : MenuDialog
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DeveloperMenuSheet(registry: ProfileRegistry, client: CoreClient?, onDialog: (MenuDialog) -> Unit, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val errata by DeveloperMenu.openErrata.collectAsStateWithLifecycle()
    val diagnostics by DeveloperMenu.openDiagnostics.collectAsStateWithLifecycle()
    val error by DeveloperMenu.error.collectAsStateWithLifecycle()
    var exporting by remember { mutableStateOf(false) }
    val shareTitle = stringResource(R.string.developer_share_title)
    val failedText = stringResource(R.string.dev_menu_failed, "%s")
    var expanded by remember { mutableStateOf<String?>(null) }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), modifier = Modifier.trayPlacement().testTag("devMenu")) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 16.dp)) {
            Text(
                stringResource(R.string.dev_menu_title),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp).semantics { heading() },
            )
            SectionLabel(stringResource(R.string.dev_menu_profiles))
            registry.profiles.forEach { profile ->
                ProfileRow(
                    profile = profile,
                    running = profile.id == registry.live,
                    expanded = expanded == profile.id,
                    onExpand = { expanded = if (expanded == profile.id) null else profile.id },
                    onSwitch = { onDialog(MenuDialog.Switch(profile)) },
                    onRename = { onDialog(MenuDialog.Rename(profile)) },
                    onDuplicate = { onDialog(MenuDialog.Duplicate(profile)) },
                    onReset = { onDialog(MenuDialog.Reset(profile)) },
                    onDelete = { onDialog(MenuDialog.Delete(profile)) }.takeIf { profile.id != ProfileStore.DEFAULT_ID && profile.id != registry.live },
                )
            }
            MenuRow(HocketIcons.Filled.Add, stringResource(R.string.dev_menu_new_profile), stringResource(R.string.dev_menu_new_profile_body), "devMenu.newProfile") { onDialog(MenuDialog.Create) }
            error?.let {
                Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp).testTag("devMenu.error"))
            }
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            if (client != null) {
                MenuRow(HocketIcons.Filled.Share, stringResource(R.string.dev_menu_export_logs), null, "devMenu.export", enabled = !exporting) {
                    exporting = true
                    DeveloperMenu.launch(failedText) {
                        try {
                            DiagnosticsBundle.share(context, DiagnosticsBundle.collect(context, client), shareTitle)
                        } finally {
                            exporting = false
                        }
                    }
                }
            }
            if (io.github.ingoau.errata.Errata.isEnabled(context)) errata?.let { open ->
                MenuRow(HocketIcons.Filled.BugReport, stringResource(R.string.errata_note), null, "devMenu.errata") {
                    onDismiss()
                    open()
                }
            }
            diagnostics?.let { openDiagnostics ->
                MenuRow(HocketIcons.Filled.BugReport, stringResource(R.string.dev_menu_diagnostics), null, "devMenu.diagnostics") {
                    onDismiss()
                    openDiagnostics()
                }
            }
            MenuRow(HocketIcons.Filled.RestartAlt, stringResource(R.string.dev_menu_restart), null, "devMenu.restart") {
                DeveloperMenu.launch(failedText) { DeveloperProfiles.restart(context) }
            }
        }
    }
}

/** The sheet's dialogs: confirmations and names for the profile actions. */
@Composable
private fun MenuDialogs(d: MenuDialog, registry: ProfileRegistry, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val failedText = stringResource(R.string.dev_menu_failed, "%s")
    fun act(block: suspend () -> Unit) = DeveloperMenu.launch(failedText, block)
    when (d) {
        MenuDialog.Create -> NameDialog(
            title = stringResource(R.string.dev_menu_new_profile),
            body = stringResource(R.string.dev_profile_create_body),
            initial = "",
            confirm = stringResource(R.string.dev_profile_create),
            onConfirm = { name -> onDismiss(); act { DeveloperProfiles.createAndSwitch(context, name) } },
            onDismiss = onDismiss,
        )
        is MenuDialog.Switch -> ConfirmDialog(
            stringResource(R.string.dev_profile_switch_confirm, d.profile.name),
            stringResource(R.string.dev_profile_switch),
            onConfirm = { act { DeveloperProfiles.switchTo(context, d.profile.id) } },
            onDismiss = onDismiss,
            destructive = false,
        )
        is MenuDialog.Rename -> NameDialog(
            title = stringResource(R.string.dev_profile_rename),
            body = null,
            initial = d.profile.name,
            confirm = stringResource(R.string.dev_profile_rename),
            onConfirm = { name -> onDismiss(); act { DeveloperProfiles.rename(d.profile.id, name) } },
            onDismiss = onDismiss,
        )
        is MenuDialog.Duplicate -> NameDialog(
            title = stringResource(R.string.dev_profile_duplicate_title, d.profile.name),
            body = stringResource(R.string.dev_profile_duplicate_body),
            initial = stringResource(R.string.dev_profile_copy_name, d.profile.name),
            confirm = stringResource(R.string.dev_profile_duplicate_action),
            onConfirm = { name -> onDismiss(); act { DeveloperProfiles.duplicateAndSwitch(context, d.profile.id, name) } },
            onDismiss = onDismiss,
        )
        is MenuDialog.Reset -> ConfirmDialog(
            stringResource(if (d.profile.id == registry.live) R.string.dev_profile_reset_running_confirm else R.string.dev_profile_reset_confirm, d.profile.name),
            stringResource(R.string.dev_profile_reset),
            onConfirm = { act { DeveloperProfiles.reset(context, d.profile.id) } },
            onDismiss = onDismiss,
        )
        is MenuDialog.Delete -> ConfirmDialog(
            stringResource(R.string.dev_profile_delete_confirm, d.profile.name),
            stringResource(R.string.dev_profile_delete),
            onConfirm = { act { DeveloperProfiles.delete(d.profile.id) } },
            onDismiss = onDismiss,
        )
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 12.dp, bottom = 4.dp).semantics { heading() },
    )
}

@Composable
private fun MenuRow(icon: ImageVector, title: String, body: String?, tag: String, enabled: Boolean = true, onClick: () -> Unit) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = body?.let { text -> @Composable { Text(text) } },
        leadingContent = { Icon(icon, null) },
        colors = ListItemDefaults.colors(containerColor = androidx.compose.ui.graphics.Color.Transparent),
        modifier = Modifier.clickable(enabled = enabled, role = Role.Button, onClick = onClick).padding(horizontal = 8.dp).testTag(tag),
    )
}

@Composable
private fun ProfileRow(
    profile: Profile,
    running: Boolean,
    expanded: Boolean,
    onExpand: () -> Unit,
    onSwitch: () -> Unit,
    onRename: () -> Unit,
    onDuplicate: () -> Unit,
    onReset: () -> Unit,
    onDelete: (() -> Unit)?,
) {
    Column {
        ListItem(
            headlineContent = { Text(profile.name) },
            supportingContent = (@Composable { Text(stringResource(R.string.dev_profile_running)) }).takeIf { running },
            leadingContent = {
                if (running) Icon(HocketIcons.Filled.CheckCircle, null, tint = MaterialTheme.colorScheme.primary)
                else Icon(HocketIcons.Filled.Person, null)
            },
            trailingContent = {
                IconButton(onClick = onExpand, modifier = Modifier.testTag("devMenu.profile.${profile.id}.more")) {
                    Icon(
                        if (expanded) HocketIcons.Filled.KeyboardArrowDown else HocketIcons.Filled.MoreVert,
                        stringResource(R.string.dev_profile_actions, profile.name),
                    )
                }
            },
            colors = ListItemDefaults.colors(containerColor = if (running) MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.5f) else androidx.compose.ui.graphics.Color.Transparent),
            modifier = Modifier
                .clickable(enabled = !running, role = Role.Button, onClick = onSwitch)
                .padding(horizontal = 8.dp)
                .testTag("devMenu.profile.${profile.id}"),
        )
        // The profile's actions open inline under it (not a popup over the sheet).
        if (expanded) {
            FlowRow(
                Modifier.fillMaxWidth().padding(start = 72.dp, end = 16.dp, bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ActionChip(HocketIcons.Filled.Edit, stringResource(R.string.dev_profile_rename), "devMenu.rename", onRename)
                ActionChip(HocketIcons.Filled.ContentCopy, stringResource(R.string.dev_profile_duplicate), "devMenu.duplicate", onDuplicate)
                ActionChip(HocketIcons.Filled.SettingsBackupRestore, stringResource(R.string.dev_profile_reset), "devMenu.reset", onReset)
                if (onDelete != null) ActionChip(HocketIcons.Filled.Delete, stringResource(R.string.dev_profile_delete), "devMenu.delete", onDelete)
            }
        }
    }
}

@Composable
private fun ActionChip(icon: ImageVector, label: String, tag: String, onClick: () -> Unit) {
    AssistChip(
        onClick = onClick,
        label = { Text(label) },
        leadingIcon = { Icon(icon, null, Modifier.size(AssistChipDefaults.IconSize)) },
        modifier = Modifier.testTag(tag),
    )
}

@Composable
private fun NameDialog(title: String, body: String?, initial: String, confirm: String, onConfirm: (String) -> Unit, onDismiss: () -> Unit) {
    var name by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                body?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text(stringResource(R.string.dev_profile_name)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().testTag("devMenu.name"),
                )
            }
        },
        confirmButton = { TextButton(enabled = name.isNotBlank(), onClick = { onConfirm(name) }, modifier = Modifier.testTag("devMenu.confirm")) { Text(confirm) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/**
 * Keeps the core's developer mode (detailed logs, answering other devices' diagnostics requests) in
 * step with the global one, in whichever profile runs. The first time, before the global flag was
 * ever set, it takes the running profile's value instead.
 */
@Composable
fun DeveloperModeSync(client: CoreClient) {
    val registry by DeveloperProfiles.registry.collectAsStateWithLifecycle()
    val settings by client.settings.collectAsStateWithLifecycle()
    // Nothing to keep in step with in a process without profiles (tests on a bare Application).
    if (!DeveloperProfiles.installed) return
    val core = settings[SettingKeys.DEVELOPER_MODE]?.value?.trim() ?: return
    val global = registry.developerMode
    LaunchedEffect(core, global) {
        val coreOn = core == "true"
        try {
            when {
                global == null -> DeveloperProfiles.setDeveloperMode(coreOn)
                global != coreOn -> client.dispatch(Commands.setSetting(SettingKeys.DEVELOPER_MODE, global.toString()))
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // The registry could not be written (a full disk): the core keeps its own value.
            android.util.Log.e("DeveloperProfiles", "developer mode sync failed", e)
        }
    }
}

/**
 * The developer mode switch's state and setter, global across profiles. Turning it off in a profile
 * other than the default asks first, then restarts into the default (the other profiles are kept).
 */
class DeveloperModeSwitch(val on: Boolean, val set: (Boolean) -> Unit)

@Composable
fun rememberDeveloperModeSwitch(): DeveloperModeSwitch {
    val context = LocalContext.current
    val registry by DeveloperProfiles.registry.collectAsStateWithLifecycle()
    var confirmOff by remember { mutableStateOf(false) }
    val failedText = stringResource(R.string.dev_menu_failed, "%s")
    if (confirmOff) {
        ConfirmDialog(
            stringResource(R.string.developer_mode_off_confirm, registry.profile(ProfileStore.DEFAULT_ID)?.name ?: ProfileStore.DEFAULT_NAME),
            stringResource(R.string.developer_mode_off_action),
            onConfirm = {
                DeveloperMenu.launch(failedText) {
                    DeveloperProfiles.setDeveloperMode(false)
                    DeveloperProfiles.switchTo(context, ProfileStore.DEFAULT_ID)
                }
            },
            onDismiss = { confirmOff = false },
        )
    }
    return DeveloperModeSwitch(registry.developerMode == true) { on ->
        if (!on && registry.live != ProfileStore.DEFAULT_ID) confirmOff = true
        else DeveloperMenu.launch(failedText) { DeveloperProfiles.setDeveloperMode(on) }
    }
}

/**
 * A line above the app naming the profile that runs, when it is not the default, so a test profile
 * is never mistaken for the real one. Tapping it opens the developer menu. With [insets] it takes the
 * status bar inset (it is the topmost bar). Not a button: the developer menu is a shake (or
 * Ctrl+Shift+D, or Settings › Advanced) away.
 */
@Composable
fun ProfileBanner(name: String, insets: WindowInsets?) {
    Box(
        Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.tertiaryContainer)
            .then(if (insets != null) Modifier.windowInsetsPadding(insets) else Modifier)
            .testTag("devMenu.banner"),
    ) {
        Text(
            stringResource(R.string.dev_profile_banner, name),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onTertiaryContainer,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
        )
    }
}
