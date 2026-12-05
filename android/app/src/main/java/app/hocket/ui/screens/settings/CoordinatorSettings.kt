package app.hocket.ui.screens.settings

import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.AppLinks
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.api.Command
import app.hocket.core.api.CommandSetCoordinatorJoinInner
import app.hocket.core.api.ConnectionState
import app.hocket.core.api.ConnectionTier
import app.hocket.core.client.CoreClient
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.LocalAppSnackbar
import app.hocket.ui.components.SnackbarRedirect
import app.hocket.ui.icons.HocketIcons
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Settings → Connect's Coordinator section: its address (typed and saved by hand; a different one
 * forgets the join key), how this device is connected to it with Disconnect / Reconnect, whether
 * this device holds a join key for it (and Forget), and Scan / Paste join link (a field under
 * the buttons), which take the
 * `hocket://coordinator?…` link `hocket-coordinator pair` prints ([JoinLink]).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ColumnScope.CoordinatorSettings() {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    val snackbar = LocalAppSnackbar.current
    val connection by client.connection.collectAsStateWithLifecycle()
    val saved = connection.coordinatorUrl
    val hasKey = saved != null && connection.joinKey == true
    // What is typed, taken afresh whenever the saved address changes (a join link sets it too).
    var url by rememberSaveable(saved) { mutableStateOf(saved.orEmpty()) }
    // Why the last scanned or pasted link wasn't used (a string resource), or 0.
    var problem by rememberSaveable { mutableIntStateOf(0) }
    var pasting by rememberSaveable { mutableStateOf(false) }
    val setText = stringResource(R.string.coordinator_join_set)
    val scope = rememberCoroutineScope()
    fun use(link: JoinLink) {
        problem = 0
        applyJoinLink(client, link)
        // Only once the core took it: it refuses an address it can't use (with its own toast).
        scope.launch { if (awaitJoinApplied(client, link)) snackbar?.showOnce(setText) }
    }
    fun save() {
        val typed = url.trim()
        if (typed == saved.orEmpty()) return
        if (typed.isEmpty()) {
            // Nothing left to connect to.
            client.dispatch(Commands.setCoordinatorUrl(null))
            client.dispatch(Command.DisconnectCoordinator)
        } else client.dispatch(Commands.setCoordinatorUrl(typed))
    }

    // The search's "coordinator" entry lands here.
    SettingsGroup(stringResource(R.string.coordinator_section), tag = "connect.coordinator") {
        item("url") {
            val changed = url.trim() != saved.orEmpty()
            OutlinedTextField(
                value = url, onValueChange = { url = it },
                label = { Text(stringResource(R.string.coordinator_url)) }, placeholder = { Text(stringResource(R.string.coordinator_url_hint)) }, singleLine = true,
                supportingText = if (changed && hasKey) ({ Text(stringResource(R.string.coordinator_url_forgets_key)) }) else null,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { save() }),
                trailingIcon = { TextButton(onClick = ::save, enabled = changed, modifier = Modifier.testTag("coordinator.save")) { Text(stringResource(R.string.coordinator_url_save)) } },
                modifier = Modifier.fillMaxWidth().padding(16.dp).testTag("coordinator.url"),
            )
        }
        if (saved != null) {
            item("status") { CoordinatorStatus(connection) }
        }
        item("joinKey") {
            Column {
                SettingRow(
                    stringResource(if (hasKey) R.string.coordinator_join_key_set else R.string.coordinator_join_key_none),
                    stringResource(if (hasKey) R.string.coordinator_join_key_set_body else R.string.coordinator_join_key_none_body),
                    tag = "coordinator.joinKey",
                    trailing = if (hasKey && saved != null) ({
                        TextButton(onClick = { client.dispatch(Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner(saved, null))) }, modifier = Modifier.testTag("coordinator.forgetKey")) {
                            Text(stringResource(R.string.coordinator_join_key_forget))
                        }
                    }) else null,
                )
                FlowRow(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (app.hocket.SetupScanner.available) {
                        Button(onClick = {
                            app.hocket.SetupScanner.scan(context,
                                onResult = { text -> JoinLink.parse(text)?.let(::use) ?: run { problem = R.string.coordinator_join_invalid } },
                                onError = { problem = R.string.coordinator_scan_failed })
                        }, shapes = ButtonDefaults.shapes(), modifier = Modifier.testTag("coordinator.scan")) {
                            Icon(HocketIcons.Filled.QrCodeScanner, null, Modifier.size(ButtonDefaults.IconSize))
                            Text(stringResource(R.string.coordinator_join_scan), Modifier.padding(start = ButtonDefaults.IconSpacing))
                        }
                    }
                    OutlinedButton(onClick = { problem = 0; pasting = !pasting }, shapes = ButtonDefaults.shapes(), modifier = Modifier.testTag("coordinator.paste")) {
                        Text(stringResource(R.string.coordinator_join_paste))
                    }
                }
                if (problem != 0) {
                    Text(stringResource(problem), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 12.dp).testTag("coordinator.joinError"))
                }
                if (pasting) PasteJoinLinkField(onUse = { pasting = false; use(it) })
            }
        }
    }
}

/**
 * Paste join link's field, under the buttons: filled in from the clipboard when that holds a join
 * link; Use takes it once it reads as one, else says why not.
 */
