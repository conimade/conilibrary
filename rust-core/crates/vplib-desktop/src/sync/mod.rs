//! T44: LAN discovery, QUIC sync, pairing, conflict adjudication and file
//! transfer glue for the Windows desktop host.
//!
//! The submodules are split so every persistence / merge rule stays testable
//! without opening a network socket:
//! * [`trusted_store`] persists pinned device certificates in the shared
//!   SQLite `devices` table (Unix seconds in the security layer, Unix
//!   milliseconds on disk, matching the Android Room schema).
//! * [`bridge`] converts `sync_log` envelopes to `vplib-sync` records, merges a
//!   remote library snapshot with the local database and applies only changed
//!   rows, reporting affected books/categories for incremental shelf refresh.
//! * [`service`] owns the background worker (mDNS + UDP discovery, QUIC control
//!   server, QUIC file transfer server, outbound client sync and pairing).

pub mod bridge;
pub mod service;
pub mod trusted_store;
pub mod types;

pub use bridge::apply_reading_position;
pub use service::{SyncConfig, SyncService, SyncWake};
pub use types::{SyncCommand, SyncEvent, SyncReport};
