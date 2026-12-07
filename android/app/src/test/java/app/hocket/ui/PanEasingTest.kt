package app.hocket.ui

import app.hocket.ui.nav.PanPredictiveEasing
import app.hocket.ui.nav.artworkPoseRotation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Predictive-back camera-pan curve and shared-artwork pose rotation invariants. */
class PanEasingTest {
    @Test
    fun startsAtZeroEndsAtOneIsMonotoneAndResponsiveEarly() {
        val e = PanPredictiveEasing
        assertEquals(0f, e.transform(0f), 1e-5f)
        assertEquals(1f, e.transform(1f), 1e-5f)
        var prev = -1f
        for (i in 0..40) {
            val v = e.transform(i / 40f)
            assertTrue("monotone at ${i / 40f}: $v after $prev", v + 1e-4f >= prev)
            assertTrue("never overshoots at ${i / 40f}: $v", v <= 1.0001f)
            prev = v
        }
        val fifth = e.transform(0.2f)
        assertTrue("responsive early scrub (~36% at t=0.2): $fifth", fifth in 0.30f..0.45f)
    }

    @Test
    fun destinationArtworkStaysUprightWhenItsOwnSourceIsNotInTheTransition() {
        val lean = -10f
        // Albums Recent card transitioning to/from AlbumDetailScreen: Library fan is not matched.
        assertEquals(0f, artworkPoseRotation(lean, source = false, isMatchFound = false, shown = 0f), 1e-5f)
        assertEquals(0f, artworkPoseRotation(lean, source = false, isMatchFound = false, shown = 0.5f), 1e-5f)
        assertEquals(0f, artworkPoseRotation(lean, source = false, isMatchFound = false, shown = 1f), 1e-5f)
        // Matched Library -> Albums flight: straightens from lean to 0 as Albums becomes visible.
        assertEquals(lean, artworkPoseRotation(lean, source = false, isMatchFound = true, shown = 0f), 1e-5f)
        assertEquals(lean * 0.5f, artworkPoseRotation(lean, source = false, isMatchFound = true, shown = 0.5f), 1e-5f)
        assertEquals(0f, artworkPoseRotation(lean, source = false, isMatchFound = true, shown = 1f), 1e-5f)
        // Library fan source: keeps its resting tilt when unmatched (e.g. tab switch or other push).
        assertEquals(lean, artworkPoseRotation(lean, source = true, isMatchFound = false, shown = 0f), 1e-5f)
        assertEquals(lean, artworkPoseRotation(lean, source = true, isMatchFound = false, shown = 1f), 1e-5f)
        // Matched Albums -> Library return: leans from upright back into the fan as Library arrives.
        assertEquals(0f, artworkPoseRotation(lean, source = true, isMatchFound = true, shown = 0f), 1e-5f)
        assertEquals(lean, artworkPoseRotation(lean, source = true, isMatchFound = true, shown = 1f), 1e-5f)
    }
}
