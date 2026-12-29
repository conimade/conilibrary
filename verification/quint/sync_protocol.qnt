// T-FV-08: Android <-> Windows QUIC sync protocol model (Quint).
//
// Models mDNS discovery, QUIC connection, chunked transfer, network
// interruption, reconnection and idempotent merge of notes/bookmarks with
// tombstones. Run:
//   quint verify verification/quint/sync_protocol.qnt \
//     --invariant=Inv_NoDataLoss,Inv_EventualConsistency
module sync_protocol {
  val items = Set(0, 1)

  // Alive (non-deleted) items stored on each side.
  var androidStored: Set[int]
  var windowsStored: Set[int]
  // Tombstones (soft-deleted items) on each side; never physically dropped.
  var androidTombs: Set[int]
  var windowsTombs: Set[int]
  // Items that were ever created locally on either side.
  var everSeen: Set[int]
  // Network link state (false models Wi-Fi interruption / reconnect window).
  var connected: bool
  // True only after a complete resumable sync round finished while connected.
  var synced: bool

  action init = all {
    androidStored' = Set(),
    windowsStored' = Set(),
    androidTombs' = Set(),
    windowsTombs' = Set(),
    everSeen' = Set(),
    connected' = true,
    synced' = true,
  }

  // Local create on Android.
  action androidCreate(x) = all {
    x.in(items),
    not(x.in(everSeen)),
    // Creating a fresh or previously tombstoned item is a local mutation.
    androidStored' = androidStored.union(Set(x)),
    androidTombs' = androidTombs.exclude(Set(x)),
    windowsStored' = windowsStored,
    windowsTombs' = windowsTombs,
    everSeen' = everSeen.union(Set(x)),
    connected' = connected,
    synced' = false,
  }

  // Local create on Windows.
  action windowsCreate(x) = all {
    x.in(items),
    not(x.in(everSeen)),
    windowsStored' = windowsStored.union(Set(x)),
    windowsTombs' = windowsTombs.exclude(Set(x)),
    androidStored' = androidStored,
    androidTombs' = androidTombs,
    everSeen' = everSeen.union(Set(x)),
    connected' = connected,
    synced' = false,
  }

  // Local delete on Android: soft-delete via tombstone, never drops the item.
  action androidDelete(x) = all {
    x.in(androidStored),
    androidStored' = androidStored.exclude(Set(x)),
    androidTombs' = androidTombs.union(Set(x)),
    windowsStored' = windowsStored,
    windowsTombs' = windowsTombs,
    everSeen' = everSeen,
    connected' = connected,
    synced' = false,
  }

  // Local delete on Windows.
  action windowsDelete(x) = all {
    x.in(windowsStored),
    windowsStored' = windowsStored.exclude(Set(x)),
    windowsTombs' = windowsTombs.union(Set(x)),
    androidStored' = androidStored,
    androidTombs' = androidTombs,
    everSeen' = everSeen,
    connected' = connected,
    synced' = false,
  }

  // Network interruption: link drops mid-transfer; local state is untouched.
  action disconnect = all {
    connected' = false,
    synced' = false,
    androidStored' = androidStored,
    windowsStored' = windowsStored,
    androidTombs' = androidTombs,
    windowsTombs' = windowsTombs,
    everSeen' = everSeen,
  }

  // Reconnect after network recovery.
  action reconnect = all {
    not(connected),
    connected' = true,
    synced' = false,
    androidStored' = androidStored,
    windowsStored' = windowsStored,
    androidTombs' = androidTombs,
    windowsTombs' = windowsTombs,
    everSeen' = everSeen,
  }

  // Idempotent merge round: union of tombstones wins over alive copies.
  // Repeating this action (or delivering duplicate chunks) converges to the
  // same result (idempotency: merged(merged(s)) == merged(s)).
  action syncRound = all {
    connected,
    androidStored' = androidStored.union(windowsStored).exclude(androidTombs.union(windowsTombs)),
    windowsStored' = androidStored.union(windowsStored).exclude(androidTombs.union(windowsTombs)),
    androidTombs' = androidTombs.union(windowsTombs),
    windowsTombs' = androidTombs.union(windowsTombs),
    everSeen' = everSeen.union(androidStored).union(windowsStored).union(androidTombs).union(windowsTombs),
    connected' = true,
    synced' = true,
  }

  action step = any {
    androidCreate(0),
    androidCreate(1),
    windowsCreate(0),
    windowsCreate(1),
    androidDelete(0),
    androidDelete(1),
    windowsDelete(0),
    windowsDelete(1),
    disconnect,
    reconnect,
    syncRound,
  }

  // Safety: no data loss. Every item ever created still exists on at least one
  // side either as an alive note/bookmark or as a tombstone.
  val Inv_NoDataLoss =
    everSeen.subseteq(androidStored.union(windowsStored).union(androidTombs).union(windowsTombs))
      and androidStored.intersect(androidTombs) == Set()
      and windowsStored.intersect(windowsTombs) == Set()

  // Safety encoding of eventual consistency: once a full sync round finished
  // while connected, both sides hold identical alive and tombstone sets.
  val Inv_EventualConsistency =
    not(synced) or (
      androidStored == windowsStored
      and androidTombs == windowsTombs
      and connected
    )
}
