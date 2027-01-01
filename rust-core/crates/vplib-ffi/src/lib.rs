#![allow(unused_crate_dependencies)]

//! UniFFI business bridge and thin Android JNI entry points.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(feature = "library")]
pub mod android_jni;
pub mod dto;
pub mod reader_api;
#[cfg(feature = "reader")]
pub mod reader_bridge;
#[cfg(feature = "reader")]
pub mod reader_ffi;
pub use dto::*;
use vplib_common::config::ReaderAppearanceConfig;

/// Derived material cache subdirectory under Android's `context.cacheDir`.
pub const MATERIAL_CACHE_SUBDIR: &str = "tex_cache";

/// Resolves Android's `context.cacheDir` into the dedicated derived PBR
/// material cache directory (`context.cacheDir/tex_cache`). The same layout is
/// used by readers: the cache is disposable and never touches library data.
pub fn android_material_cache_dir(context_cache_dir: &str) -> PathBuf {
    Path::new(context_cache_dir).join(MATERIAL_CACHE_SUBDIR)
}

/// Android host entry point for material cache loading/baking.
///
/// The host passes `context.cacheDir` plus a quality selector (`mobile` by
/// default, `desktop` for high-resolution devices). Failures are reported as
/// plain strings so the Kotlin caller can log and continue with fallback
/// rendering instead of crashing.
#[cfg(feature = "library")]
pub fn load_android_library_materials(
    context_cache_dir: &str,
    quality: &str,
) -> Result<vplib_renderer::LibraryMaterials, String> {
    let cache_dir = android_material_cache_dir(context_cache_dir);
    let preset = vplib_renderer::MaterialPreset::parse(quality);
    vplib_renderer::load_or_bake_materials_preset(&cache_dir, preset)
        .map_err(|error| error.to_string())
}

#[cfg(not(feature = "library"))]
pub fn load_android_library_materials(
    context_cache_dir: &str,
    quality: &str,
) -> Result<(), String> {
    let _ = (context_cache_dir, quality);
    Err("vplib library feature is not enabled".to_string())
}

