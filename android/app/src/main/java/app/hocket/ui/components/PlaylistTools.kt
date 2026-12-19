package app.hocket.ui.components

import android.content.Context
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.core.ActionIds
import app.hocket.core.Commands
import app.hocket.core.PlaylistFolders
import app.hocket.core.PlaylistNamer
import app.hocket.core.Queries
import app.hocket.core.api.ActionDescriptor
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.Playlist
import app.hocket.core.api.PlaylistSort
import app.hocket.core.api.QueryResult
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.rememberPlaylistNamer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/**
 * What a menu hands its host to ask about before (or instead of) running: the registry's
 * ui-handled playlist tools, and destructive actions with no undo, which confirm first. The menu
 * closes, then the host shows the dialog ([MenuDialogHost]), which outlives it.
 */
@Immutable
sealed interface MenuDialog {
    /** A new, empty playlist inside [folder] (the top level: empty). */
    data class NewPlaylist(val folder: List<String>) : MenuDialog
    data class EditPlaylist(val id: String) : MenuDialog
    data class PlaylistCover(val id: String) : MenuDialog
    data class MoveToFolder(val ids: List<String>) : MenuDialog
    data class SortPlaylist(val id: String) : MenuDialog
    data class DeletePlaylists(val ids: List<String>) : MenuDialog
    data class RenameFolder(val path: List<String>) : MenuDialog
    /** Any other destructive action without undo: "Delete saved queue? This can't be undone." */
    data class Confirm(val action: ActionDescriptor, val target: ActionTarget) : MenuDialog

    companion object {
        private val PLAYLIST_TOOLS = setOf(
            ActionIds.NEW_PLAYLIST, ActionIds.EDIT_PLAYLIST, ActionIds.CHANGE_PLAYLIST_COVER, ActionIds.MOVE_TO_FOLDER,
            ActionIds.SORT_PLAYLIST, ActionIds.DELETE_PLAYLIST,
        )

        /**
         * Destructive and not undoable: asks first. Remove download is left out: the songs download
         * again, and the menus' download row toggles it in place.
         */
        fun confirms(a: ActionDescriptor): Boolean = a.destructive && !a.undoable && a.id != ActionIds.UNPIN

        /** Whether a menu hands [a] to its host ([of]) rather than running it. */
        fun hosted(a: ActionDescriptor): Boolean = a.id in PLAYLIST_TOOLS || confirms(a)

        /** The dialog [a] opens for [target]; null when it has nothing to act on. */
        fun of(a: ActionDescriptor, target: ActionTarget): MenuDialog? {
            val ids = (target as? ActionTarget.Playlists)?.data?.ids.orEmpty()
            return when (a.id) {
                ActionIds.NEW_PLAYLIST -> NewPlaylist(emptyList())
                ActionIds.EDIT_PLAYLIST -> ids.singleOrNull()?.let { EditPlaylist(it) }
                ActionIds.CHANGE_PLAYLIST_COVER -> ids.singleOrNull()?.let { PlaylistCover(it) }
                ActionIds.SORT_PLAYLIST -> ids.singleOrNull()?.let { SortPlaylist(it) }
                ActionIds.MOVE_TO_FOLDER -> ids.takeIf { it.isNotEmpty() }?.let { MoveToFolder(it) }
                ActionIds.DELETE_PLAYLIST -> ids.takeIf { it.isNotEmpty() }?.let { DeletePlaylists(it) }
                else -> if (confirms(a)) Confirm(a, target) else null
            }
        }
    }
}

/**
 * Shows [dialog]; [onDone] once it is done with: `true` when it applied something (sent its
 * command), `false` when it was cancelled. Called once, whichever comes first.
 */
