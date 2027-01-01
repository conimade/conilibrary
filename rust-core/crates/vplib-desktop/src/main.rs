#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! ConiLibrary Windows desktop host.
//!
//! T35: 1360 x 910 (3:2) default logical window, 960 x 640 minimum, F11/Esc
//! borderless fullscreen state machine and crash-safe atomic window state.
//! T36: shared wgpu context (DX12 -> VULKAN -> GL), warm-wood clear surface
//! and egui top control bar mounted as a transparent overlay.
//! T37: mouse wheel/drag/arrow L1 pan & zoom, L2 shelf switching and spine
//! pull interactions, global shortcuts and graded Esc back navigation.

#[allow(dead_code)]
mod db;
mod gpu_host;
mod importer;
mod input_mapper;
mod ipc;
#[allow(dead_code)]
mod platform;
mod reader_launch;
mod scene_pass;
mod sync;
mod ui;
mod ui_overlay;
mod window_state;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};

use winit::window::{Fullscreen, Icon, Window, WindowAttributes, WindowId};
use vplib_scene::SceneState;

fn window_icon() -> Option<Icon> {
    let bytes = include_bytes!("../../../assets/icons/library.png");
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).ok()
}

use db::Database;
use gpu_host::GpuHost;
use importer::{
    pick_ebook_files_with_rfd, pick_ebook_folder_with_rfd, ImportConfig, ImportEvent,
    ImportService,
};
use input_mapper::{
    map_winit_key, InputEffect, InputMapper, L2_SCROLL_LINE_THRESHOLD,
    L2_SCROLL_PIXEL_THRESHOLD, MAX_SCROLL_STEP, PIXEL_WHEEL_ZOOM_SENSITIVITY, WHEEL_ZOOM_PER_LINE,
};
use sync::{
    apply_reading_position, SyncCommand, SyncConfig, SyncEvent, SyncReport, SyncService, SyncWake,
};
use ui::{
    ConflictSide, LibraryCatalog, SyncDialogAction, WorkspaceAction, WorkspaceController,
};
use ui_overlay::{OverlayAction, OverlayState, UiOverlay};
use window_state::{
    centered_window_position, default_state_path, logical_to_physical, WindowState,
    WindowStateStore, APP_DATA_DIR, DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH,
};

/// Logical-pixel travel before a spine press becomes a shelf-slot drag.
const L2_SPINE_DRAG_THRESHOLD: f32 = 6.0;

#[derive(Debug, Clone, Copy)]
struct L2BookPress {
    book_id: u64,
    start_logical: [f32; 2],
    /// Cursor offset from the spine centre at press time (logical points).
    grab_offset: [f32; 2],
    dragging: bool,
}

struct DesktopApp {
    window: Option<Arc<Window>>,
    state: WindowState,
    store: WindowStateStore,
    gpu: Option<GpuHost>,
    ui: Option<UiOverlay>,
    overlay_state: OverlayState,
    modifiers: Modifiers,
    controller: WorkspaceController,
    database: Database,
    device_id: String,
    logical_viewport: [f32; 2],
    cursor_logical: Option<[f32; 2]>,
    l2_dragging: bool,
    l2_drag_last: Option<[f32; 2]>,
    /// Pending/active L2 spine press (click pulls the book, drag moves slot).
    l2_book_press: Option<L2BookPress>,
    input: InputMapper,
    import_service: ImportService,
    /// Books committed by the import worker but not yet flushed into the live
    /// catalog/deck (coalesced and throttled so large batches never flood the
    /// UI thread with per-book shelf rebuilds).
    pending_imported_books: Vec<importer::ImportedBook>,
    import_batch_active: bool,
    last_import_ui_refresh: Instant,
    sync_service: Option<SyncService>,
    material_cache_dir: PathBuf,
    material_loader: vplib_renderer::AsyncMaterialLoader,
    material_preset: vplib_renderer::MaterialPreset,
    material_applied_preset: Option<vplib_renderer::MaterialPreset>,
    last_frame: Instant,
    /// True once the first 3D frame has been submitted/presented (`T2`).
    first_frame_presented: bool,
    /// When the library became resident (used for the 1.5 s prewarm delay).
    resident_since: Instant,
    /// Hidden `ConiReader --prewarm` child process, if one was spawned.
    prewarm_child: Option<std::process::Child>,
    /// Whether an active reader session is assumed (suppresses prewarming).
    reader_active: bool,
    /// Set once prewarming was spawned or abandoned, avoiding retry loops.
    prewarm_decided: bool,
    /// True when a timer-driven repaint (animation/spine streaming) is pending.
    repaint_scheduled: bool,
}

/// Windows host derived material cache directory:
/// `%LOCALAPPDATA%\ConiLibrary\tex_cache` (falling back to the database
/// directory's sibling when `LOCALAPPDATA` is unavailable).
fn default_tex_cache_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join(db::APP_DATA_DIR)
            .join("tex_cache");
    }
    db::default_db_path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("tex_cache")
}

/// Cross-thread events delivered to the winit event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UserEvent {
    Wake,
    /// Real-time progress pushed by ConiReader over the named pipe.
    RefreshBookRibbon(String),
}

