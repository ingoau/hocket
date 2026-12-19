package app.hocket.ui.lyrics

import app.hocket.ui.components.trayPlacement
import app.hocket.core.has
import app.hocket.core.engaged
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.interaction.collectIsDraggedAsState
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.material3.Surface
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.layout.layout
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.Dp
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import kotlinx.coroutines.flow.first
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import app.hocket.ui.a11y.LocalReducedMotion
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.Commands
import app.hocket.core.Queries
import app.hocket.core.SettingKeys
import app.hocket.core.api.LyricLine
import app.hocket.core.api.Lyrics
import app.hocket.core.api.LyricsSource
import app.hocket.core.api.LyricsTier
import app.hocket.core.api.QueryResult
import app.hocket.core.lyrics.LyricsCursor
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.DragSelectCallbacks
import app.hocket.ui.components.EmptyState
import app.hocket.ui.components.LocalDragSelectHost
import app.hocket.ui.components.ProvideDragSelectHost
import app.hocket.ui.components.lazyListDragSelect
import app.hocket.ui.icons.HocketIcons

/**
 * Native lyrics renderer, after Apple Music (by way of AMLL and huddlefm's native renderer, see
 * [LyricsMotion]). Syllable tier: each syllable lights from its own cue timings with a soft leading
 * edge, sung words rise a little and short held words swell and glow letter by letter
 * ([SyllableLineText]); all driven by the extrapolated position (`PositionStamp` + clock,
 * `CoreClient.positionNow`) at frame rate, never by event arrival. Line tier: the whole line lights
 * at once (syllables are never fabricated); unsynced: scrollable text. Lines that overlap (a
 * background vocal or duet voice over the main line) are lit and swept together; the focus (scale,
 * scroll) stays on the main voice, and background vocals slide out under their line while it is
 * sung and fold away after. The current line grows and lights on springs; the list scrolls to it a
 * moment early with the lines rippling into place one after another ([StaggeredScroll]); lines
 * further away soften (depth of field); long gaps breathe three dots. Duet voices sit on their own
 * sides. Tap to seek, offset control, fluid background. Position sampled every display frame up to 60 fps (30 fps on
 * battery saver, slower still with reduced motion) and stopped when not visible; the scroll and the springs run only while
 * something moves; battery saver drops the depth-of-field blur and the fluid background.
 *
 * Accessibility: the page is one labelled container ("Lyrics"); each line is one item with its text,
 * a "current line" state on the line being sung and a "background vocal" state on sub-voice lines,
 * "Play from this line" as its click and "Share lyrics" as its long-click. Nothing is a live region:
 * lines and syllables are never announced as they pass; the instrumental dots are one labelled
 * item. With a screen reader on, background vocals stay in place (it reads every line). With reduced
 * motion (animations removed) the sweep becomes a static highlight of the lit line, blur, line
 * scaling, rising and swelling words and the folding background vocals are off, the list jumps
 * instead of scrolling, the fluid background stands still and the position is sampled 4 times a
 * second.
 *
 * Holding a line opens the share screen ([LyricsShareDialog]) with that line on a card.
 *
 * [listModifier] applies to the lines only (the full player fades them out at its slot's edges).
 * [backdrop] draws the artwork's backdrop behind the lines (on unless [embedded]).
 * [embedded] (the full player) also leaves out the tier, source and timing row under the lines: the
 * player offers it from the song menu ([LyricsTimingSheet]).
 */