@Composable
fun MenuDialogHost(dialog: MenuDialog, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    val latest by rememberUpdatedState(onDone)
    val done = remember(dialog) {
        var called = false
        { applied: Boolean -> if (!called) { called = true; latest(applied) } }
    }
    val cancel = { done(false) }
    when (dialog) {
        is MenuDialog.NewPlaylist -> NewPlaylistDialog(onCreate = { name ->
            // Inside a folder, the new playlist goes in it.
            client.dispatch(Commands.createPlaylist(PlaylistFolders.nameIn(dialog.folder, name.trim()), emptyList()))
            done(true)
        }, onDismiss = cancel)
        is MenuDialog.EditPlaylist -> EditPlaylistDialog(dialog.id, done)
        is MenuDialog.PlaylistCover -> PlaylistCoverSheet(dialog.id, done)
        is MenuDialog.MoveToFolder -> MoveToFolderDialog(dialog.ids, done)
        is MenuDialog.SortPlaylist -> SortPlaylistDialog(dialog.id, done)
        is MenuDialog.DeletePlaylists -> DeletePlaylistsDialog(dialog.ids, done)
        is MenuDialog.RenameFolder -> RenameFolderDialog(dialog.path, done)
        is MenuDialog.Confirm -> ConfirmDialog(
            text = stringResource(R.string.menu_confirm_action, dialog.action.label),
            confirmLabel = dialog.action.label,
            // ConfirmDialog dismisses after confirming: done(true) has already been called by then.
            onConfirm = { client.dispatch(Commands.runAction(dialog.action.id, dialog.target)); done(true) },
            onDismiss = cancel,
        )
    }
}

/** One playlist, loaded once (null while it loads, or when it is gone). */
@Composable
private fun rememberPlaylist(id: String): Playlist? {
    val client = LocalCoreClient.current
    val playlist by produceState<Playlist?>(initialValue = null, id) {
        value = (client.query(Queries.playlist(id)) as? QueryResult.PlaylistDetail)?.data
    }
    return playlist
}

/** The account's playlists, loaded once (null while they load). */
@Composable
private fun rememberPlaylists(): List<Playlist>? {
    val client = LocalCoreClient.current
    val serverId = client.account.value?.id
    val playlists by produceState<List<Playlist>?>(initialValue = null, serverId) {
        value = serverId?.let { (client.query(Queries.playlists(it)) as? QueryResult.Playlists)?.data }.orEmpty()
    }
    return playlists
}

