package app.hocket.ui.player

import app.hocket.ui.components.trayPlacement
import kotlinx.coroutines.launch
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledIconToggleButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.IconToggleButtonColors
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SplitButtonDefaults
import androidx.compose.material3.SplitButtonLayout
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.ripple
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.collectLatest
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.AlignmentLine
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.LastBaseline
import androidx.compose.ui.layout.HorizontalAlignmentLine
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.playback.AudioOutputs
import app.hocket.playback.CastDevices
import app.hocket.core.ArtworkSizes
import app.hocket.core.ref
import app.hocket.core.Commands
import app.hocket.core.SettingKeys
import app.hocket.core.has
import app.hocket.core.SwipeOptions
import app.hocket.core.api.ActiveTransition
import app.hocket.core.api.ArtworkEdge
import app.hocket.core.api.ArtworkLayout
import app.hocket.core.api.Command
import app.hocket.core.api.DeviceInfo
import app.hocket.core.api.Platform
import app.hocket.core.api.QueueSource
import app.hocket.core.api.RepeatMode
import app.hocket.core.api.TrackSummary
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.components.Artwork
import app.hocket.ui.components.PlaylistPicker
import app.hocket.ui.components.HoldSwipeMenuOverlay
import app.hocket.ui.components.HoldSwipeMenuState
import app.hocket.ui.components.MenuPage
import app.hocket.ui.components.holdSwipeMenuAnchor
import app.hocket.ui.components.rememberHoldSwipeMenuState
import app.hocket.ui.components.RatingStars
import app.hocket.ui.components.formatClock
import app.hocket.ui.icons.HocketIcons
import app.hocket.ui.lyrics.LyricsPage
import app.hocket.ui.lyrics.PlayerLyricLine
import app.hocket.ui.queue.QueueList
import app.hocket.ui.queue.recentOtherQueues
import app.hocket.ui.theme.Motion
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.roundToLong
import app.hocket.ui.theme.fromArtwork

/**
 * The full player (#40's prototypes, made Material 3 Expressive). Top to bottom:
 *
 * - the drag handle (a tap collapses the player);
 * - the mode area: the big artwork in [PlayerMode.Artwork], or the lyrics or the queue in its place,
 *   straight on the player's backdrop (the artwork then sits small beside the title);
 * - the title row: a thumbnail slot (lyrics / queue), title and artist (a tap on either opens the
 *   song's details in a sheet), the star rating (draggable; shown with `display.playerRating`, off by default) and a
 *   tonal add-to-playlist button;
 * - spread over what is left: the wavy seek bar with elapsed and
 *   remaining time and, between them, "Playing on <device>" (only while another device plays) or
 *   the current notice; the transport button group (play/pause shows a loading indicator while
 *   buffering); and the action row: the queue's name as a split button (the name opens the queue,
 *   the chevron the queue switcher), the device switcher, lyrics and the song menu ([PlayerLayout]).
 *
 * There is ONE artwork ([PlayerArtwork]), drawn over the page and moved in a graphics layer between
 * the big slot and the thumbnail slot as [modeFraction] goes 0 (artwork) to 1 (another mode); both
 * slots are measured into [hero], which the sheet's flying artwork also lands on. Swiping it skips,
 * with the neighbours' covers ([neighbours]) sliding in ([SkipCarousel]).
 *
 * At least a screen tall; on short screens or at large font sizes the whole page scrolls, without
 * an overscroll effect (a swipe past either end, or on a page that fits, must not stretch the
 * player). [position] is read in the draw phase (the seek bar) and once a second (its labels),
 * never here. While not [shown] (the sheet collapsed, the page composed but transparent) the seek
 * bar's wave and the title's marquee hold still.
 */