@Composable
fun LyricsPage(visible: Boolean, modifier: Modifier = Modifier, embedded: Boolean = false, listModifier: Modifier = Modifier, backdrop: Boolean = !embedded) {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val saver by client.batterySaver.collectAsStateWithLifecycle()
    val batterySaver = saver.has(app.hocket.core.api.SaverFeature.LighterLyrics)
    val stillBackground = saver.has(app.hocket.core.api.SaverFeature.StillBackground)
    // Simple lyrics: whole lines light at once (the reduced-motion rendering, with a short fade),
    // so the tick only has to notice the next line: ~12 a second.
    val simple = saver.has(app.hocket.core.api.SaverFeature.SimpleLyrics)
    val reducedMotion = LocalReducedMotion.current
    val settings by client.settings.collectAsStateWithLifecycle()
    val animatedSetting = settings[SettingKeys.DISPLAY_ANIMATED_BACKGROUND]?.value?.trim() != "false"
    val current = rememberCurrentLyrics()
    val trackId = current.trackId
    val lyrics = current.lyrics

    // Position every display frame up to 60 fps, so the sweep and the rising words move as smoothly
    // as the springs around them; 30 fps on battery saver (lighter lyrics), ~12 with simple lyrics; 4 per second with reduced motion (enough to
    // move the static highlight between lines); nothing when not visible, and no frames at all
    // while paused (the position is frozen until a seek, play or another track).
    // A fresh stamp from the player can land a little behind the extrapolated position; the
    // lyrics then run at half speed until it catches up (PlayheadSmoother) instead of stepping back.
    // Only run the playhead loop when synced lyrics are actually shown: static/unsynced lyrics
    // need zero frames, and line-synced lyrics only change highlight on whole-line boundaries
    // (~12 Hz via `simple`) rather than 60 fps syllable sweeps.
    val playheadActive = visible && lyrics != null && lyrics.tier != LyricsTier.Unsynced
    val playheadSimple = simple || lyrics?.tier != LyricsTier.Syllable
    val positionMs by rememberLyricsPlayhead(playheadActive, reducedMotion, batterySaver, playheadSimple, trackId)

    // Battery saver: 60 Hz while the lyrics show (the full player's own cap covers it there too).
    app.hocket.ui.player.RefreshRateCap(active = visible)

    val pageLabel = stringResource(R.string.lyrics_page_a11y)
    Box(modifier.fillMaxSize().semantics { contentDescription = pageLabel; isTraversalGroup = true }.testTag("lyrics.page")) {
        // Inside the full player (embedded) the player's own artwork gradient shows through (and the
        // side panel's lyrics page draws its own, wider than the page).
        if (backdrop) LyricsBackground(entry?.track?.coverArt, animated = animatedSetting && !stillBackground, visible = visible, modifier = Modifier.fillMaxSize())
        if (trackId == null) { EmptyState(stringResource(R.string.empty_queue_title), stringResource(R.string.empty_queue_body)); return@Box }
        if (current.loaded && lyrics == null) {
            Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                EmptyState(stringResource(R.string.empty_lyrics_title), stringResource(R.string.empty_lyrics_body))
                // Asks the sources again (the server may have lyrics now); the core toasts a failure.
                TextButton(onClick = { client.dispatch(Commands.fetchLyrics(trackId)) }, modifier = Modifier.testTag("lyrics.refetch")) { Text(stringResource(R.string.lyrics_refetch)) }
                val external = settings[SettingKeys.LYRICS_EXTERNAL_ENABLED]?.value?.trim() == "true"
                // External sources off: a link to the setting (outside the main shell, where there's nowhere to go, a hint).
                val openSetting = app.hocket.ui.LocalDetailNavigator.current?.openSetting
                if (!external) {
                    if (openSetting != null) TextButton(onClick = { openSetting(app.hocket.ui.nav.Route.SettingsLyrics, "lyrics.external") }, modifier = Modifier.testTag("lyrics.externalSetting")) { Text(stringResource(R.string.empty_lyrics_external_link)) }
                    else Text(stringResource(R.string.empty_lyrics_external_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            return@Box
        }
        if (!current.loaded) { LyricsLoading(trackId); return@Box }
        val doc = lyrics ?: return@Box
        var share by remember(doc.trackId) { mutableStateOf<LyricsShareRequest?>(null) }
        Column(Modifier.fillMaxSize()) {
            // A new song starts from a fresh list: no scroll, shift or line state carried over.
            // (The position is read in the list, so its per-frame ticks recompose only the list.)
            key(doc.trackId) { LyricsList(doc, { positionMs }, reducedMotion, lowPower = batterySaver, simple = simple, embedded = embedded, onSeek = { client.dispatch(Commands.seekTo(it)) }, onShare = { share = it }, listModifier = listModifier, modifier = Modifier.weight(1f)) }
            // Inside the full player the timing lives in the song menu instead ([LyricsTimingSheet]).
            if (!embedded) OffsetControl(doc, onOffset = { client.dispatch(Commands.setLyricsOffset(doc.trackId, it)) })
        }
        val track = entry?.track
        share?.let { request ->
            if (track != null && track.id == doc.trackId && request.lines.any { it in doc.lines.indices }) {
                LyricsShareDialog(doc, track, request, onDismiss = { share = null })
            }
        }
    }
}

/**
 * The lyrics' playhead (ms), ticking while [visible]: every display frame up to ~60 fps, 30 on
 * battery saver ([batterySaver]: lighter lyrics), ~12 with [simple] lyrics, 4 a second with
 * [reducedMotion]; no frames at all while paused. Smoothed by [PlayheadSmoother].
 */
@Composable
internal fun rememberLyricsPlayhead(visible: Boolean, reducedMotion: Boolean, batterySaver: Boolean, simple: Boolean, trackId: String?): androidx.compose.runtime.State<Long> {
    val client = LocalCoreClient.current
    val positionMs = remember { mutableStateOf(0L) }
    var value by positionMs
    LaunchedEffect(visible, reducedMotion, batterySaver, simple, trackId) {
        if (!visible) return@LaunchedEffect
        // At most about 60 a second: on a 90 or 120 Hz screen every other frame or so (the springs
        // still run at the screen's rate).
        val interval = when {
            reducedMotion -> 250_000_000L
            simple -> 80_000_000L
            batterySaver -> 33_000_000L
            else -> 15_000_000L
        }
        var last = 0L
        val smoother = PlayheadSmoother()
        while (true) {
            val mark = client.positionMark()
            withFrameNanos { now ->
                if (!mark.moving || interval == 0L || now - last >= interval) {
                    value = smoother.next(client.positionNow(), mark.moving && !reducedMotion)
                    last = now
                }
            }
            client.awaitPositionMayMove(mark)
        }
    }
    return positionMs
}

/**
 * While a song's lyrics load: placeholder lines where the lyrics will be. Only after a moment, so
 * lyrics that are already here don't flash a skeleton first.
 */
@Composable
private fun LyricsLoading(trackId: String) {
    var shown by remember(trackId) { mutableStateOf(false) }
    LaunchedEffect(trackId) { kotlinx.coroutines.delay(LYRICS_SKELETON_DELAY_MS); shown = true }
    if (!shown) return
    app.hocket.ui.components.ShimmerHost {
        BoxWithConstraints(Modifier.fillMaxSize().clearAndSetSemantics { }.testTag("lyrics.loading")) {
            Column(Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, top = maxHeight * LyricsMotion.FOCUS_POSITION), verticalArrangement = Arrangement.spacedBy(22.dp)) {
                LYRICS_SKELETON_WIDTHS.forEach { w -> app.hocket.ui.components.SkeletonLine(Modifier.fillMaxWidth(w), 26.dp) }
            }
        }
    }
}

private const val LYRICS_SKELETON_DELAY_MS = 250L
private val LYRICS_SKELETON_WIDTHS = listOf(0.78f, 0.62f, 0.86f, 0.54f, 0.7f, 0.45f)

/**
 * The lyrics' playhead, kept from stepping back. When the position is re-synced to the player and
 * lands up to [MAX_HOLD_MS] behind the last one, the playhead holds where it was and then moves on
 * at half the real position's pace until the two meet (the sweep slows a touch instead of jumping
 * back). It never runs ahead on its own: while the real position stands still, so does it. A
 * bigger jump either way (a seek), or a position that is not [moving], is taken as it is.
 */
internal class PlayheadSmoother {
    private var lastRaw = Long.MIN_VALUE
    private var hold = 0L

    fun next(rawMs: Long, moving: Boolean): Long {
        val step = rawMs - lastRaw
        hold = when {
            !moving || lastRaw == Long.MIN_VALUE -> 0L
            step < 0 && -step <= MAX_HOLD_MS -> (hold - step).coerceAtMost(MAX_HOLD_MS.toLong())
            step < 0 || step > MAX_STEP_MS -> 0L
            else -> (hold - step / 2).coerceAtLeast(0L)
        }
        lastRaw = rawMs
        return rawMs + hold
    }

    companion object {
        /** Re-syncs further back than this are taken as they are (a seek, a skip back). */
        const val MAX_HOLD_MS = 300
        /** A step forward bigger than this is a seek: whatever was held is dropped. */
        const val MAX_STEP_MS = 1_000L
    }
}

/**
 * The current track's lyrics: the core's live copy once it has one, else fetched once per track
 * (and again after the core forgets its cached lyrics, so a stale copy never shows).
 * [CurrentLyrics.loaded] tells "none" (loaded, null) from "still asking" (not loaded).
 */
@Composable
internal fun rememberCurrentLyrics(): CurrentLyrics {
    val client = LocalCoreClient.current
    val entry by client.nowPlaying.collectAsStateWithLifecycle()
    val lyricsMap by client.lyrics.collectAsStateWithLifecycle()
    val generation by client.lyricsGeneration.collectAsStateWithLifecycle()
    val trackId = entry?.track?.id
    var fetched by remember { mutableStateOf<Lyrics?>(null) }
    var fetchedFor by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(trackId, generation) {
        fetched = null; fetchedFor = null
        if (trackId != null) { fetched = (client.query(Queries.lyrics(trackId)) as? QueryResult.LyricsResult)?.data; fetchedFor = trackId }
    }
    val live = trackId != null && lyricsMap.containsKey(trackId)
    val lyrics: Lyrics? = if (live) lyricsMap[trackId] else if (fetchedFor == trackId) fetched else null
    return CurrentLyrics(trackId, lyrics, loaded = live || (trackId != null && fetchedFor == trackId))
}

/** See [rememberCurrentLyrics]. */
@androidx.compose.runtime.Immutable
internal data class CurrentLyrics(val trackId: String?, val lyrics: Lyrics?, val loaded: Boolean)

/**
 * The lyrics' tier and source, and (synced lyrics) the timing offset with earlier / reset / later as
 * labelled 48 dp buttons. Under the standalone page, over its dark backdrop ([LyricsContrast]); in
 * the [LyricsTimingSheet] in the sheet's own colours.
 */
@Composable
internal fun OffsetControl(
    doc: Lyrics,
    onOffset: (Int) -> Unit,
    modifier: Modifier = Modifier,
    systemBarPadding: Boolean = true,
    secondary: Color = LyricsContrast.secondary,
    active: Color = LyricsContrast.active,
    padding: PaddingValues = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
) {
    Row(modifier.fillMaxWidth().then(if (systemBarPadding) Modifier.navigationBarsPadding() else Modifier).padding(padding), verticalAlignment = Alignment.CenterVertically) {
        val tier = stringResource(when (doc.tier) { LyricsTier.Syllable -> R.string.lyrics_tier_syllable; LyricsTier.Line -> R.string.lyrics_tier_line; LyricsTier.Unsynced -> R.string.lyrics_tier_unsynced })
        val source = stringResource(when (doc.source) { LyricsSource.Server -> R.string.lyrics_source_server; LyricsSource.External -> R.string.lyrics_source_external; LyricsSource.Embedded -> R.string.lyrics_source_embedded })
        Text("$tier${stringResource(R.string.dot_separator)}$source", style = MaterialTheme.typography.labelSmall, color = secondary, modifier = Modifier.weight(1f))
        if (doc.tier != LyricsTier.Unsynced) {
            Text(stringResource(R.string.lyrics_offset_value, doc.offsetMs), style = MaterialTheme.typography.labelMedium, color = active, modifier = Modifier.padding(end = 4.dp))
            // Labelled 48 dp buttons (a "−" glyph alone reads as "minus").
            IconButton(onClick = { onOffset(doc.offsetMs - 100) }, modifier = Modifier.testTag("lyrics.offset.earlier")) { Icon(HocketIcons.Filled.Remove, stringResource(R.string.lyrics_offset_earlier_a11y), tint = active) }
            IconButton(onClick = { onOffset(0) }, modifier = Modifier.testTag("lyrics.offset.reset")) { Icon(HocketIcons.Filled.RestartAlt, stringResource(R.string.lyrics_offset_reset_a11y), tint = active) }
            IconButton(onClick = { onOffset(doc.offsetMs + 100) }, modifier = Modifier.testTag("lyrics.offset.later")) { Icon(HocketIcons.Filled.Add, stringResource(R.string.lyrics_offset_later_a11y), tint = active) }
        }
    }
}

/**
 * "Lyrics timing" from the full player's song menu (while the lyrics show): what the lyrics are
 * (word-, line- or unsynced, and where they came from) and, for synced lyrics, the timing offset,
 * as under the standalone lyrics page.
 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
fun LyricsTimingSheet(onDismiss: () -> Unit) {
    val client = LocalCoreClient.current
    val doc = rememberCurrentLyrics().lyrics
    androidx.compose.material3.ModalBottomSheet(onDismissRequest = onDismiss, modifier = Modifier.trayPlacement().testTag("lyrics.timing")) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 16.dp)) {
            Text(
                stringResource(R.string.player_lyrics_timing),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp).semantics { heading() },
            )
            if (doc == null) {
                Text(stringResource(R.string.empty_lyrics_title), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 24.dp, vertical = 12.dp))
            } else {
                OffsetControl(
                    doc,
                    onOffset = { client.dispatch(Commands.setLyricsOffset(doc.trackId, it)) },
                    systemBarPadding = false,
                    secondary = MaterialTheme.colorScheme.onSurfaceVariant,
                    active = MaterialTheme.colorScheme.onSurface,
                    padding = PaddingValues(start = 24.dp, end = 12.dp, top = 8.dp),
                )
            }
        }
    }
}

/** Semantics the renderer publishes per lyric line, so tests can see the sweep without reading pixels. */
object LyricsSemantics {
    /** Per-syllable 0..1 progress of a syllable-tier line (empty for other tiers). */
    val Sweep = SemanticsPropertyKey<List<Float>>("LyricSweep")
    /** `main` or `bg` (a background sub-voice line, rendered smaller and dimmer). */
    val Voice = SemanticsPropertyKey<String>("LyricVoice")
    /** The line is lit: primary, or singing over the primary line right now. */
    val Lit = SemanticsPropertyKey<Boolean>("LyricLit")
    /** The line the view scrolls to and scales up (the main voice, even when a background line is primary). */
    val Focused = SemanticsPropertyKey<Boolean>("LyricFocused")
    /** The depth-of-field blur radius the line is easing to, in dp (0 with reduced motion and on battery saver). */
    val Blur = SemanticsPropertyKey<Float>("LyricBlur")
    var SemanticsPropertyReceiver.lyricSweep by Sweep
    var SemanticsPropertyReceiver.lyricVoice by Voice
    var SemanticsPropertyReceiver.lyricLit by Lit
    var SemanticsPropertyReceiver.lyricFocused by Focused
}

/**
 * The line the list follows: the cursor's primary line, unless that is a background sub-voice line
 * (it starts with or after the line it is sung over, so it is often the later-starting primary). The
 * focus then stays on the main voice: the main line the adapter placed it after, whether or not
 * that line is still running, so a finished background line never outranks it.
 */
internal fun focusLine(doc: Lyrics, cursor: LyricsCursor): Int {
    val primary = cursor.lineIndex
    if (primary < 0 || !doc.lines[primary].background) return primary
    cursor.activeLines.firstOrNull { !doc.lines[it].background }?.let { return it }
    for (i in primary downTo 0) if (!doc.lines[i].background && doc.lines[i].startMs != null) return i
    return primary
}


/** The breathing dots in a long gap: placed before line [before], from [startMs] to [endMs] (offset-adjusted). */
@androidx.compose.runtime.Immutable
internal data class Interlude(val before: Int, val startMs: Long, val endMs: Long)

/**
 * Where the breathing dots go, if anywhere: in the cursor's instrumental gap (from its grace period
 * after the last sung line to the next line), or before a first line that starts
 * [LyricsMotion.INTRO_GAP_MS] or more in.
 */
internal fun interlude(doc: Lyrics, cursor: LyricsCursor): Interlude? {
    if (doc.tier == LyricsTier.Unsynced) return null
    val position = cursor.effectiveMs
    var next = -1
    var nextStart = Long.MAX_VALUE
    var sungUntil = Long.MIN_VALUE
    doc.lines.forEachIndexed { i, line ->
        val start = line.startMs?.toLong() ?: return@forEachIndexed
        if (start <= position) sungUntil = maxOf(sungUntil, LyricsCursor.lineEnd(doc.lines, i))
        else if (start < nextStart) { nextStart = start; next = i }
    }
    if (next < 0) return null
    if (sungUntil == Long.MIN_VALUE) return if (nextStart >= LyricsMotion.INTRO_GAP_MS) Interlude(next, 0L, nextStart) else null
    if (!cursor.inGap) return null
    return Interlude(next, sungUntil + LyricsCursor.GAP_GRACE_MS, nextStart)
}

/**
 * Every line index before which an instrumental gap (or a long intro) can show breathing dots,
 * computed once from the document's timings (independent of [Lyrics.offsetMs], which shifts every
 * timestamp equally) so interlude slots keep stable lazy indices and open/close smoothly.
 */
internal fun interludeSlots(doc: Lyrics): List<Int> {
    if (doc.tier == LyricsTier.Unsynced || doc.lines.isEmpty()) return emptyList()
    val timed = doc.lines.indices.mapNotNull { i -> doc.lines[i].startMs?.toLong()?.let { i to it } }
        .sortedWith(compareBy<Pair<Int, Long>> { it.second }.thenBy { it.first })
    if (timed.isEmpty()) return emptyList()
    val slots = ArrayList<Int>()
    val (firstIdx, firstStart) = timed[0]
    if (firstStart >= LyricsMotion.INTRO_GAP_MS) slots += firstIdx
    var sungUntil = LyricsCursor.lineEnd(doc.lines, firstIdx)
    for (k in 1 until timed.size) {
        val (idx, start) = timed[k]
        if (start - sungUntil > LyricsCursor.GAP_MS) slots += idx
        sungUntil = maxOf(sungUntil, LyricsCursor.lineEnd(doc.lines, idx))
    }
    return slots.distinct().sorted()
}

/** Whether a lyric line's screen bounds are visibly inside the lyrics viewport (not scrolled off). */
internal fun isLineVisibleInViewport(line: androidx.compose.ui.geometry.Rect, viewport: androidx.compose.ui.geometry.Rect): Boolean {
    if (line.height <= 0f || viewport.height <= 0f) return false
    val visibleTop = maxOf(line.top, viewport.top)
    val visibleBottom = minOf(line.bottom, viewport.bottom)
    return (visibleBottom - visibleTop) >= line.height * 0.75f
}

/** Depth of field: lines two or more from the focus soften with distance, as AMLL's do toward the edges. */
internal fun lineBlur(distance: Int): Float = when {
    distance <= 1 -> 0f
    distance == 2 -> 0.8f
    distance == 3 -> 1.6f
    else -> 2.4f
}

private sealed class LyricsSlot(val key: Any) {
    class Line(val index: Int) : LyricsSlot(index)
    class Gap(val before: Int) : LyricsSlot("interlude:$before")
}

@Composable
private fun LyricsList(doc: Lyrics, position: () -> Long, reducedMotion: Boolean, lowPower: Boolean, simple: Boolean, embedded: Boolean, onSeek: (Long) -> Unit, onShare: (LyricsShareRequest) -> Unit, listModifier: Modifier, modifier: Modifier) {
    val positionMs = position()
    val cursor = remember(doc, positionMs) { LyricsCursor.at(doc, positionMs) }
    val focus = remember(doc, cursor) { focusLine(doc, cursor) }
    // The view moves to a line a moment before it is sung.
    val feel = LocalLyricsFeel.current
    val ahead = remember(doc, positionMs, feel) { focusLine(doc, LyricsCursor.at(doc, positionMs + feel.leadMs)) }
    val gap = remember(doc, cursor) { interlude(doc, cursor) }
    // Static slot layout: every line and every possible instrumental gap keeps one permanent lazy
    // index for the song, so opening or closing the breathing dots never shifts indices or jumps.
    val slots = remember(doc) { interludeSlots(doc).toSet() }
    val items = remember(doc, slots) {
        buildList<LyricsSlot>(doc.lines.size + slots.size) {
            for (i in doc.lines.indices) {
                if (i in slots) add(LyricsSlot.Gap(i))
                add(LyricsSlot.Line(i))
            }
        }
    }
    val lineToLazy = remember(items, doc.lines.size) {
        IntArray(doc.lines.size).also { arr ->
            items.forEachIndexed { lazy, slot -> if (slot is LyricsSlot.Line) arr[slot.index] = lazy }
        }
    }
    val gapToLazy = remember(items) {
        buildMap { items.forEachIndexed { lazy, slot -> if (slot is LyricsSlot.Gap) put(slot.before, lazy) } }
    }
    val target = when {
        gap != null && cursor.effectiveMs + feel.leadMs < gap.endMs -> gapToLazy[gap.before] ?: lineToLazy.getOrElse(gap.before) { 0 }
        ahead >= 0 -> lineToLazy.getOrElse(ahead) { 0 }
        else -> lineToLazy.getOrElse(doc.lines.indexOfFirst { it.startMs != null }.coerceAtLeast(0)) { 0 }
    }
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val scroller = remember(listState, feel) { StaggeredScroll(listState, scope, feel) }
    val dragged by listState.interactionSource.collectIsDraggedAsState()
    var dragSelected by remember(doc.trackId) { mutableStateOf<Set<Int>>(emptySet()) }
    var lastDragCount by remember(doc.trackId) { mutableIntStateOf(1) }
    if (dragSelected.isNotEmpty()) lastDragCount = dragSelected.size
    // Snapshot revealed background lines and active interlude when drag-select begins so playback
    // never opens/collapses slots and shifts lyrics under a held finger mid-drag.
    var frozenRevealed by remember(doc.trackId) { mutableStateOf<Set<Int>?>(null) }
    var frozenGap by remember(doc.trackId) { mutableStateOf<Interlude?>(null) }
    // Anchor and latest line indices keyed on trackId (not doc) so offset/tier updates keep drag state.
    val dragIndices = remember(doc.trackId) { IntArray(2) { -1 } }
    val dragSelecting = dragSelected.isNotEmpty()
    val effectiveGap = if (dragSelecting) frozenGap else gap
    // The user's hold on the list: a drag, an active drag-select, and the fling (or wheel, key or
    // accessibility scroll) after it; the scroller's own moves don't count (they take no scroll lock).
    val held by rememberUpdatedState(dragged || listState.isScrollInProgress || dragSelecting)
    // The user's scroll (or drag-select) wins: whatever was moving stops where it is, and the list
    // comes back with the next line.
    LaunchedEffect(dragged, dragSelecting) { if (dragged || dragSelecting) scroller.stop() }
    LaunchedEffect(target) {
        if (target < 0 || held) return@LaunchedEffect
        val previous = scroller.target
        val visible = listState.layoutInfo.visibleItemsInfo.any { it.index == target }
        // A far seek or the first lines: jump. Any line already on screen glides smoothly.
        if (reducedMotion || previous < 0 || !visible) scroller.snap(target)
        else scroller.follow(target) { held }
    }
    val sides = remember(doc) { doc.agents.associate { it.id to it.side.toInt() } }
    // Duets leave each side's lines a share of the width toward the other voice, as Apple Music does.
    val duet = remember(doc) { doc.lines.any { l -> l.agent?.let { sides[it] } == 1 } }
    // The main line each background line is sung over (the adapter puts it right after).
    val mains = remember(doc) { IntArray(doc.lines.size) { i -> var j = i; while (j >= 0 && doc.lines[j].background) j--; j } }
    val context = androidx.compose.ui.platform.LocalContext.current
    // Background vocals fold away under their line while it is not sung (Apple Music's), except for
    // a screen reader, which reads every line, or with reduced motion (nothing slides).
    val manager = remember(context) { context.getSystemService(android.view.accessibility.AccessibilityManager::class.java) }
    // Seeded now, not after the first frame: a screen reader user's list never starts folded.
    var touchExploration by remember(manager) { mutableStateOf(manager?.isTouchExplorationEnabled == true) }
    DisposableEffect(manager) {
        val listener = android.view.accessibility.AccessibilityManager.TouchExplorationStateChangeListener { touchExploration = it }
        manager?.addTouchExplorationStateChangeListener(listener)
        onDispose { manager?.removeTouchExplorationStateChangeListener(listener) }
    }
    val collapse = !reducedMotion && !touchExploration
    // Lines drawn as with reduced motion (no rise, swell, sweep or scale); [simple] alone still scrolls and fades.
    val still = reducedMotion || simple
    val instrumental = stringResource(R.string.lyrics_instrumental)
    val listCoords = remember { arrayOfNulls<LayoutCoordinates>(1) }
    val lineCoords = remember(doc.trackId) { mutableMapOf<Int, LayoutCoordinates>() }
    val view = LocalView.current
    val haptics = LocalHapticFeedback.current

    fun isLiveRevealed(i: Int): Boolean {
        val line = doc.lines.getOrNull(i) ?: return false
        if (!line.background || !collapse) return true
        val lit = i in cursor.activeLines || (i == focus && !cursor.inGap)
        val main = mains[i]
        return lit || (main >= 0 && (main in cursor.activeLines || (main == focus && !cursor.inGap)))
    }

    fun isLineRevealed(i: Int): Boolean {
        val line = doc.lines.getOrNull(i) ?: return false
        if (!line.background || !collapse) return true
        frozenRevealed?.let { return i in it }
        return isLiveRevealed(i)
    }

    fun isLinePickable(i: Int): Boolean {
        val line = doc.lines.getOrNull(i) ?: return false
        return line.text.isNotBlank() && isLineRevealed(i)
    }

    val latestIsLinePickable by rememberUpdatedState(::isLinePickable)
    val latestIsLiveRevealed by rememberUpdatedState(::isLiveRevealed)
    val latestGap by rememberUpdatedState(gap)
    val latestOnShare by rememberUpdatedState(onShare)
    val lyricsDragSelect = remember(doc, items, haptics, view, scroller, dragIndices) {
        object : DragSelectCallbacks {
            private var capNotified = false

            private fun lineIndexAt(lazyIndex: Int): Int? =
                (items.getOrNull(lazyIndex) as? LyricsSlot.Line)?.index

            override fun isSelectable(lazyIndex: Int): Boolean {
                val i = lineIndexAt(lazyIndex) ?: return false
                return latestIsLinePickable(i)
            }

            override fun onStart(anchorIndex: Int): Boolean {
                val i = lineIndexAt(anchorIndex) ?: return false
                if (!latestIsLinePickable(i)) return false
                scroller.stop()
                frozenRevealed = doc.lines.indices.filterTo(HashSet()) { idx ->
                    doc.lines[idx].background && latestIsLiveRevealed(idx)
                }
                frozenGap = latestGap
                dragIndices[0] = i
                dragIndices[1] = i
                capNotified = false
                dragSelected = setOf(i)
                return true
            }

            override fun onRangeChange(anchorIndex: Int, currentIndex: Int) {
                val start = dragIndices[0].takeIf { it in doc.lines.indices } ?: lineIndexAt(anchorIndex) ?: return
                val end = lineIndexAt(currentIndex) ?: return
                dragIndices[1] = end
                val next = dragSharedLineRange(doc, start, end, isPickable = { latestIsLinePickable(it) })
                if (next.isNotEmpty() && next != dragSelected) {
                    dragSelected = next
                    if (next.size < MAX_SHARED_LINES) capNotified = false
                    haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
                } else if (next.size >= MAX_SHARED_LINES && !capNotified && end !in next) {
                    capNotified = true
                    haptics.performHapticFeedback(HapticFeedbackType.Reject)
                }
            }

            override fun canAutoScroll(direction: Int): Boolean {
                // Once the share cap is reached, don't keep scrolling further away from the anchor
                // (which would push the selected lines off screen); scrolling back toward the anchor
                // stays enabled.
                if (dragSelected.size < MAX_SHARED_LINES) return true
                val anchor = dragIndices[0]
                val last = dragIndices[1]
                return when {
                    direction > 0 -> last < anchor
                    direction < 0 -> last > anchor
                    else -> true
                }
            }

            override fun onEnd(cancelled: Boolean) {
                val picked = dragSelected
                val anchor = dragIndices[0]
                dragSelected = emptySet()
                frozenRevealed = null
                frozenGap = null
                dragIndices[0] = -1
                dragIndices[1] = -1
                if (!cancelled && picked.isNotEmpty()) {
                    latestOnShare(
                        LyricsShareRequest(
                            lines = picked,
                            anchorLine = if (anchor in picked) anchor else picked.min(),
                            source = {
                                val visible = screenBounds(view, listCoords[0])
                                var union: androidx.compose.ui.geometry.Rect? = null
                                for (idx in picked) {
                                    val c = lineCoords[idx] ?: continue
                                    val bounds = screenBounds(view, c) ?: continue
                                    if (visible != null && !isLineVisibleInViewport(bounds, visible)) continue
                                    union = if (union == null) bounds else androidx.compose.ui.geometry.Rect(
                                        left = minOf(union.left, bounds.left),
                                        top = minOf(union.top, bounds.top),
                                        right = maxOf(union.right, bounds.right),
                                        bottom = maxOf(union.bottom, bounds.bottom),
                                    )
                                }
                                union?.let(::SourceLine)
                            },
                        ),
                    )
                }
            }
        }
    }

    @Composable
    fun LineRow(i: Int, line: LyricLine, lazy: Int) {
        // Lit: every line being sung right now (main, duet, background), and the focused main
        // line held after it ends until the gap state. Each lit line sweeps its own syllables
        // from the same position; a finished background line goes dim with its main line.
        val lit = i in cursor.activeLines || (i == focus && !cursor.inGap)
        val focused = i == focus
        val distance = if (focus < 0) 2 else kotlin.math.abs(i - focus)
        val side = line.agent?.let { sides[it] } ?: 0
        // Live cursor only on the singing/focused rows. Past rows keep a stable "held at 1"
        // sweep; future rows stay at 0 — neither recomposes when the playhead moves.
        val past = !lit && !focused && (line.startMs?.toLong() ?: Long.MAX_VALUE) <= cursor.effectiveMs
        // Still lines light as a whole: no cursor, so a tick recomposes no line until the lit one changes.
        val lineCursor = if ((lit || focused) && !still) cursor else LyricsCursor.EMPTY
        val revealed = isLineRevealed(i)
        val blur = if (dragSelecting || still || lowPower || lit || doc.tier == LyricsTier.Unsynced) 0f else lineBlur(distance)
        // The core compares `position - offset` against the line start, so seeking to a line's
        // start means `start + offset` in audio time.
        LyricLineView(
            i, line, doc.tier, lit, focused, lit || distance <= 1, revealed, side, duet, lineCursor, past, still, blur.dp,
            simple = simple,
            dragSelected = i in dragSelected,
            dragSelecting = dragSelecting,
            lag = { scroller.lag(lazy) },
            onShift = { scroller.shift(lazy, it) },
            shifts = remember(scroller, lazy) { LineShifts(scroller, lazy) },
            viewport = { view -> screenBounds(view, listCoords[0]) },
            onCoords = { c -> if (c != null) lineCoords[i] = c else lineCoords.remove(i) },
            onClick = { line.startMs?.let { onSeek((it.toLong() + doc.offsetMs).coerceAtLeast(0)) } },
            onShare = { onShare(LyricsShareRequest(i, it)) },
        )
    }

    BoxWithConstraints(modifier.fillMaxSize().onGloballyPositioned { listCoords[0] = it }) {
        // Room above and below for the first and last lines to reach the focus line.
        val padding = PaddingValues(start = 24.dp, end = 24.dp, top = maxHeight * LyricsMotion.FOCUS_POSITION, bottom = maxHeight * (1 - LyricsMotion.FOCUS_POSITION))
        ProvideDragSelectHost { dragHost ->
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize()
                    .then(listModifier)
                    .lazyListDragSelect(
                        listState = listState,
                        host = dragHost,
                        callbacks = lyricsDragSelect,
                        hotZone = if (embedded) 44.dp else 68.dp,
                        maxScrollSpeed = if (embedded) 520.dp else 720.dp,
                    )
                    .testTag("lyrics.list"),
                contentPadding = padding,
            ) {
                itemsIndexed(items, key = { _, slot -> slot.key }) { lazy, slot ->
                    when (slot) {
                        is LyricsSlot.Line -> LineRow(slot.index, doc.lines[slot.index], lazy)
                        is LyricsSlot.Gap -> {
                            val slotGap = effectiveGap?.takeIf { it.before == slot.before }
                            val ending = slotGap != null && cursor.effectiveMs + feel.leadMs >= slotGap.endMs
                            val side = doc.lines[slot.before].agent?.let { sides[it] } ?: 0
                            InterludeSlot(
                                gap = slotGap,
                                ending = ending,
                                timeMs = if (slotGap != null) cursor.effectiveMs else 0L,
                                side = side,
                                reducedMotion = still,
                                label = instrumental,
                                lag = { scroller.lag(lazy) },
                                isVisible = { listState.layoutInfo.visibleItemsInfo.any { it.index == lazy } },
                                onShift = { scroller.shift(lazy, it) },
                                shifts = remember(scroller, lazy) { LineShifts(scroller, lazy) },
                            )
                        }
                    }
                }
            }
        }
        // Floating pill showing the live drag-selection count and cap while dragging across lines.
        AnimatedVisibility(
            visible = dragSelecting,
            enter = if (reducedMotion) fadeIn(snap()) else fadeIn(tween(120)) + scaleIn(tween(150), initialScale = 0.92f),
            exit = if (reducedMotion) fadeOut(snap()) else fadeOut(tween(100)) + scaleOut(tween(120), targetScale = 0.92f),
            modifier = Modifier.align(Alignment.TopCenter).padding(top = 8.dp),
        ) {
            Surface(
                shape = CircleShape,
                color = Color.Black.copy(alpha = 0.78f),
                contentColor = Color.White,
                shadowElevation = 4.dp,
                modifier = Modifier.testTag("lyrics.dragSelect.badge"),
            ) {
                Row(
                    Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(HocketIcons.Filled.Share, null, Modifier.size(16.dp), tint = Color.White)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        stringResource(R.string.lyrics_share_drag_count, lastDragCount, MAX_SHARED_LINES),
                        style = MaterialTheme.typography.labelLarge,
                        color = Color.White,
                    )
                }
            }
        }
    }
}

