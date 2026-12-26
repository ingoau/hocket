package app.hocket.ui.lyrics

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import app.hocket.R
import app.hocket.core.api.Lyrics
import app.hocket.ui.a11y.LocalReducedMotion
import app.hocket.ui.components.DragSelectCallbacks
import app.hocket.ui.icons.HocketIcons

/**
 * Lyric lines being picked to share by holding one and dragging across others, in the player's
 * lyrics ([LyricsPage]) and in a song's details ([SongLyricsPage]): which are under the finger so
 * far, and where the lines sit on screen, for the share card to come out of them. The gesture is
 * [app.hocket.ui.components.lazyListDragSelect]'s, with [rememberLyricsDragCallbacks].
 */
@Stable
internal class LyricsDragSelection {
    /** The lines picked so far, by index; empty unless a drag is on. */
    var lines by mutableStateOf<Set<Int>>(emptySet())
        private set
    /** How many were picked last, for the badge to show as it fades. */
    var lastCount by mutableIntStateOf(1)
        private set
    val active: Boolean get() = lines.isNotEmpty()

    /** The line held first, and the one the finger is on (not state: read by the gesture only). */
    var anchor = -1
        private set
    var current = -1
        private set

    /** The list's coordinates and its lines' (not state: read on release and on close only). */
    var list: LayoutCoordinates? = null
    private val placed = mutableMapOf<Int, LayoutCoordinates>()

    /** Line [index] sits at [coords], or is gone (null). */
    fun place(index: Int, coords: LayoutCoordinates?) {
        if (coords != null) placed[index] = coords else placed.remove(index)
    }

    fun begin(index: Int) {
        anchor = index
        current = index
        pick(setOf(index))
    }

    fun move(index: Int) { current = index }

    fun pick(picked: Set<Int>) {
        lines = picked
        if (picked.isNotEmpty()) lastCount = picked.size
    }

    fun end() {
        lines = emptySet()
        anchor = -1
        current = -1
    }

    /** Where [picked] sit on screen now, those of them in the list's view: null with none there. */
    fun source(view: android.view.View, picked: Set<Int>): SourceLine? {
        val visible = screenBounds(view, list)
        return picked
            .mapNotNull { screenBounds(view, placed[it]) }
            .filter { visible == null || isLineVisibleInViewport(it, visible) }
            .reduceOrNull { a, b -> Rect(minOf(a.left, b.left), minOf(a.top, b.top), maxOf(a.right, b.right), maxOf(a.bottom, b.bottom)) }
            ?.let(::SourceLine)
    }
}

/**
 * What a hold and drag over [doc]'s lines does to [selection]: picks from the held line to the one
 * under the finger, up to [MAX_SHARED_LINES], and hands them to [onShare] when it lifts. [lineAt] is
 * the line at a list index (null for anything else there); only [isPickable] ones are picked.
 * [onBegin] and [onEnd] bracket the drag.
 */
@Composable
internal fun rememberLyricsDragCallbacks(
    doc: Lyrics,
    selection: LyricsDragSelection,
    lineAt: (Int) -> Int?,
    isPickable: (Int) -> Boolean,
    onShare: (LyricsShareRequest) -> Unit,
    onBegin: () -> Unit = {},
    onEnd: () -> Unit = {},
): DragSelectCallbacks {
    val haptics = LocalHapticFeedback.current
    val view = LocalView.current
    val latestLineAt by rememberUpdatedState(lineAt)
    val latestPickable by rememberUpdatedState(isPickable)
    val latestShare by rememberUpdatedState(onShare)
    val latestBegin by rememberUpdatedState(onBegin)
    val latestEnd by rememberUpdatedState(onEnd)
    return remember(doc, selection, haptics, view) {
        object : DragSelectCallbacks {
            private var capNotified = false

            override fun isSelectable(lazyIndex: Int): Boolean = latestLineAt(lazyIndex)?.let { latestPickable(it) } == true

            override fun onStart(anchorIndex: Int): Boolean {
                val i = latestLineAt(anchorIndex) ?: return false
                if (!latestPickable(i)) return false
                latestBegin()
                capNotified = false
                selection.begin(i)
                return true
            }

            override fun onRangeChange(anchorIndex: Int, currentIndex: Int) {
                val start = selection.anchor.takeIf { it in doc.lines.indices } ?: latestLineAt(anchorIndex) ?: return
                val end = latestLineAt(currentIndex) ?: return
                selection.move(end)
                val next = dragSharedLineRange(doc, start, end, isPickable = { latestPickable(it) })
                if (next.isNotEmpty() && next != selection.lines) {
                    selection.pick(next)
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
                if (selection.lines.size < MAX_SHARED_LINES) return true
                return when {
                    direction > 0 -> selection.current < selection.anchor
                    direction < 0 -> selection.current > selection.anchor
                    else -> true
                }
            }

            override fun onEnd(cancelled: Boolean) {
                val picked = selection.lines
                val anchor = selection.anchor
                selection.end()
                latestEnd()
                if (!cancelled && picked.isNotEmpty()) latestShare(LyricsShareRequest(
                    lines = picked,
                    anchorLine = if (anchor in picked) anchor else picked.min(),
                    source = { selection.source(view, picked) },
                ))
            }
        }
    }
}

/** A pill over the lyrics while lines are dragged across: how many are picked, of how many at most. */
@Composable
internal fun LyricsDragBadge(selection: LyricsDragSelection, modifier: Modifier = Modifier) {
    val reducedMotion = LocalReducedMotion.current
    AnimatedVisibility(
        visible = selection.active,
        enter = if (reducedMotion) fadeIn(snap()) else fadeIn(tween(120)) + scaleIn(tween(150), initialScale = 0.92f),
        exit = if (reducedMotion) fadeOut(snap()) else fadeOut(tween(100)) + scaleOut(tween(120), targetScale = 0.92f),
        modifier = modifier,
    ) {
        Surface(
            shape = CircleShape,
            color = Color.Black.copy(alpha = 0.78f),
            contentColor = Color.White,
            shadowElevation = 4.dp,
            modifier = Modifier.testTag("lyrics.dragSelect.badge"),
        ) {
            Row(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(HocketIcons.Filled.Share, null, Modifier.size(16.dp), tint = Color.White)
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.lyrics_share_drag_count, selection.lastCount, MAX_SHARED_LINES), style = MaterialTheme.typography.labelLarge, color = Color.White)
            }
        }
    }
}