@Composable
internal fun FullPlayer(
    mode: PlayerMode,
    onMode: (PlayerMode) -> Unit,
    onCollapse: () -> Unit,
    onOpenAlbum: (String) -> Unit,
    onOpenArtist: (String) -> Unit,
    position: () -> Long,
    hero: HeroGeometry,
    modeFraction: () -> Float,
    artworkHidden: () -> Boolean,
    artworkScale: () -> Float,
    lyricsVisible: Boolean,
    onPreviewToggle: (Color) -> Unit,
    /** The player shows (even part way, as it is swiped) in artwork mode: the line being sung (`lyrics.playerLine`) ticks. */
    lyricLineVisible: Boolean = false,
    immersive: ArtworkLayout? = null,
    carousel: SkipCarousel = remember { SkipCarousel() },
    neighbours: Neighbours = Neighbours.None,
    coverArt: String?,
    neighbourLayouts: Pair<ArtworkLayout?, ArtworkLayout?> = null to null,
    mixTransition: ActiveTransition? = null,
    mixProgress: () -> Float = { 0f },
    mixLayouts: Pair<ArtworkLayout?, ArtworkLayout?> = null to null,
    headerAlpha: () -> Float = { 1f },
    swipeUp: SwipeUpPull? = null,
    swipeUpAction: String? = null,
    actionsMode: PlayerMode = mode,
    fullScreenToggle: Boolean? = null,
    onToggleFullScreen: () -> Unit = {},
    asPanel: Boolean = false,
    shown: () -> Boolean = { true },
) {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val settings by client.settings.collectAsStateWithLifecycle()
    val showRating = settings[SettingKeys.DISPLAY_PLAYER_RATING]?.value?.trim() == "true"
    val lyricLine = settings[SettingKeys.LYRICS_PLAYER_LINE]?.value?.trim() == "true"
    val quickMenusEnabled = settings[SettingKeys.SWIPE_QUICK_MENUS]?.value?.trim() != "false"
    val sleep by client.sleepTimer.collectAsStateWithLifecycle()
    val track = entry?.track
    val density = LocalDensity.current
    var handoff by remember { mutableStateOf(false) }
    /** The device picker brought up by a swipe, following the finger (null when opened otherwise). */
    var handoffPull by remember { mutableStateOf<app.hocket.ui.components.SheetPull?>(null) }
    var queues by remember { mutableStateOf(false) }
    var info by remember { mutableStateOf(false) }
    var lyricsTiming by remember { mutableStateOf(false) }
    // While the lyrics show, the song menu offers their timing (the row that sat under them).
    val lyricsDoc = if (mode == PlayerMode.Lyrics) app.hocket.ui.lyrics.rememberCurrentLyrics().lyrics else null
    val timingLabel = stringResource(R.string.player_lyrics_timing)
    val refetchLabel = stringResource(R.string.lyrics_refetch)
    val songMenu = app.hocket.ui.components.rememberSongMenu()
    val sleepLabel = stringResource(R.string.player_sleep_timer)
    val resources = androidx.compose.ui.platform.LocalResources.current
    var addTo by remember { mutableStateOf(false) }
    hero.artInset = with(density) { PAGE_PADDING.toPx() }
    hero.artMax = with(density) { MAX_ART.toPx() }
    hero.artPad = with(density) { ART_PAD.toPx() }
    // Scrolling the queue folds the controls below it away (the upright layout only).
    val scope = rememberCoroutineScope()
    val collapse = remember(scope) { ControlsCollapse(scope) }
    collapse.range = with(density) { COLLAPSE_SCROLL.toPx() }
    val reducedMotion = LocalReducedMotion.current
    // The song menu's extras are built here (the quick menus preload them), so a running sleep
    // timer needs a ticking clock to keep its remaining time current; only ticks while one runs.
    val sleepEndsAt = sleep?.endsAt
    val sleepNow by produceState(System.currentTimeMillis(), sleepEndsAt) {
        while (sleepEndsAt != null) {
            value = System.currentTimeMillis()
            kotlinx.coroutines.delay(1_000L - value % 1_000L)
        }
    }
    val sleepState = sleep?.let { t -> t.endsAt?.let { resources.getString(R.string.sleep_active, formatClock((it - sleepNow).toLong().coerceAtLeast(0))) } ?: resources.getString(R.string.sleep_active_end_of_track) }
    val menuExtras = track?.let { t ->
        val timing = lyricsDoc?.let { doc ->
            app.hocket.ui.components.SongMenuExtra(timingLabel, HocketIcons.Filled.Tune, onClick = { lyricsTiming = true },
                supporting = resources.getString(R.string.lyrics_offset_value, doc.offsetMs), testTag = "player.lyricsTiming", item = app.hocket.core.MenuItemIds.LYRICS_TIMING)
        }
        // While the lyrics show (found or not): ask their sources again, past the cache (the core
        // toasts the outcome). Under More: rarely needed.
        val refetch = if (mode == PlayerMode.Lyrics) app.hocket.ui.components.SongMenuExtra(refetchLabel, HocketIcons.Filled.Refresh,
            onClick = { client.dispatch(Commands.fetchLyrics(t.id)) }, testTag = "player.lyricsRefetch", underMore = true) else null
        listOfNotNull(timing, refetch, app.hocket.ui.components.SongMenuExtra(sleepLabel, HocketIcons.Filled.Bedtime,
            page = MenuPage.Sleep, supporting = sleepState, highlighted = sleep != null, testTag = "player.sleep",
            // Under More until it's set; a running timer stays in view.
            underMore = sleep == null))
    }.orEmpty()
    /** Opens the song menu ([pull] when a swipe brings it up); false when there is no song. */
    val openMenu: (app.hocket.ui.components.SheetPull?, MenuPage) -> Boolean = { pull, initialPage ->
        // The song menu is hosted at the app level, not in this (moving) sheet; the player adds
        // the sleep timer as its extra (it has no other place in the player), and Lyrics timing
        // (with lyrics) as the core's app item, placed and folded like the core's own rows.
        track?.let {
            songMenu.open(it, extras = menuExtras, pull = pull,
                screen = app.hocket.core.api.MenuScreen.NowPlaying, initialPage = initialPage)
        } ?: false
    }
    val quickMenu = rememberHoldSwipeMenuState()
    val deviceQuickItems = rememberDeviceQuickMenuItems("player.connect.menu", scanning = quickMenu.isOpen(PlayerQuickMenu.Devices))
    val quickAddPlaylists = rememberQuickAddPlaylists(track, enabled = quickMenusEnabled)
    val quickSongCoreMenu = rememberQuickSongMenu(track, menuExtras, enabled = quickMenusEnabled)
    val songActionQuickItems = buildPlayerSongActionItems(
        track = track,
        coreMenu = quickSongCoreMenu,
        extras = menuExtras,
        onAddTo = { addTo = true },
        onInfo = { info = true },
        onOpenAlbum = onOpenAlbum,
        onOpenArtist = onOpenArtist,
        onOpenSongMenuPage = { page -> openMenu(null, page); Unit },
    )
    // `swipe.playerUp` set to the device picker or the song menu: the swipe brings it up as a sheet
    // that follows the finger (the queue and the lyrics are the sheet's own [SwipeUpPull.onOpen]).
    if (swipeUp != null) SideEffect {
        swipeUp.openSheet = when (swipeUpAction) {
            SwipeOptions.PLAYER_UP_CONNECT -> { pull ->
                // Dropping back closes this picker only, never one opened after it.
                pull.onClosed = { if (handoffPull === pull) { handoff = false; handoffPull = null } }
                handoffPull?.dismiss()
                handoffPull = pull
                handoff = true
                true
            }
            SwipeOptions.PLAYER_UP_MENU -> { pull -> openMenu(pull, MenuPage.Main) }
            else -> null
        }
    }
    // As the side panel, the player sits clear of the system bars already (under the status bar,
    // above the mini player's line): its handle and action row add no room for them.
    BoxWithConstraints(Modifier.fillMaxSize().then(if (asPanel) Modifier.consumeWindowInsets(WindowInsets.systemBars) else Modifier)) {
        val viewport = maxHeight
        val pageWidth = maxWidth
        val scroll = rememberScrollState()
        // The panel layout's full-screen toggle sits at the handle's end ([fullScreenToggle]: whether it is full screen now).
        val fullScreenLabel = stringResource(if (fullScreenToggle == true) R.string.player_exit_full_screen else R.string.player_full_screen)
        val header = @Composable {
            Box(Modifier.fillMaxWidth()) {
                PlayerHandle(onCollapse)
                if (fullScreenToggle != null) {
                    IconButton(onClick = onToggleFullScreen, modifier = Modifier.align(Alignment.BottomEnd).padding(end = PAGE_PADDING - 12.dp).testTag("player.fullScreen")) {
                        Icon(if (fullScreenToggle) HocketIcons.Filled.CloseFullscreen else HocketIcons.Filled.OpenInFull, fullScreenLabel)
                    }
                }
            }
        }
        // Landscape (a phone on its side, a tablet's full screen): artwork beside the controls, so
        // nothing has to scroll.
        val wide = !asPanel && pageWidth > viewport && pageWidth >= WIDE_MIN_WIDTH
        // On a tall enough side-by-side page (a tablet's full screen) the artwork leaves the lyrics or
        // the queue for a slot above the title, not the thumbnail beside it.
        val artAbove = wide && viewport >= ART_ABOVE_MIN_HEIGHT
        hero.artAbove = artAbove
        val folding = !wide && mode == PlayerMode.Queue
        val fold = { if (wide) 0f else collapse.fraction }
        // Out of the queue (or the upright layout, or with nothing queued: nothing left to scroll
        // back) the controls unfold; straight away where the page changes shape.
        LaunchedEffect(folding, track == null) { if (!folding || track == null) collapse.animateTo(0f, instant = reducedMotion || wide) }
        // Picking queue entries folds the controls away too: the queue takes their room and the
        // selection's drawer rises over what is left. They unfold as the selection ends, unless the
        // queue had already folded them.
        val pickedAll by client.selection.collectAsStateWithLifecycle()
        val pickedKind by client.selectionKind.collectAsStateWithLifecycle()
        val picking = folding && pickedAll.active && pickedKind == app.hocket.core.client.SelectionKind.QueueItems
        val foldedForPicking = remember { booleanArrayOf(false) }
        // What the fold leaves of the controls (the title, the seek bar, the transport) fades out
        // under the drawer meanwhile, rather than peeking half cut above it. Read in draw only.
        val pickFade = androidx.compose.animation.core.animateFloatAsState(if (picking) 0f else 1f, androidx.compose.animation.core.tween(220), label = "pickFade")
        val pickHidden = Modifier.graphicsLayer { alpha = pickFade.value }.then(if (picking) Modifier.clearAndSetSemantics { } else Modifier)
        // And the queue grows down over them to just above the drawer's peek (its height, as the drawer reports it).
        var drawerPeekPx by remember { androidx.compose.runtime.mutableIntStateOf(0) }
        LaunchedEffect(picking) {
            if (picking) {
                foldedForPicking[0] = collapse.fraction < 1f
                collapse.animateTo(1f, instant = reducedMotion)
            } else if (foldedForPicking[0]) {
                foldedForPicking[0] = false
                collapse.animateTo(0f, instant = reducedMotion)
            }
        }
        // Narrow screens (display size "largest" leaves ~320 dp): a lower transport.
        // (And beside the artwork on a short page: a phone on its side.)
        val transportHeight = if (pageWidth < 360.dp || (wide && viewport < 480.dp)) 68.dp else TRANSPORT_HEIGHT
        // What the action row leaves when it has folded away: the navigation bar's room.
        val navBottom = if (asPanel) 0.dp else WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
        val playbackOptionsLabel = stringResource(R.string.player_playback_options)
        LaunchedEffect(picking, queues, handoff, info, addTo, quickMenusEnabled) {
            if (picking || queues || handoff || info || addTo || !quickMenusEnabled) quickMenu.close()
        }
        LaunchedEffect(mode) { quickMenu.close() }
        LaunchedEffect(Unit) {
            snapshotFlow { shown() }.collect { if (!it) quickMenu.close() }
        }
        Box(Modifier.fillMaxSize().verticalScroll(scroll, overscrollEffect = null).testTag("player.page")) {
            PlayerLayout(
                wide = wide,
                artAbove = artAbove,
                minHeight = viewport,
                hero = hero,
                fold = fold,
                lift = { 1f - pickFade.value },
                liftTo = { drawerPeekPx },
                foldedBottom = navBottom + 12.dp,
                transportHeight = transportHeight,
                // The artwork is drawn over the page: under an immersive one (or one sliding in
                // during a skip swipe) the page keeps the handle's room (invisible) and the real one
                // goes on top.
                header = {
                    Box(
                        Modifier
                            .graphicsLayer { alpha = if (immersive != null || carousel.offset != 0f) 0f else headerAlpha() }
                            .then(if (immersive != null) Modifier.clearAndSetSemantics { } else Modifier),
                    ) { header() }
                },
                area = { ModeArea(mode, hero, lyricsVisible, queueModifier = if (folding) Modifier.nestedScroll(collapse.connection) else Modifier, queueDrawer = wide) },
                title = {
                    Box(pickHidden) {
                        PlayerTitle(
                            mode = mode,
                            hero = hero,
                            showRating = showRating,
                            carousel = carousel,
                            neighbours = neighbours,
                            thumbInRow = !artAbove,
                            onInfo = { info = true },
                            onAddTo = { addTo = true },
                            addToModifier = Modifier.holdSwipeMenuAnchor(
                                quickMenu,
                                PlayerQuickMenu.AddToPlaylist,
                                enabled = quickMenusEnabled && !picking && quickAddPlaylists.playlists.isNotEmpty(),
                                allowLongPress = false,
                            ),
                            shown = shown,
                        )
                    }
                },
                seek = { Box(pickHidden) { PlayerSeek(position, fold, shown) } },
                above = { if (lyricLine) Box(pickHidden) { AboveTitleLine(lyricLineVisible, modeFraction, onOpen = { onMode(PlayerMode.Lyrics) }) } },
                // Its room whenever the setting is on, with lyrics or not, so the artwork stays put from song to song.
                aboveRoom = if (lyricLine) with(density) { LYRIC_LINE_ROOM.toDp() } else 0.dp,
                transport = {
                    val playing by client.isPlaying.collectAsStateWithLifecycle()
                    val buffering by client.buffering.collectAsStateWithLifecycle()
                    val optionsOpen = quickMenu.isOpen(PlayerQuickMenu.PlaybackOptions)
                    TransportRow(
                        playing = playing,
                        buffering = buffering,
                        onPrevious = { client.dispatch(Command.Previous) },
                        onToggle = { if (optionsOpen) quickMenu.close() else client.dispatch(Command.TogglePlay) },
                        onNext = { client.dispatch(Command.Next) },
                        height = foldedTransport(transportHeight, fold()),
                        playPauseMenuOpen = optionsOpen,
                        playPauseModifier = Modifier
                            .holdSwipeMenuAnchor(quickMenu, PlayerQuickMenu.PlaybackOptions, enabled = quickMenusEnabled && !picking)
                            .semantics {
                                if (quickMenusEnabled && !picking) {
                                    onLongClick(playbackOptionsLabel) { quickMenu.openForTap(PlayerQuickMenu.PlaybackOptions); true }
                                }
                            },
                        modifier = pickHidden.padding(horizontal = PAGE_PADDING),
                    )
                },
                actions = {
                    PlayerActions(
                        mode = actionsMode,
                        onMode = onMode,
                        switcherOpen = queues,
                        onSwitchQueue = { queues = true },
                        onConnect = { handoff = true },
                        onMore = { openMenu(null, MenuPage.Main); Unit },
                        quickMenu = quickMenu,
                        quickMenusEnabled = quickMenusEnabled,
                        hasQuickDevices = deviceQuickItems.size > 1,
                        hasQuickSongActions = songActionQuickItems.isNotEmpty(),
                        // Folding away: fading as it slides off the bottom of the page.
                        modifier = Modifier
                            .graphicsLayer { alpha = (1f - 1.6f * fold()).coerceIn(0f, 1f) }
                            .navigationBarsPadding().padding(start = PAGE_PADDING, end = PAGE_PADDING, bottom = 16.dp),
                    )
                },
            )
        }
        Box(pickHidden) {
        PlayerArtwork(
            // The scene's cover: it changes with its layout and colours (the sheet's scene).
            coverArt = coverArt,
            title = track?.title,
            hero = hero,
            modeFraction = modeFraction,
            hidden = artworkHidden,
            scale = artworkScale,
            thumbMode = mode != PlayerMode.Artwork,
            onShowArtwork = { onMode(PlayerMode.Artwork) },
            onPreviewToggle = onPreviewToggle,
            immersive = immersive,
            carousel = carousel,
            neighbours = neighbours,
            neighbourLayouts = neighbourLayouts,
            mixTransition = mixTransition,
            mixProgress = mixProgress,
            mixLayouts = mixLayouts,
        )
        }
        // The handle over the artwork: over an immersive one (its colours following the artwork's
        // top, dark over a light top, not the controls below), and over a card's page while a skip
        // swipe can bring an artwork under it.
        val fg = immersive?.let { immersiveHeaderColor(it) } ?: LocalContentColor.current
        val scheme = MaterialTheme.colorScheme.copy(onSurface = fg, onSurfaceVariant = fg.copy(alpha = 0.8f))
        MaterialTheme(colorScheme = scheme) {
            androidx.compose.runtime.CompositionLocalProvider(LocalContentColor provides fg) {
                Box(
                    Modifier
                        .offset { IntOffset(0, -scroll.value) }
                        .graphicsLayer { alpha = if (immersive != null || carousel.offset != 0f) headerAlpha() else 0f }
                        .then(if (immersive == null) Modifier.clearAndSetSemantics { } else Modifier),
                ) { header() }
            }
        }
        // Picked queue entries: their drawer rises from the player's bottom over the controls, not
        // inside the queue's panel (a phone's leaves room for only a couple of rows).
        if (folding) app.hocket.ui.components.SelectionDrawer(Modifier.matchParentSize(), kinds = setOf(app.hocket.core.client.SelectionKind.QueueItems),
            onSelectAll = { scope.launch { app.hocket.ui.queue.selectUpcoming(client) }; Unit }, onPeekHeight = { drawerPeekPx = it })
        // Hold-or-swipe-up quick menus anchored to Play/Pause, Queue, Device switcher, More, and
        // Add to playlist, drawn above everything in the player so they never clip and stay in the
        // same pointer tree as the opening gesture.
        val deviceElsewhere = playingOn(remoteDevice()) != null
        HoldSwipeMenuOverlay(quickMenu, Modifier.matchParentSize(), edgePadding = PAGE_PADDING) { menuId ->
            playerQuickMenuSpec(
                menu = menuId as PlayerQuickMenu,
                queueShown = actionsMode == PlayerMode.Queue,
                deviceItems = deviceQuickItems,
                deviceElsewhere = deviceElsewhere,
                songActionItems = songActionQuickItems,
                addPlaylists = quickAddPlaylists,
            )
        }
    }
    if (handoff) HandoffSheet(onDismiss = { handoff = false; handoffPull?.dismiss(); handoffPull = null }, pull = handoffPull)
    if (queues) QueuesSheet(onDismiss = { queues = false })
    if (lyricsTiming) app.hocket.ui.lyrics.LyricsTimingSheet(onDismiss = { lyricsTiming = false })
    if (info) SongInfoSheet(onDismiss = { info = false }, onOpenAlbum = { info = false; onOpenAlbum(it) }, onOpenArtist = { info = false; onOpenArtist(it) })
    if (addTo && track != null) PlaylistPicker(Commands.tracks(listOf(track.ref)), onDismiss = { addTo = false })
}