@Composable
private fun DialogLoading() {
    Box(Modifier.fillMaxWidth().height(120.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
}

/**
 * The raw name an edit saves: with playlist folders on, the folder it is in stays and [typed] is
 * only its own name (a slash in it is part of the name, written `\/`); an unchanged name keeps the
 * raw one as it was.
 */
internal fun editedPlaylistName(raw: String, typed: String, namer: PlaylistNamer): String {
    val name = typed.trim()
    if (!namer.folders) return name
    if (name == namer.name(raw)) return raw
    return PlaylistFolders.nameIn(namer.folder(raw), name.replace("/", "\\/"))
}

/**
 * Edit details: the playlist's name, its description and whether it is public (`RenamePlaylist`,
 * undoable). With playlist folders on, the folder shows under the name and stays as it is; Move to
 * folder changes it.
 */
@Composable
private fun EditPlaylistDialog(id: String, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    val namer = rememberPlaylistNamer()
    val p = rememberPlaylist(id)
    var name by remember(p) { mutableStateOf(p?.let { namer.name(it) }.orEmpty()) }
    var comment by remember(p) { mutableStateOf(p?.comment.orEmpty()) }
    var public by remember(p) { mutableStateOf(p?.public == true) }
    AlertDialog(
        onDismissRequest = { onDone(false) },
        title = { Text(stringResource(R.string.playlist_edit_title)) },
        text = {
            if (p == null) DialogLoading()
            else Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                val folder = namer.folderLabel(p)
                OutlinedTextField(
                    value = name, onValueChange = { name = it }, label = { Text(stringResource(R.string.playlist_name)) }, singleLine = true,
                    supportingText = folder?.let { f -> { Text(stringResource(R.string.playlist_edit_in_folder, f), maxLines = 1, overflow = TextOverflow.Ellipsis) } },
                    modifier = Modifier.fillMaxWidth().testTag("playlistEdit.name"),
                )
                OutlinedTextField(
                    value = comment, onValueChange = { comment = it }, label = { Text(stringResource(R.string.playlist_description)) }, minLines = 2, maxLines = 5,
                    modifier = Modifier.fillMaxWidth().testTag("playlistEdit.description"),
                )
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).toggleable(public, role = Role.Switch, onValueChange = { public = it })
                        .padding(vertical = 8.dp).testTag("playlistEdit.public"),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.playlist_public), style = MaterialTheme.typography.bodyLarge)
                        Text(stringResource(R.string.playlist_public_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Spacer(Modifier.width(12.dp))
                    Switch(checked = public, onCheckedChange = null)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = p != null && name.isNotBlank(), modifier = Modifier.testTag("playlistEdit.save"), onClick = {
                if (p != null) client.dispatch(Commands.renamePlaylist(
                    p.id, editedPlaylistName(p.name, name, namer),
                    comment = comment.trim().takeIf { it != p.comment.orEmpty().trim() },
                    public = public.takeIf { it != p.public },
                ))
                onDone(p != null)
            }) { Text(stringResource(R.string.action_save)) }
        },
        dismissButton = { TextButton(onClick = { onDone(false) }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** Where a picked cover waits for the core to read it (it reads the file after the dispatch). */
private const val COVER_DIR = "playlist-covers"
/** Picked covers older than this are gone by the next pick: the core has long since read them. */
private const val COVER_KEEP_MS = 10 * 60_000L
/** The largest image the sheet copies for upload. */
internal const val COVER_MAX_BYTES = 10L * 1024 * 1024

/** What became of a picked cover: copied ([Copied]), [TooBig] (refused before copying) or [Unreadable]. */
private sealed interface CoverCopy {
    data class Copied(val file: File) : CoverCopy
    data object TooBig : CoverCopy
    data object Unreadable : CoverCopy
}

/** The picked image's size as its provider reports it (OpenableColumns.SIZE); null when it doesn't say. */
private fun coverSize(context: Context, uri: android.net.Uri): Long? = runCatching {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
        val i = c.getColumnIndex(OpenableColumns.SIZE)
        if (i >= 0 && c.moveToFirst() && !c.isNull(i)) c.getLong(i) else null
    }
}.getOrNull()

/**
 * Copies the picked image into the cache for the core to read (it takes a path). Older copies go
 * first. Refuses one over [COVER_MAX_BYTES] (by its reported size, or while copying when it
 * reports none).
 */
private fun copyCover(context: Context, uri: android.net.Uri): CoverCopy {
    if ((coverSize(context, uri) ?: 0L) > COVER_MAX_BYTES) return CoverCopy.TooBig
    var file: File? = null
    return try {
        val dir = File(context.cacheDir, COVER_DIR).apply { mkdirs() }
        val now = System.currentTimeMillis()
        dir.listFiles()?.filter { now - it.lastModified() > COVER_KEEP_MS }?.forEach { it.delete() }
        val type = context.contentResolver.getType(uri)
        val ext = type?.let { android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(it) } ?: "img"
        val out = File(dir, "cover-$now.$ext").also { file = it }
        val copied = context.contentResolver.openInputStream(uri)?.use { input ->
            out.outputStream().use { output ->
                val buf = ByteArray(64 * 1024)
                var total = 0L
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    total += n
                    if (total > COVER_MAX_BYTES) return@use false
                    output.write(buf, 0, n)
                }
                true
            }
        } ?: return CoverCopy.Unreadable.also { out.delete() }
        if (copied) CoverCopy.Copied(out) else CoverCopy.TooBig.also { out.delete() }
    } catch (e: Exception) {
        file?.delete()
        CoverCopy.Unreadable
    }
}

/**
 * Change cover: choose an image (the photo picker) to upload as the playlist's cover, or remove the
 * custom one (back to the server's own). The copy runs in the app's scope, so closing the sheet
 * while it copies doesn't drop it; an unreadable or oversized image says so in a snackbar. The core
 * checks the image and says when it can't.
 */
@Composable
private fun PlaylistCoverSheet(id: String, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    val context = LocalContext.current.applicationContext
    val snackbar = LocalAppSnackbar.current
    val fallbackScope = rememberCoroutineScope()
    var copying by remember { mutableStateOf(false) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        copying = true
        fun tell(text: Int) {
            val message = context.getString(text)
            if (snackbar != null) snackbar.showOnce(message) else Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
        }
        // Not the sheet's own scope: swiping it away mustn't cancel the copy and drop the command.
        val work: suspend kotlinx.coroutines.CoroutineScope.() -> Unit = {
            when (val result = withContext(Dispatchers.IO) { copyCover(context, uri) }) {
                is CoverCopy.Copied -> { client.dispatch(Commands.setPlaylistCover(id, result.file.absolutePath)); onDone(true) }
                CoverCopy.TooBig -> { tell(R.string.playlist_cover_too_big); copying = false }
                CoverCopy.Unreadable -> { tell(R.string.playlist_cover_unreadable); copying = false }
            }
        }
        if (snackbar != null) snackbar.launch(work) else fallbackScope.launch(block = work)
    }
    // Closed while copying: done with as far as the host goes; the copy still finishes (or says why not).
    ModalBottomSheet(onDismissRequest = { onDone(copying) }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), modifier = Modifier.trayPlacement().testTag("playlistCover")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 16.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.playlist_cover_title), style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(start = 8.dp, bottom = 12.dp).semantics { heading() })
            if (copying) DialogLoading()
            else {
                MenuRow(AnnotatedString(stringResource(R.string.playlist_cover_choose)), HocketIcons.Filled.Image, connectedShape(0, 2), tag = "playlistCover.choose") {
                    pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                }
                MenuRow(AnnotatedString(stringResource(R.string.playlist_cover_remove)), HocketIcons.Filled.HideImage, connectedShape(1, 2), tag = "playlistCover.remove") {
                    client.dispatch(Commands.setPlaylistCover(id, null))
                    onDone(true)
                }
            }
        }
    }
}

