package app.hocket.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.core.PlaylistFolders
import app.hocket.core.PlaylistNamer
import app.hocket.core.client.CoreClient

/** The client for the whole tree. Screens read state from it and dispatch through it. */
val LocalCoreClient = staticCompositionLocalOf<CoreClient> { error("No CoreClient bound") }

/**
 * Opens library detail screens from anywhere in the tree (list rows' accessibility actions "Go to
 * album" / "Go to artist", the add to playlist sheet's "Open playlist"). Null outside the main
 * shell: the actions are then not offered. [openSetting] opens a settings screen scrolled to the
 * setting with that tag (the lyrics page's "Turn on external lyrics").
 */
class DetailNavigator(
    val openAlbum: (String) -> Unit,
    val openArtist: (String) -> Unit,
    val openPlaylist: ((String) -> Unit)? = null,
    val openSetting: ((route: app.hocket.ui.nav.Route, tag: String) -> Unit)? = null,
)
val LocalDetailNavigator = staticCompositionLocalOf<DetailNavigator?> { null }

@Composable
fun core(): CoreClient = LocalCoreClient.current

/** What to call playlists under the `library.playlistFolders` setting: their shown names and folders. */
@Composable
fun rememberPlaylistNamer(): PlaylistNamer {
    val settings by LocalCoreClient.current.settings.collectAsStateWithLifecycle()
    val folders = PlaylistFolders.enabled(settings)
    return remember(folders) { PlaylistNamer(folders) }
}