impl DesktopApp {
    fn new(
        state: WindowState,
        store: WindowStateStore,
        event_proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, Box<dyn Error>> {
        let state = state.sanitized();
        let import_config = ImportConfig::default();
        let device_id = import_config.device_id.clone();
        let books_dir = import_config.books_dir.clone();
        let database = Database::open(&import_config.db_path)?;
        let catalog = LibraryCatalog::from_database(&database)?;
        let controller = WorkspaceController::new_with_books_dir(
            state.width as f32,
            state.height as f32,
            catalog,
            books_dir.clone(),
        )?;
        let input = InputMapper::new(state.width as f32, state.height as f32);
        let import_proxy = event_proxy.clone();
        let import_service = ImportService::with_config_and_wake(
            import_config,
            Some(Box::new(move || {
                let _ = import_proxy.send_event(UserEvent::Wake);
            })),
        )?;
        let sync_proxy = event_proxy.clone();
        let sync_wake: SyncWake = Box::new(move || {
            let _ = sync_proxy.send_event(UserEvent::Wake);
        });
        let sync_service = match SyncService::with_config_and_wake(
            SyncConfig::default(),
            Some(sync_wake),
        ) {
            Ok(service) => Some(service),
            Err(error) => {
                eprintln!("[ConiLibrary] warning: LAN sync service disabled: {error}");
                None
            }
        };
        let logical_viewport = [state.width as f32, state.height as f32];
        let material_cache_dir = default_tex_cache_dir();
        let material_proxy = event_proxy.clone();
        let mut material_loader = vplib_renderer::AsyncMaterialLoader::with_wake(move || {
            let _ = material_proxy.send_event(UserEvent::Wake);
        });
        let ipc_proxy = event_proxy.clone();
        ipc::spawn_progress_listener(move |book_id| {
            let _ = ipc_proxy.send_event(UserEvent::RefreshBookRibbon(book_id));
        });
        let material_preset = vplib_renderer::MaterialPreset::HighPbr;
        material_loader.request(material_preset, material_cache_dir.clone());
        let mut overlay_state = OverlayState::default();
        overlay_state.material_preset = material_preset;
        overlay_state.material_bake_pending = true;
        overlay_state.ui_font_family = state.ui_font_family.clone();
        Ok(Self {
            window: None,
            state,
            store,
            gpu: None,
            ui: None,
            overlay_state,
            modifiers: Modifiers::default(),
            controller,
            database,
            device_id,
            logical_viewport,
            cursor_logical: None,
            l2_dragging: false,
            l2_drag_last: None,
            l2_book_press: None,
            input,
            import_service,
            pending_imported_books: Vec::new(),
            import_batch_active: false,
            last_import_ui_refresh: Instant::now(),
            sync_service,
            material_cache_dir,
            material_loader,
            material_preset,
            material_applied_preset: None,
            last_frame: Instant::now(),
            first_frame_presented: false,
            resident_since: Instant::now(),
            prewarm_child: None,
            reader_active: false,
            prewarm_decided: false,
            repaint_scheduled: false,
        })
    }

    /// Applies the newest completed background material request, if any.
    /// Superseded requests are discarded by the loader; uploads swap the bind
    /// group in place without clearing the current frame.
    fn apply_ready_materials(&mut self) -> bool {
        let mut any_result = false;
        while let Some(loaded) = self.material_loader.poll() {
            any_result = true;
            match loaded.result {
                Ok(materials) => {
                    eprintln!(
                        "[ConiLibrary] PBR materials ready ({} shelf_wood={}x{}, cover_atlas={}x{})",
                        materials.preset.label(),
                        materials.shelf_wood.width,
                        materials.shelf_wood.height,
                        materials.book_cover_atlas.width,
                        materials.book_cover_atlas.height,
                    );
                    if let (Some(gpu), Some(ui)) = (self.gpu.as_ref(), self.ui.as_mut()) {
                        ui.set_library_materials(gpu.device(), gpu.queue(), &materials);
                    }
                    self.material_applied_preset = Some(loaded.preset);
                    self.overlay_state.status_message =
                        Some(format!("材质档位已切换：{}", loaded.preset.label()));
                }
                Err(error) => {
                    eprintln!(
                        "[ConiLibrary] warning: PBR material bake failed for {}: {error}",
                        self.material_cache_dir.display()
                    );
                    self.overlay_state.status_message =
                        Some(format!("材质准备失败，继续使用当前画面：{error}"));
                }
            }
        }
        self.overlay_state.material_bake_pending = self.material_loader.is_pending();
        any_result
    }

    fn set_material_preset(
        &mut self,
        preset: vplib_renderer::MaterialPreset,
        window: &Window,
    ) {
        self.overlay_state.material_preset = preset;
        if self.material_preset == preset
            && (self.material_loader.is_pending()
                || self.material_applied_preset == Some(preset))
        {
            return;
        }
        self.material_preset = preset;
        self.overlay_state.material_bake_pending = true;
        self.overlay_state.status_message =
            Some(format!("正在后台准备材质：{}...", preset.label()));
        self.material_loader
            .request(preset, self.material_cache_dir.clone());
        window.request_redraw();
    }

    fn build_window_attributes(&self, event_loop: &ActiveEventLoop) -> WindowAttributes {
        let mut attributes = Window::default_attributes()
            .with_title("ConiLibrary · 虚拟3D个人图书馆")
            .with_inner_size(self.state.logical_size())
            .with_min_inner_size(WindowState::minimum_logical_size())
            .with_window_icon(window_icon());

        let saved_on_monitor = match (self.state.x, self.state.y) {
            (Some(x), Some(y)) => event_loop.available_monitors().any(|monitor| {
                let pos = monitor.position();
                let size = monitor.size();
                let right = i64::from(pos.x) + i64::from(size.width);
                let bottom = i64::from(pos.y) + i64::from(size.height);
                i64::from(x) >= i64::from(pos.x)
                    && i64::from(y) >= i64::from(pos.y)
                    && i64::from(x) < right
                    && i64::from(y) < bottom
            }),
            _ => false,
        };
        if saved_on_monitor {
            if let (Some(x), Some(y)) = (self.state.x, self.state.y) {
                attributes = attributes.with_position(PhysicalPosition::new(x, y));
            }
        } else if let Some(monitor) = event_loop.primary_monitor() {
            let window_size =
                logical_to_physical(self.state.logical_size(), monitor.scale_factor());
            let position =
                centered_window_position(monitor.position(), monitor.size(), window_size);
            attributes = attributes.with_position(position);
        }
        attributes
    }

    fn apply_fullscreen(&self, window: &Window) {
        if self.state.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
        } else {
            window.set_fullscreen(None);
        }
    }

    fn capture_and_save(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let position = window.outer_position().ok();
        let inner_size = window.inner_size();
        let scale_factor = window.scale_factor();
        self.state
            .capture_windowed_geometry(position, Some(inner_size), scale_factor);
        if let Err(error) = self.store.save(&self.state) {
            eprintln!(
                "[ConiLibrary] warning: could not persist window state to {}: {error}",
                self.store.path().display()
            );
        }
    }

    fn toggle_fullscreen(&mut self) {
        self.state.toggle_fullscreen();
        self.overlay_state.fullscreen = self.state.fullscreen;
        if let Some(window) = self.window.as_ref() {
            self.apply_fullscreen(window);
            window.request_redraw();
        }
        self.capture_and_save();
    }