private val INTERLUDE_HEIGHT = 44.dp

/**
 * Collapsible slot for an instrumental gap's breathing dots: zero height while inactive, opens
 * and closes via [StaggeredScroll] shifts so neighbouring lines ripple smoothly instead of jumping.
 */
@Composable
private fun InterludeSlot(
    gap: Interlude?,
    ending: Boolean,
    timeMs: Long,
    side: Int,
    reducedMotion: Boolean,
    label: String,
    lag: () -> Float,
    isVisible: () -> Boolean,
    onShift: (Float) -> Unit,
    shifts: LineShifts,
) {
    val active = gap != null
    val heightPx = with(androidx.compose.ui.platform.LocalDensity.current) { INTERLUDE_HEIGHT.roundToPx() }
    val open = remember { mutableStateOf(active && !ending) }
    val closing = remember { arrayOfNulls<StaggeredScroll.Kick>(1) }
    DisposableEffect(shifts) {
        onDispose { closing[0]?.let { shifts.cancel(it); closing[0] = null } }
    }
    LaunchedEffect(active, ending, reducedMotion) {
        when {
            active && !ending -> {
                closing[0]?.let { shifts.cancel(it); closing[0] = null }
                if (!open.value) {
                    if (reducedMotion || !isVisible()) open.value = true
                    else withFrameNanos { onShift(heightPx.toFloat()); open.value = true }
                }
            }
            active && ending -> {
                if (open.value && !reducedMotion && closing[0] == null) {
                    withFrameNanos { closing[0] = shifts.begin(-heightPx.toFloat()) }
                }
            }
            else -> {
                val pending = closing[0]
                if (open.value) {
                    when {
                        pending != null -> withFrameNanos { shifts.apply(pending); closing[0] = null; open.value = false }
                        reducedMotion || !isVisible() -> open.value = false
                        else -> withFrameNanos { onShift(-heightPx.toFloat()); open.value = false }
                    }
                } else if (pending != null) {
                    shifts.cancel(pending)
                    closing[0] = null
                }
            }
        }
    }
    Box(
        Modifier.fillMaxWidth().layout { measurable, constraints ->
            val h = if (open.value) heightPx else 0
            val placeable = if (open.value) measurable.measure(constraints.copy(minHeight = h, maxHeight = h)) else null
            layout(constraints.maxWidth, h) { placeable?.place(0, 0) }
        },
    ) {
        if (open.value && gap != null) {
            InterludeDots(gap, timeMs, side, reducedMotion, label, lag = lag)
        }
    }
}

