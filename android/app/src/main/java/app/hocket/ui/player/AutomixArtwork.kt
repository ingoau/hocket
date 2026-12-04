package app.hocket.ui.player

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.core.api.ActiveTransition
import app.hocket.core.client.AutomixClock
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.components.Artwork

/**
 * Tracks an active AutoMix / crossfade transition for [nowPlayingKey] and returns the active
 * transition along with a draw-phase progress reader (`0f..1f`). Only runs a frame loop while a
 * transition is playing and below `1f`, so reading the lambda inside `graphicsLayer` causes zero
 * recompositions per frame.
 */
@Composable
internal fun rememberAutomixTransition(nowPlayingKey: String?): Pair<ActiveTransition?, () -> Float> {
    val client = LocalCoreClient.current
    // Only the transition and the clock offset are read, through derived states: the caller (the
    // whole now-playing sheet) must not recompose on every volume step or ping.
    val transport = client.transport.collectAsStateWithLifecycle()
    val connection = client.connection.collectAsStateWithLifecycle()
    val transition by remember { derivedStateOf { transport.value.transition } }
    val clockOffsetMs by remember { derivedStateOf { connection.value.clockOffsetMs } }
    val active = AutomixClock.activeFor(transition, nowPlayingKey)

    val progressState = remember { mutableFloatStateOf(0f) }
    val pairGuard = remember { PairGuard() }

    // A new transition between the same two items (after a cut the UI never saw, say) starts over.
    val pairKey = active?.let { "${it.fromKey}\u0000${it.toKey}\u0000${it.startMs}\u0000${it.endMs}" }
    if (pairGuard.pairKey != pairKey) {
        pairGuard.pairKey = pairKey
        pairGuard.maxProgress = 0f
        progressState.floatValue = if (active != null) {
            AutomixClock.progress(active, client.now(), clockOffsetMs).also {
                pairGuard.maxProgress = it
            }
        } else {
            0f
        }
    }

    LaunchedEffect(
        pairKey,
        active?.isPlaying,
        active?.elapsedMs,
        active?.takenAt,
        active?.startMs,
        active?.endMs,
        clockOffsetMs,
    ) {
        if (active == null) {
            progressState.floatValue = 0f
            return@LaunchedEffect
        }
        fun sample(): Float {
            val raw = AutomixClock.progress(active, client.now(), clockOffsetMs)
            // Monotonic against small resyncs (the handover's restamp); a big step back is a new fade.
            val next = if (raw < pairGuard.maxProgress - RESTART_DROP) raw else maxOf(pairGuard.maxProgress, raw)
            pairGuard.maxProgress = next
            progressState.floatValue = next
            return next
        }
        var current = sample()
        if (!active.isPlaying) return@LaunchedEffect
        while (current < 1f) {
            withFrameMillis {
                current = sample()
            }
        }
    }

    return active to { progressState.floatValue }
}

/** A step back in progress at least this big is a new fade, not a resync. */
private const val RESTART_DROP = 0.2f

private class PairGuard {
    var pairKey: String? = null
    var maxProgress: Float = 0f
}

/**
 * Renders [coverArt], or cross-dissolves gradually from `transition.fromCoverArt` to
 * `transition.toCoverArt` using [progress] (read in the draw phase) while an AutoMix / crossfade
 * transition is active. Keys both layers by cover ID so handover causes no image reload or jump.
 */
@Composable
internal fun AutomixArtwork(
    coverArt: String?,
    size: Int,
    contentDescription: String?,
    modifier: Modifier = Modifier,
    shape: Shape = RectangleShape,
    transition: ActiveTransition? = null,
    progress: () -> Float = { 0f },
    fromModifier: Modifier = Modifier,
    toModifier: Modifier = Modifier,
    fadeOutFrom: Boolean = false,
) {
    if (transition == null) {
        Artwork(coverArt, size, contentDescription, modifier.then(fromModifier), shape)
        return
    }
    Box(modifier.clip(shape)) {
        key(transition.fromCoverArt) {
            Artwork(
                transition.fromCoverArt,
                size,
                null,
                // A see-through outgoing layer (an immersive artwork's feathered edges) fades out,
                // or it shows through the incoming one and vanishes when the mix ends.
                Modifier.fillMaxSize().then(if (fadeOutFrom) Modifier.graphicsLayer { alpha = 1f - progress() } else Modifier).then(fromModifier),
                RectangleShape,
            )
        }
        key(transition.toCoverArt) {
            Artwork(
                transition.toCoverArt,
                size,
                contentDescription,
                Modifier
                    .fillMaxSize()
                    .graphicsLayer { alpha = progress() }
                    .then(toModifier),
                RectangleShape,
            )
        }
    }
}