/** The upright layout's column on a wide page (a tablet held upright): the artwork's largest size plus its margins and a little. */
private val TALL_MAX_WIDTH = 600.dp

/** The least width for the side-by-side layout (a landscape phone is about 700 dp and up). */
private val WIDE_MIN_WIDTH = 560.dp
/** In the side-by-side layout, the controls' column is at most this wide (centred in what the artwork leaves). */
private val WIDE_CONTROLS_MAX = 560.dp
/** The least page height for the artwork above the title in the side-by-side layout, and its largest size. */
private val ART_ABOVE_MIN_HEIGHT = 600.dp
private val ART_ABOVE_MAX = 280.dp
/** The gaps between the title, the seek bar, the transport and the actions in the side-by-side layout. */
private val WIDE_GAP = 20.dp

/** The page's side margins (everything aligns to them), the artwork's largest size and its vertical margin. */
internal val PAGE_PADDING = 20.dp
private val MAX_ART = 520.dp
private val ART_PAD = 8.dp
/** The band the line being sung takes above the title (`lyrics.playerLine`): the artwork moves up by it. In sp, as the line grows with the font. */
private val LYRIC_LINE_ROOM = 24.sp
/** The least room the mode area gets. */
private val MIN_AREA = 220.dp
/** The transport's height (the skip buttons are this square). */
private val TRANSPORT_HEIGHT = 84.dp
/** The transport's height folded under a scrolled queue, as a share of its own. */
private const val FOLDED_TRANSPORT = 0.66f
/** What the seek bar gives up as the controls fold (the room its times took). */
private val SEEK_FOLD = 20.dp
/** The transport's height [fold]ed (never below a touch target). */
private fun foldedTransport(height: Dp, fold: Float): Dp =
    androidx.compose.ui.unit.lerp(height, (height * FOLDED_TRANSPORT).coerceAtLeast(48.dp).coerceAtMost(height), fold.coerceIn(0f, 1f))
/** How far the queue scrolls to fold the controls away ([ControlsCollapse]). */
private val COLLAPSE_SCROLL = 160.dp

/** The least gaps above the transport and the action row (the seek bar's follows the title's: see [PlayerLayout]). */
private val TRANSPORT_GAP = 12.dp
private val ACTIONS_GAP = 16.dp

/**
 * The largest gap from the seek bar's times to the transport: the same as from the title block to
 * the seek bar. Past it, the controls stay packed at the bottom.
 */
private val MAX_GAP = 40.dp

/**
 * The page's layout: the header, the mode area at a card artwork's size (as large as the width
 * allows, up to [MAX_ART], shrinking on short screens but never below what [MIN_AREA] leaves; the
 * same whatever the artwork's style, so the controls never move between a card and an immersive
 * artwork, which takes the area's full width from the top of the page), then the controls:
 * the title, the seek bar, the transport and the actions. The gap from the title block's visual
 * bottom ([TitleBottom]: the stars, or the artist line) to the wave ([SeekWaveTop]) is the same as
 * from the times ([SeekTimesBaseline]) to the transport (unless that would bring the stars' touch
 * area onto the seek bar's); those and the gaps around the action row share what is left of
 * [minHeight] (on top of [TRANSPORT_GAP] and [ACTIONS_GAP]) up to [MAX_GAP]. Past that, the controls
 * stay packed at the bottom and the mode area takes the rest, the artwork centred in it
 * ([HeroGeometry.artTop]; an immersive artwork stays at the top, its continuation filling the gap:
 * [HeroGeometry.immersiveTop]; the room above it, under the status bar and the handle, is its top
 * strip).
 * The same in every mode: lyrics and the queue take the artwork's place, so nothing below moves when
 * the mode changes. Inside the page's vertical scroll, so it can be taller than the screen. The
 * artwork's side goes to [HeroGeometry.artSide].
 */
@Composable
private fun PlayerLayout(
    wide: Boolean,
    artAbove: Boolean,
    minHeight: Dp,
    hero: HeroGeometry,
    fold: () -> Float,
    foldedBottom: Dp,
    transportHeight: Dp,
    header: @Composable () -> Unit,
    area: @Composable () -> Unit,
    title: @Composable () -> Unit,
    seek: @Composable () -> Unit,
    transport: @Composable () -> Unit,
    actions: @Composable () -> Unit,
    lift: () -> Float = { 0f },
    liftTo: () -> Int = { 0 },
    above: @Composable () -> Unit = {},
    aboveRoom: Dp = 0.dp,
) {
    if (wide) PlayerLayoutWide(minHeight, hero, artAbove, header, area, title, seek, transport, actions)
    else PlayerLayoutTall(minHeight, hero, fold, foldedBottom, transportHeight, header, area, title, seek, transport, actions, lift, liftTo, above, aboveRoom)
}

@Composable
private fun PlayerLayoutTall(
    minHeight: Dp,
    hero: HeroGeometry,
    fold: () -> Float,
    foldedBottom: Dp,
    transportHeight: Dp,
    header: @Composable () -> Unit,
    area: @Composable () -> Unit,
    title: @Composable () -> Unit,
    seek: @Composable () -> Unit,
    transport: @Composable () -> Unit,
    actions: @Composable () -> Unit,
    lift: () -> Float,
    liftTo: () -> Int,
    above: @Composable () -> Unit,
    aboveRoom: Dp,
) {
    Layout(contents = listOf(header, area, title, seek, transport, actions, above)) { slots, constraints ->
        val k = fold().coerceIn(0f, 1f)
        val full = constraints.maxWidth
        // On a wide page (a tablet held upright) the controls (and a card's area) keep to a centred
        // column, so the seek bar and the buttons don't stretch edge to edge; an immersive artwork
        // still takes the page's full width.
        val w = minOf(full, TALL_MAX_WIDTH.roundToPx())
        val x0 = (full - w) / 2
        val areaW = if (hero.immersive) full else w
        val areaX = if (hero.immersive) 0 else x0
        val loose = Constraints(maxWidth = w)
        fun measure(i: Int) = slots[i].map { it.measure(loose) }
        val hp = slots[0].map { it.measure(Constraints(maxWidth = full)) }
        val tp = measure(2)
        val sp = measure(3)
        val xp = measure(4)
        val ap = measure(5)
        // Zero high, its bottom on the title row's top, in [aboveRoom]: a band between the artwork and
        // the title row, out of the artwork's share of the page (lyrics and the queue keep it).
        val bp = measure(6)
        val band = aboveRoom.roundToPx()
        fun height(p: List<Placeable>) = p.maxOfOrNull { it.height } ?: 0
        val hh = height(hp)
        // The title row less what its folding stars have taken off: the area gets that back.
        val titleFold = hero.titleFold.roundToInt()
        val th = height(tp) + titleFold
        val shNow = height(sp)
        val xhNow = height(xp)
        val ahNow = height(ap)
        // How far the title block's visual bottom and the wave are from their rows' edges.
        val below = tp.firstOrNull()?.get(TitleBottom)?.takeIf { it != AlignmentLine.Unspecified }?.let { height(tp) - it } ?: 0
        val wave = sp.firstOrNull()?.get(SeekWaveTop)?.takeIf { it != AlignmentLine.Unspecified } ?: 0
        val timesNow = sp.firstOrNull()?.get(SeekTimesBaseline)?.takeIf { it != AlignmentLine.Unspecified } ?: shNow
        // The page is laid out for the seek bar's and the transport's unfolded heights (the
        // artwork's size, the gaps), the fold only moving the room they give up. (The action row
        // and the times' baseline don't change with it.)
        val sh = if (shNow > 0) shNow + (SEEK_FOLD * k).roundToPx() else 0
        val xh = if (xhNow > 0) transportHeight.roundToPx() else 0
        val ah = ahNow
        val times = timesNow
        val gapX = if (xh > 0) TRANSPORT_GAP.roundToPx() else 0
        val gapA = if (ah > 0) ACTIONS_GAP.roundToPx() else 0
        // With a share s on each of the transport's and the actions' gaps and under the actions,
        // the times-to-transport gap is (sh - times) + gapX + s; the title-to-seek-bar gap matches
        // it: the seek bar sits c + s under the title row (never closer than touching).
        val c = if (sh > 0) (sh - times) + gapX - wave - below else 0
        val rest = sh + xh + ah + gapX + gapA
        val view = minHeight.roundToPx()
        val pad = ART_PAD.roundToPx()
        val minArea = MIN_AREA.roundToPx()
        val maxSide = minOf(w - 2 * PAGE_PADDING.roundToPx(), MAX_ART.roundToPx())
        // The same for a card and an immersive artwork: the controls never move between the two.
        val fullSide = (view - hh - th - rest - maxOf(c, 0) - 2 * pad).coerceIn(minOf(minArea - 2 * pad, maxSide), maxSide).coerceAtLeast(0)
        hero.headerHeight = hh.toFloat()
        val spare = (view - hh - (fullSide + 2 * pad) - th - rest).coerceAtLeast(0).toFloat()
        // Three shares, plus the seek bar's gap once it is above nothing (c + s > 0).
        val most = (MAX_GAP.toPx() - (sh - times) - gapX).coerceAtLeast(0f)
        val share = (if (c + spare / 3f > 0f) (spare - c) / 4f else spare / 3f).coerceIn(0f, most).roundToInt()
        val seekGap = maxOf(c + share, 0)
        // What the gaps leave goes to the mode area, above the controls.
        val fullExtra = (spare.roundToInt() - 3 * share - seekGap).coerceAtLeast(0)
        // The band comes out of the area alone, so the controls stay put: its spare room first, then
        // the artwork's size.
        val extra = (fullExtra - band).coerceAtLeast(0)
        val side = (fullSide - (band - (fullExtra - extra))).coerceAtLeast(0)
        hero.artSide = side.toFloat()
        val areaH = side + 2 * pad + extra
        // Centred in the area; with the band, as high as it was less all of the band (as far as the
        // top margin allows), not half of it.
        hero.artTop = (pad + (if (band > 0) (fullExtra / 2 - band).coerceIn(0, extra) else extra / 2)).toFloat()
        // An immersive artwork from the top of the area (under the status bar and the handle: the
        // room there is its top strip), raised only as far as it must be to end above the title.
        hero.immersiveTop = minOf(0, areaH - areaW).toFloat()
        // Folding ([fold]): the gaps close, the seek bar and the transport take their folded heights
        // and the action row leaves [foldedBottom]; the mode area grows by what they give up.
        val shareK = (share * (1f - k)).roundToInt()
        val seekGapK = (seekGap * (1f - k)).roundToInt()
        val gapAK = (gapA * (1f - k)).roundToInt()
        val ahK = androidx.compose.ui.util.lerp(ah, minOf(ah, foldedBottom.roundToPx()), k)
        val controls = seekGap + sh + gapX + share + xh + gapA + share + ah + share
        val controlsK = seekGapK + shNow + gapX + shareK + xhNow + gapAK + shareK + ahK + shareK
        val areaK = areaH + (controls - controlsK).coerceAtLeast(0)
        // Lifted ([lift], picking queue entries with a drawer [liftTo] px tall over the page's bottom):
        // the area runs on over the (faded) controls to the drawer's top; they stay where they are, under it.
        val l = lift().coerceIn(0f, 1f)
        val peek = liftTo()
        val areaL = if (l > 0f && peek > 0) androidx.compose.ui.util.lerp(areaK, maxOf(areaK, view - peek - hh - band - titleFold), l) else areaK
        val mp = slots[1].map { it.measure(Constraints.fixed(areaW, areaL + band + titleFold)) }
        val titleTop = hh + areaK + band + titleFold
        val seekTop = hh + areaK + band + th + seekGapK
        val transportTop = seekTop + shNow + gapX + shareK
        val actionsTop = transportTop + xhNow + gapAK + shareK
        layout(full, maxOf(actionsTop + ahK + shareK, view)) {
            hp.forEach { it.place(0, 0) }
            // Lifted, the area goes over the controls it covers (it takes their touches).
            if (l > 0f) {
                bp.forEach { it.place(x0, titleTop) }
                tp.forEach { it.place(x0, titleTop) }
                sp.forEach { it.place(x0, seekTop) }
                xp.forEach { it.place(x0, transportTop) }
            }
            mp.forEach { it.place(areaX, hh) }
            if (l <= 0f) {
                bp.forEach { it.place(x0, titleTop) }
                tp.forEach { it.place(x0, titleTop) }
                sp.forEach { it.place(x0, seekTop) }
                xp.forEach { it.place(x0, transportTop) }
            }
            // Folded all the way, the action row is gone (off the page, out of reach).
            if (k < 1f) ap.forEach { it.place(x0, actionsTop) }
        }
    }
}

