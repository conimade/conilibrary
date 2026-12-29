package com.vplib.ui.state

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * T-FV-10: reducer tests mirroring the Quint model invariants
 * `Inv_NoUseAfterFreeSurface` and `Inv_NoStalePageCommit`.
 */
class ReaderLifecycleStateTest {
    private fun assertInvariants(state: ReaderLifecycleState) {
        assertTrue("no use-after-free surface", state.noUseAfterFreeSurface)
        assertTrue("no stale page commit", state.noStalePageCommit)
    }

    @Test
    fun surfaceDestroyInvalidatesRenderTaskAndRecreateRestoresIt() {
        var state = ReaderLifecycleState()
        assertInvariants(state)
        assertTrue(state.acceptsFrame(1L))

        state = reduce(state, ReaderLifecycleEvent.SurfaceDestroyed)
        assertInvariants(state)
        assertFalse(state.surfaceAlive)
        assertFalse(state.renderActive)
        assertFalse("stale frame must be rejected after destroy", state.acceptsFrame(1L))

        // Stale frame submission does not reactivate rendering.
        val rejected = reduce(state, ReaderLifecycleEvent.FrameSubmitted(1L))
        assertEquals(state, rejected)
        assertInvariants(rejected)

        state = reduce(state, ReaderLifecycleEvent.SurfaceRecreated)
        assertInvariants(state)
        assertTrue(state.surfaceAlive)
        assertTrue(state.acceptsFrame(state.surfaceGen))
    }

    @Test
    fun typographyChangeRejectsStalePaginationCommit() {
        var state = ReaderLifecycleState()
        assertInvariants(state)
        val oldGeneration = state.paginationGen

        state = reduce(state, ReaderLifecycleEvent.TypographyChanged)
        assertInvariants(state)
        assertFalse(state.acceptsPage(oldGeneration))

        val stale = reduce(state, ReaderLifecycleEvent.PageCommitted(oldGeneration))
        assertEquals(state, stale)
        assertInvariants(stale)

        val current = state.paginationGen
        state = reduce(state, ReaderLifecycleEvent.PageCommitted(current))
        assertInvariants(state)
        assertEquals(current, state.committedPageGen)
    }

    @Test
    fun illegalTransitionsAreNoOps() {
        val initial = ReaderLifecycleState()
        assertEquals(initial, reduce(initial, ReaderLifecycleEvent.SurfaceRecreated))
        val destroyed = reduce(initial, ReaderLifecycleEvent.SurfaceDestroyed)
        assertEquals(destroyed, reduce(destroyed, ReaderLifecycleEvent.SurfaceDestroyed))
        assertEquals(initial, reduce(initial, ReaderLifecycleEvent.StaleFrameRejected(1L)))
        assertEquals(initial, reduce(initial, ReaderLifecycleEvent.StalePageRejected(9L)))
    }

    @Test
    fun exhaustiveInterleavingsKeepBothInvariants() {
        val events: List<ReaderLifecycleEvent> = buildList {
            for (g in 1L..4L) {
                add(ReaderLifecycleEvent.FrameSubmitted(g))
                add(ReaderLifecycleEvent.StaleFrameRejected(g))
                add(ReaderLifecycleEvent.PageCommitted(g))
                add(ReaderLifecycleEvent.StalePageRejected(g))
            }
            add(ReaderLifecycleEvent.SurfaceDestroyed)
            add(ReaderLifecycleEvent.SurfaceRecreated)
            add(ReaderLifecycleEvent.TypographyChanged)
        }
        // Deterministic bounded exploration of all event sequences of length 3.
        for (a in events) {
            val s1 = reduce(ReaderLifecycleState(), a)
            assertInvariants(s1)
            for (b in events) {
                val s2 = reduce(s1, b)
                assertInvariants(s2)
                for (c in events) {
                    val s3 = reduce(s2, c)
                    assertInvariants(s3)
                }
            }
        }
    }
}