@Composable
private fun PasteJoinLinkField(onUse: (JoinLink) -> Unit) {
    val context = LocalContext.current
    var text by rememberSaveable { mutableStateOf("") }
    var invalid by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (text.isEmpty()) clipboardText(context)?.takeIf { JoinLink.parse(it) != null }?.let { text = it.trim() }
    }
    fun submit() { JoinLink.parse(text)?.let(onUse) ?: run { invalid = true } }
    OutlinedTextField(
        value = text, onValueChange = { text = it; invalid = false },
        label = { Text(stringResource(R.string.coordinator_join_link)) }, placeholder = { Text(stringResource(R.string.coordinator_join_link_hint)) }, singleLine = true,
        isError = invalid, supportingText = if (invalid) ({ Text(stringResource(R.string.coordinator_join_invalid)) }) else null,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { submit() }),
        trailingIcon = { TextButton(onClick = ::submit, enabled = text.isNotBlank(), modifier = Modifier.testTag("coordinator.pasteUse")) { Text(stringResource(R.string.coordinator_join_use)) } },
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp).testTag("coordinator.pasteField"),
    )
}

private fun clipboardText(context: Context): String? = runCatching {
    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
}.getOrNull()

/**
 * How this device is connected to the coordinator (tier, peers, error or round trip), with
 * Disconnect or Reconnect.
 */
@Composable
private fun CoordinatorStatus(connection: ConnectionState) {
    val client = LocalCoreClient.current
    val status = when (connection.tier) {
        ConnectionTier.Local -> stringResource(R.string.connection_local)
        ConnectionTier.Lan -> pluralStringResource(R.plurals.connection_lan, connection.peerCount.toInt(), connection.peerCount.toInt())
        ConnectionTier.Coordinator -> pluralStringResource(R.plurals.connection_coordinator, connection.peerCount.toInt(), connection.peerCount.toInt())
    }
    val connected = connection.connected && connection.tier == ConnectionTier.Coordinator
    Box(Modifier.testTag("coordinator.status")) {
        SettingRow(status, connection.error ?: connection.roundTripMs?.let { "${it.toInt()} ms" }, trailing = {
            if (connected) TextButton(onClick = { client.dispatch(Command.DisconnectCoordinator) }, modifier = Modifier.testTag("coordinator.disconnect")) { Text(stringResource(R.string.coordinator_disconnect)) }
            else TextButton(onClick = { client.dispatch(Command.ConnectCoordinator) }, modifier = Modifier.testTag("coordinator.reconnect")) { Text(stringResource(R.string.coordinator_reconnect)) }
        })
    }
}

/** Uses [link]'s coordinator and join key. */
fun applyJoinLink(client: CoreClient, link: JoinLink) { client.dispatch(link.command()) }

/**
 * Whether the core took [link] after [applyJoinLink]: its connection state names the link's address
 * and holds a join key within [timeoutMs]. False when the core refused it (an address it can't use,
 * such as `ws://` to a public host, or to a private one without `connect.allowInsecureCoordinator`).
 */
suspend fun awaitJoinApplied(client: CoreClient, link: JoinLink, timeoutMs: Long = 5_000): Boolean =
    withTimeoutOrNull(timeoutMs) { client.connection.first { it.coordinatorUrl == link.url.trim() && it.joinKey == true } } != null

/**
 * A join link opened from outside the app (the system camera, a shared link; [AppLinks.coordinator]):
 * never switches coordinator without asking. "Use this coordinator?" names its address; Use applies
 * it, then "Coordinator set" in [host] (or the sheet's that redirects snackbars) once the core has
 * taken it ([awaitJoinApplied]). Cancel drops it.
 */
@Composable
fun CoordinatorLinkCollector(host: SnackbarHostState) {
    val client = LocalCoreClient.current
    val setText = stringResource(R.string.coordinator_join_set)
    val pending by AppLinks.coordinator.collectAsStateWithLifecycle()
    // Set once the user answers, so the snackbar shows after the dialog closes.
    var applied by remember { mutableStateOf<JoinLink?>(null) }
    LaunchedEffect(applied) {
        val link = applied ?: return@LaunchedEffect
        // Only once the core took it: a refused link leaves the core's toast saying why.
        if (awaitJoinApplied(client, link)) (SnackbarRedirect.host ?: host).showSnackbar(setText)
        applied = null
    }
    val link = pending ?: return
    AlertDialog(
        onDismissRequest = { AppLinks.consumeCoordinator(link) },
        title = { Text(stringResource(R.string.coordinator_join_confirm_title)) },
        text = { Text(stringResource(R.string.coordinator_join_confirm_body, link.url)) },
        confirmButton = {
            TextButton(onClick = {
                AppLinks.consumeCoordinator(link)
                applyJoinLink(client, link)
                applied = link
            }, modifier = Modifier.testTag("coordinator.joinConfirm")) { Text(stringResource(R.string.coordinator_join_confirm)) }
        },
        dismissButton = {
            TextButton(onClick = { AppLinks.consumeCoordinator(link) }, modifier = Modifier.testTag("coordinator.joinCancel")) { Text(stringResource(android.R.string.cancel)) }
        },
        modifier = Modifier.testTag("coordinator.joinDialog"),
    )
}
