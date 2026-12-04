package app.hocket.core.client

import app.hocket.core.api.ActiveTransition
import app.hocket.core.api.PositionStamp
import app.hocket.core.api.TransportState

/**
 * Extrapolates playback position from the last [PositionStamp] the way the Connect protocol
 * intends: `position + (now - takenAt) * rate` while playing, frozen otherwise. `takenAt` is on the
 * session clock, so the connection's `clockOffsetMs` (session - local) is applied first.
 *
 * Pure so it can be unit-tested; the 60 Hz ticker in [CoreClient] just calls it every frame.
 */
object PositionClock {
    fun extrapolate(stamp: PositionStamp, nowLocalMs: Double, clockOffsetMs: Double = 0.0, durationMs: Long? = null): Long {
        val base = stamp.positionMs.toLong()
        if (!stamp.isPlaying) return clamp(base, durationMs)
        val sessionNow = nowLocalMs + clockOffsetMs
        val elapsed = (sessionNow - stamp.takenAt).coerceAtLeast(0.0) * stamp.rate
        return clamp(base + elapsed.toLong(), durationMs)
    }

    fun extrapolate(transport: TransportState, nowLocalMs: Double, clockOffsetMs: Double = 0.0, durationMs: Long? = null): Long =
        extrapolate(transport.position, nowLocalMs, clockOffsetMs, durationMs)

    private fun clamp(value: Long, durationMs: Long?): Long {
        val lower = value.coerceAtLeast(0)
        return if (durationMs != null && durationMs > 0) lower.coerceAtMost(durationMs) else lower
    }
}

/**
 * Extrapolates visual fade progress (`0f..1f`) for an active AutoMix / crossfade transition from
 * [TransportState.transition]. Mirrors [PositionClock] so pause/resume, buffering, and session
 * clock offsets stay aligned with the audio fade.
 */
object AutomixClock {
    private const val MAX_EXTRAPOLATE_GAP_MS = 3_600_000.0

    fun activeFor(transition: ActiveTransition?, nowPlayingKey: String?): ActiveTransition? {
        if (transition == null || nowPlayingKey == null) return null
        if (nowPlayingKey != transition.fromKey && nowPlayingKey != transition.toKey) return null
        if (transition.endMs <= transition.startMs) return null
        if (transition.fromCoverArt == transition.toCoverArt) return null
        return transition
    }

    fun progress(transition: ActiveTransition, nowLocalMs: Double, clockOffsetMs: Double = 0.0): Float {
        val start = transition.startMs.toDouble()
        val end = transition.endMs.toDouble()
        val span = end - start
        if (span <= 0.0) return 1f
        val base = transition.elapsedMs.toDouble()
        val elapsed = if (transition.isPlaying) {
            val dt = nowLocalMs + clockOffsetMs - transition.takenAt
            if (dt in 0.0..MAX_EXTRAPOLATE_GAP_MS) (base + dt).coerceAtMost(end) else base.coerceAtMost(end)
        } else {
            base.coerceAtMost(end)
        }
        return ((elapsed - start) / span).toFloat().coerceIn(0f, 1f)
    }
}