/** One choice in a dialog's radio list. */
@Composable
private fun RadioRow(selected: Boolean, label: String, tag: String, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Row(
        modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(12.dp))
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick).testTag(tag).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = selected, onClick = null)
        Spacer(Modifier.width(12.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** Every folder in [tree], parents before their subfolders. */
private fun <T> allFolders(tree: app.hocket.core.PlaylistFolder<T>): List<List<String>> = tree.folders.flatMap { listOf(it.path) + allFolders(it) }

/**
 * Move to folder: the top level, each folder the playlists are already grouped into, or a new one
 * (typed as a path, `Rock/90s`). Starts on the folder the (first) playlist is in.
 */
@Composable
private fun MoveToFolderDialog(ids: List<String>, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    val namer = rememberPlaylistNamer()
    val playlists = rememberPlaylists()
    val folders = remember(playlists) { playlists?.let { allFolders(PlaylistFolders.tree(it) { p -> p.name }) } }
    val moving = remember(playlists, ids) { playlists?.filter { it.id in ids } }
    val current = remember(moving) { moving?.firstOrNull()?.let { namer.folder(it) } }
    // The folder every one of them is already in (null when they are spread out): moving there does nothing.
    val shared = remember(moving) { moving?.map { namer.folder(it) }?.distinct()?.singleOrNull() }
    // The chosen folder; null: a new one, typed in [path].
    var chosen by remember(current) { mutableStateOf<List<String>?>(current ?: emptyList()) }
    var path by remember { mutableStateOf("") }
    val typed = path.takeIf { it.isNotBlank() }?.let { PlaylistFolders.segments(it) }
    val target = chosen ?: typed
    AlertDialog(
        onDismissRequest = { onDone(false) },
        title = { Text(pluralStringResource(R.plurals.playlist_move_title, ids.size, ids.size)) },
        text = {
            if (folders == null) DialogLoading()
            else Column(Modifier.selectableGroup().verticalScroll(rememberScrollState())) {
                RadioRow(chosen == emptyList<String>(), stringResource(R.string.playlist_move_top_level), "moveToFolder.top") { chosen = emptyList() }
                folders.forEach { f ->
                    RadioRow(chosen == f, f.last(), "moveToFolder.folder", Modifier.padding(start = (16 * (f.size - 1)).dp)) { chosen = f }
                }
                RadioRow(chosen == null, stringResource(R.string.playlist_move_new_folder), "moveToFolder.new") { chosen = null }
                if (chosen == null) OutlinedTextField(
                    value = path, onValueChange = { path = it }, label = { Text(stringResource(R.string.playlist_folder_name)) },
                    supportingText = { Text(stringResource(R.string.playlist_move_new_folder_hint)) }, singleLine = true,
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp).testTag("moveToFolder.path"),
                )
            }
        },
        confirmButton = {
            TextButton(enabled = folders != null && target != null && target != shared, modifier = Modifier.testTag("moveToFolder.move"), onClick = {
                target?.let { client.dispatch(Commands.movePlaylistsToFolder(ids, it)) }
                onDone(target != null)
            }) { Text(stringResource(R.string.playlist_move)) }
        },
        dismissButton = { TextButton(onClick = { onDone(false) }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** The words for each way a playlist sorts. */
@Composable
private fun sortLabel(by: PlaylistSort): String = stringResource(when (by) {
    PlaylistSort.Title -> R.string.playlist_sort_title
    PlaylistSort.Artist -> R.string.playlist_sort_artist
    PlaylistSort.Album -> R.string.playlist_sort_album
    PlaylistSort.Year -> R.string.playlist_sort_year
    PlaylistSort.Duration -> R.string.playlist_sort_duration
    PlaylistSort.DateAdded -> R.string.playlist_sort_date_added
    PlaylistSort.Shuffle -> R.string.playlist_sort_shuffle
})

/** Sort playlist: puts its songs in an order once (undoable), by a key, ascending or descending (not for Shuffle). */
@Composable
private fun SortPlaylistDialog(id: String, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    var by by remember { mutableStateOf(PlaylistSort.Title) }
    var descending by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = { onDone(false) },
        title = { Text(stringResource(R.string.playlist_sort_dialog_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Column(Modifier.selectableGroup()) {
                    PlaylistSort.entries.forEach { s -> RadioRow(by == s, sortLabel(s), "sortPlaylist.${s.string}") { by = s } }
                }
                if (by != PlaylistSort.Shuffle) {
                    HorizontalDivider(Modifier.padding(vertical = 8.dp))
                    ChoiceRow(
                        listOf(false to stringResource(R.string.playlist_sort_ascending), true to stringResource(R.string.playlist_sort_descending)),
                        isSelected = { it == descending }, onSelect = { descending = it }, modifier = Modifier.testTag("sortPlaylist.direction"),
                    )
                }
            }
        },
        confirmButton = {
            TextButton(modifier = Modifier.testTag("sortPlaylist.sort"), onClick = { client.dispatch(Commands.sortPlaylist(id, by, descending)); onDone(true) }) {
                Text(stringResource(R.string.playlist_sort_apply))
            }
        },
        dismissButton = { TextButton(onClick = { onDone(false) }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** Delete playlist: one confirm for all of them (no undo: the server forgets them). */
@Composable
private fun DeletePlaylistsDialog(ids: List<String>, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    val namer = rememberPlaylistNamer()
    val one = if (ids.size == 1) rememberPlaylist(ids.single()) else null
    val text = if (ids.size == 1) stringResource(R.string.playlist_delete_confirm, one?.let { namer.name(it) } ?: stringResource(R.string.kind_playlist))
        else pluralStringResource(R.plurals.playlist_delete_many_confirm, ids.size, ids.size)
    ConfirmDialog(text, stringResource(R.string.action_delete), onConfirm = { ids.forEach { client.dispatch(Commands.deletePlaylist(it)) }; onDone(true) }, onDismiss = { onDone(false) })
}

/** Rename folder: every playlist in it (and its subfolders) follows. */
@Composable
private fun RenameFolderDialog(path: List<String>, onDone: (applied: Boolean) -> Unit) {
    val client = LocalCoreClient.current
    var name by remember(path) { mutableStateOf(path.lastOrNull().orEmpty()) }
    AlertDialog(
        onDismissRequest = { onDone(false) },
        title = { Text(stringResource(R.string.playlist_folder_rename)) },
        text = {
            OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text(stringResource(R.string.playlist_folder_name)) }, singleLine = true,
                modifier = Modifier.fillMaxWidth().testTag("folderRename.name"))
        },
        confirmButton = {
            TextButton(enabled = name.isNotBlank() && name.trim() != path.lastOrNull(), modifier = Modifier.testTag("folderRename.save"), onClick = {
                client.dispatch(Commands.renamePlaylistFolder(path, name.trim()))
                onDone(true)
            }) { Text(stringResource(R.string.playlist_rename)) }
        },
        dismissButton = { TextButton(onClick = { onDone(false) }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/**
 * A playlist folder's menu (a long press on its row): New playlist here, Rename folder, and
 * Ungroup (its playlists and folders move up a level). [onDismiss] once it and what it opened are gone.
 */
@Composable
fun PlaylistFolderMenu(path: List<String>, count: Int, onDismiss: () -> Unit) {
    val client = LocalCoreClient.current
    var dialog by remember { mutableStateOf<MenuDialog?>(null) }
    var sheetOpen by remember { mutableStateOf(true) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    fun closeThen(after: () -> Unit) {
        scope.launch { sheetState.hide() }.invokeOnCompletion { sheetOpen = false; after(); if (dialog == null) onDismiss() }
    }
    if (sheetOpen) ModalBottomSheet(onDismissRequest = { sheetOpen = false; onDismiss() }, sheetState = sheetState, modifier = Modifier.trayPlacement().testTag("folderMenu")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 16.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(Modifier.padding(start = 8.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(HocketIcons.Filled.Folder, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.width(12.dp))
                Column {
                    Text(path.lastOrNull().orEmpty(), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })
                    Text(pluralStringResource(R.plurals.library_count_playlists, count, count), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            MenuRow(AnnotatedString(stringResource(R.string.playlist_new_here)), HocketIcons.Filled.PlaylistAdd, connectedShape(0, 3), tag = "folderMenu.new") {
                closeThen { dialog = MenuDialog.NewPlaylist(path) }
            }
            MenuRow(AnnotatedString(stringResource(R.string.playlist_folder_rename)), HocketIcons.Filled.DriveFileRenameOutline, connectedShape(1, 3), tag = "folderMenu.rename") {
                closeThen { dialog = MenuDialog.RenameFolder(path) }
            }
            MenuRow(AnnotatedString(stringResource(R.string.playlist_folder_ungroup)), HocketIcons.Filled.FolderOff, connectedShape(2, 3),
                supporting = stringResource(R.string.playlist_folder_ungroup_body), tag = "folderMenu.ungroup") {
                closeThen { client.dispatch(Commands.ungroupPlaylistFolder(path)) }
            }
        }
    }
    dialog?.let { d -> MenuDialogHost(d, onDone = { dialog = null; onDismiss() }) }
}

/** "New playlist" at the head of the Playlists list (inside a folder, it goes in that folder). */
@Composable
fun NewPlaylistRow(onClick: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().heightIn(min = 64.dp).clickable(role = Role.Button, onClick = onClick).padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(48.dp).clip(RoundedCornerShape(ListArtCorner)).background(MaterialTheme.colorScheme.primaryContainer), contentAlignment = Alignment.Center) {
            Icon(HocketIcons.Filled.Add, null, tint = MaterialTheme.colorScheme.onPrimaryContainer)
        }
        Spacer(Modifier.width(14.dp))
        Text(stringResource(R.string.playlist_new), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.primary, maxLines = 1)
    }
}