    fn exit_fullscreen(&mut self) {
        if self.state.fullscreen {
            self.state.fullscreen = false;
            self.overlay_state.fullscreen = false;
            if let Some(window) = self.window.as_ref() {
                self.apply_fullscreen(window);
                window.request_redraw();
            }
            self.capture_and_save();
        }
    }

    fn apply_action(&mut self, action: OverlayAction) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match action {
            OverlayAction::ToggleFullscreen => self.toggle_fullscreen(),
            OverlayAction::OpenSearch => {
                self.controller.open_service_desk(&mut self.overlay_state);
                window.request_redraw();
            }
            OverlayAction::OpenSyncDialog => self.open_sync_dialog(&window),
            OverlayAction::OpenSettings => {
                self.overlay_state.open_settings();
                self.overlay_state.ensure_available_ui_fonts();
                window.request_redraw();
            }
            OverlayAction::RequestImport => {
                let paths = pick_ebook_files_with_rfd();
                self.submit_import(paths, &window);
            }
            OverlayAction::RequestImportFolder => {
                let paths: Vec<PathBuf> = pick_ebook_folder_with_rfd().into_iter().collect();
                self.submit_import(paths, &window);
            }
            OverlayAction::Sync(action) => self.apply_sync_action(action, &window),
            OverlayAction::SetMaterialPreset(preset) => {
                self.set_material_preset(preset, &window);
            }
            OverlayAction::SetUiFontFamily(family) => {
                self.set_ui_font_family(family, &window);
            }
        }
    }

    fn set_ui_font_family(&mut self, family: Option<String>, window: &Window) {
        let normalized = family
            .map(|family| family.trim().to_owned())
            .filter(|family| !family.is_empty());
        if self.state.ui_font_family == normalized
            && self.overlay_state.ui_font_family == normalized
        {
            return;
        }
        self.state.ui_font_family = normalized.clone();
        self.overlay_state.ui_font_family = normalized;
        self.capture_and_save();
        window.request_redraw();
    }

    fn submit_sync_command(&mut self, command: SyncCommand) -> Result<(), String> {
        let Some(service) = self.sync_service.as_ref() else {
            return Err("多端同步服务未启动，请检查本机端口 47890-47892 是否被占用。".to_owned());
        };
        service.submit(command).map_err(|error| error.to_string())
    }

    fn open_sync_dialog(&mut self, window: &Window) {
        self.overlay_state.open_sync();
        let mut errors = Vec::new();
        if let Err(error) = self.submit_sync_command(SyncCommand::RefreshDevices) {
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
        if let Err(error) = self.submit_sync_command(SyncCommand::CreatePairingOffer) {
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
        if !errors.is_empty() {
            self.overlay_state.sync.last_error = Some(errors.join("；"));
        }
        window.request_redraw();
    }

    fn apply_sync_action(&mut self, action: SyncDialogAction, window: &Arc<Window>) {
        match action {
            SyncDialogAction::Close => {
                self.overlay_state.close_sync();
            }
            SyncDialogAction::RefreshDevices => {
                if let Err(error) = self.submit_sync_command(SyncCommand::RefreshDevices) {
                    self.overlay_state.sync.last_error = Some(error);
                }
            }
            SyncDialogAction::RefreshPairing => {
                if let Err(error) = self.submit_sync_command(SyncCommand::CreatePairingOffer) {
                    self.overlay_state.sync.last_error = Some(error);
                }
            }
            SyncDialogAction::PairPeer {
                input,
                target_device_id,
            } => match self.submit_sync_command(SyncCommand::PairPeer {
                input,
                target_device_id,
            }) {
                Ok(()) => {
                    self.overlay_state.sync.last_error = None;
                    self.overlay_state.status_message =
                        Some("正在与对端设备配对...".to_owned());
                }
                Err(error) => {
                    self.overlay_state.sync.last_error = Some(error);
                }
            },
            SyncDialogAction::StartSync {
                peer_device_id,
                policy,
            } => {
                let peer_name = self
                    .overlay_state
                    .sync
                    .devices
                    .iter()
                    .find(|device| device.device_id == peer_device_id)
                    .map(|device| device.device_name.clone())
                    .unwrap_or_else(|| peer_device_id.clone());
                match self.submit_sync_command(SyncCommand::StartSync {
                    peer_device_id: peer_device_id.clone(),
                    policy: policy.to_progress_policy(),
                }) {
                    Ok(()) => {
                        self.overlay_state.sync.syncing_device_id = Some(peer_device_id);
                        self.overlay_state.sync.last_error = None;
                        self.overlay_state.status_message =
                            Some(format!("正在与 {peer_name} 同步..."));
                    }
                    Err(error) => {
                        self.overlay_state.sync.last_error = Some(error);
                    }
                }
            }
            SyncDialogAction::ResolveConflict { book_id, side } => {
                self.resolve_sync_conflict(book_id, side);
            }
            SyncDialogAction::DeferConflicts => {
                self.overlay_state.sync.pending_conflicts.clear();
                self.overlay_state.status_message = Some(
                    "已暂缓裁决，当前暂保留最大阅读进度；稍后可重新同步再次检查。".to_owned(),
                );
            }
        }
        window.request_redraw();
    }

    fn resolve_sync_conflict(&mut self, book_id: u64, side: ConflictSide) {
        let Some(conflict) = self.overlay_state.sync.conflict(book_id).cloned() else {
            return;
        };
        let Some(position) = ui::sync_dialog::conflict_position(&conflict, side) else {
            self.overlay_state.sync.last_error =
                Some(format!("无法解析《{}》的阅读位置", conflict.book_title));
            return;
        };
        let Ok(book_id_i64) = i64::try_from(book_id) else {
            self.overlay_state.sync.last_error = Some("冲突书目编号超出范围".to_owned());
            return;
        };
        let side_label = match side {
            ConflictSide::Local => "本机",
            ConflictSide::Remote => "对端",
        };
        match apply_reading_position(
            &mut self.database,
            &self.device_id,
            book_id_i64,
            &position,
            ui::unix_time_ms(),
        ) {
            Ok(Some(category_id)) => {
                self.overlay_state.sync.remove_conflict(book_id);
                self.overlay_state.sync.last_error = None;
                let report = SyncReport {
                    peer_device_id: conflict.remote_device.clone(),
                    peer_device_name: conflict.remote_device.clone(),
                    books_changed: 1,
                    affected_book_ids: vec![book_id_i64],
                    affected_category_ids: vec![category_id],
                    succeeded: true,
                    summary: format!("已保留{side_label}阅读位置"),
                    ..SyncReport::default()
                };
                match self.controller.reload_after_sync(&self.database, &report) {
                    Ok(()) => {
                        self.overlay_state.status_message = Some(format!(
                            "已裁决《{}》：保留{}阅读位置（第 {} 章 · 偏移 {}）并刷新书架",
                            conflict.book_title,
                            side_label,
                            position.chapter_index,
                            position.char_offset
                        ));
                    }
                    Err(error) => {
                        self.overlay_state.status_message = Some(format!(
                            "已保存《{}》的裁决，但刷新书架失败：{error}",
                            conflict.book_title
                        ));
                    }
                }
            }
            Ok(None) => {
                self.overlay_state.sync.remove_conflict(book_id);
                self.overlay_state.status_message =
                    Some(format!("《{}》已不存在，已忽略该冲突", conflict.book_title));
            }
            Err(error) => {
                self.overlay_state.sync.last_error = Some(format!("保存冲突裁决失败：{error}"));
            }
        }
    }

    fn apply_workspace_action(&mut self, action: WorkspaceAction, window: &Arc<Window>) {
        if let Err(error) = self.controller.apply_workspace_action(
            action,
            &mut self.database,
            &self.device_id,
            &mut self.overlay_state,
        ) {
            self.overlay_state.status_message = Some(format!("操作失败：{error}"));
        }
        self.dispatch_scene_actions();
        window.request_redraw();
    }

    /// Consumes V2.0 external scene events and hands open-book requests to
    /// the standalone ConiReader process, preferring a prewarmed instance.
    fn dispatch_scene_actions(&mut self) {
        for action in self.controller.take_scene_actions() {
            if self.prewarm_child.is_some()
                && reader_launch::try_activate_prewarm(&action)
            {
                self.prewarm_child = None;
                self.prewarm_decided = true;
                self.reader_active = true;
                self.overlay_state.status_message =
                    Some("已唤醒预热阅读器".to_owned());
                continue;
            }
            // A prewarm instance that could not be activated must not linger
            // as a zombie while the cold reader handles the request.
            if self.prewarm_child.is_some() {
                reader_launch::shutdown_prewarm(&mut self.prewarm_child);
            }
            match reader_launch::launch_reader(&action) {
                Ok(()) => {
                    self.reader_active = true;
                    self.prewarm_decided = true;
                    self.overlay_state.status_message =
                        Some("正在唤起 ConiReader 阅读器...".to_owned());
                }
                Err(reader_launch::ReaderLaunchError::Missing {
                    uri,
                    file_path,
                    detail,
                }) => {
                    self.overlay_state.status_message = None;
                    self.overlay_state.reader_missing = Some(ui_overlay::ReaderMissingDialog {
                        uri,
                        file_path,
                        detail,
                    });
                }
                Err(error) => {
                    self.overlay_state.status_message =
                        Some(format!("无法唤起阅读器：{error}"));
                }
            }
        }
    }

    fn highlight_shelf(&mut self, shelf_id: u64, book_id: Option<u64>) {
        if let Some(group) = self.controller.topology.shelf_group(shelf_id) {
            let category_id = group.category_id as i32;
            self.controller.highlighted_category_id = Some(category_id);
            self.controller.highlighted_book_id =
                book_id.and_then(|id| i64::try_from(id).ok());
            self.overlay_state.category_panel.highlighted_category_id = Some(category_id);
        }
    }

    fn submit_import(&mut self, paths: Vec<PathBuf>, window: &Window) {
        if paths.is_empty() {
            return;
        }
        match self.import_service.submit(paths) {
            Ok(()) => {
                self.overlay_state.status_message = Some("正在后台扫描并导入电子书...".to_owned());
            }
            Err(error) => {
                self.overlay_state.status_message =
                    Some(format!("无法启动后台导入：{error}"));
            }
        }
        window.request_redraw();
    }

    fn drain_import_events(&mut self, window: &Window) {
        const IMPORT_UI_REFRESH_INTERVAL: Duration = Duration::from_millis(300);
        let mut status = None;
        let mut catalog_changed = false;
        for event in self.import_service.poll() {
            match event {
                ImportEvent::ScanProgress(scan) => {
                    status = Some(format!(
                        "正在扫描文件夹：已检查 {} 个文件夹 · 发现 {} 项可导入…",
                        scan.scanned_dirs, scan.found_candidates
                    ));
                }
                ImportEvent::Started { total } => {
                    self.pending_imported_books.clear();
                    self.import_batch_active = true;
                    // Make the first batch of committed books visible promptly.
                    self.last_import_ui_refresh =
                        Instant::now() - IMPORT_UI_REFRESH_INTERVAL;
                    status = Some(format!("正在后台导入电子书，共 {total} 项..."));
                }
                ImportEvent::BookImported(book) => {
                    // Buffer committed books; a throttled coalesced flush below
                    // updates catalog + affected shelves without per-book work.
                    self.pending_imported_books.push(book);
                }
                ImportEvent::Progress(progress) => {
                    if progress.processed < progress.total {
                        status = Some(format!(
                            "正在后台导入电子书：{}/{} · 已入库 {} 本",
                            progress.processed, progress.total, progress.imported
                        ));
                    }
                }
                ImportEvent::Finished(report) => {
                    self.flush_pending_imported_books(&mut catalog_changed);
                    self.import_batch_active = false;
                    match self
                        .controller
                        .reload_after_import(&self.database, &report)
                    {
                        Ok(()) => {
                            catalog_changed = true;
                            status = Some(format!(
                                "导入完成：成功 {} 本 · 重复跳过 {} 本 · 格式不支持 {} 本 · 失败 {} 本",
                                report.imported.len(),
                                report.duplicate_count(),
                                report.unsupported_count(),
                                report.failed.len()
                            ));
                        }
                        Err(error) => {
                            status = Some(format!("导入完成，但刷新书架失败：{error}"));
                        }
                    }
                }
            }
        }
        if self.import_batch_active
            && !self.pending_imported_books.is_empty()
            && self.last_import_ui_refresh.elapsed() >= IMPORT_UI_REFRESH_INTERVAL
        {
            self.flush_pending_imported_books(&mut catalog_changed);
            self.last_import_ui_refresh = Instant::now();
        }
        if status.is_some() || catalog_changed {
            if let Some(status) = status {
                self.overlay_state.status_message = Some(status);
            }
            window.request_redraw();
        }
    }

    fn flush_pending_imported_books(&mut self, catalog_changed: &mut bool) {
        if self.pending_imported_books.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.pending_imported_books);
        if let Err(error) = self.controller.apply_imported_books(&batch) {
            eprintln!(
                "[ConiLibrary] warning: streaming {} imported books into UI failed: {error}",
                batch.len()
            );
        } else {
            *catalog_changed = true;
        }
    }

    fn drain_sync_events(&mut self, window: &Window) {
        let events = match self.sync_service.as_ref() {
            Some(service) => service.poll(),
            None => return,
        };
        if events.is_empty() {
            return;
        }
        for event in events {
            // Keep one pure state transition path shared with unit tests.
            self.overlay_state.sync.apply_event(&event);
            match event {
                SyncEvent::DevicesUpdated { .. } => {
                    self.overlay_state.nearby_devices = self.overlay_state.sync.online_count();
                }
                SyncEvent::PairingOfferReady(_) => {}
                SyncEvent::PairingCompleted { device_name, .. } => {
                    self.overlay_state.status_message =
                        Some(format!("已与 {device_name} 完成配对，可立即开始同步"));
                }
                SyncEvent::SyncFinished(report) => {
                    if !report.conflicts.is_empty() {
                        self.overlay_state.sync_open = true;
                    }
                    let status = match self.controller.reload_after_sync(&self.database, &report) {
                        Ok(()) => report.summary.clone(),
                        Err(error) => {
                            format!("{}；刷新 3D 书架失败：{error}", report.summary)
                        }
                    };
                    self.overlay_state.status_message = Some(status);
                }
                SyncEvent::OperationFailed { context, message } => {
                    self.overlay_state.status_message =
                        Some(format!("{context}失败：{message}"));
                }
            }
        }
        window.request_redraw();
    }

    fn apply_input_effect(&mut self, effect: InputEffect, window: &Arc<Window>) {
        match effect {
            InputEffect::None => {}
            InputEffect::ToggleFullscreen => self.toggle_fullscreen(),
            InputEffect::ExitFullscreen => self.exit_fullscreen(),
            InputEffect::OpenSearch => {
                self.controller.open_service_desk(&mut self.overlay_state);
                window.request_redraw();
            }
            InputEffect::FlyToShelf(shelf_id) => {
                let _ = self.controller.deck.set_current_shelf(shelf_id);
                self.highlight_shelf(shelf_id, None);
                window.request_redraw();
            }
            InputEffect::SwitchShelf(shelf_id) => {
                self.highlight_shelf(shelf_id, None);
                window.request_redraw();
            }
            InputEffect::PullBook(book_id) => {
                let shelf_id = self.controller.deck.current_shelf_id();
                self.highlight_shelf(shelf_id, Some(book_id));
                window.request_redraw();
            }
            InputEffect::CloseBook
            | InputEffect::ClosePopup
            | InputEffect::ReshelveBook
            | InputEffect::ReturnToOverview => window.request_redraw(),
        }
    }

    fn logical_window_size(window: &Window) -> [f32; 2] {
        let size = window.inner_size();
        let scale = window.scale_factor().max(f32::EPSILON as f64) as f32;
        [
            (size.width as f32 / scale).max(1.0),
            (size.height as f32 / scale).max(1.0),
        ]
    }

    fn update_viewport(&mut self, window: &Window) {
        let [width, height] = Self::logical_window_size(window);
        self.logical_viewport = [width, height];
    }

    fn sync_surface_size(&mut self, window: &Window) {
        let size = window.inner_size();
        self.input.resize(size.width, size.height);
        self.controller.resize(size.width, size.height);
        self.update_viewport(window);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(size.width, size.height);
        }
        window.request_redraw();
    }

    /// Spawns `ConiReader --prewarm --parent-pid <PID>` once the library has
    /// been resident for 1.5 s with no active reader instance.
    const PREWARM_DELAY: Duration = Duration::from_millis(1500);

    fn maybe_spawn_prewarm(&mut self) {
        if self.prewarm_decided || self.reader_active || self.prewarm_child.is_some() {
            return;
        }
        if self.resident_since.elapsed() < Self::PREWARM_DELAY {
            return;
        }
        self.prewarm_decided = true;
        if let Some(child) = reader_launch::spawn_prewarm(std::process::id()) {
            eprintln!("[ConiLibrary] spawned prewarmed ConiReader pid={}", child.id());
            self.prewarm_child = Some(child);
        }
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop, window: &Arc<Window>) {
        self.apply_ready_materials();
        self.maybe_spawn_prewarm();
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        self.last_frame = now;

        self.input.update(
            dt,
            &mut self.controller.scene,
            &mut self.controller.camera,
            &self.controller.deck,
        );
        self.controller.advance(dt);
        let animating = self.controller.scene.is_animating()
            || self.controller.camera.velocity().length_squared() > 0.0;
        self.controller.sync_overlay(&mut self.overlay_state);
        self.overlay_state.fullscreen = self.state.fullscreen;
        self.dispatch_scene_actions();

        let render_result = match (self.gpu.as_mut(), self.ui.as_mut()) {
            (Some(gpu), Some(ui)) => ui.render(
                gpu,
                window,
                &self.controller,
                &mut self.overlay_state,
            ),
            _ => return,
        };

        match render_result {
            Ok(outcome) => {
                // Schedule the next frame for active camera/reader animations and
                // egui-requested delayed repaints (WaitUntil only wakes about_to_wait).
                let timer_repaint = animating
                    || matches!(outcome.repaint_after, Some(delay) if delay < Duration::from_secs(3600));
                self.repaint_scheduled = timer_repaint;
                if animating {
                    window.request_redraw();
                }
                if !self.first_frame_presented {
                    self.first_frame_presented = true;
                    vplib_common::profiler::mark(vplib_common::StartupPhase::T2);
                    vplib_common::profiler::print_report();
                }
                let ui_overlay::OverlayOutcome {
                    actions,
                    workspace_actions,
                    repaint_after,
                } = outcome;
                for action in actions {
                    self.apply_action(action);
                }
                for action in workspace_actions {
                    self.apply_workspace_action(action, window);
                }
                let streaming = self
                    .ui
                    .as_ref()
                    .is_some_and(|ui| !ui.scene_streaming_complete());
                match repaint_after {
                    Some(delay) if delay.is_zero() => window.request_redraw(),
                    Some(delay) if delay < Duration::from_secs(3600) => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + delay));
                    }
                    _ if animating => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(
                            Instant::now() + Duration::from_millis(16),
                        ));
                    }
                    _ if streaming => {}
                    _ if !self.prewarm_decided && !self.reader_active => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(
                            self.resident_since + Self::PREWARM_DELAY,
                        ));
                    }
                    _ => event_loop.set_control_flow(ControlFlow::Wait),
                }
                // Keep redrawing while shelves / labels stream in on the
                // background worker so each stage appears as soon as ready.
                if streaming {
                    self.repaint_scheduled = true;
                    event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(30)));
                }
            }
            Err(ui_overlay::OverlayRenderError::Surface(error)) => match error {
                wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated => {
                    if let Some(gpu) = self.gpu.as_mut() {
                        gpu.reconfigure();
                    }
                    window.request_redraw();
                }
                wgpu::SurfaceError::Timeout => window.request_redraw(),
                wgpu::SurfaceError::OutOfMemory => {
                    eprintln!("[ConiLibrary] wgpu surface out of memory; exiting");
                    event_loop.exit();
                }
                wgpu::SurfaceError::Other => window.request_redraw(),
            },
        }
    }

    fn on_cursor_moved(&mut self, x: f64, y: f64, window: &Arc<Window>) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let scale = window.scale_factor().max(f64::EPSILON) as f64;
        let logical = [(x / scale) as f32, (y / scale) as f32];
        self.cursor_logical = Some(logical);
        let l2 = self.controller.scene.state() == SceneState::ShelfViewL2;
        if !l2 {
            self.l2_dragging = false;
            self.l2_drag_last = None;
            self.l2_book_press = None;
            self.controller.l2_book_drag = None;
        } else if let Some(mut press) = self.l2_book_press {
            let dx = logical[0] - press.start_logical[0];
            let dy = logical[1] - press.start_logical[1];
            if !press.dragging && (dx * dx + dy * dy).sqrt() >= L2_SPINE_DRAG_THRESHOLD {
                press.dragging = true;
                self.l2_dragging = false;
                self.l2_drag_last = None;
            }
            if press.dragging {
                self.controller.l2_book_drag = Some(ui::l2_shelf::L2SpineDrag {
                    book_id: press.book_id,
                    cursor: logical,
                    grab_offset: press.grab_offset,
                    target_slot: self.l2_target_slot(logical),
                });
            }
            self.l2_book_press = Some(press);
        } else if self.l2_dragging {
            if let Some(last) = self.l2_drag_last {
                let dx = logical[0] - last[0];
                let dy = logical[1] - last[1];
                self.controller.l2_view.pan_by(dx, dy);
            }
            self.l2_drag_last = Some(logical);
            // Keep the drag alive when the pointer approaches a window edge:
            // warp it back to the viewport centre so the shelf can be dragged
            // without any upper/lower/left/right boundary.
            if let Some(center) = self.l2_drag_recenter_target(logical) {
                let scale = window.scale_factor().max(f64::EPSILON);
                let _ = window.set_cursor_position(PhysicalPosition::new(
                    center[0] as f64 * scale,
                    center[1] as f64 * scale,
                ));
                self.cursor_logical = Some(center);
                self.l2_drag_last = Some(center);
            }
        }
        if l2 {
            // L2 spine picking works in shelf-bay frame pixels; convert the
            // window position through the same zoom/pan transform as the painter.
            let (input_x, input_y) = ui::l2_shelf::viewport_to_frame_with_view(
                logical[0],
                logical[1],
                self.logical_viewport[0],
                self.logical_viewport[1],
                &self.controller.l2_view,
            );
            self.input.on_cursor_moved(
                input_x,
                input_y,
                &self.controller.scene,
                &self.controller.deck,
            );
        } else {
            self.input.on_cursor_moved(
                x as f32,
                y as f32,
                &self.controller.scene,
                &self.controller.deck,
            );
        }
        window.request_redraw();
    }

    /// Returns the viewport centre when a logical pointer position is close to
    /// any window edge during an L2 shelf drag, signalling that the cursor
    /// should be warped back to the centre to continue an unlimited drag.
    fn l2_drag_recenter_target(&self, logical: [f32; 2]) -> Option<[f32; 2]> {
        const EDGE_MARGIN: f32 = 24.0;
        let [w, h] = self.logical_viewport;
        if !(w.is_finite() && h.is_finite()) || w <= EDGE_MARGIN * 2.0 || h <= EDGE_MARGIN * 2.0 {
            return None;
        }
        if logical[0] <= EDGE_MARGIN
            || logical[0] >= w - EDGE_MARGIN
            || logical[1] <= EDGE_MARGIN
            || logical[1] >= h - EDGE_MARGIN
        {
            Some([w * 0.5, h * 0.5])
        } else {
            None
        }
    }

    /// Converts a logical window position to shelf-bay frame pixels.
    fn l2_frame_point(&self, logical: [f32; 2]) -> (f32, f32) {
        ui::l2_shelf::viewport_to_frame_with_view(
            logical[0],
            logical[1],
            self.logical_viewport[0],
            self.logical_viewport[1],
            &self.controller.l2_view,
        )
    }

    /// Returns the book spine currently under the logical pointer, if any.
    fn l2_pick_book(&self, logical: [f32; 2]) -> Option<u64> {
        let (fx, fy) = self.l2_frame_point(logical);
        self.controller.deck.pick_current_book_id(fx, fy)
    }

    /// Returns the tier-major bay slot under the logical pointer.
    fn l2_target_slot(&self, logical: [f32; 2]) -> Option<usize> {
        let (fx, fy) = self.l2_frame_point(logical);
        self.controller
            .deck
            .current_layout()?
            .slot_index_at(fx, fy)
    }

    /// Computes the cursor offset from a spine centre so the dragged spine
    /// stays anchored under the pointer while it follows the cursor.
    fn l2_spine_grab_offset(&self, book_id: u64, logical: [f32; 2]) -> [f32; 2] {
        let Ok(book_id_i64) = i64::try_from(book_id) else {
            return [0.0, 0.0];
        };
        let Some((fx, fy)) = self.controller.spine_center_px(book_id_i64) else {
            return [0.0, 0.0];
        };
        let (cx, cy) = ui::l2_shelf::frame_to_viewport_with_view(
            fx,
            fy,
            self.logical_viewport[0],
            self.logical_viewport[1],
            &self.controller.l2_view,
        );
        [logical[0] - cx, logical[1] - cy]
    }

    /// Recomputes the L2 hovered spine after the shelf zoom/pan changed.
    fn refresh_l2_pointer(&mut self) {
        if self.controller.scene.state() != SceneState::ShelfViewL2 {
            return;
        }
        let Some([lx, ly]) = self.cursor_logical else {
            return;
        };
        let (fx, fy) = ui::l2_shelf::viewport_to_frame_with_view(
            lx,
            ly,
            self.logical_viewport[0],
            self.logical_viewport[1],
            &self.controller.l2_view,
        );
        self.input.on_cursor_moved(
            fx,
            fy,
            &self.controller.scene,
            &self.controller.deck,
        );
    }

    fn on_key_event(&mut self, event: winit::event::KeyEvent, window: &Arc<Window>) {
        let ctrl = self.modifiers.state().control_key();
        let Some(key) = map_winit_key(&event.logical_key, ctrl) else {
            return;
        };
        match event.state {
            ElementState::Pressed => {
                let effect = self.input.on_key_pressed(
                    key,
                    event.repeat,
                    &self.controller.topology,
                    &mut self.controller.scene,
                    &mut self.controller.deck,
                    &mut self.overlay_state,
                );
                self.apply_input_effect(effect, window);
            }
            ElementState::Released => self.input.on_key_released(key),
        }
    }
}