/**
 * The landscape layout: the header across the top, the mode area on the start side as a square as
 * tall as the page allows (lyrics and the queue take its place, as in [PlayerLayout], the artwork then
 * small beside the title), and the controls stacked in a column beside it, centred on the page's
 * height. [HeroGeometry.artSide] is the square's side; nothing is immersive here (the sheet keeps an
 * immersive artwork to portrait shapes).
 */
@Composable
private fun PlayerLayoutWide(
    minHeight: Dp,
    hero: HeroGeometry,
    artAbove: Boolean,
    header: @Composable () -> Unit,
    area: @Composable () -> Unit,
    title: @Composable () -> Unit,
    seek: @Composable () -> Unit,
    transport: @Composable () -> Unit,
    actions: @Composable () -> Unit,
) {
    // Where the artwork lands above the title in a non-artwork mode ([artAbove]); empty itself.
    val artSlot = @Composable { if (artAbove) Box(Modifier.onGloballyPositioned { hero.small = hero.measure(it) }) }
    Layout(contents = listOf(header, area, title, seek, transport, actions, artSlot)) { slots, constraints ->
        val w = constraints.maxWidth
        val view = minHeight.roundToPx()
        val margin = PAGE_PADDING.roundToPx()
        val pad = ART_PAD.roundToPx()
        val hp = slots[0].map { it.measure(Constraints(maxWidth = w)) }
        val hh = hp.maxOfOrNull { it.height } ?: 0
        val avail = (view - hh).coerceAtLeast(0)
        // The square: as tall as the page below the header allows, at most half the width.
        val side = minOf(avail - 2 * pad - margin, w / 2 - 2 * margin).coerceAtLeast(0)
        val areaW = side + 2 * margin
        hero.artSide = side.toFloat()
        hero.headerHeight = hh.toFloat()
        val restW = w - areaW
        val colW = minOf(restW, WIDE_CONTROLS_MAX.roundToPx())
        val colX = areaW + (restW - colW) / 2
        val col = Constraints(maxWidth = colW)
        val tp = slots[2].map { it.measure(col) }
        val sp = slots[3].map { it.measure(col) }
        val xp = slots[4].map { it.measure(col) }
        val ap = slots[5].map { it.measure(col) }
        fun height(p: List<Placeable>) = p.maxOfOrNull { it.height } ?: 0
        val th = height(tp)
        val sh = height(sp)
        val xh = height(xp)
        val ah = height(ap)
        // The gaps share what the column leaves on a short page (a phone on its side), down to 8 dp.
        val gap = ((avail - th - sh - xh - ah) / 3).coerceIn(8.dp.roundToPx(), WIDE_GAP.roundToPx())
        val rest = th + gap + sh + gap + xh + gap + ah
        // The artwork above the title (a non-artwork mode): as large as the column and the page
        // leave, up to [ART_ABOVE_MAX]; its room opens with the mode, the column staying centred.
        val artSide = if (artAbove) minOf(ART_ABOVE_MAX.roundToPx(), colW - 2 * margin, avail - rest - gap - 2 * margin).coerceAtLeast(0) else 0
        val artRoom = if (artSide > 0) ((artSide + gap) * hero.modeFraction().coerceIn(0f, 1f)).roundToInt() else 0
        val artP = slots[6].map { it.measure(Constraints.fixed(artSide, artSide)) }
        val block = artRoom + rest
        val top = hh + ((avail - block) / 2).coerceAtLeast(0)
        val areaH = maxOf(avail, block)
        hero.artTop = ((areaH - side) / 2).toFloat()
        hero.immersiveTop = 0f
        val mp = slots[1].map { it.measure(Constraints.fixed(areaW, areaH)) }
        layout(w, maxOf(hh + areaH, view)) {
            hp.forEach { it.place(0, 0) }
            mp.forEach { it.place(0, hh) }
            var y = top + artRoom
            artP.forEach { it.place(colX + margin, y - artSide - gap) }
            tp.forEach { it.place(colX, y) }
            y += th + gap
            sp.forEach { it.place(colX, y) }
            y += sh + gap
            xp.forEach { it.place(colX, y) }
            y += xh + gap
            ap.forEach { it.place(colX, y) }
        }
    }
}

/**
 * The sheet's drag handle (Material's bottom sheet handle) under the status bar. A tap closes the
 * player, as the handle of a modal bottom sheet does; dragging anywhere on the page moves it.
 */
@Composable
private fun PlayerHandle(onCollapse: () -> Unit) {
    val label = stringResource(R.string.player_collapse)
    Box(Modifier.fillMaxWidth().statusBarsPadding().height(HANDLE_AREA), contentAlignment = Alignment.Center) {
        Box(
            Modifier
                .size(width = 64.dp, height = HANDLE_AREA)
                .clip(RoundedCornerShape(16.dp))
                .clickable(onClickLabel = label, role = Role.Button, onClick = onCollapse)
                .semantics { contentDescription = label }
                .testTag("player.collapse"),
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size(width = 32.dp, height = 4.dp).clip(CircleShape).background(LocalContentColor.current.copy(alpha = 0.4f)))
        }
    }
}

private val HANDLE_AREA = 48.dp

/**
 * The mode area: empty in artwork mode (the one artwork is drawn over it), else Lyrics or the Queue
 * in the artwork's slot ([ModeSlot]), crossfading with a slight grow as the artwork shrinks away.
 * Its bounds go to [hero] (the big artwork sits at their top). Lists fade out at the slot's top and
 * bottom edges.
 */
@Composable
private fun ModeArea(mode: PlayerMode, hero: HeroGeometry, lyricsVisible: Boolean, queueModifier: Modifier = Modifier, queueDrawer: Boolean = false) {
    val reduced = LocalReducedMotion.current
    Box(Modifier.fillMaxSize().onGloballyPositioned { hero.area = hero.measure(it) }) {
        AnimatedContent(
            targetState = mode,
            transitionSpec = {
                if (reduced) fadeIn(tween(0)) togetherWith fadeOut(tween(0))
                else (fadeIn(tween(220, delayMillis = 60)) + scaleIn(tween(260, delayMillis = 60), initialScale = 0.96f)) togetherWith fadeOut(tween(120))
            },
            label = "playerMode",
            modifier = Modifier.fillMaxSize(),
        ) { m ->
            when (m) {
                PlayerMode.Artwork, PlayerMode.About -> Spacer(Modifier.fillMaxSize())
                // The rows' own 16 dp start padding plus 4 dp: aligned with the page's 20 dp margins.
                PlayerMode.Queue -> ModeSlot {
                    QueueList(Modifier.fillMaxSize().then(queueModifier), contentPadding = PaddingValues(horizontal = PAGE_PADDING - 16.dp), controlsAtBottom = true, listModifier = Modifier.fadingEdges(top = 32.dp, bottom = 0.dp), selectionDrawer = queueDrawer)
                }
                PlayerMode.Lyrics -> ModeSlot { LyricsPage(visible = lyricsVisible, modifier = Modifier.fillMaxSize(), embedded = true, listModifier = Modifier.fadingEdges(top = LYRICS_FADE, bottom = LYRICS_FADE_BOTTOM)) }
            }
        }
    }
}

/**
 * Where lyrics and the queue sit: the artwork's slot (its top, down to the title row, which gives it
 * the room its folded stars took; the same with an immersive artwork), across the page's full width, straight
 * on the player's backdrop with no container. Content is clipped to the slot; the lists fade at its
 * edges.
 */
@Composable
private fun ModeSlot(content: @Composable () -> Unit) {
    Box(
        Modifier
            .fillMaxSize()
            .layout { measurable, constraints ->
                val w = constraints.maxWidth
                val h = constraints.maxHeight
                val pad = ART_PAD.roundToPx()
                // The artwork's height plus whatever the title row's folded stars gave the area.
                val sh = h - 2 * pad
                val p = measurable.measure(Constraints.fixed(w, sh.coerceAtLeast(0)))
                layout(w, h) { p.place(0, pad) }
            }
            .clipToBounds()
            .testTag("player.panel"),
    ) { content() }
}

/** How far the lyric lines fade in and out at the slot's top and bottom. */
private val LYRICS_FADE = 72.dp
// The focused line sits near the top (`LyricsList` scrolls it 220 px in), so only the bottom, where
// the upcoming lines run out, has room for a longer fade (#34).
private val LYRICS_FADE_BOTTOM = 128.dp

/**
 * Content scrolling out of the mode slot fades at its top and bottom edges instead of being cut:
 * over [top] and [bottom] (the lyrics' big lines need the longer fade to dissolve rather than be
 * sliced by the slot's edge).
 */