/// Active UniFFI runtime object exposed to Kotlin as `VplibRuntime`.
///
/// T05 only provides the contract and stub implementations; later tasks wire
/// these calls into the scene graph, reader and sync engine.
pub struct VplibRuntime {
    next_callback_id: AtomicU64,
    callbacks: Mutex<HashMap<u64, Arc<dyn LibraryEventCallback>>>,
    appearance_callbacks: Mutex<HashMap<u64, Arc<dyn AppearanceChangedCallback>>>,
    reader_theme: Mutex<ReaderThemeDto>,
    reader_appearance: Mutex<ReaderAppearanceConfig>,
    /// Shared SQLite database attached by the host for appearance persistence.
    /// `None` keeps the legacy in-memory behavior for tests/hosts that never call
    /// `attach_database`.
    database: Mutex<Option<vplib_common::db::Database>>,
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
            appearance_callbacks: Mutex::new(HashMap::new()),
            reader_theme: Mutex::new(ReaderThemeDto::parchment_default()),
            reader_appearance: Mutex::new(ReaderAppearanceConfig::default()),
            database: Mutex::new(None),
        }
    }

    /// Attaches the host SQLite database (`vplib_library.db`) and loads the
    /// persisted reader appearance row into memory. Opening uses
    /// [`vplib_common::db::Database::open_shared`] so Android Room's schema
    /// version and tables are left untouched; only the additive
    /// `reader_preferences` table/columns are ensured on demand.
    pub fn attach_database(&self, db_path: String) -> bool {
        let trimmed = db_path.trim();
        if trimmed.is_empty() {
            log::warn!("attach_database called with an empty path");
            return false;
        }
        match vplib_common::db::Database::open_shared(trimmed) {
            Ok(database) => {
                match vplib_common::db::settings::load_reader_appearance(database.connection()) {
                    Ok(config) => {
                        if let Ok(mut slot) = self.database.lock() {
                            *slot = Some(database);
                        }
                        if let Ok(mut current) = self.reader_appearance.lock() {
                            *current = config;
                        }
                        true
                    }
                    Err(error) => {
                        log::warn!("attach_database: failed to load appearance: {error}");
                        false
                    }
                }
            }
            Err(error) => {
                log::warn!("attach_database: failed to open {trimmed}: {error}");
                false
            }
        }
    }

    fn load_config_from_store(&self) -> ReaderAppearanceConfig {
        let loaded = match self.database.lock() {
            Ok(guard) => guard.as_ref().map(|database| {
                vplib_common::db::settings::load_reader_appearance(database.connection())
            }),
            Err(_) => None,
        };
        match loaded {
            Some(Ok(config)) => {
                if let Ok(mut current) = self.reader_appearance.lock() {
                    *current = config.clone();
                }
                config
            }
            Some(Err(error)) => {
                log::warn!("load_reader_appearance failed: {error}");
                self.reader_appearance
                    .lock()
                    .map(|guard| guard.clone())
                    .unwrap_or_default()
            }
            None => self
                .reader_appearance
                .lock()
                .map(|guard| guard.clone())
                .unwrap_or_default(),
        }
    }

    fn persist_config(&self, config: &ReaderAppearanceConfig) {
        if let Ok(guard) = self.database.lock() {
            if let Some(database) = guard.as_ref() {
                if let Err(error) = vplib_common::db::settings::save_reader_appearance(
                    database.connection(),
                    config,
                ) {
                    log::warn!("save_reader_appearance failed: {error}");
                }
            }
        }
    }

    /// Current V2.2 reader appearance configuration.
    pub fn get_reader_appearance(&self) -> ReaderAppearanceDto {
        let config = self.load_config_from_store();
        reader_api::config_to_dto(&config)
    }

    /// Apply a local appearance edit (normalized, timestamp advanced),
    /// persist it to the attached SQLite database and notify every registered
    /// appearance callback.
    pub fn update_reader_appearance(&self, config: ReaderAppearanceDto) -> ReaderAppearanceDto {
        let next = reader_api::dto_to_config(&config);
        let current = self.load_config_from_store();
        let updated = reader_api::apply_local_update(&current, next);
        self.persist_config(&updated);
        if let Ok(mut guard) = self.reader_appearance.lock() {
            *guard = updated.clone();
        }
        let dto = reader_api::config_to_dto(&updated);
        self.emit_appearance_changed(dto.clone());
        dto
    }

    /// Merge an appearance config received over LAN sync with Last-Write-Wins.
    /// When the remote side is newer, the local state is replaced/persisted and
    /// host UI + renderer callbacks are notified for a hot appearance update.
    pub fn apply_remote_reader_appearance(
        &self,
        remote: ReaderAppearanceDto,
    ) -> ReaderAppearanceDto {
        let remote_config = reader_api::dto_to_config(&remote);
        let current = self.load_config_from_store();
        #[cfg(feature = "library")]
        let (winner, applied_remote) = {
            let merged =
                vplib_sync::sync_payload::merge_appearance_lww(&current, &remote_config);
            (merged.config, merged.applied_remote)
        };
        #[cfg(not(feature = "library"))]
        let (winner, applied_remote) =
            reader_api::merge_remote_appearance(&current, &remote_config);
        if applied_remote {
            self.persist_config(&winner);
            if let Ok(mut guard) = self.reader_appearance.lock() {
                *guard = winner.clone();
            }
        }
        let dto = reader_api::config_to_dto(&winner);
        if applied_remote {
            self.emit_appearance_changed(dto.clone());
        }
        dto
    }

    /// Encodes the current appearance as a MessagePack `SyncPayload::Preferences`
    /// frame ready for the LAN sync control stream. Returns an empty vector
    /// when built without the `library` sync feature or on encode failure.
    pub fn export_appearance_sync_payload(&self, device_id: String) -> Vec<u8> {
        let config = self.load_config_from_store();
        #[cfg(feature = "library")]
        {
            match vplib_sync::sync_payload::SyncPayload::preferences(device_id, config)
                .encode_msgpack()
            {
                Ok(bytes) => return bytes,
                Err(error) => {
                    log::warn!("export_appearance_sync_payload failed: {error}");
                    return Vec::new();
                }
            }
        }
        #[cfg(not(feature = "library"))]
        {
            let _ = (device_id, config);
            Vec::new()
        }
    }

    /// Decodes a `SyncPayload::Preferences` frame, merges its appearance with
    /// Last-Write-Wins and persists/emits when the remote side wins.
    pub fn apply_appearance_sync_payload(
        &self,
        device_id: String,
        payload: Vec<u8>,
    ) -> ReaderAppearanceDto {
        #[cfg(feature = "library")]
        {
            match vplib_sync::sync_payload::SyncPayload::decode_msgpack(&payload) {
                Ok(sync) => {
                    if let Some(remote) = sync.appearance() {
                        log::info!("appearance sync payload received from {device_id}");
                        let dto = reader_api::config_to_dto(remote);
                        return self.apply_remote_reader_appearance(dto);
                    }
                }
                Err(error) => {
                    log::warn!("apply_appearance_sync_payload decode failed: {error}");
                }
            }
            self.get_reader_appearance()
        }
        #[cfg(not(feature = "library"))]
        {
            let _ = (device_id, payload);
            self.get_reader_appearance()
        }
    }

    pub fn paper_color_presets(&self) -> Vec<PaperColorPresetDto> {
        reader_api::paper_color_preset_dtos()
    }

    pub fn text_color_presets(&self) -> Vec<TextColorPresetDto> {
        reader_api::text_color_preset_dtos()
    }

    pub fn quick_appearance_presets(&self) -> Vec<QuickAppearancePresetDto> {
        reader_api::quick_appearance_preset_dtos()
    }

    pub fn check_appearance_contrast(
        &self,
        paper_hex: String,
        text_hex: String,
    ) -> AppearanceContrastReportDto {
        reader_api::contrast_report(&paper_hex, &text_hex)
    }

    pub fn optimize_text_contrast(&self, paper_hex: String, text_hex: String) -> String {
        reader_api::optimize_text_contrast(&paper_hex, &text_hex)
    }

    pub fn register_appearance_callback(
        &self,
        callback: Box<dyn AppearanceChangedCallback>,
    ) -> u64 {
        let handle = self.next_callback_id.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut callbacks) = self.appearance_callbacks.lock() {
            callbacks.insert(handle, Arc::from(callback));
        }
        handle
    }

    pub fn unregister_appearance_callback(&self, handle: u64) {
        if let Ok(mut callbacks) = self.appearance_callbacks.lock() {
            callbacks.remove(&handle);
        }
    }

    fn emit_appearance_changed(&self, config: ReaderAppearanceDto) {
        let callbacks: Vec<Arc<dyn AppearanceChangedCallback>> =
            match self.appearance_callbacks.lock() {
                Ok(callbacks) => callbacks.values().cloned().collect(),
                Err(_) => Vec::new(),
            };
        for callback in callbacks {
            callback.on_appearance_changed(config.clone());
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
        #[cfg(feature = "reader")]
        {
            return reader_bridge::load_reader_book(
                &file_path,
                viewport_width,
                viewport_height,
                font_size,
                line_height,
                code_block_wrap,
                show_code_line_numbers,
            );
        }
        #[cfg(not(feature = "reader"))]
        {
            let _ = (
                file_path,
                viewport_width,
                viewport_height,
                font_size,
                line_height,
                code_block_wrap,
                show_code_line_numbers,
            );
            reader_feature_disabled()
        }
    }

    /// Cached variant of [`Self::load_reader_book`] using the host-provided
    /// derived cache directory (`context.cacheDir/reader/` on Android).
    #[allow(clippy::too_many_arguments)]
    pub fn load_reader_book_cached(
        &self,
        file_path: String,
        cache_dir: String,
        viewport_width: f64,
        viewport_height: f64,
        font_size: f64,
        line_height: f64,
        code_block_wrap: bool,
        show_code_line_numbers: bool,
    ) -> ReaderBookDto {
        #[cfg(feature = "reader")]
        {
            return reader_bridge::load_reader_book_cached(
                &file_path,
                &cache_dir,
                viewport_width,
                viewport_height,
                font_size,
                line_height,
                code_block_wrap,
                show_code_line_numbers,
            );
        }
        #[cfg(not(feature = "reader"))]
        {
            let _ = (
                file_path,
                cache_dir,
                viewport_width,
                viewport_height,
                font_size,
                line_height,
                code_block_wrap,
                show_code_line_numbers,
            );
            reader_feature_disabled()
        }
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

    /// Classifies a batch of books with the shared Rust hybrid classifier.
    ///
    /// `model_dir` is optional: an empty/missing path or an unreadable model
    /// only logs a warning and degrades to the deterministic rule funnel, never
    /// panicking or aborting the host import batch.
    pub fn classify_books_batch(
        &self,
        inputs: Vec<BookClassificationInputDto>,
        model_dir: Option<String>,
    ) -> Vec<BookClassificationResultDto> {
        let model_dir = model_dir.and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                log::warn!(
                    "classify_books_batch received an empty model_dir; using rule-only classification"
                );
                None
            } else {
                Some(std::path::PathBuf::from(trimmed))
            }
        });
        let batch: Vec<vplib_reader::BookClassificationInput> = inputs
            .into_iter()
            .map(|input| vplib_reader::BookClassificationInput {
                title: input.title,
                author: input.author,
                publisher: input.publisher,
                description: input.description,
                subject: input.subject,
                toc: input.toc,
                text_sample: input.text_sample,
            })
            .collect();
        let mut pipeline = vplib_reader::BookClassifierPipeline::new(model_dir);
        let results = pipeline.classify_batch(&batch);
        results
            .into_iter()
            .map(|result| {
                let app_category_id =
                    vplib_reader::model_category_to_app_category(result.category_id);
                BookClassificationResultDto {
                    category_id: result.category_id as u32,
                    app_category_id,
                    confidence: f64::from(result.confidence),
                    source: result.source.as_str().to_owned(),
                }
            })
            .collect()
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

