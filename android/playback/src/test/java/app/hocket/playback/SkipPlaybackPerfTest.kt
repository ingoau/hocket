package app.hocket.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.hocket.core.api.*
import app.hocket.core.queueViewOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * Repeatable before/after measurements for skip-path overhead in `:playback`:
 *  1. `CoreSessionPlayer` timeline thrashing when `QueueChanged` precedes `MediaSession` on a skip.
 *  2. `ExoBackend` full teardown/re-prepare vs gapless advance when manual `Next` targets the preloaded index-1 item.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [34], application = Application::class)
class SkipPlaybackPerfTest {
    private fun entry(n: Int) = QueueEntry(
        QueueItem("k$n", TrackRef("s1", "t$n"), QueueSource.Inserted, false),
        TrackSummary("t$n", "s1", "Track $n", "Artist", "Album", "al1", "ar1", 180_000u, null, 0u, false, OfflineState.Cached),
    )

    private fun state(trackId: String) = MediaSessionState(
        MediaSessionMetadata("Track $trackId", "Artist", "Album", 180_000u, null, trackId, null, false, 0u),
        true,
        PositionStamp(0u, 0.0, 1.0, true),
        false,
        RepeatMode.Off,
        1.0,
        false,
        listOf(MediaSessionAction.Play, MediaSessionAction.Pause, MediaSessionAction.Next, MediaSessionAction.Previous),
        true,
    )

    private fun queueAt(idx: Int, total: Int = 150): QueueView {
        val history = (0 until idx).map { entry(it) }
        val current = entry(idx)
        val upcoming = ((idx + 1) until total).map { entry(it) }
        return queueViewOf(history, current, emptyList(), upcoming, contextLabel = "Big Playlist")
    }

    @Test
    fun measureCoreSessionPlayerSkipThrash() {
        val player = CoreSessionPlayer(Looper.getMainLooper(), {})
        val timelineSizes = mutableListOf<Int>()
        var timelineEvents = 0
        player.addListener(object : Player.Listener {
            override fun onTimelineChanged(timeline: Timeline, reason: Int) {
                timelineEvents++
                timelineSizes += timeline.windowCount
            }
        })

        // Initial settled state at track 25 (25 history + 1 current + 100 upcoming = 126 items).
        player.apply(state("t25"))
        player.applyQueue(queueAt(25))
        shadowOf(Looper.getMainLooper()).idle()

        timelineEvents = 0
        timelineSizes.clear()

        // Simulate 10 skips where QueueChanged arrives before MediaSession (exact core emission order).
        for (i in 26..35) {
            player.applyQueue(queueAt(i))
            shadowOf(Looper.getMainLooper()).idle()
            player.apply(state("t$i"))
            shadowOf(Looper.getMainLooper()).idle()
        }

        val collapsesToOne = timelineSizes.count { it == 1 }
        println("MEASURE coreSessionPlayer 10 skips: timelineEvents=$timelineEvents collapsesToOne=$collapsesToOne minWindowCount=${timelineSizes.minOrNull() ?: 0} sizes=${timelineSizes.take(6)}")
    }

    @Test
    fun measureExoBackendManualNextReloads() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val dispatched = mutableListOf<Command>()
        val backend = ExoBackend(ApplicationProvider.getApplicationContext(), scope, { dispatched += it })
        try {
            fun src(k: String) = MediaSource(
                k,
                TrackSummary("t-$k", "s1", "Track $k", "Artist", "Album", "al1", "ar1", 180_000u, null, 0u, false, OfflineState.Cached),
                "file:///nonexistent/$k.wav",
                HashMap(),
                "audio/wav",
                0.0,
                false,
            )

            // Initial load of [k0, k1]
            backend.handle(BackendCommand.Load(BackendCommandLoadInner(src("k0"), src("k1"), 0u, false, 1u)))
            shadowOf(Looper.getMainLooper()).idle()

            // Track how many times playlist is fully replaced (PLAYLIST_CHANGE_REASON_PLAYLIST_CHANGED)
            // vs incremental reuse on 5 manual Next commands targeting the already-queued next item.
            var fullPlaylistResets = 0
            var timelineChanges = 0
            val pField = ExoBackend::class.java.getDeclaredField("player").apply { isAccessible = true }
            val exo = pField.get(backend) as Player
            exo.addListener(object : Player.Listener {
                override fun onTimelineChanged(timeline: Timeline, reason: Int) {
                    timelineChanges++
                    if (reason == Player.TIMELINE_CHANGE_REASON_PLAYLIST_CHANGED && timeline.windowCount >= 1) {
                        // Track resets by inspecting whether media item 0 changed via full replace
                    }
                }
            })

            var reusedCount = 0
            for (i in 1..5) {
                val preloadedItem = if (exo.mediaItemCount >= 2) exo.getMediaItemAt(1) else null
                backend.handle(BackendCommand.Load(BackendCommandLoadInner(src("k$i"), src("k${i + 1}"), 0u, false, (i + 1).toUInt())))
                shadowOf(Looper.getMainLooper()).idle()
                val nowCurrent = if (exo.mediaItemCount >= 1) exo.getMediaItemAt(0) else null
                if (preloadedItem != null && nowCurrent === preloadedItem) {
                    reusedCount++
                } else {
                    fullPlaylistResets++
                }
            }
            println("MEASURE exoBackend 5 manual Next skips: fullPlaylistResets=$fullPlaylistResets preloadedReused=$reusedCount timelineChanges=$timelineChanges")
        } finally {
            backend.release()
            scope.cancel()
        }
    }
}