private fun Modifier.fadingEdges(top: Dp = 20.dp, bottom: Dp = 28.dp): Modifier = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        val top = top.toPx().coerceAtLeast(1f)
        val bottom = bottom.toPx().coerceAtLeast(1f)
        // Eased: mostly gone over the outer half, so a line there dissolves rather than reads cut.
        drawRect(Brush.verticalGradient(0f to Color.Transparent, 0.5f to Color.Black.copy(alpha = 0.3f), 1f to Color.Black, startY = 0f, endY = top), blendMode = BlendMode.DstIn, size = size.copy(height = top))
        drawRect(Brush.verticalGradient(0f to Color.Black, 0.5f to Color.Black.copy(alpha = 0.3f), 1f to Color.Transparent, startY = size.height - bottom, endY = size.height), blendMode = BlendMode.DstIn, topLeft = Offset(0f, size.height - bottom), size = size.copy(height = bottom))
    }

/** The title row ([TitleRow]), or what to do when nothing is queued. */
@Composable
private fun PlayerTitle(mode: PlayerMode, hero: HeroGeometry, showRating: Boolean, carousel: SkipCarousel, neighbours: Neighbours, thumbInRow: Boolean, onInfo: () -> Unit, onAddTo: () -> Unit, addToModifier: Modifier = Modifier, shown: () -> Boolean) {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val track = entry?.track
    Column(Modifier.fillMaxWidth().padding(horizontal = PAGE_PADDING)) {
        if (track == null) {
            Column(Modifier.fillMaxWidth().padding(vertical = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(stringResource(R.string.empty_queue_title), style = MaterialTheme.typography.headlineSmall)
                Text(stringResource(R.string.empty_queue_body), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
            }
        } else {
            TitleRow(track, compact = mode != PlayerMode.Artwork, hero, showRating, carousel, neighbours, thumbInRow, onInfo, onAddTo, addToModifier, shown)
        }
    }
}

/**
 * The device holding the transport lease (playing), when it is another one we know of. Not when
 * nobody holds it (a cold start with a restored queue, or after Stop), nor when the lease still
 * names this device or one that is gone (a stale lease that has not lapsed yet): this device is
 * then simply not playing.
 */
@Composable
private fun remoteDevice(): DeviceInfo? {
    val client = LocalCoreClient.current
    val owns by client.ownsTransport.collectAsStateWithLifecycle()
    val devices by client.devices.collectAsStateWithLifecycle()
    val transport by client.transport.collectAsStateWithLifecycle()
    val owner = transport.lease.owner ?: return null
    if (owns) return null
    return devices.firstOrNull { it.id == owner && !it.isSelf }
}

/**
 * Where playback is heard, when that isn't this phone: another device ("Pixel"), another device's
 * Cast receiver ("Pixel → Living Room TV"), or this phone's Cast receiver.
 */
@Composable
private fun playingOn(remote: DeviceInfo?): String? {
    val client = LocalCoreClient.current
    val transport by client.transport.collectAsStateWithLifecycle()
    val cast by CastDevices.state.collectAsStateWithLifecycle()
    val owns by client.ownsTransport.collectAsStateWithLifecycle()
    val renderer = transport.renderer
    return when {
        remote != null && renderer != null -> stringResource(R.string.handoff_device_to_renderer, remote.name, renderer)
        remote != null -> remote.name
        // This phone's receiver, while this phone plays (a session can outlast a handoff away).
        owns -> cast.active?.name
        else -> null
    }
}

/** The wavy seek bar with elapsed and remaining time, and the status line between them ([SeekStatus]). */
@Composable
private fun PlayerSeek(position: () -> Long, fold: () -> Float = { 0f }, shown: () -> Boolean = { true }) {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val playing by client.isPlaying.collectAsStateWithLifecycle()
    val reducedMotion = LocalReducedMotion.current
    val track = entry?.track ?: return
    val syncing = rememberConnectSyncing()
    val saver by client.batterySaver.collectAsStateWithLifecycle()
    Column(
        Modifier
            .fillMaxWidth()
            // Folding: the times fade out and the bar gives up the room they sat in (clipped there,
            // so its touch area doesn't reach the gaps between the transport's buttons).
            .clipToBounds()
            .layout { m, c ->
                val p = m.measure(c)
                layout(p.width, p.height - (SEEK_FOLD * fold().coerceIn(0f, 1f)).roundToPx()) { p.place(0, 0) }
            }
            .padding(horizontal = PAGE_PADDING)
            .graphicsLayer { alpha = if (syncing) CONNECT_SYNC_ALPHA else 1f },
    ) {
        WavySeekBar(position = position, durationMs = track.durationMs.toLong(), playing = playing && !reducedMotion, onSeek = { client.dispatch(Commands.seekTo(it)) },
            stillWave = saver.has(app.hocket.core.api.SaverFeature.StillSeekWave), advancing = playing, centre = { SeekStatus() }, timesFold = fold, shown = shown())
    }
}

/**
 * The line being sung (`lyrics.playerLine`), centred just above the title in the band the layout
 * keeps for it; zero high, so nothing moves as lines come and go. Gone as the mode leaves the artwork.
 * Tapping it opens the lyrics ([onOpen]).
 */
@Composable
private fun AboveTitleLine(visible: Boolean, modeFraction: () -> Float, onOpen: () -> Unit) {
    PlayerLyricLine(
        visible = visible,
        onClick = onOpen,
        textStyle = TextStyle(fontSize = 20.sp, lineHeight = 25.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center),
        color = LocalContentColor.current,
        // A little into the title row's top margin: midway between a card's bottom edge and the title.
        modifier = Modifier.fillMaxWidth().padding(horizontal = PAGE_PADDING).offset { IntOffset(0, 8.dp.roundToPx()) },
        alpha = { (1f - 2f * modeFraction()).coerceIn(0f, 1f) },
    )
}

/**
 * One line between the times: a problem (the error colour) first; else "Playing on <device>" in the
 * accent colour, only while another device holds the lease; else the sleep timer, or autoplay's
 * reason for this song. Nothing otherwise. Zero high, centred on the times' centre line: its style
 * is taller than the times', so as a status came and went the row (and the page round it) would move.
 */
@Composable
private fun SeekStatus() {
    Box(
        Modifier.layout { m, c ->
            val p = m.measure(c.copy(minHeight = 0, maxHeight = Constraints.Infinity))
            layout(p.width, 0) { p.place(0, -p.height / 2) }
        },
        contentAlignment = Alignment.Center,
    ) { SeekStatusLine() }
}

@Composable
private fun SeekStatusLine() {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val playerNotice by client.playerNotice.collectAsStateWithLifecycle()
    val sleep by client.sleepTimer.collectAsStateWithLifecycle()
    val notice = playerNoticeText(playerNotice)
    val remote = remoteDevice()
    val target = playingOn(remote)
    val style = MaterialTheme.typography.labelLarge
    @Composable fun line(text: String, color: Color, tag: String, weight: FontWeight? = null) =
        Text(text, style = style, color = color, fontWeight = weight, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center, modifier = Modifier.testTag(tag))
    when {
        notice != null -> line(notice, MaterialTheme.colorScheme.error, "player.notice")
        target != null -> line(stringResource(R.string.player_playing_on, target), MaterialTheme.colorScheme.primary, "player.playingOn", FontWeight.Bold)
        sleep != null -> {
            val t = sleep!!
            line(t.endsAt?.let { stringResource(R.string.sleep_active, formatClock((it - System.currentTimeMillis()).toLong().coerceAtLeast(0))) } ?: stringResource(R.string.sleep_active_end_of_track), MaterialTheme.colorScheme.onSurfaceVariant, "player.sleepLine")
        }
        else -> (entry?.item?.source as? QueueSource.Autoplay)?.let { line(stringResource(R.string.player_autoplay_reason, it.data.reason), MaterialTheme.colorScheme.tertiary, "player.autoplayReason") }
    }
}

/**
 * The title and the artist line (two targets, both opening the song's details, [SongInfoSheet]),
 * the star rating under them (when [showRating]), and
 * add to playlist (a tonal round button). The title's target takes the row's top margin and the
 * artist's reaches 48 dp down where nothing is below it (the stars in artwork mode leave it its line,
 * with Compose's touch slop round it). In a non-artwork mode a thumbnail slot opens at the start of
 * the row (its width follows [HeroGeometry.modeFraction] in the layout phase); the one artwork lands
 * in it. The thumbnail is 48 dp with the title and artist centred on it (or, where they span more,
 * from the title's cap height to the artist's baseline). The stars show in artwork mode only,
 * folding away with the mode change ([HeroGeometry.titleFold]: the mode area takes the room, so
 * nothing below moves). While the artwork is swiped, the neighbour's title, artist and rating
 * crossfade in with the swipe.
 */
@Composable
private fun TitleRow(track: TrackSummary, compact: Boolean, hero: HeroGeometry, showRating: Boolean, carousel: SkipCarousel, neighbours: Neighbours, thumbInRow: Boolean, onInfo: () -> Unit, onAddTo: () -> Unit, addToModifier: Modifier = Modifier, shown: () -> Boolean) {
    val client = LocalCoreClient.current
    val infoLabel = stringResource(R.string.player_about_title)
    val trackDesc = stringResource(R.string.player_track_a11y, track.title, track.artist ?: stringResource(R.string.unknown_artist))
    val previous = neighbours.previous?.track
    val capHeight = rememberCapHeightPx(MaterialTheme.typography.headlineSmallEmphasized.fontSize)
    // The thumbnail's side as the last layout worked it out (it follows the title and artist lines'
    // metrics, which change only with the font scale).
    var thumbSide by remember { mutableIntStateOf(0) }
    // The stars show in artwork mode only: they fade and fold away as the artwork flies to the
    // thumbnail (and stay composed until that has finished).
    val starsLeft by remember(hero) { derivedStateOf { hero.modeFraction() < 1f } }
    // The title scrolls when it does not fit, but not while the artwork is being swiped.
    val swiping by remember(carousel) { derivedStateOf { carousel.fraction() != 0f } }
    Layout(
        contents = listOf(
            {
                // The thumbnail slot (the one artwork lands in it); empty itself. (Not where the
                // artwork goes above the title instead: [PlayerLayoutWide].)
                Box(if (thumbInRow) Modifier.onGloballyPositioned { hero.small = hero.measure(it) } else Modifier)
            },
            {
                Box(Modifier.fillMaxWidth()) {
                    Column(Modifier.fillMaxWidth().graphicsLayer { alpha = outgoingAlpha(carousel.fraction()) }) {
                        // The page's heading and a polite live region: it changes once per track, so a
                        // track change is announced once (never the position). A tap opens the details.
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .clickable(onClickLabel = infoLabel, role = Role.Button, onClick = onInfo)
                                .semantics(mergeDescendants = true) { heading(); liveRegion = LiveRegionMode.Polite; contentDescription = trackDesc }
                                .testTag("player.title")
                                .padding(top = 16.dp),
                        ) { MarqueeText(track.title, titleStyle(), running = !swiping, shown = shown) }
                        // The artist line: a second target for the song's details.
                        Box(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = if (showRating && !compact) 0.dp else 48.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .clickable(onClickLabel = infoLabel, role = Role.Button, onClick = onInfo)
                                .testTag("player.artistLine"),
                        ) { ArtistLine(track, tagged = true, running = !swiping, shown = shown) }
                    }
                    // The neighbours' lines, faded in as the artwork is swiped towards them.
                    for ((neighbour, sign) in listOf(previous to 1f, neighbours.next?.track to -1f)) {
                        if (neighbour == null || neighbour === track) continue
                        Column(Modifier.matchParentSize().graphicsLayer { alpha = incomingAlpha(carousel.fraction() * sign) }.clearAndSetSemantics { }) {
                            Text(neighbour.title, style = titleStyle(), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 16.dp))
                            ArtistLine(neighbour, tagged = false)
                        }
                    }
                }
            },
            {
                if (showRating && (!compact || starsLeft)) {
                    val tint = MaterialTheme.colorScheme.primary
                    val emptyTint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f)
                    // Folding away with the mode change.
                    Box(Modifier.graphicsLayer { alpha = (1f - 2f * hero.modeFraction()).coerceIn(0f, 1f) }) {
                        // The neighbours' ratings, handing over with their title and artist as the
                        // artwork is swiped, so the new rating is already showing when the skip lands.
                        // Under the current stars, which keep the touches.
                        for ((neighbour, sign) in listOf(previous to 1f, neighbours.next?.track to -1f)) {
                            if (neighbour == null || neighbour === track) continue
                            RatingStars(
                                neighbour.rating.toInt(),
                                onRate = {},
                                starSize = STAR_SIZE,
                                spacing = 8.dp,
                                tint = tint,
                                emptyTint = emptyTint,
                                verticalAlignment = Alignment.Top,
                                modifier = Modifier
                                    .clearAndSetSemantics { }
                                    .graphicsLayer { alpha = incomingAlpha(carousel.fraction() * sign) },
                            )
                        }
                        RatingStars(
                            track.rating.toInt(),
                            onRate = { client.dispatch(Commands.rateTrack(track.ref, it)) },
                            starSize = STAR_SIZE,
                            spacing = 8.dp,
                            tint = tint,
                            emptyTint = emptyTint,
                            // The stars at the top of their 48 dp touch row, which hangs below them.
                            verticalAlignment = Alignment.Top,
                            modifier = Modifier
                                .then(if (compact) Modifier.clearAndSetSemantics { } else Modifier)
                                .graphicsLayer { alpha = outgoingAlpha(carousel.fraction()) },
                        )
                    }
                }
            },
            {
                FilledTonalIconButton(onClick = onAddTo, shapes = IconButtonDefaults.shapes(), modifier = Modifier.size(48.dp).then(addToModifier).testTag("player.addToPlaylist")) {
                    Icon(HocketIcons.AutoMirrored.Filled.PlaylistAdd, stringResource(R.string.player_add_to_playlist))
                }
            },
        ),
        modifier = Modifier.fillMaxWidth(),
    ) { (thumbSlot, text, stars, add), constraints ->
        val w = constraints.maxWidth
        val f = hero.modeFraction()
        val gap = THUMB_GAP.roundToPx()
        val addGap = 12.dp.roundToPx()
        val a = add.first().measure(Constraints())
        // The thumbnail's width opens with the mode (it lands as the mode animates).
        val side0 = thumbSide.takeIf { it > 0 } ?: HeroGeometry.SMALL_SIZE.roundToPx()
        val reserve = if (thumbInRow) ((side0 + gap) * f).roundToInt() else 0
        val textW = (w - reserve - addGap - a.width).coerceAtLeast(0)
        val t = text.first().measure(Constraints(minWidth = textW, maxWidth = textW))
        val sp = stars.firstOrNull()?.measure(Constraints(maxWidth = textW))
        // The title + artist pair: from the title's cap height to the artist's baseline. The
        // thumbnail (at least [THUMB_MIN]; large fonts on narrow screens cap it at a share of the
        // row) and the add button are centred on it, in every mode.
        val first = t[FirstBaseline]
        val last = t[LastBaseline]
        val capTop = if (first == AlignmentLine.Unspecified) 0 else (first - capHeight).roundToInt().coerceAtLeast(0)
        val baseline = if (last == AlignmentLine.Unspecified) t.height else last
        val span = baseline - capTop
        val side = span.coerceIn(THUMB_MIN.roundToPx(), minOf(THUMB_MAX.roundToPx(), (w * THUMB_MAX_SHARE).roundToInt()))
        if (side != thumbSide) thumbSide = side
        val thumb = thumbSlot.first().measure(Constraints.fixed(side, side))
        val centre = capTop + span / 2
        // The block's visual bottom: the star glyphs' bottoms in artwork mode (when rated), else the
        // artist's baseline; it moves from one to the other as the stars fold away with the mode.
        val artistBottom = t[ArtistBottom].takeIf { it != AlignmentLine.Unspecified } ?: t.height
        val starsTop = artistBottom + STAR_GAP.roundToPx()
        val glyphs = starsTop + STAR_GLYPH_BOTTOM.roundToPx()
        val full = if (showRating) glyphs else baseline
        val bottom = lerpF(full.toFloat(), baseline.toFloat(), f).roundToInt()
        // What hangs below that line (the same in every mode, so the line does not move): the
        // stars' touch row, the artist's descenders, the button and the thumbnail.
        val below = maxOf(
            if (showRating) starsTop + 48.dp.roundToPx() - glyphs else 0,
            t.height - baseline,
            centre + (a.height + 1) / 2 - baseline,
            centre + (side + 1) / 2 - baseline,
        )
        val top = minOf(0, centre - a.height / 2, centre - side / 2)
        val h = bottom - top + below
        // What the folding stars have taken off the row: the mode area takes it, so nothing below moves.
        hero.titleFold = (full - bottom).toFloat()
        layout(w, h, mapOf(TitleBottom to bottom - top)) {
            thumb.place(0, centre - side / 2 - top)
            t.place(reserve, -top)
            sp?.place(reserve, starsTop - top)
            a.place(w - a.width, centre - a.height / 2 - top)
        }
    }
}

