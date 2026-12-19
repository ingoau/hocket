package app.hocket.ui.components

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.ref
import app.hocket.core.api.ActionDescriptor
import app.hocket.core.api.ActionTarget
import app.hocket.core.api.MenuScreen
import app.hocket.ui.player.trackArtists
import kotlinx.coroutines.flow.collectLatest
import app.hocket.core.api.OfflineState
import app.hocket.core.api.Pin
import app.hocket.core.api.TrackSummary
import app.hocket.ui.DetailNavigator
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.LocalDetailNavigator

/**
 * A row a context adds to the song menu (the player's sleep timer, a playlist's remove). Extras
 * sit in one place: the short list's first rows (they count towards it: `Query.Menu`'s `extras`),
 * or (destructive ones) the menu's last, always in view. [replaces] names a core row (or action)
 * the extra stands in for (the playlist's remove, which knows the entry's position), so the menu
 * does not list both. [item] makes it one of the core's app-handled rows instead (the player's
 * Lyrics timing, `lyricsTiming`): the core places, folds or hides it like its own. [page] opens a
 * sub-page of the menu in place (the player's sleep timer); the [onClick] then serves no purpose.
 */
@Immutable
class SongMenuExtra(
    val label: String,
    val icon: ImageVector,
    val onClick: (() -> Unit)? = null,
    val supporting: String? = null,
    val destructive: Boolean = false,
    val highlighted: Boolean = false,
    val testTag: String? = null,
    val replaces: String? = null,
    /** A menu sub-page to open in place (the player's sleep timer); [onClick] is ignored then. */
    val page: MenuPage? = null,
    /** The core's app-handled menu item this row is ([app.hocket.core.MenuItemIds]). */
    val item: String? = null,
    /** Under More rather than atop the short list (the player's sleep timer while it isn't set). */
    val underMore: Boolean = false,
)

/**
 * One opening of the song menu: the song, what its actions act on (queue rows pass their item), the
 * context's extras, and the playlist it was opened from (names the registry's "Remove from …").
 */
@Immutable
data class SongMenuRequest(val track: TrackSummary, val target: ActionTarget, val extras: List<SongMenuExtra> = emptyList(), val context: String? = null, val pull: SheetPull? = null, val screen: MenuScreen = MenuScreen.List, val initialPage: MenuPage = MenuPage.Main)

/**
 * Opens THE song menu. There is one per screen tree, hosted at the app level ([SongMenuHost]) and
 * driven by this state, so the menu looks and behaves the same from every list, the queue and the
 * full player, and its sheet never lives inside a surface that moves or leaves composition (the
 * player sheet): it is dismissed by its own gesture and nothing else.
 */
@Stable
class SongMenuController {
    /** Asked for, actions not loaded yet. */
    internal var pending by mutableStateOf<SongMenuRequest?>(null)
    /** On screen, with the registry's actions it was opened with. */
    internal var shown by mutableStateOf<Pair<SongMenuRequest, CoreMenu>?>(null)

    /**
     * Opens the menu for [track]; with [pull], brought up by a drag that it follows (see [SheetPull]).
     * [screen] is where it was opened (the player, the song's album or artist page).
     */
    fun open(track: TrackSummary, target: ActionTarget = Commands.tracks(listOf(track.ref)), extras: List<SongMenuExtra> = emptyList(), context: String? = null, pull: SheetPull? = null, screen: MenuScreen = MenuScreen.List, initialPage: MenuPage = MenuPage.Main): Boolean {
        if (shown != null) return false
        pending?.pull?.dismiss()
        // A pull that drops back closes its own menu, never one opened after it.
        pull?.onClosed = { if (pending?.pull === pull || shown?.first?.pull === pull) close() }
        pending = SongMenuRequest(track, target, extras, context, pull, screen, initialPage)
        return true
    }

    val isOpen: Boolean get() = pending != null || shown != null

    internal fun close() {
        pending?.pull?.dismiss()
        shown?.first?.pull?.dismiss()
        pending = null
        shown = null
    }
}

val LocalSongMenu = staticCompositionLocalOf<SongMenuController?> { null }

