package app.hocket.share

import app.hocket.ui.components.trayPlacement
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonGroupDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.ShareLink
import app.hocket.core.api.ShareService
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons

/** How many of [links] were made. */
fun List<ShareLink>.made(): Int = count { !it.url.isNullOrBlank() }

/**
 * Several shared links: on their own lines or on one line (a connected pair), named or bare (a
 * switch), the text that makes, then Share. The choices are the synced share settings, so the
 * next share starts from them on any device. Tags: `[tag].newLines`, `[tag].oneLine`,
 * `[tag].labels`, `[tag].preview`, `[tag].failed`, `[tag].send`.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ShareLinksBody(links: List<ShareLink>, tag: String, onSend: (String) -> Unit) {
    val client = LocalCoreClient.current
    val settings by client.settings.collectAsStateWithLifecycle()
    val format = ShareFormat.of(settings[SettingKeys.SHARE_SEPARATOR]?.value, settings[SettingKeys.SHARE_LABELS]?.value)
    val text = formatShareLinks(links, format)
    val failed = links.size - links.made()
    // Once: a second tap while the sheet hides would open the share sheet again.
    var sent by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(ButtonGroupDefaults.ConnectedSpaceBetween)) {
            listOf(Triple(false, R.string.share_new_lines, "newLines"), Triple(true, R.string.share_one_line, "oneLine")).forEachIndexed { i, (oneLine, label, id) ->
                ToggleButton(
                    checked = format.oneLine == oneLine,
                    onCheckedChange = { client.dispatch(Commands.setSetting(SettingKeys.SHARE_SEPARATOR, format.copy(oneLine = oneLine).separatorJson())) },
                    shapes = if (i == 0) ButtonGroupDefaults.connectedLeadingButtonShapes() else ButtonGroupDefaults.connectedTrailingButtonShapes(),
                    colors = ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.secondaryContainer, contentColor = MaterialTheme.colorScheme.onSecondaryContainer),
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp).semantics { role = Role.RadioButton }.testTag("$tag.$id"),
                ) { Text(stringResource(label)) }
            }
        }
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(16.dp)) {
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
                    .toggleable(value = format.labels, role = Role.Switch) { on -> client.dispatch(Commands.setSetting(SettingKeys.SHARE_LABELS, on.toString())) }
                    .padding(horizontal = 16.dp, vertical = 12.dp).testTag("$tag.labels"),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.share_labels), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurface)
                    Text(stringResource(R.string.share_labels_hint), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Spacer(Modifier.width(16.dp))
                Switch(checked = format.labels, onCheckedChange = null)
            }
        }
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHighest, shape = RoundedCornerShape(16.dp)) {
            Text(
                text,
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.fillMaxWidth().heightIn(max = 220.dp).verticalScroll(rememberScrollState()).padding(14.dp).testTag("$tag.preview"),
            )
        }
        if (failed > 0) {
            Text(pluralStringResource(R.plurals.share_failed, failed, failed), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error, modifier = Modifier.testTag("$tag.failed"))
        }
        Button(onClick = { if (!sent) { sent = true; onSend(text) } }, modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).testTag("$tag.send")) {
            Icon(HocketIcons.Filled.Share, null, Modifier.size(20.dp))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.action_share))
        }
    }
}

/**
 * Share for what has no item menu of its own (several albums, artists or playlists): gets one
 * Navidrome or Squigly link per item, then the share sheet for one, or [ShareLinksBody] for
 * several. Tag: `shareLinks`.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ShareLinksSheet(target: ActionTarget, service: ShareService, onDismiss: () -> Unit) {
    val client = LocalCoreClient.current
    val context = LocalContext.current
    var links by remember { mutableStateOf<List<ShareLink>?>(null) }
    LaunchedEffect(target, service) {
        val got = ShareActions.links(client, target, service)
        if (got.size > 1 && got.made() > 0) links = got else { ShareActions.sendLinks(context, got, ShareFormat()); onDismiss() }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), modifier = Modifier.trayPlacement().testTag("shareLinks")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            val got = links
            if (got == null) {
                Column(Modifier.fillMaxWidth().padding(vertical = 24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    LoadingIndicator(Modifier.size(56.dp))
                    Text(stringResource(R.string.share_busy_links), style = MaterialTheme.typography.titleMedium)
                }
            } else {
                Text(
                    pluralStringResource(R.plurals.share_title, got.made(), got.made()),
                    style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(horizontal = 24.dp).semantics { heading() },
                )
                ShareLinksBody(got, "shareLinks") { text -> ShareActions.sendText(context, text); onDismiss() }
            }
        }
    }
}
