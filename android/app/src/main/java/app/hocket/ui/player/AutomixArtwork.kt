package app.hocket.ui.player

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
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
    val transport by client.transport.collectAsStateWithLifecycle()
    val connection by client.connection.collectAsStateWithLifecycle()
    val active = AutomixClock.activeFor(transport.transition, nowPlayingKey)
    val clockOffsetMs = connection.clockOffsetMs

    val progressState = remember { mutableFloatStateOf(0f) }
    val pairGuard = remember { PairGuard() }

    val pairKey = active?.let { "${it.fromKey}\u0000${it.toKey}" }
    if (pairGuard.pairKey != pairKey) {
        pairGuard.pairKey = pairKey
        pairGuard.maxProgress = 0f
        progressState.floatValue = if (active != null) {
            AutomixClock.progress(active, System.currentTimeMillis().toDouble(), clockOffsetMs).also {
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
            val raw = AutomixClock.progress(active, System.currentTimeMillis().toDouble(), clockOffsetMs)
            val next = maxOf(pairGuard.maxProgress, raw)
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
                Modifier.fillMaxSize().then(fromModifier),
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