/** A background vocal's space closing after its fade, as [StaggeredScroll.beginShift] runs it. */
@Stable
internal class LineShifts(private val scroller: StaggeredScroll, private val index: Int) {
    fun begin(dy: Float) = scroller.beginShift(index, dy)
    fun apply(shift: StaggeredScroll.Kick?) = scroller.applyShift(shift)
    fun cancel(shift: StaggeredScroll.Kick?) = scroller.cancelShift(shift)
}

/** Simple lyrics (battery saver): how long a line takes to light or dim. */
private const val SIMPLE_FADE_MS = 150

private val dotEnter = androidx.compose.animation.core.CubicBezierEasing(0.34f, 1.56f, 0.64f, 1f)
private val dotLight = androidx.compose.animation.core.CubicBezierEasing(0.56f, 0.01f, 0.45f, 1f)

/**
 * AMLL's interlude: three dots that pop in, breathe, light one by one through the gap, and swell
 * then vanish just before the next line. With reduced motion they only light up, in place.
 */
@Composable
private fun InterludeDots(gap: Interlude, timeMs: Long, side: Int, reducedMotion: Boolean, label: String, lag: () -> Float, modifier: Modifier = Modifier) {
    val playing by LocalCoreClient.current.isPlaying.collectAsStateWithLifecycle()
    // Keep the 3-dot breathing animation at display refresh rate even when line-synced lyrics run
    // the outer playhead at ~12 Hz, without ticking while paused or under reduced motion.
    var liveMs by remember(gap) { mutableLongStateOf(timeMs) }
    LaunchedEffect(timeMs) { liveMs = timeMs }
    LaunchedEffect(gap, reducedMotion, playing) {
        if (reducedMotion || !playing) return@LaunchedEffect
        var lastFrame = 0L
        while (true) {
            androidx.compose.animation.core.withInfiniteAnimationFrameNanos { now ->
                if (lastFrame != 0L) {
                    val dt = ((now - lastFrame) / 1_000_000L).coerceIn(0L, 100L)
                    liveMs = (liveMs + dt).coerceAtMost(gap.endMs)
                }
                lastFrame = now
            }
        }
    }
    Box(
        modifier.fillMaxWidth().height(INTERLUDE_HEIGHT)
            .graphicsLayer { translationY = lag() }
            .semantics { contentDescription = label }
            .testTag("lyrics.interlude")
            .drawBehind {
                val total = (gap.endMs - gap.startMs).toFloat()
                val elapsed = (liveMs - gap.startMs).toFloat()
                if (total <= 0f || elapsed >= total) return@drawBehind
                val e = elapsed.coerceAtLeast(0f)
                val exit = minOf(600f, total * 0.25f)
                val enter = minOf(500f, total * 0.2f)
                val body = maxOf(1f, total - exit)
                var scale = 1f
                var alpha = 1f
                if (!reducedMotion) {
                    scale = dotEnter.transform((e / enter).coerceIn(0f, 1f))
                    alpha = (e / (enter * 0.6f)).coerceIn(0f, 1f)
                    scale *= 1f + 0.07f * kotlin.math.sin(e / 2_500f * kotlin.math.PI.toFloat() * 2f)
                    if (e > body) {
                        val x = (e - body) / exit
                        if (x < 0.65f) scale *= 1f + 0.15f * (1f - (1f - x / 0.65f) * (1f - x / 0.65f))
                        else { val y = (x - 0.65f) / 0.35f; scale *= 1.15f * (1f - y * y); alpha *= 1f - y }
                    }
                }
                if (alpha <= 0f || scale <= 0f) return@drawBehind
                val progress = (e / body).coerceIn(0f, 1f)
                val dot = 10.dp.toPx()
                val space = 7.dp.toPx()
                val width = dot * 3 + space * 2
                // The voice's side, mirrored in a right-to-left layout as its lines are.
                val atEnd = (side == 1) != (layoutDirection == androidx.compose.ui.unit.LayoutDirection.Rtl)
                val left = if (atEnd) size.width - width - 2.dp.toPx() else 2.dp.toPx()
                val pivotX = if (atEnd) size.width else left
                val cy = size.height / 2
                withTransform({ scale(scale, scale, Offset(pivotX, cy)) }) {
                    for (k in 0 until 3) {
                        val light = dotLight.transform((progress * 3 - k).coerceIn(0f, 1f))
                        drawCircle(Color.White.copy(alpha = (alpha * (0.25f + 0.7f * light)).coerceIn(0f, 1f)), dot / 2, Offset(left + dot / 2 + k * (dot + space), cy))
                    }
                }
            },
    )
}