/** The title block's visual bottom ([TitleRow]): the star glyphs' bottoms, or the artist's baseline. */
private val TitleBottom = HorizontalAlignmentLine(::maxOf)

/** The stars' size in the title block. */
private val STAR_SIZE = 20.dp
/** Where the star glyphs end in their [STAR_SIZE] icons (the star's points reach 21 of 24 units). */
private val STAR_GLYPH_BOTTOM = 17.5.dp
/** The room between the artist line's box and the stars' icons (about 8 dp from its descenders to the star glyphs). */
private val STAR_GAP = 1.dp
/** The gap between the thumbnail and the text, and the thumbnail's bounds (it follows the text block). */
private val THUMB_GAP = 14.dp
private val THUMB_MIN = 48.dp
private val THUMB_MAX = 96.dp
/** The thumbnail's largest share of the row's width (keeps room for the text at large font sizes). */
private const val THUMB_MAX_SHARE = 0.22f

/** The cap height (px) of the system sans-serif, bold, at [fontSize]: where a title's letters start. */
@Composable
private fun rememberCapHeightPx(fontSize: androidx.compose.ui.unit.TextUnit): Float {
    val px = with(LocalDensity.current) { fontSize.toPx() }
    return remember(px) {
        val paint = android.graphics.Paint().apply {
            typeface = android.graphics.Typeface.create(android.graphics.Typeface.SANS_SERIF, android.graphics.Typeface.BOLD)
            textSize = px
        }
        val bounds = android.graphics.Rect()
        paint.getTextBounds("H", 0, 1, bounds)
        -bounds.top.toFloat()
    }
}

/** The current song's lines while the artwork is swiped [f] of the way to a neighbour: gone by half way. */
private fun outgoingAlpha(f: Float): Float = (1f - 2f * abs(f)).coerceIn(0f, 1f)

/** A neighbour's lines at [f] (towards it, 0..1): in over the second half, so the two never overlap. */
private fun incomingAlpha(f: Float): Float = (2f * f - 1f).coerceIn(0f, 1f)

/** The title's style: the emphasized headline, extra bold. */
@Composable
private fun titleStyle() = MaterialTheme.typography.headlineSmallEmphasized.copy(fontWeight = FontWeight.ExtraBold)

/** The artist line: the track's artist string as given (muted, one line; the playing track's scrolls when too long). */
@Composable
private fun ArtistLine(track: TrackSummary, tagged: Boolean, running: Boolean = false, shown: () -> Boolean = { true }) {
    val text = track.artist ?: stringResource(R.string.unknown_artist)
    val style = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurfaceVariant)
    val modifier = Modifier
        .layout { m, c ->
            val p = m.measure(c)
            layout(p.width, p.height, mapOf(ArtistBottom to p.height)) { p.place(0, 0) }
        }
    // The playing track's artists scroll like its title rather than being cut short (#17); a
    // neighbour's line (shown only mid-swipe) keeps the ellipsis.
    if (tagged) Box(modifier) { MarqueeText(text, style, running, shown, marqueeTag = "player.artist.marquee", textTag = "player.artist") }
    else Text(text, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = modifier)
}

/** The bottom of the artist line's text (its target can reach further down): the stars go under it. */
private val ArtistBottom = HorizontalAlignmentLine(::minOf)

/**
 * One line of [text] that, when it does not fit, scrolls (a marquee): after [MARQUEE_DELAY_MS] one
 * slow pass ([MARQUEE_SPEED]) brings the text round to where it started, then it pauses and goes
 * again, the edges fading softly (the start edge only while the text is away from it). It holds
 * still while not [running] (the artwork being swiped), and does not scroll at all with reduced
 * motion: an ellipsis then. The whole text is in
 * the semantics either way. While not [shown] (the collapsed sheet's transparent page) it pauses
 * where it is, and goes on from there once it shows again.
 */