#[cfg(not(feature = "reader"))]
fn reader_feature_disabled() -> ReaderBookDto {
    ReaderBookDto {
        title: String::new(),
        author: String::new(),
        format: String::new(),
        error: "vplib reader feature is not enabled".to_string(),
        pages: Vec::new(),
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

    fn sample_classification_input(title: &str, description: &str) -> BookClassificationInputDto {
        BookClassificationInputDto {
            title: title.to_string(),
            author: String::new(),
            publisher: String::new(),
            description: description.to_string(),
            subject: String::new(),
            toc: Vec::new(),
            text_sample: String::new(),
        }
    }

    #[test]
    fn classify_books_batch_falls_back_when_model_dir_is_missing_or_empty() {
        let runtime = VplibRuntime::new();
        let input = sample_classification_input(
            "人类简史",
            "十万年前，地球上至少有六种不同的人，为何最终只剩下智人一种？",
        );
        for model_dir in [None, Some(String::new()), Some("Z:\\definitely\\missing\\models".to_string())] {
            let results = runtime.classify_books_batch(vec![input.clone()], model_dir);
            assert_eq!(results.len(), 1);
            // No panic and deterministic fallback (model id 0 -> app id 1).
            assert_eq!(results[0].source, "fallback");
            assert_eq!(results[0].category_id, 0);
            assert_eq!(results[0].app_category_id, 1);
        }
    }

    #[test]
    fn classify_books_batch_uses_local_model_when_available() {
        let model_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("assets")
            .join("models");
        if !model_dir.join("model_quantized.onnx").is_file()
            || !model_dir.join("tokenizer.json").is_file()
        {
            eprintln!("skipping FFI semantic test: model assets are not present");
            return;
        }
        let runtime = VplibRuntime::new();
        let input = sample_classification_input(
            "人类简史",
            "十万年前，地球上至少有六种不同的人，为何最终只剩下智人一种？",
        );
        let results = runtime.classify_books_batch(
            vec![input],
            Some(model_dir.to_string_lossy().into_owned()),
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].source, "semantic");
        assert_eq!(results[0].category_id, 1);
        assert_eq!(results[0].app_category_id, 2);
        assert!(results[0].confidence > 0.0);
    }

    #[test]
    fn android_material_cache_dir_hangs_off_context_cache_dir() {
        let root = std::path::Path::new("C:/android/cache");
        let dir = android_material_cache_dir("C:/android/cache");
        assert_eq!(dir, root.join("tex_cache"));
        assert!(dir.starts_with(root));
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
