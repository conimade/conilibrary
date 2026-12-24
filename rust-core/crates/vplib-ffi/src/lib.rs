#![allow(unused_crate_dependencies)]

//! UniFFI business bridge and thin Android JNI entry points.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub mod android_jni;
pub mod dto;
pub use dto::*;

/// Active UniFFI runtime object exposed to Kotlin as `VplibRuntime`.
///
/// T05 only provides the contract and stub implementations; later tasks wire
/// these calls into the scene graph, reader and sync engine.
pub struct VplibRuntime {
    next_callback_id: AtomicU64,
    callbacks: Mutex<HashMap<u64, Arc<dyn LibraryEventCallback>>>,
    reader_theme: Mutex<ReaderThemeDto>,
}

impl Default for VplibRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl VplibRuntime {
    pub fn new() -> Self {
        Self {
            next_callback_id: AtomicU64::new(0),
            callbacks: Mutex::new(HashMap::new()),
            reader_theme: Mutex::new(ReaderThemeDto::parchment_default()),
        }
    }

    pub fn api_version(&self) -> String {
        "1.1.0".to_string()
    }

    /// Returns a deterministic stub snapshot for contract smoke tests.
    pub fn test_snapshot(&self) -> LibrarySnapshotDto {
        dto::test_snapshot()
    }

    /// Stub: later tasks will drive the L1 -> L2 camera transition.
    pub fn navigate_to_shelf(&self, _shelf_id: u64, _book_id: Option<u64>) {}

    /// Stub: later tasks will open the L3 reader with the same wgpu device.
    pub fn open_book_in_reader(&self, _book_id: u64) {}

    /// Stub: later tasks will refresh affected 3D shelf spines incrementally.
    pub fn apply_incremental_sync(&self, _book_ids: Vec<u64>) {}

    pub fn set_reader_theme(&self, theme: ReaderThemeDto) {
        if let Ok(mut current) = self.reader_theme.lock() {
            *current = theme;
        }
    }

    pub fn current_reader_theme(&self) -> ReaderThemeDto {
        self.reader_theme
            .lock()
            .map(|theme| theme.clone())
            .unwrap_or_else(|_| ReaderThemeDto::parchment_default())
    }

    pub fn register_event_callback(&self, callback: Box<dyn LibraryEventCallback>) -> u64 {
        let handle = self.next_callback_id.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut callbacks) = self.callbacks.lock() {
            callbacks.insert(handle, Arc::from(callback));
        }
        handle
    }

    pub fn unregister_event_callback(&self, handle: u64) {
        if let Ok(mut callbacks) = self.callbacks.lock() {
            callbacks.remove(&handle);
        }
    }
}

// Generated UniFFI scaffolding: FFI glue for the DTOs, `VplibRuntime`,
// `LibraryEventCallback` and the exported checksum/contract symbols.
uniffi::include_scaffolding!("vplib");
