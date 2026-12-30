package app.hocket.ui.screens.settings

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.SettingKeys
import app.hocket.core.api.DiagnosticsSourceState
import app.hocket.core.api.DiagnosticsSourceStatus
import app.hocket.core.api.Query
import app.hocket.core.api.QueryDiagnosticsSourceInner
import app.hocket.core.api.QueryResult
import app.hocket.diagnostics.DiagnosticsBundle
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.formatBytes
import io.github.ingoau.errata.Errata
import java.io.File
import java.time.Instant
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun ErrataSettings(screen: String) {
    val context = LocalContext.current
    var enabled by remember { mutableStateOf(Errata.isEnabled(context)) }
    var connected by remember { mutableStateOf(Errata.isConnected(context)) }
    var picking by rememberSaveable { mutableStateOf(false) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { connected = Errata.isConnected(context) }
    Column(Modifier.fillMaxWidth()) {
        ListItem(
            headlineContent = { Text(stringResource(R.string.errata)) },
            supportingContent = if (enabled) {{ Text(stringResource(if (connected) R.string.errata_connected else R.string.errata_pair)) }} else null,
            trailingContent = {
                Switch(enabled, onCheckedChange = {
                    Errata.setEnabled(context, it)
                    enabled = it
                }, modifier = Modifier.testTag("errata.enable"))
            },
        )
        if (enabled) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = { picking = true }, modifier = Modifier.testTag("errata.open")) {
                    Text(stringResource(R.string.errata_note))
                }
                if (connected) TextButton(onClick = { Errata.disconnect(context); connected = false }) {
                    Text(stringResource(R.string.errata_disconnect))
                }
            }
        }
    }
    if (enabled && picking) ErrataPicker(screen, onDismiss = { picking = false })
}

internal data class NoteSource(val name: String, val id: String? = null)

internal fun writeNoteFile(dir: File, name: String, at: Long, text: String): File {
    val stem = name.lowercase().replace(Regex("[^a-z0-9]+"), "-").take(60).trim('-').ifEmpty { "device" }
    var file = File(dir, "$stem.log")
    var suffix = 2
    while (file.exists()) file = File(dir, "$stem-${suffix++}.log")
    file.bufferedWriter().use {
        it.write("Source: $name\nIncident: ${Instant.ofEpochMilli(at)}\n\n")
        it.write(text)
    }
    return file
}