@Composable
private fun LyricLineView(index: Int, line: LyricLine, tier: LyricsTier, lit: Boolean, focused: Boolean, near: Boolean, revealed: Boolean, side: Int, duet: Boolean, cursor: LyricsCursor, past: Boolean, reducedMotion: Boolean, blur: Dp, lag: () -> Float, onShift: (Float) -> Unit, shifts: LineShifts, viewport: (android.view.View) -> androidx.compose.ui.geometry.Rect?, onClick: () -> Unit, onShare: (() -> SourceLine?) -> Unit, simple: Boolean = false, dragSelected: Boolean = false, dragSelecting: Boolean = false, onCoords: ((LayoutCoordinates?) -> Unit)? = null) {
    // [reducedMotion] is also on for simple lyrics (battery saver): everything snaps but the line's
    // lighting, which takes a short fade rather than a jump.
    // Read while drawing only: the line grows, lights and (background vocals) slides out without
    // recomposing.
    val feel = LocalLyricsFeel.current
    val effectiveLit = if (dragSelecting) dragSelected else lit
    val scale = animateFloatAsState(if (effectiveLit || reducedMotion) 1f else LyricsMotion.INACTIVE_SCALE, spring(dampingRatio = feel.dampingRatio, stiffness = feel.scaleStiffness), label = "lineScale")
    val bright = animateFloatAsState(if (effectiveLit) 1f else 0f, if (simple) tween(SIMPLE_FADE_MS) else if (reducedMotion) snap() else tween(feel.brightenMs), label = "lineBright")
    val selectHighlight = animateFloatAsState(if (dragSelected) 1f else 0f, if (reducedMotion) snap() else tween(120), label = "lineSelect")
    val blurRadius = animateFloatAsState(blur.value, if (reducedMotion) snap() else tween(feel.blurMs), label = "lineBlur")
    val shown = animateFloatAsState(if (revealed) 1f else 0f, if (reducedMotion) snap() else spring(dampingRatio = feel.dampingRatio, stiffness = feel.scaleStiffness), label = "lineShown")
    // Background sub-voices: smaller and lighter than the main voice.
    val baseSize = if (line.background) 18.sp else 28.sp
    val weight = if (line.background) FontWeight.SemiBold else FontWeight.Bold
    val tone = if (line.background) LyricTone.Background else LyricTone.Main
    val currentState = stringResource(R.string.lyrics_state_current)
    val backgroundState = stringResource(R.string.lyrics_state_background)
    val seekHere = stringResource(R.string.lyrics_seek_here)
    val shareLabel = stringResource(R.string.lyrics_share)
    val haptics = LocalHapticFeedback.current
    val dragSelectHost = LocalDragSelectHost.current
    val view = LocalView.current
    // Where the line is laid out and how it is drawn, for its text to fly into the share card and
    // back (not state: read on hold and on close only).
    val coords = remember { arrayOfNulls<LayoutCoordinates>(1) }
    DisposableEffect(index) { onDispose { onCoords?.invoke(null) } }
    // Balanced rows (no lone word on the last one), as Apple Music wraps.
    val lineStyle = TextStyle(fontSize = baseSize, fontWeight = weight, lineHeight = baseSize * 1.2, textAlign = if (side == 1) TextAlign.End else TextAlign.Start, lineBreak = LineBreak.Heading)
    val share: (() -> Unit)? = if (line.text.isBlank()) null else ({
        onShare {
            val c = coords[0] ?: return@onShare null
            val bounds = screenBounds(view, c) ?: return@onShare null
            val visible = viewport(view)
            if (visible != null && !isLineVisibleInViewport(bounds, visible)) return@onShare null
            SourceLine(bounds)
        }
    })
    val currentShare by rememberUpdatedState(share)
    val a11yText = listOfNotNull(line.text, line.translation).joinToString(". ")
    val a11yState = listOfNotNull(if (focused) currentState else null, if (line.background) backgroundState else null).joinToString(", ")
    // Syllable sweep from this line's own timing (a background line lit beside its main line sweeps
    // independently); held at 1 once the line has ended, 0 before it starts. With reduced motion
    // the rendered sweep is static: the whole lit line highlighted, nothing moving across it.
    val sweep = remember(line, tier, reducedMotion, lit, focused, past, if ((lit || focused) && !reducedMotion) cursor.effectiveMs else 0L) {
        when {
            tier != LyricsTier.Syllable -> emptyList()
            reducedMotion -> List(line.syllables.size) { if (lit) 1f else 0f }
            lit || focused -> LyricsCursor.sweep(line, cursor.effectiveMs)
            past -> List(line.syllables.size) { 1f }
            else -> List(line.syllables.size) { 0f }
        }
    }
    // The time the words rise and swell by, held once the line goes by so they settle as it dims.
    val heldTime = remember { LongArray(1) }
    if (lit || focused) heldTime[0] = cursor.effectiveMs
    val origin = androidx.compose.ui.graphics.TransformOrigin(if (side == 1) 1f else 0f, 0.5f)
    // What the drawn text reaches above its row as it rises (LyricText's margin, a quarter em).
    val riseRoom = with(androidx.compose.ui.platform.LocalDensity.current) { (baseSize * 0.3f).toDp() }
    // A background vocal's space: open while it shows. It opens at once (the lines it moves are
    // held where they were and glide to their places, see StaggeredScroll.shift); it closes once
    // the vocal has faded, the lines gliding over its space from the moment the fade begins. Both
    // in a frame callback with the matching shift, so a jump and its hold land in the same frame.
    val open = remember { mutableStateOf(revealed) }
    val height = remember { IntArray(1) }
    if (line.background) LaunchedEffect(revealed) {
        if (open.value == revealed) return@LaunchedEffect
        if (reducedMotion) { open.value = revealed; return@LaunchedEffect }
        if (revealed) {
            withFrameNanos { onShift(height[0].toFloat()); open.value = true }
            return@LaunchedEffect
        }
        // Begun inside the try: cancelled right after the frame that began it, it is still
        // taken back (a begun shift left pending would hold the lines after it forever).
        var closing: StaggeredScroll.Kick? = null
        try {
            withFrameNanos { closing = shifts.begin(-height[0].toFloat()) }
            androidx.compose.runtime.snapshotFlow { shown.value <= 0.01f }.first { it }
            withFrameNanos { shifts.apply(closing); open.value = false }
        } finally {
            if (open.value) shifts.cancel(closing)
        }
    }
    Box(
        Modifier.fillMaxWidth().then(
            if (!line.background) Modifier
            else Modifier.layout { measurable, constraints ->
                // The space opens at once and closes once the vocal has faded (see the reveal
                // effect above); the vocal itself slides and fades in the line's own layer.
                val placeable = measurable.measure(constraints)
                height[0] = placeable.height
                // Folded away: not placed at all, so it takes no taps over the next line and
                // no accessibility service finds it there.
                layout(placeable.width, if (open.value) placeable.height else 0) { if (open.value) placeable.place(0, 0) }
            },
        ),
        contentAlignment = if (side == 1) Alignment.TopEnd else Alignment.TopStart,
    ) {
        Column(
            Modifier.fillMaxWidth(if (duet) 0.85f else 1f)
                // Outside the layer and its padding: the whole row is the touch target.
                // Tap seeks, hold shares; unsynced lines have nowhere to seek to, but can still be held.
                .then(
                    when {
                        line.startMs != null -> Modifier.combinedClickable(
                            onClickLabel = seekHere,
                            onClick = onClick,
                            onLongClickLabel = if (dragSelectHost == null) shareLabel else null,
                            onLongClick = if (dragSelectHost == null) share else null,
                        )
                        // combinedClickable gives the long-press haptic itself; here it is ours to give.
                        share != null && dragSelectHost == null -> Modifier.pointerInput(Unit) { detectTapGestures(onLongPress = { haptics.performHapticFeedback(HapticFeedbackType.LongPress); currentShare?.invoke() }) }
                        else -> Modifier
                    },
                )
                .testTag("lyrics.line.$index")
                // One item per line: its text (and translation), its state; no live region.
                .clearAndSetSemantics {
                    contentDescription = a11yText
                    if (a11yState.isNotEmpty()) stateDescription = a11yState
                    if (dragSelecting) this.selected = dragSelected
                    if (line.startMs != null) onClick(seekHere) { onClick(); true }
                    if (share != null) onLongClick(shareLabel) { share(); true }
                    this[LyricsSemantics.Sweep] = sweep
                    this[LyricsSemantics.Voice] = if (line.background) "bg" else "main"
                    this[LyricsSemantics.Lit] = lit
                    this[LyricsSemantics.Focused] = focused
                    this[LyricsSemantics.Blur] = blur.value
                }
                // Offscreen: the line is drawn once at its own size and the layer scaled and moved, so
                // it grows and glides smoothly (text drawn scaled steps from pixel to pixel).
                .graphicsLayer {
                    // A background vocal also slides out from behind its line and grows from 80%
                    // (AMLL's reveal), or shrinks back and fades: one layer with the line's own
                    // motion (a placement layer around this one lost the line while it faded).
                    val reveal = if (line.background) shown.value.coerceIn(0f, 1f) else 1f
                    scaleX = scale.value * (0.8f + 0.2f * reveal); scaleY = scaleX
                    translationY = lag() - (1f - reveal) * 0.8f * height[0]
                    alpha = reveal
                    transformOrigin = if (line.background) androidx.compose.ui.graphics.TransformOrigin(if (side == 1) 1f else 0f, 0f) else origin
                    // A blurred line (or one still easing out of its blur) is a layer already, the
                    // blur's: no second one around it.
                    compositingStrategy = if (dragSelecting || selectHighlight.value > 0.005f || reducedMotion || blur > 0.dp || blurRadius.value > 0.05f) androidx.compose.ui.graphics.CompositingStrategy.Auto else androidx.compose.ui.graphics.CompositingStrategy.Offscreen
                }
                // Inside the moving layer (a blur outside it would cut off a line moved past its box).
                // Eased from one radius to the next as the focus moves on, not stepped, and set on
                // the layer, so it changes without recomposing. Decal edges (unbounded, no clip):
                // the default edge treatment clips the blurred glyphs to the line's box, so the halo
                // of text near the sides was cut off (#68); for the same reason a blurred line has
                // no offscreen layer of its own around the blur.
                .graphicsLayer {
                    val r = blurRadius.value.dp.toPx()
                    renderEffect = if (r > 0.1f) androidx.compose.ui.graphics.BlurEffect(r, r, androidx.compose.ui.graphics.TileMode.Decal) else null
                    clip = false
                }
                .drawBehind {
                    val bg = selectHighlight.value
                    if (bg > 0.005f) {
                        val padX = 12.dp.toPx()
                        val padY = 3.dp.toPx()
                        val r = 14.dp.toPx()
                        val topLeft = Offset(-padX, padY)
                        val rectSize = Size(size.width + padX * 2f, (size.height - padY * 2f).coerceAtLeast(0f))
                        drawRoundRect(
                            color = Color.White.copy(alpha = 0.14f * bg),
                            topLeft = topLeft,
                            size = rectSize,
                            cornerRadius = CornerRadius(r, r),
                        )
                        drawRoundRect(
                            color = Color.White.copy(alpha = 0.22f * bg),
                            topLeft = topLeft,
                            size = rectSize,
                            cornerRadius = CornerRadius(r, r),
                            style = Stroke(width = 1.dp.toPx()),
                        )
                    }
                }
                // Inside the layer: room for the words to rise and glow, at least 0.3 em (so more with
                // larger fonts, and a little more than 4 dp for background vocals already).
                .padding(vertical = maxOf(if (line.background) 4.dp else 10.dp, riseRoom))
                // Inside the scale: the bounds as drawn, the size as laid out.
                .onGloballyPositioned { coords[0] = it; onCoords?.invoke(it) },
            horizontalAlignment = if (side == 1) Alignment.End else Alignment.Start,
        ) {
            if (tier == LyricsTier.Syllable && line.syllables.isNotEmpty()) {
                val fullSweep = remember(line.syllables.size) { List(line.syllables.size) { 1f } }
                val shownSweep = if (dragSelected) fullSweep else sweep
                SyllableLineText(line, lineStyle, tone, shownSweep, heldTime[0], bright = { bright.value }, motion = !reducedMotion && !dragSelecting, background = line.background, near = near, modifier = Modifier.fillMaxWidth())
            } else {
                // Line-timed (and unsynced): the whole line lights at once; no syllables invented.
                BasicText(line.text, style = lineStyle, color = { androidx.compose.ui.graphics.lerp(tone.idle, tone.sung, bright.value) }, modifier = Modifier.fillMaxWidth())
            }
            line.translation?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = LyricsContrast.secondary, modifier = Modifier.padding(top = 4.dp)) }
        }
    }
}
