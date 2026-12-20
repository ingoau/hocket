package app.hocket.ui.screens.settings

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.api.AccountInfo
import app.hocket.core.api.AccountKind
import app.hocket.core.api.Query
import app.hocket.core.api.QueryResult
import app.hocket.core.api.RefreshOptions
import app.hocket.core.api.StorageSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.formatBytes

@Composable
internal fun RefreshServerRow() {
    val account by LocalCoreClient.current.account.collectAsStateWithLifecycle()
    var show by rememberSaveable(account?.id) { mutableStateOf(false) }
    SettingRow(
        stringResource(R.string.settings_refresh_server),
        stringResource(R.string.settings_refresh_server_body),
        onClick = if (account != null) ({ show = true }) else null,
        tag = "server.refresh",
    )
    if (show) account?.let { RefreshServerDialog(it) { show = false } }
}

@Composable
private fun RefreshServerDialog(account: AccountInfo, dismiss: () -> Unit) {
    val client = LocalCoreClient.current
    val storage by produceState<StorageSummary?>(null, client) {
        value = (client.query(Query.Storage) as? QueryResult.Storage)?.data
    }
    val features = account.features
    val artistDetails = account.kind == AccountKind.Navidrome
    var library by rememberSaveable { mutableStateOf(features.librarySync) }
    var artwork by rememberSaveable { mutableStateOf(features.coverArt) }
    var lyrics by rememberSaveable { mutableStateOf(features.lyrics) }
    var artist by rememberSaveable { mutableStateOf(artistDetails) }
    var audio by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(stringResource(R.string.settings_refresh_server)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(stringResource(R.string.refresh_hint), style = MaterialTheme.typography.bodySmall)
                if (features.librarySync) RefreshOption(R.string.refresh_library, library) { library = it }
                if (features.coverArt) RefreshOption(R.string.refresh_artwork, artwork, storage?.imagesBytes) { artwork = it }
                if (features.lyrics) RefreshOption(R.string.refresh_lyrics, lyrics, storage?.lyricsBytes) { lyrics = it }
                if (artistDetails) RefreshOption(R.string.refresh_artist, artist, storage?.metadataBytes) { artist = it }
                RefreshOption(R.string.refresh_audio, audio, storage?.downloadsBytes) { audio = it }
                if (audio) Text(stringResource(R.string.refresh_audio_hint), style = MaterialTheme.typography.bodySmall)
            }
        },
        dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.action_cancel)) } },
        confirmButton = {
            TextButton(
                enabled = library || artwork || lyrics || artist || audio,
                modifier = Modifier.testTag("refresh.submit"),
                onClick = {
                    client.dispatch(Commands.refreshFromServer(RefreshOptions(library, artwork, lyrics, artist, audio)))
                    dismiss()
                },
            ) { Text(stringResource(R.string.refresh_action)) }
        },
    )
}

@Composable
private fun RefreshOption(@StringRes label: Int, selected: Boolean, bytes: Double? = null, change: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(selected, role = Role.Checkbox, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(checked = selected, onCheckedChange = null)
        Text(stringResource(label), Modifier.weight(1f).padding(horizontal = 12.dp))
        if (bytes != null && bytes > 0) Text(formatBytes(bytes), style = MaterialTheme.typography.bodySmall)
    }
}