@Composable
internal fun ErrataPicker(
    screen: String,
    onDismiss: () -> Unit,
    openNote: (android.app.Activity, List<File>, String) -> Unit = { activity, files, route ->
        Errata.open(activity, attachments = files, screen = route)
    },
) {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    val activity = LocalActivity.current ?: return
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val devMode = setting(SettingKeys.DEVELOPER_MODE).bool == true
    val status by client.roomDiagnostics.collectAsStateWithLifecycle()
    val room = status.takeIf { devMode }
    val at = rememberSaveable { System.currentTimeMillis() }
    val selected = remember(client, devMode) { mutableStateListOf<String>() }
    var includeLocal by rememberSaveable { mutableStateOf(true) }
    var local by remember(client) { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }

    LaunchedEffect(client) {
        try {
            local = withContext(Dispatchers.IO) { DiagnosticsBundle.collect(context, client).ownText }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            failed = true
        }
    }
    LaunchedEffect(client, devMode) { if (devMode) client.collectRoomDiagnostics() }
    val sources = listOfNotNull(room?.coordinator) + room?.devices.orEmpty()
    val checked = sources.filter { it.id in selected }
    val ready = buildList {
        if (includeLocal && local != null) add(NoteSource("Android"))
        checked.filter { it.state == DiagnosticsSourceState.Received }.forEach { add(NoteSource(it.name, it.id)) }
    }
    val pending = buildList {
        if (includeLocal && local == null) add(stringResource(R.string.errata_local))
        checked.filter { it.state == DiagnosticsSourceState.Waiting || it.state == DiagnosticsSourceState.Receiving }.forEach { add(it.name) }
    }

    fun proceed(selection: List<NoteSource>) {
        busy = true
        failed = false
        scope.launch {
            val dir = File(context.cacheDir, "errata/${UUID.randomUUID()}")
            try {
                val files = withContext(Dispatchers.IO) {
                    if (selection.isNotEmpty()) check(dir.mkdirs())
                    selection.map { source ->
                        val text = if (source.id == null) checkNotNull(local) else {
                            val query = Query.DiagnosticsSource(QueryDiagnosticsSourceInner(checkNotNull(room).requestId, source.id))
                            checkNotNull((client.query(query) as? QueryResult.Text)?.data?.takeIf { it.isNotEmpty() })
                        }
                        writeNoteFile(dir, source.name, at, text)
                    }
                }
                // Errata copies on a background thread before showing its Activity.
                // The originals can go when Hocket resumes after the composer.
                if (files.isNotEmpty()) {
                    var paused = false
                    lifecycle.addObserver(object : LifecycleEventObserver {
                        override fun onStateChanged(source: androidx.lifecycle.LifecycleOwner, event: Lifecycle.Event) {
                            if (event == Lifecycle.Event.ON_PAUSE) paused = true
                            if (paused && event == Lifecycle.Event.ON_RESUME) {
                                source.lifecycle.removeObserver(this)
                                dir.deleteRecursively()
                            }
                        }
                    })
                }
                openNote(activity, files, screen)
                onDismiss()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                dir.deleteRecursively()
                busy = false
                failed = true
            }
        }
    }

    AlertDialog(
        modifier = Modifier.testTag("errata.picker"),
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text(stringResource(R.string.errata_include)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(stringResource(R.string.errata_hint))
                if (room?.done == true && room.roomAnswered && room.startedAt < at) {
                    val time = android.text.format.DateFormat.getTimeFormat(context).format(java.util.Date(room.startedAt.toLong()))
                    Text(stringResource(R.string.errata_cached, time))
                }
                NoteRow(stringResource(R.string.errata_local), stringResource(if (local == null) R.string.developer_loading else R.string.errata_ready), includeLocal, !busy) { includeLocal = it }
                if (devMode && (room == null || (!room.roomAnswered && !room.done))) Text(stringResource(R.string.developer_others_asking))
                sources.forEach { source ->
                    val available = source.state in listOf(DiagnosticsSourceState.Waiting, DiagnosticsSourceState.Receiving, DiagnosticsSourceState.Received)
                    NoteRow(source.name, progress(source, room?.coordinator == source, room?.coordinatorLog == true), available && source.id in selected, available && !busy) {
                        if (it) selected.add(source.id) else selected.remove(source.id)
                    }
                }
                if (pending.isNotEmpty()) Text(stringResource(R.string.errata_pending, pending.joinToString()))
                if (failed) Text(stringResource(R.string.errata_failed), color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            Button(modifier = Modifier.testTag("errata.continue"), enabled = !busy && ready.isNotEmpty(), onClick = { proceed(ready) }) {
                Text(stringResource(R.string.errata_continue, ready.size))
            }
        },
        dismissButton = {
            TextButton(modifier = Modifier.testTag("errata.skip"), enabled = !busy, onClick = { proceed(emptyList()) }) { Text(stringResource(R.string.errata_skip)) }
        },
    )
}

@Composable
private fun NoteRow(name: String, detail: String, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    ListItem(
        headlineContent = { Text(name) },
        supportingContent = { Text(detail) },
        leadingContent = { Checkbox(checked, onCheckedChange = null, enabled = enabled) },
        modifier = Modifier.toggleable(value = checked, enabled = enabled, role = Role.Checkbox, onValueChange = change),
        colors = ListItemDefaults.colors(containerColor = androidx.compose.ui.graphics.Color.Transparent),
    )
}

@Composable
private fun progress(s: DiagnosticsSourceStatus, coordinator: Boolean, full: Boolean) = when (s.state) {
    DiagnosticsSourceState.Waiting -> stringResource(R.string.developer_state_waiting)
    DiagnosticsSourceState.Receiving -> stringResource(R.string.developer_state_receiving, s.partsReceived.toInt(), s.parts.toInt())
    DiagnosticsSourceState.Received -> if (coordinator) stringResource(if (full) R.string.errata_rooms else R.string.developer_coordinator_version)
        else stringResource(R.string.developer_state_received, formatBytes(s.bytes.toDouble()))
    DiagnosticsSourceState.Declined -> stringResource(R.string.developer_state_declined)
    DiagnosticsSourceState.Incomplete -> stringResource(R.string.developer_state_incomplete, s.partsReceived.toInt(), s.parts.toInt())
    DiagnosticsSourceState.NoAnswer -> stringResource(R.string.developer_state_no_answer)
}