@Composable
private fun MarqueeText(text: String, style: androidx.compose.ui.text.TextStyle, running: Boolean, shown: () -> Boolean = { true }, marqueeTag: String = "player.title.marquee", textTag: String? = null) {
    val textModifier = if (textTag != null) Modifier.testTag(textTag) else Modifier
    if (LocalReducedMotion.current) {
        Text(text, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = textModifier)
        return
    }
    val density = LocalDensity.current
    val spacing = with(density) { MARQUEE_SPACING.roundToPx() }
    val speed = with(density) { MARQUEE_SPEED.toPx() }
    val fade = with(density) { MARQUEE_FADE.toPx() }
    val offset = remember(text) { Animatable(0f) }
    var textWidth by remember(text) { mutableIntStateOf(0) }
    var boxWidth by remember { mutableIntStateOf(0) }
    val overflows = textWidth > boxWidth && boxWidth > 0
    val currentShown by rememberUpdatedState(shown)
    LaunchedEffect(text, overflows, running) {
        offset.snapTo(0f)
        if (!overflows || !running) return@LaunchedEffect
        val distance = (textWidth + spacing).toFloat()
        val passMs = distance / speed * 1000
        val cycleMs = MARQUEE_DELAY_MS + passMs
        val origin = android.os.SystemClock.uptimeMillis()
        // Hidden, it draws no frames; shown again, it picks up where its wait-and-pass cycle,
        // counted from the start, has got to, as if it had been running all along.
        snapshotFlow { currentShown() }.collectLatest { visible ->
            if (!visible) return@collectLatest
            val t = (android.os.SystemClock.uptimeMillis() - origin) % cycleMs
            var wait = 0L
            if (t < MARQUEE_DELAY_MS) {
                offset.snapTo(0f)
                wait = (MARQUEE_DELAY_MS - t).roundToLong()
            } else {
                offset.snapTo((t - MARQUEE_DELAY_MS) / passMs * distance)
            }
            while (true) {
                if (wait > 0) kotlinx.coroutines.delay(wait)
                offset.animateTo(distance, tween(((distance - offset.value) / speed * 1000).roundToInt(), easing = LinearEasing))
                offset.snapTo(0f)
                wait = MARQUEE_DELAY_MS
            }
        }
    }
    Layout(
        content = { Text(text, style = style, maxLines = 1, softWrap = false, modifier = textModifier) },
        modifier = Modifier
            .fillMaxWidth()
            .then(if (overflows) Modifier.testTag(marqueeTag) else Modifier)
            .clipToBounds()
            .graphicsLayer {
                compositingStrategy = if (overflows) CompositingStrategy.Offscreen else CompositingStrategy.Auto
            }
            .drawWithContent {
                drawContent()
                if (!overflows) return@drawWithContent
                // The copy that follows the text round.
                translate(left = textWidth + spacing.toFloat()) { this@drawWithContent.drawContent() }
                val start = (offset.value / fade).coerceIn(0f, 1f)
                if (start > 0f) {
                    drawRect(Brush.horizontalGradient(0f to Color.Black.copy(alpha = 1f - start), 1f to Color.Black, startX = 0f, endX = fade), size = size.copy(width = fade), blendMode = BlendMode.DstIn)
                }
                drawRect(Brush.horizontalGradient(0f to Color.Black, 1f to Color.Transparent, startX = size.width - fade, endX = size.width), topLeft = Offset(size.width - fade, 0f), size = size.copy(width = fade), blendMode = BlendMode.DstIn)
            },
    ) { measurables, constraints ->
        val p = measurables.first().measure(constraints.copy(minWidth = 0, maxWidth = Constraints.Infinity))
        val w = if (constraints.hasBoundedWidth) constraints.maxWidth else p.width
        if (p.width != textWidth) textWidth = p.width
        if (w != boxWidth) boxWidth = w
        layout(w, p.height, mapOf(FirstBaseline to p[FirstBaseline], LastBaseline to p[LastBaseline])) {
            p.placeWithLayer(0, 0) { translationX = -offset.value }
        }
    }
}

/** The title marquee's wait before each pass, its speed, the gap before the text comes round, and its edge fades. */
private const val MARQUEE_DELAY_MS = 1_800L
private val MARQUEE_SPEED = 30.dp
private val MARQUEE_SPACING = 48.dp
private val MARQUEE_FADE = 16.dp

/**
 * The row under the transport (#40): the queue's name as a split button (the name opens the queue,
 * filled with the accent while it is shown; the chevron opens the queue switcher; holding or
 * swiping up on either opens a quick-switch menu of recent queues), the device switcher
 * ([DeviceButton]), lyrics (a toggle, filled while shown) and the song menu.
 */
@Composable
private fun PlayerActions(
    mode: PlayerMode,
    onMode: (PlayerMode) -> Unit,
    switcherOpen: Boolean,
    onSwitchQueue: () -> Unit,
    onConnect: () -> Unit,
    onMore: () -> Unit,
    quickMenu: HoldSwipeMenuState,
    quickMenusEnabled: Boolean,
    hasQuickDevices: Boolean,
    hasQuickSongActions: Boolean,
    modifier: Modifier = Modifier,
) {
    val client = LocalCoreClient.current
    val queue by client.queue.collectAsStateWithLifecycle()
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val name = queue.contextLabel?.takeIf { it.isNotBlank() }
        ?: (if (entry?.item?.source is QueueSource.Autoplay) stringResource(R.string.player_playing_from_autoplay) else null)
        ?: stringResource(R.string.player_mode_queue)
    val queueShown = mode == PlayerMode.Queue
    val lyricsShown = mode == PlayerMode.Lyrics
    val queueDesc = stringResource(R.string.player_queue_a11y, name)
    val switchLabel = stringResource(R.string.player_switch_queue)
    val lyricsLabel = stringResource(R.string.player_mode_lyrics)
    val saved by client.savedQueues.collectAsStateWithLifecycle()
    val recentQueues = recentOtherQueues(saved, queue.savedQueueId, limit = RECENT_QUEUE_MENU_LIMIT)
    val recentQueuesLabel = stringResource(R.string.player_recent_queues)
    val recentMenuOpen = quickMenu.isOpen(PlayerQuickMenu.RecentQueues)
    val chevronExpanded = switcherOpen || recentMenuOpen
    // TalkBack: the same recent-queues menu as a long-press action on both halves.
    val recentQueueSemantics = Modifier.semantics {
        if (quickMenusEnabled && recentQueues.isNotEmpty()) {
            onLongClick(recentQueuesLabel) { quickMenu.openForTap(PlayerQuickMenu.RecentQueues); true }
        }
    }
    Row(modifier.fillMaxWidth().height(48.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        val colors = if (queueShown) ButtonDefaults.buttonColors() else ButtonDefaults.filledTonalButtonColors()
        SplitButtonLayout(
            leadingButton = {
                SplitButtonDefaults.LeadingButton(
                    onClick = {
                        if (recentMenuOpen) quickMenu.close()
                        else onMode(if (queueShown) PlayerMode.Artwork else PlayerMode.Queue)
                    },
                    colors = colors,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("player.mode.queue")
                        .semantics { contentDescription = queueDesc; selected = queueShown }.then(recentQueueSemantics),
                ) {
                    // The queue's glyph at the segment's start (filled while the queue shows), then
                    // its name, start-aligned: a long name ends in an ellipsis, never moving the glyph.
                    Icon(
                        if (queueShown) HocketIcons.AutoMirrored.Filled.QueueMusic else HocketIcons.AutoMirrored.Outlined.QueueMusic,
                        contentDescription = null,
                        modifier = Modifier.size(ButtonDefaults.IconSize).testTag("player.mode.queue.icon"),
                    )
                    Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                    Text(
                        name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        textAlign = TextAlign.Start,
                        modifier = Modifier.weight(1f).testTag("player.mode.queue.name"),
                    )
                }
            },
            trailingButton = {
                val turn by animateFloatAsState(if (chevronExpanded) 180f else 0f, Motion.settle, label = "chevron")
                SplitButtonDefaults.TrailingButton(
                    checked = switcherOpen,
                    onCheckedChange = {
                        if (recentMenuOpen) quickMenu.close() else onSwitchQueue()
                    },
                    colors = colors,
                    modifier = Modifier.heightIn(min = 48.dp).testTag("player.switchQueue").semantics { contentDescription = switchLabel }.then(recentQueueSemantics),
                ) {
                    // Up: the switcher opens upwards, as a sheet or quick menu.
                    Icon(HocketIcons.Filled.KeyboardArrowDown, null, Modifier.size(SplitButtonDefaults.TrailingIconSize).graphicsLayer { rotationZ = 180f + turn })
                }
            },
            // Armed only when quick menus are on and there is at least one other saved queue.
            modifier = Modifier.weight(1f).holdSwipeMenuAnchor(quickMenu, PlayerQuickMenu.RecentQueues, enabled = quickMenusEnabled && recentQueues.isNotEmpty()),
        )
        DeviceButton(
            onConnect = onConnect,
            modifier = Modifier.holdSwipeMenuAnchor(
                quickMenu,
                PlayerQuickMenu.Devices,
                enabled = quickMenusEnabled && hasQuickDevices,
                allowLongPress = false,
            ),
        )
        FilledIconToggleButton(
            checked = lyricsShown,
            onCheckedChange = { onMode(if (lyricsShown) PlayerMode.Artwork else PlayerMode.Lyrics) },
            shapes = IconButtonDefaults.toggleableShapes(),
            colors = IconToggleButtonColors(
                containerColor = Color.Transparent, contentColor = LocalContentColor.current,
                disabledContainerColor = Color.Transparent, disabledContentColor = LocalContentColor.current.copy(alpha = 0.38f),
                checkedContainerColor = MaterialTheme.colorScheme.primary, checkedContentColor = MaterialTheme.colorScheme.onPrimary,
            ),
            modifier = Modifier.size(48.dp).testTag("player.mode.lyrics"),
        ) { Icon(HocketIcons.Filled.Lyrics, lyricsLabel) }
        IconButton(
            onClick = onMore,
            shapes = IconButtonDefaults.shapes(),
            modifier = Modifier
                .size(48.dp)
                .holdSwipeMenuAnchor(
                    quickMenu,
                    PlayerQuickMenu.SongActions,
                    enabled = quickMenusEnabled && hasQuickSongActions,
                    allowLongPress = false,
                )
                .testTag("player.more"),
        ) {
            Icon(HocketIcons.Filled.MoreVert, stringResource(R.string.action_more))
        }
    }
}

/**
 * The device switcher: the playing device's icon (this phone, or the headphones it plays out of; the laptop / speaker another
 * device is), tonal while this device plays and filled with the accent while it controls another
 * one. A tap opens the device picker; a long press pulls playback straight to this device. Its
 * corners tighten while pressed (the expressive icon button's press shape).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DeviceButton(onConnect: () -> Unit, modifier: Modifier = Modifier) {
    val client = LocalCoreClient.current
    val devices by client.devices.collectAsStateWithLifecycle()
    val remote = remoteDevice()
    val target = playingOn(remote)
    val transport by client.transport.collectAsStateWithLifecycle()
    // Casting from here, or the device playing casts: the Cast icon.
    val casting = target != null && (remote == null || transport.renderer != null)
    val elsewhere = target != null
    val syncing = rememberConnectSyncing()
    val haptics = LocalHapticFeedback.current
    val takeOverLabel = stringResource(R.string.player_take_over)
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val corner by animateFloatAsState(if (pressed) 0.25f else 0.5f, Motion.morph, label = "deviceCorner")
    val container by animateColorAsState(if (elsewhere) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.secondaryContainer, label = "deviceContainer")
    val content by animateColorAsState(if (elsewhere) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSecondaryContainer, label = "deviceContent")
    val playingOn = target?.let { stringResource(R.string.player_playing_on, it) }
    val context = LocalContext.current
    DisposableEffect(context) { AudioOutputs.start(context); onDispose { } }
    val output by AudioOutputs.outputs.collectAsStateWithLifecycle()
    val cast by CastDevices.state.collectAsStateWithLifecycle()
    // Casting from here: what the receiver is; the device playing casts: we can't tell, so Cast.
    val icon = if (casting) castIcon(cast.active?.kind.takeIf { remote == null }, filled = true) else remote?.let { deviceIcon(it.platform) } ?: outputButtonIcon(output.current)
    Box(
        modifier
            .size(48.dp)
            .graphicsLayer { shape = RoundedCornerShape(percent = (corner * 100).roundToInt()); clip = true; alpha = if (syncing) CONNECT_SYNC_ALPHA else 1f }
            .background(container)
            .combinedClickable(
                interactionSource = interaction,
                indication = ripple(color = content),
                role = Role.Button,
                onClick = onConnect,
                onLongClickLabel = takeOverLabel,
                onLongClick = {
                    val self = devices.firstOrNull { it.isSelf }
                    if (remote == null && casting) {
                        // Casting from here: back to this phone (paused, where it was).
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        CastDevices.stop()
                    } else if (elsewhere && self != null) {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        client.dispatch(Commands.handoffTo(self.id))
                    } else onConnect()
                },
            )
            .semantics { if (playingOn != null) stateDescription = playingOn }
            .testTag("player.connect"),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, stringResource(R.string.player_connect), tint = content)
    }
}

/** This phone's button while it plays: what it plays out of (earbuds, the car, a speaker), else the phone. */
private fun outputButtonIcon(output: AudioOutputs.Output?): ImageVector = when (output?.form) {
    AudioOutputs.Form.Headphones -> HocketIcons.Filled.Headphones
    AudioOutputs.Form.Earbuds -> HocketIcons.Filled.Earbuds
    AudioOutputs.Form.Speaker -> HocketIcons.Filled.Speaker
    AudioOutputs.Form.Car -> HocketIcons.Filled.DirectionsCar
    AudioOutputs.Form.HearingAid -> HocketIcons.Filled.Hearing
    AudioOutputs.Form.Tv -> HocketIcons.Filled.Tv
    AudioOutputs.Form.Unknown -> if (output?.kind == AudioOutputs.Kind.Usb) HocketIcons.Filled.Usb else HocketIcons.Filled.Speaker
    AudioOutputs.Form.Phone, null -> HocketIcons.Filled.PhoneAndroid
}

/** A device's icon by platform: a phone, a computer, or a speaker (the coordinator). */
internal fun deviceIcon(platform: Platform): ImageVector = when (platform) {
    Platform.Android -> HocketIcons.Filled.PhoneAndroid
    Platform.Coordinator -> HocketIcons.Filled.Speaker
    else -> HocketIcons.Filled.Computer
}

/**
 * The song's details (the old About mode) in a sheet, from a tap on the title or the artist line:
 * the rating, then
 * what the library knows of the track. Album and artist rows go to their pages.
 */
@Composable
private fun SongInfoSheet(onDismiss: () -> Unit, onOpenAlbum: (String) -> Unit, onOpenArtist: (String) -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), modifier = Modifier.trayPlacement().testTag("player.info")) {
        PlayerAbout(Modifier.fillMaxWidth().navigationBarsPadding(), onOpenAlbum = onOpenAlbum, onOpenArtist = onOpenArtist, onClose = onDismiss)
    }
}

