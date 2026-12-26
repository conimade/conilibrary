#![allow(unused_crate_dependencies)]

//! UniFFI business bridge and thin Android JNI entry points.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub mod android_jni;
pub mod dto;
pub mod reader_bridge;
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

    /// Records the camera-goto request; the Android host reacts to the same
    /// navigation event by mounting the L2 shelf view on the shared surface.
    pub fn navigate_to_shelf(&self, shelf_id: u64, book_id: Option<u64>) {
        log::info!("navigate_to_shelf shelf_id={shelf_id} book_id={book_id:?}");
    }

    /// Records the L3 reader open request on the shared wgpu surface.
    pub fn open_book_in_reader(&self, book_id: u64) {
        log::info!("open_book_in_reader book_id={book_id}");
    }

    /// Records the incremental spine refresh request for affected books.
    pub fn apply_incremental_sync(&self, book_ids: Vec<u64>) {
        log::info!("apply_incremental_sync book_ids={book_ids:?}");
    }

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

    /// Loads and paginates a book with the shared Rust `vplib-reader` engine.
    ///
    /// Android's Compose reader renders the returned styled blocks directly
    /// instead of stripping EPUB HTML to plain text in Kotlin.
    #[allow(clippy::too_many_arguments)]
    pub fn load_reader_book(
        &self,
        file_path: String,
        viewport_width: f64,
        viewport_height: f64,
        font_size: f64,
        line_height: f64,
        code_block_wrap: bool,
        show_code_line_numbers: bool,
    ) -> ReaderBookDto {
        reader_bridge::load_reader_book(
            &file_path,
            viewport_width,
            viewport_height,
            font_size,
            line_height,
            code_block_wrap,
            show_code_line_numbers,
        )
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

    /// Fans out a selection event to every registered UniFFI callback.
    ///
    /// The callback interface is already part of the UDL contract
    /// (`LibraryEventCallback.on_text_selected`); this helper lets the reader
    /// pipeline deliver selections without taking locks while calling Kotlin.
    pub fn emit_text_selected(&self, selection: TextSelectionDto) {
        let callbacks: Vec<Arc<dyn LibraryEventCallback>> = match self.callbacks.lock() {
            Ok(callbacks) => callbacks.values().cloned().collect(),
            Err(_) => Vec::new(),
        };
        for callback in callbacks {
            callback.on_text_selected(selection.clone());
        }
    }

    /// Converts a reader-engine selection into a DTO and emits it through the
    /// UniFFI `on_text_selected` callback channel.
    pub fn emit_reader_selection(
        &self,
        book_id: u64,
        selection: &vplib_reader::ReaderTextSelection,
    ) -> TextSelectionDto {
        let dto = TextSelectionDto::from_reader_selection(book_id, selection);
        self.emit_text_selected(dto.clone());
        dto
    }
}

// Generated UniFFI scaffolding: FFI glue for the DTOs, `VplibRuntime`,
// `LibraryEventCallback` and the exported checksum/contract symbols.
uniffi::include_scaffolding!("vplib");

#[cfg(test)]
mod tests {
    use super::*;

    struct SelectionRecorder {
        seen: Arc<Mutex<Vec<TextSelectionDto>>>,
    }

    impl LibraryEventCallback for SelectionRecorder {
        fn on_library_changed(&self) {}
        fn on_book_selected(&self, _book_id: u64) {}
        fn on_landmark_clicked(&self, _landmark_id: String) {}
        fn on_text_selected(&self, selection: TextSelectionDto) {
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(selection);
            }
        }
        fn on_sync_state_changed(&self, _state: String, _progress: f64) {}
    }

    #[test]
    fn emit_reader_selection_reaches_registered_callback() {
        let runtime = VplibRuntime::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handle = runtime.register_event_callback(Box::new(SelectionRecorder {
            seen: seen.clone(),
        }));

        let selection = vplib_reader::ReaderTextSelection {
            chapter_index: 3,
            start_char_offset: 120,
            end_char_offset: 126,
            selected_text: "长按划词测试".to_string(),
            paragraph_text: "长按划词测试段落".to_string(),
        };
        let emitted = runtime.emit_reader_selection(42, &selection);
        assert_eq!(emitted.book_id, 42);
        assert_eq!(emitted.chapter_index, 3);
        assert_eq!(emitted.start_char_offset, 120);
        assert_eq!(emitted.end_char_offset, 126);
        assert_eq!(emitted.selected_text, "长按划词测试");

        {
            let recorded = seen.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0], emitted);
        }

        runtime.unregister_event_callback(handle);
        runtime.emit_reader_selection(42, &selection);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }
}
