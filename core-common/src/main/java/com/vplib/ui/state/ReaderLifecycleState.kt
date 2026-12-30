package com.vplib.ui.state

/**
 * T-FV-10: pure reducer for the Android reader lifecycle state machine.
 *
 * One-to-one mirror of `verification/quint/android_lifecycle.qnt`:
 * - Surface lifecycle: `surfaceGen` / `surfaceAlive` / `renderGen` / `renderActive`.
 * - Async pagination: `paginationGen` / `committedPageGen`.
 *
 * Invariants (property-tested in `ReaderLifecycleStateTest`):
 * - `Inv_NoUseAfterFreeSurface`: a render task is only active while the surface
 *   is alive and its generation is the current surface generation.
 * - `Inv_NoStalePageCommit`: the committed page always belongs to the current
 *   pagination generation; stale job results are dropped.
 */
data class ReaderLifecycleState(
    val surfaceGen: Long = 1L,
    val surfaceAlive: Boolean = true,
    val renderGen: Long = 1L,
    val renderActive: Boolean = true,
    val paginationGen: Long = 1L,
    val committedPageGen: Long = 1L,
) {
    /** No-use-after-free invariant (mirrors Inv_NoUseAfterFreeSurface). */
    val noUseAfterFreeSurface: Boolean
        get() = (surfaceAlive || !renderActive) &&
            (!renderActive || (surfaceAlive && renderGen == surfaceGen))

    /** No-stale-commit invariant (mirrors Inv_NoStalePageCommit). */
    val noStalePageCommit: Boolean
        get() = committedPageGen <= paginationGen

    /** A render frame issued for [generation] may be submitted now. */
    fun acceptsFrame(generation: Long): Boolean =
        surfaceAlive && generation == surfaceGen

    /** A pagination job issued for [generation] may commit its result now. */
    fun acceptsPage(generation: Long): Boolean =
        generation == paginationGen
}

sealed interface ReaderLifecycleEvent {
    data object SurfaceDestroyed : ReaderLifecycleEvent
    data object SurfaceRecreated : ReaderLifecycleEvent
    data object TypographyChanged : ReaderLifecycleEvent
    data class FrameSubmitted(val generation: Long) : ReaderLifecycleEvent
    data class StaleFrameRejected(val generation: Long) : ReaderLifecycleEvent
    data class PageCommitted(val generation: Long) : ReaderLifecycleEvent
    data class StalePageRejected(val generation: Long) : ReaderLifecycleEvent
}

/** Pure state transition function. Illegal events leave the state unchanged. */
fun reduce(state: ReaderLifecycleState, event: ReaderLifecycleEvent): ReaderLifecycleState =
    when (event) {
        is ReaderLifecycleEvent.SurfaceDestroyed ->
            if (!state.surfaceAlive) {
                state
            } else {
                val nextGen = state.surfaceGen + 1
                state.copy(
                    surfaceGen = nextGen,
                    surfaceAlive = false,
                    renderGen = nextGen,
                    renderActive = false,
                )
            }
        is ReaderLifecycleEvent.SurfaceRecreated ->
            if (state.surfaceAlive) {
                state
            } else {
                val nextGen = state.surfaceGen + 1
                state.copy(
                    surfaceGen = nextGen,
                    surfaceAlive = true,
                    renderGen = nextGen,
                    renderActive = true,
                )
            }
        is ReaderLifecycleEvent.TypographyChanged ->
            state.copy(
                paginationGen = state.paginationGen + 1,
            )
        is ReaderLifecycleEvent.FrameSubmitted ->
            if (state.acceptsFrame(event.generation)) {
                state.copy(renderGen = state.surfaceGen, renderActive = true)
            } else {
                state
            }
        is ReaderLifecycleEvent.StaleFrameRejected -> state
        is ReaderLifecycleEvent.PageCommitted ->
            if (state.acceptsPage(event.generation)) {
                state.copy(committedPageGen = event.generation)
            } else {
                state
            }
        is ReaderLifecycleEvent.StalePageRejected -> state
    }