/**
 * The song menu for this tree: the app-level one inside the main shell, or (for a screen shown on its
 * own) one hosted here.
 */
@Composable
fun rememberSongMenu(): SongMenuController {
    LocalSongMenu.current?.let { return it }
    val local = remember { SongMenuController() }
    SongMenuHost(local, LocalDetailNavigator.current)
    return local
}

/**
 * Hosts [controller]'s sheet ([MenuSheet] for one song). The core's menu is fetched before
 * the sheet is shown, so it opens at its final height instead of growing (and re-anchoring) under
 * the finger. [navigator] performs "Go to album / artist" (the shell's collapses the player as it
 * navigates). Song info opens its own sheet here, after the menu has gone.
 */
@Composable
fun SongMenuHost(controller: SongMenuController, navigator: DetailNavigator?) {
    val client = LocalCoreClient.current
    val pending = controller.pending
    val pins by client.pins.collectAsStateWithLifecycleCompat()
    LaunchedEffect(pending) {
        val request = pending ?: return@LaunchedEffect
        val menu = client.itemMenu(request.target, MenuKind.Song, screen = request.screen, hasInfo = true, extras = request.extras)
        if (controller.pending == request) {
            controller.pending = null
            controller.shown = request to menu
        }
    }
    // The user's menu customisation (or the Queue section) changed: the open menu follows.
    LaunchedEffect(Unit) {
        client.actionsChanged.collectLatest {
            val (request, _) = controller.shown ?: return@collectLatest
            val menu = client.itemMenu(request.target, MenuKind.Song, screen = request.screen, hasInfo = true, extras = request.extras)
            if (controller.shown?.first == request) controller.shown = request to menu
        }
    }
    var infoFor by remember { mutableStateOf<TrackSummary?>(null) }
    controller.shown?.let { (request, menu) ->
        val track = request.track
        val dot = stringResource(R.string.dot_separator)
        val unknown = stringResource(R.string.unknown_artist)
        val subject = remember(request, pins) { songSubject(track, request.context, pins, dot, unknown) }
        // Keyed on the request: a new opening starts from a fresh sheet state, never a stale one.
        androidx.compose.runtime.key(request) {
            MenuSheet(
                subject, request.target, menu,
                onDismiss = { controller.close() },
                extras = request.extras,
                onGoToAlbum = track.albumId?.let { id -> navigator?.let { { it.openAlbum(id) } } },
                onGoToArtist = navigator?.let { n -> { id -> n.openArtist(id) } },
                onInfo = { infoFor = track },
                pull = request.pull,
                canPreview = request.screen != app.hocket.core.api.MenuScreen.NowPlaying,
                initialPage = request.initialPage,
            )
        }
    }
    infoFor?.let { t ->
        ModalBottomSheet(onDismissRequest = { infoFor = null }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), modifier = Modifier.trayPlacement().testTag("songMenu.infoSheet")) {
            app.hocket.ui.player.PlayerAbout(
                Modifier.fillMaxWidth().navigationBarsPadding(), track = t, title = stringResource(R.string.menu_song_info), onClose = { infoFor = null },
                onOpenAlbum = navigator?.let { n -> { id -> infoFor = null; n.openAlbum(id) } },
                onOpenArtist = navigator?.let { n -> { id -> infoFor = null; n.openArtist(id) } },
            )
        }
    }
}

/** The header and toggles of one song's menu, the same from its three dots and from a selection of it. */
internal fun songSubject(track: TrackSummary, context: String?, pins: List<Pin>, dot: String, unknownArtist: String): MenuSubject = MenuSubject(
    kind = MenuKind.Song,
    title = track.title,
    subtitle = listOfNotNull(track.artist ?: unknownArtist, track.album).joinToString(dot),
    coverArt = track.coverArt,
    loved = if (track.loved) Tick.On else Tick.Off,
    rating = track.rating.toInt(),
    downloaded = track.offline == OfflineState.Downloaded || pins.any { it.target == Commands.trackPin(track.id) },
    trackId = track.id,
    trackSource = track.serverId,
    albumId = track.albumId, album = track.album,
    artistId = track.artistId, artist = track.artist,
    artists = track.trackArtists(),
    context = context,
)