impl ApplicationHandler<UserEvent> for DesktopApp {
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.repaint_scheduled {
            self.repaint_scheduled = false;
            if let Some(window) = self.window.clone() {
                window.request_redraw();
            }
        }
        self.maybe_spawn_prewarm();
        if !self.prewarm_decided && !self.reader_active {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                self.resident_since + Self::PREWARM_DELAY,
            ));
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        if let Some(window) = self.window.clone() {
            if let UserEvent::RefreshBookRibbon(book_id) = event {
                match book_id.parse::<i64>() {
                    Ok(id) => match self.controller.refresh_book_ribbon(id, &self.database) {
                        Ok(true) => {
                            if let Some(book) = self.controller.catalog.book(id) {
                                self.overlay_state.status_message =
                                    Some(format!("《{}》阅读进度已同步", book.title));
                            }
                        }
                        Ok(false) => {}
                        Err(error) => {
                            eprintln!(
                                "[ConiLibrary] warning: ribbon refresh failed for {id}: {error}"
                            );
                        }
                    },
                    Err(_) => {
                        eprintln!("[ConiLibrary] warning: invalid book id from reader: {book_id}");
                    }
                }
                window.request_redraw();
            }
            if self.apply_ready_materials() {
                window.request_redraw();
            }
            self.drain_import_events(&window);
            self.drain_sync_events(&window);
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = self.build_window_attributes(event_loop);
        match event_loop.create_window(attributes) {
            Ok(window) => {
                let window = Arc::new(window);
                // Inject the native dark warm-wood class brush before any paint
                // so Windows never flashes a white client area.
                platform::win_background::apply_dark_background(&window);
                vplib_common::profiler::mark(vplib_common::StartupPhase::T1);
                let size = window.inner_size();
                self.input.resize(size.width, size.height);
                self.controller.resize(size.width, size.height);
                self.update_viewport(&window);
                self.apply_fullscreen(&window);
                match GpuHost::new(window.clone()) {
                    Ok(gpu) => {
                        eprintln!(
                            "[ConiLibrary] wgpu ready: backend={:?} adapter={}",
                            gpu.backend(),
                            gpu.adapter_name()
                        );
                        let config = gpu.config();
                        let ui = UiOverlay::new(
                            gpu.device(),
                            gpu.queue(),
                            &window,
                            gpu.surface_format(),
                            &self.controller.topology,
                            config.width,
                            config.height,
                        );
                        self.gpu = Some(gpu);
                        self.ui = Some(ui);
                        self.overlay_state.fullscreen = self.state.fullscreen;
                        self.last_frame = Instant::now();
                        window.request_redraw();
                    }
                    Err(error) => {
                        eprintln!("[ConiLibrary] failed to initialize wgpu: {error}");
                        event_loop.exit();
                    }
                }
                self.window = Some(window);
            }
            Err(error) => {
                eprintln!("[ConiLibrary] failed to create main window: {error}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if let Some(ui) = self.ui.as_mut() {
            ui.on_window_event(&window, &event);
        }

        match event {
            WindowEvent::CloseRequested => {
                self.capture_and_save();
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.on_cursor_moved(position.x, position.y, &window);
            }
            WindowEvent::CursorLeft { .. } => {
                if self.l2_dragging && self.controller.scene.state() == SceneState::ShelfViewL2 {
                    // Do not cancel an active shelf drag when the pointer
                    // leaves the window: recenter it and keep dragging so the
                    // shelf can be moved without any boundary.
                    let [w, h] = self.logical_viewport;
                    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                        let center = [w * 0.5, h * 0.5];
                        let scale = window.scale_factor().max(f64::EPSILON);
                        let _ = window.set_cursor_position(PhysicalPosition::new(
                            center[0] as f64 * scale,
                            center[1] as f64 * scale,
                        ));
                        self.cursor_logical = Some(center);
                        self.l2_drag_last = Some(center);
                        window.request_redraw();
                        return;
                    }
                }
                self.input.on_cursor_left();
                self.l2_dragging = false;
                self.l2_drag_last = None;
                self.l2_book_press = None;
                self.controller.l2_book_drag = None;
                window.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.controller.scene.state() == SceneState::ShelfViewL2 {
                    let (delta_x, delta_y, is_lines) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (x, y, true),
                        MouseScrollDelta::PixelDelta(position) => {
                            (position.x as f32, position.y as f32, false)
                        }
                    };
                    let horizontal = delta_x.is_finite()
                        && delta_y.is_finite()
                        && if is_lines {
                            delta_x.abs() >= L2_SCROLL_LINE_THRESHOLD
                                && delta_x.abs() >= delta_y.abs()
                        } else {
                            delta_x.abs() >= L2_SCROLL_PIXEL_THRESHOLD
                                && delta_x.abs() > delta_y.abs()
                        };
                    if !horizontal {
                        // Vertical wheel zooms the shelf around the pointer.
                        if delta_y.is_finite() {
                            let factor = if is_lines {
                                WHEEL_ZOOM_PER_LINE
                                    .powf(delta_y.clamp(-MAX_SCROLL_STEP, MAX_SCROLL_STEP))
                            } else {
                                (delta_y.clamp(-360.0, 360.0) * PIXEL_WHEEL_ZOOM_SENSITIVITY).exp()
                            };
                            if factor.is_finite() && (factor - 1.0).abs() > 1.0e-6 {
                                let cursor = self.cursor_logical.unwrap_or([
                                    self.logical_viewport[0] * 0.5,
                                    self.logical_viewport[1] * 0.5,
                                ]);
                                self.controller.l2_view.zoom_at(
                                    cursor[0],
                                    cursor[1],
                                    self.logical_viewport[0],
                                    self.logical_viewport[1],
                                    factor,
                                );
                                self.refresh_l2_pointer();
                            }
                        }
                        window.request_redraw();
                        return;
                    }
                }
                let effect = self.input.on_mouse_wheel(
                    delta,
                    &self.controller.topology,
                    &mut self.controller.scene,
                    &mut self.controller.camera,
                    &mut self.controller.deck,
                );
                self.apply_input_effect(effect, &window);
                window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if self.controller.scene.state() == SceneState::ShelfViewL2
                    && button == MouseButton::Left
                {
                    match state {
                        ElementState::Pressed => {
                            self.l2_book_press = None;
                            self.controller.l2_book_drag = None;
                            let logical = self.cursor_logical;
                            let picked = logical.and_then(|pos| self.l2_pick_book(pos));
                            if let (Some(pos), Some(book_id)) = (logical, picked) {
                                // Defer: a release pulls the book out, while
                                // moving past the drag threshold relocates it
                                // to the shelf bay under the cursor.
                                self.l2_book_press = Some(L2BookPress {
                                    book_id,
                                    start_logical: pos,
                                    grab_offset: self.l2_spine_grab_offset(book_id, pos),
                                    dragging: false,
                                });
                                self.l2_dragging = false;
                                self.l2_drag_last = None;
                            } else {
                                let effect = self.input.on_mouse_button(
                                    state,
                                    button,
                                    &self.controller.topology,
                                    &mut self.controller.scene,
                                    &mut self.controller.camera,
                                    &mut self.controller.deck,
                                    &mut self.overlay_state,
                                );
                                if effect != InputEffect::None {
                                    self.apply_input_effect(effect, &window);
                                } else {
                                    // Press on the wooden frame or an empty area starts
                                    // dragging the whole shelf (free pan, no limits).
                                    self.l2_dragging = true;
                                    self.l2_drag_last = self.cursor_logical;
                                }
                            }
                        }
                        ElementState::Released => {
                            self.l2_dragging = false;
                            self.l2_drag_last = None;
                            if let Some(press) = self.l2_book_press.take() {
                                let drag = self.controller.l2_book_drag.take();
                                if press.dragging {
                                    if let Some(slot) = drag.and_then(|drag| drag.target_slot) {
                                        let book_id = press.book_id as i64;
                                        if let Err(error) = self.controller.move_book_to_slot(
                                            &mut self.database,
                                            &self.device_id,
                                            book_id,
                                            slot as i32,
                                            ui::unix_time_ms(),
                                            &mut self.overlay_state,
                                        ) {
                                            self.overlay_state.status_message =
                                                Some(format!("移动书籍失败：{error}"));
                                        }
                                    }
                                    self.refresh_l2_pointer();
                                } else {
                                    // Simple click on a spine keeps the original
                                    // pull-book interaction.
                                    let effect = self.input.on_mouse_button(
                                        ElementState::Pressed,
                                        button,
                                        &self.controller.topology,
                                        &mut self.controller.scene,
                                        &mut self.controller.camera,
                                        &mut self.controller.deck,
                                        &mut self.overlay_state,
                                    );
                                    self.apply_input_effect(effect, &window);
                                }
                            }
                        }
                    }
                    window.request_redraw();
                    return;
                }
                let effect = self.input.on_mouse_button(
                    state,
                    button,
                    &self.controller.topology,
                    &mut self.controller.scene,
                    &mut self.controller.camera,
                    &mut self.controller.deck,
                    &mut self.overlay_state,
                );
                self.apply_input_effect(effect, &window);
            }
            WindowEvent::PinchGesture { delta, .. } => {
                let effect = self.input.on_pinch_gesture(
                    delta,
                    &mut self.controller.scene,
                    &mut self.controller.camera,
                );
                self.apply_input_effect(effect, &window);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.on_key_event(event, &window);
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.sync_surface_size(&window);
            }
            WindowEvent::DroppedFile(path) => {
                self.submit_import(vec![path], &window);
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop, &window);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.capture_and_save();
        reader_launch::shutdown_prewarm(&mut self.prewarm_child);
    }
}

fn main() {
    let process_started = Instant::now();
    vplib_common::profiler::init_from_env_and_args();
    vplib_common::profiler::mark_t0(process_started);
    if let Err(error) = run() {
        eprintln!("[ConiLibrary] fatal error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    debug_assert_eq!(DEFAULT_WIDTH, 1360.0);
    debug_assert_eq!(DEFAULT_HEIGHT, 910.0);
    debug_assert_eq!(MIN_WIDTH, 960.0);
    debug_assert_eq!(MIN_HEIGHT, 640.0);

    let store = WindowStateStore::new(default_state_path());
    let state = store.load();
    if let Some(parent) = store.path().parent() {
        debug_assert!(parent.ends_with(APP_DATA_DIR));
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = DesktopApp::new(state, store, proxy)?;
    event_loop.run_app(&mut app)?;
    Ok(())
}