/**
 * The player's one artwork: laid out at the big slot's size and moved and scaled in a graphics
 * layer to wherever [HeroGeometry.playerArt] says (the big slot, the thumbnail slot, or between as
 * the mode changes), its corners going from the big radius to the thumbnail's. In artwork mode it
 * shrinks a little while paused (Navic), a horizontal swipe skips with the neighbours' covers
 * sliding in beside it ([SkipCarousel]; an immersive neighbour edge to edge with its own seam, a
 * card one as a card), and a long press toggles a whole-app dynamic colour preview from it; as a
 * thumbnail, a tap brings the artwork back. While the sheet's flying artwork is in the air
 * ([hidden]) it is not drawn.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun PlayerArtwork(
    coverArt: String?,
    title: String?,
    hero: HeroGeometry,
    modeFraction: () -> Float,
    hidden: () -> Boolean,
    scale: () -> Float,
    thumbMode: Boolean,
    onShowArtwork: () -> Unit,
    onPreviewToggle: (Color) -> Unit,
    immersive: ArtworkLayout? = null,
    carousel: SkipCarousel = remember { SkipCarousel() },
    neighbours: Neighbours = Neighbours.None,
    neighbourLayouts: Pair<ArtworkLayout?, ArtworkLayout?> = null to null,
    mixTransition: ActiveTransition? = null,
    mixProgress: () -> Float = { 0f },
    mixLayouts: Pair<ArtworkLayout?, ArtworkLayout?> = null to null,
) {
    val client = LocalCoreClient.current
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val density = LocalDensity.current
    val reduced = LocalReducedMotion.current
    val threshold = with(density) { 96.dp.toPx() }
    val seed by artworkSeed(coverArt)
    val desc = stringResource(R.string.player_artwork_a11y, title ?: "")
    val previewDesc = stringResource(R.string.player_dynamic_preview)
    val nextLabel = stringResource(R.string.action_next)
    val previousLabel = stringResource(R.string.action_previous)
    val showLabel = stringResource(R.string.player_show_artwork)
    // No cover, no colours of its own to preview.
    val togglePreview = {
        val s = seed.fromArtwork
        if (s != null) { haptics.performHapticFeedback(HapticFeedbackType.LongPress); onPreviewToggle(s) }
    }
    val currentThumbMode = androidx.compose.runtime.rememberUpdatedState(thumbMode)
    // Pages one span apart: a card's width and margin between cards, the full width where an
    // immersive artwork is one of them (it fills the page edge to edge).
    val anyImmersive = immersive != null || neighbourLayouts.first != null || neighbourLayouts.second != null
    val span = { pageSpan(hero, anyImmersive) }
    hero.swipe = { carousel.offset * (1f - modeFraction()) }
    Box(
        Modifier
            // Laid out at its current size and place (so its bounds are what shows; it relays out
            // only while the mode or the paused size animates, never during a sheet drag).
            .layout { measurable, constraints ->
                val r = hero.playerArt(modeFraction(), scale())
                val side = r.width.roundToInt().coerceAtLeast(1)
                carousel.span = span()
                val placeable = measurable.measure(Constraints.fixed(side, side))
                layout(constraints.maxWidth, constraints.maxHeight) { placeable.place(r.left.roundToInt(), r.top.roundToInt()) }
            }
            .graphicsLayer {
                if (hidden() || hero.bigSlot().width <= 0f) { alpha = 0f; return@graphicsLayer }
                translationX = hero.swipe()
                // Swiping up to the queue lifts the artwork (and its neighbours, off screen).
                translationY = -hero.lift()
            }
            .then(with(carousel) {
                Modifier.gesture(client, scope, haptics, enabled = !thumbMode, reduced = reduced, rubberThreshold = threshold)
            })
            // Long-press everywhere; a tap only as the thumbnail (back to the artwork). Pointer
            // gestures, mirrored by the actions below.
            .pointerInput(Unit) { detectTapGestures(onLongPress = { togglePreview() }, onTap = { if (currentThumbMode.value) onShowArtwork() }) }
            .testTag("player.artwork")
            .semantics {
                contentDescription = desc
                customActions = listOf(
                    CustomAccessibilityAction(nextLabel) { client.dispatch(Command.Next); true },
                    CustomAccessibilityAction(previousLabel) { client.dispatch(Command.Previous); true },
                    CustomAccessibilityAction(previewDesc) { togglePreview(); true },
                )
                if (thumbMode) onClick(showLabel) { onShowArtwork(); true }
            },
    ) {
        Box(
            Modifier.fillMaxSize().graphicsLayer {
                val f = modeFraction()
                // A card shrinks a little as it lifts towards the queue (the cover only: the
                // neighbours stay a page away, off screen).
                if (!hero.immersive) (1f - SwipeUpPull.SHRINK * hero.liftFraction()).let { scaleX = it; scaleY = it }
                shape = RoundedCornerShape(hero.cornerFor(f, size.width))
                clip = true
                shadowElevation = hero.elevationFor(f, this)
            },
        ) {
            val fromLayout = if (mixTransition != null) mixLayouts.first else immersive
            val toLayout = mixLayouts.second
            AutomixArtwork(
                coverArt = coverArt,
                size = ArtworkSizes.FULL,
                contentDescription = null,
                modifier = Modifier.fillMaxSize(),
                shape = RectangleShape,
                transition = mixTransition,
                progress = mixProgress,
                fromModifier = Modifier.immersiveFade(fromLayout?.bottom, fraction = { 1f - modeFraction() }, top = fromLayout?.top),
                toModifier = Modifier.immersiveFade(toLayout?.bottom, fraction = { 1f - modeFraction() }, top = toLayout?.top),
                fadeOutFrom = fromLayout != null,
            )
        }
        // The neighbours, off screen at rest (so their covers are loaded before a swipe shows them).
        if (!thumbMode && !reduced) {
            val previous = neighbours.previous?.let { PeekCover(it.track.coverArt, neighbourLayouts.first) }
            val next = neighbours.next?.let { PeekCover(it.track.coverArt, neighbourLayouts.second) }
            previous?.let { NeighbourCover(it, hero, scale, side = 1f, span, tag = "player.artwork.previous") }
            next?.let { NeighbourCover(it, hero, scale, side = -1f, span, tag = "player.artwork.next") }
        }
    }
}

/**
 * How far apart the swipe's pages are (px): with an immersive artwork among them, the page's width
 * (edge to edge, side by side); with cards only, a card's width plus the side margin, or, where the
 * card is narrower than the page allows (short screens, large fonts), far enough to wait off screen.
 */
internal fun pageSpan(hero: HeroGeometry, anyImmersive: Boolean): Float {
    val a = hero.area
    if (anyImmersive) return a.width.coerceAtLeast(1f)
    val card = hero.cardSlot()
    // Past the page's own edge too: beside the controls (the landscape layout) the area ends long
    // before the page does, and a neighbour a page away must still be off screen.
    val page = hero.root?.takeIf { it.isAttached }?.size?.width?.toFloat() ?: 0f
    return maxOf(card.width + hero.artInset, a.width - card.left, card.right, page - card.left).coerceAtLeast(1f)
}

/** A neighbour's cover and, when it is shown immersive, its layout. */
private data class PeekCover(val coverArt: String?, val immersive: ArtworkLayout?)

/**
 * A neighbour beside the player's artwork, a page's [span] away on [side] (1 = before it, the
 * previous; -1 = after it, the next), always in its own style: an immersive neighbour fills its
 * edge-to-edge square (its continuation is drawn under the page by the sheet), a card is a card in
 * the card's slot, whatever the current artwork is.
 */
@Composable
private fun NeighbourCover(cover: PeekCover, hero: HeroGeometry, scale: () -> Float, side: Float, span: () -> Float, tag: String) {
    val density = LocalDensity.current
    val cardCorner = with(density) { HeroGeometry.HERO_CORNER.toPx() }
    val immersive = cover.immersive
    Box(
        Modifier
            .layout { measurable, constraints ->
                val r = hero.playerArt(0f, scale())
                val target = if (immersive != null) hero.immersiveSlot() else hero.cardSlot()
                val w = target.width.roundToInt().coerceAtLeast(1)
                val p = measurable.measure(Constraints.fixed(w, target.height.roundToInt().coerceAtLeast(1)))
                val dx = (target.left - side * span() - r.left).roundToInt()
                val dy = (target.top - r.top).roundToInt()
                layout(constraints.maxWidth, constraints.maxHeight) { p.place(dx, dy) }
            }
            .graphicsLayer {
                shape = RoundedCornerShape(if (immersive != null) 0f else cardCorner)
                clip = true
                // Drawn only while the artwork is swiped. At rest it waits a page away (composed, so
                // its cover is loaded), but when the artwork flies to the thumbnail (a mode change)
                // or with the sheet, that page shrinks with the artwork's transform and its edge
                // would show at the side of the screen.
                alpha = if (hero.swipe() != 0f) 1f else 0f
            }
            .testTag(tag)
            .clearAndSetSemantics { },
    ) {
        Artwork(cover.coverArt, ArtworkSizes.FULL, null, Modifier.fillMaxSize().then(if (immersive != null) Modifier.immersiveFade(immersive.bottom, fraction = { 1f }, top = immersive.top) else Modifier), RectangleShape)
    }
}
