package app.hocket.cast

import com.google.android.gms.cast.MediaStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CastStatusTest {
    private val s = CastStatus()

    @Test
    fun aLoadReportsReadyOnceThenEachChangeOnce() {
        s.loading("k1")
        // The load already said it is buffering.
        assertEquals(emptyList<CastStatus.Event>(), s.update("k1", MediaStatus.PLAYER_STATE_LOADING, 0))
        assertEquals(listOf(CastStatus.Event.Ready, CastStatus.Event.Playing), s.update("k1", MediaStatus.PLAYER_STATE_PLAYING, 0))
        assertEquals(emptyList<CastStatus.Event>(), s.update("k1", MediaStatus.PLAYER_STATE_PLAYING, 0))
        assertEquals(listOf(CastStatus.Event.Paused), s.update("k1", MediaStatus.PLAYER_STATE_PAUSED, 0))
        assertEquals(listOf(CastStatus.Event.Buffering), s.update("k1", MediaStatus.PLAYER_STATE_BUFFERING, 0))
        assertEquals(listOf(CastStatus.Event.Playing), s.update("k1", MediaStatus.PLAYER_STATE_PLAYING, 0))
    }

    @Test
    fun finishingEndsOnceAndAnErrorFails() {
        s.loading("k1")
        s.update("k1", MediaStatus.PLAYER_STATE_PLAYING, 0)
        assertEquals(listOf(CastStatus.Event.Ended), s.update("k1", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_FINISHED))
        assertEquals(emptyList<CastStatus.Event>(), s.update("k1", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_FINISHED))
        s.loading("k2")
        assertEquals(listOf(CastStatus.Event.Failed), s.update("k2", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_ERROR))
        // Replaced by a load: nothing about the item.
        s.loading("k3")
        assertEquals(emptyList<CastStatus.Event>(), s.update("k3", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_INTERRUPTED))
    }

    @Test
    fun aPreloadedFollowUpNeedsNoReady() {
        s.loading("k1")
        s.update("k1", MediaStatus.PLAYER_STATE_PLAYING, 0)
        s.transitioned("k2")
        assertEquals(listOf(CastStatus.Event.Playing), s.update("k2", MediaStatus.PLAYER_STATE_PLAYING, 0))
    }

    @Test
    fun onlyWaitForAnAdvanceAtTheEndOfAPlayingItemWithAFollowUp() {
        assertTrue(CastRenderer.awaitQueueAdvance(true, true, 285_059, 293_360))
        assertTrue(CastRenderer.awaitQueueAdvance(true, true, 230_000, 240_000))
        assertFalse(CastRenderer.awaitQueueAdvance(true, true, 40_000, 240_000))
        assertFalse(CastRenderer.awaitQueueAdvance(true, true, 40_000, 0))
        assertFalse(CastRenderer.awaitQueueAdvance(true, true, 0, 8_000))
        assertFalse(CastRenderer.awaitQueueAdvance(false, true, 235_000, 240_000))
        assertFalse(CastRenderer.awaitQueueAdvance(true, false, 235_000, 240_000))
    }

    @Test
    fun aQueuedItemStartingSupersedesThePreviousItemsDecodeError() {
        s.loading("a")
        s.update("a", MediaStatus.PLAYER_STATE_PLAYING, 0)
        val error = checkNotNull(s.claimFailure())
        assertNull(s.claimFailure())
        s.transitioned("b")
        assertEquals(listOf(CastStatus.Event.Playing), s.update("b", MediaStatus.PLAYER_STATE_PLAYING, 0))
        assertFalse(s.isCurrent(error))
        // The new item can fail in its own right without another explicit load.
        val nextError = checkNotNull(s.claimFailure())
        assertTrue(s.isCurrent(nextError))
        s.transitioned("b")
        assertFalse(s.isCurrent(nextError))
    }

    @Test
    fun onlyAnUnresolvedFailureOfTheSameLoadSurvives() {
        s.loading("a")
        val error = checkNotNull(s.claimFailure())
        s.update("a", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_ERROR)
        assertTrue(s.isCurrent(error))
        assertNull(s.claimFailure())
        s.loading("a")
        assertFalse(s.isCurrent(error))
        val retry = checkNotNull(s.claimFailure())
        s.update("a", MediaStatus.PLAYER_STATE_IDLE, MediaStatus.IDLE_REASON_FINISHED)
        assertFalse(s.isCurrent(retry))
        s.reset()
        assertNull(s.claimFailure())
    }

    @Test
    fun aTranscodeStartsAtItsOffsetInWholeSeconds() {
        val url = "https://srv/rest/stream?id=t0&format=mp3"
        assertEquals(url, CastRenderer.streamUrl(url, 0))
        assertEquals("$url&timeOffset=42", CastRenderer.streamUrl(url, 42_000))
        assertEquals("https://srv/s?timeOffset=1", CastRenderer.streamUrl("https://srv/s", 1_999))
    }
}
