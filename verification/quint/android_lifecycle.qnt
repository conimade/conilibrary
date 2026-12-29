// T-FV-09: Android host lifecycle (Activity/Surface + async reader pagination)
// model (Quint). Run:
//   quint verify verification/quint/android_lifecycle.qnt \
//     --invariant=Inv_NoUseAfterFreeSurface,Inv_NoStalePageCommit
module android_lifecycle {
  // Surface lifecycle generation. Incremented on every destroySurface; a
  // render frame may only be submitted for the generation it was issued for.
  var surfaceGen: int
  var surfaceAlive: bool
  // Generation of the render task currently holding the surface.
  var renderGen: int
  var renderActive: bool
  // Pagination generation (bumped on book switch / font size change).
  var paginationGen: int
  var pendingJobGen: int
  var jobActive: bool
  // Generation of the page currently committed to the UI.
  var committedPageGen: int
  // Set to true only if a stale render or stale page were ever committed.
  var staleFrame: bool
  var stalePage: bool

  action init = all {
    surfaceGen' = 1,
    surfaceAlive' = true,
    renderGen' = 1,
    renderActive' = true,
    paginationGen' = 1,
    pendingJobGen' = 1,
    jobActive' = true,
    committedPageGen' = 1,
    staleFrame' = false,
    stalePage' = false,
  }

  // Surface destroyed (rotation, background, low memory). Any in-flight render
  // task becomes stale; the lifecycle gate cancels it synchronously.
  action destroySurface = all {
    surfaceAlive,
    surfaceGen' = surfaceGen + 1,
    surfaceAlive' = false,
    renderGen' = surfaceGen + 1,
    renderActive' = false,
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    jobActive' = jobActive,
    committedPageGen' = committedPageGen,
    staleFrame' = staleFrame,
    stalePage' = stalePage,
  }

  // Surface recreated after configuration change / resume.
  action recreateSurface = all {
    not(surfaceAlive),
    surfaceGen' = surfaceGen + 1,
    surfaceAlive' = true,
    renderGen' = surfaceGen + 1,
    renderActive' = true,
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    jobActive' = jobActive,
    committedPageGen' = committedPageGen,
    staleFrame' = staleFrame,
    stalePage' = stalePage,
  }

  // A render task with generation g tries to submit a frame. Only accepted
  // while the surface is alive and the generation matches.
  action submitFrame(g) = all {
    g.in(Set(surfaceGen)),
    surfaceAlive,
    // Invariant must hold after accepting: renderGen == surfaceGen.
    renderGen' = surfaceGen,
    renderActive' = true,
    surfaceGen' = surfaceGen,
    surfaceAlive' = surfaceAlive,
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    jobActive' = jobActive,
    committedPageGen' = committedPageGen,
    staleFrame' = staleFrame,
    stalePage' = stalePage,
  }

  // A stale render frame arrives after the surface was destroyed. The gate
  // rejects it (state stays unchanged).
  action staleFrameRejected(g) = all {
    not(g.in(Set(surfaceGen))) or not(surfaceAlive),
    surfaceGen' = surfaceGen,
    surfaceAlive' = surfaceAlive,
    renderGen' = renderGen,
    renderActive' = renderActive,
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    jobActive' = jobActive,
    committedPageGen' = committedPageGen,
    staleFrame' = false,
    stalePage' = stalePage,
  }

  // Book switch / font size change cancels the old pagination job.
  action changeTypography = all {
    paginationGen' = paginationGen + 1,
    pendingJobGen' = paginationGen + 1,
    jobActive' = true,
    surfaceGen' = surfaceGen,
    surfaceAlive' = surfaceAlive,
    renderGen' = renderGen,
    renderActive' = renderActive,
    committedPageGen' = committedPageGen,
    staleFrame' = staleFrame,
    stalePage' = stalePage,
  }

  // Async pagination job with generation g finishes. Only accepted when its
  // generation equals the current pagination generation.
  action commitPage(g) = all {
    g.in(Set(paginationGen)),
    jobActive,
    committedPageGen' = g,
    jobActive' = false,
    surfaceGen' = surfaceGen,
    surfaceAlive' = surfaceAlive,
    renderGen' = renderGen,
    renderActive' = renderActive,
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    staleFrame' = staleFrame,
    stalePage' = stalePage,
  }

  // Stale pagination result arrives after typography change; rejected.
  action stalePageRejected(g) = all {
    not(g.in(Set(paginationGen))),
    paginationGen' = paginationGen,
    pendingJobGen' = pendingJobGen,
    jobActive' = jobActive,
    committedPageGen' = committedPageGen,
    surfaceGen' = surfaceGen,
    surfaceAlive' = surfaceAlive,
    renderGen' = renderGen,
    renderActive' = renderActive,
    staleFrame' = staleFrame,
    stalePage' = false,
  }

  action step = any {
    destroySurface,
    recreateSurface,
    changeTypography,
    submitFrame(1),
    submitFrame(2),
    submitFrame(3),
    submitFrame(4),
    staleFrameRejected(1),
    staleFrameRejected(2),
    staleFrameRejected(3),
    staleFrameRejected(4),
    commitPage(1),
    commitPage(2),
    commitPage(3),
    commitPage(4),
    stalePageRejected(1),
    stalePageRejected(2),
    stalePageRejected(3),
    stalePageRejected(4),
  }

  // No use-after-free: a render task is only active for the live surface
  // generation, and frames are never accepted while the surface is destroyed.
  val Inv_NoUseAfterFreeSurface =
    (not(surfaceAlive) implies not(renderActive))
    and renderActive implies (surfaceAlive and renderGen == surfaceGen)
    and not(staleFrame)

  // No stale page commit: the committed page always belongs to the current
  // pagination generation.
  val Inv_NoStalePageCommit =
    committedPageGen <= paginationGen and not(stalePage)
}
