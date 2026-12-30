#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! ConiReader V2.0 Windows desktop host.
//!
//! * Standalone pure reader built on `winit` + `egui` + `wgpu` + `vplib-reader`.
//! * Accepts a `conireader://open?...` protocol URL or a direct
//!   `.epub` / `.txt` / `.pdf` file path on the command line.
//! * Without arguments it shows a minimal "最近阅读" (max 20 books) card.
//! * Progress and bookmark changes are written to the shared SQLite database
//!   after a 2-second debounce (and flushed on book switch / window close).

#[allow(dead_code)]
mod db;
mod gpu_host;
mod importer;
#[allow(dead_code)]
mod platform;
mod ui;
mod window_state;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Context, FontData, FontDefinitions, FontFamily, Frame, RichText};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

use db::{BookEntity, Database};
use gpu_host::GpuHost;
use importer::{book_id_from_hash, managed_book_path, EbookFormat};
use ui::reader_hud::{ReaderHud, ReaderSettingsStore};
use ui::{paths, persist_reading_progress, unix_time_ms};
use vplib_common::BookOpenUri;
use window_state::{
    centered_window_position, default_state_path, logical_to_physical, WindowState,
    WindowStateStore, DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH,
};

/// Debounce window for progress/bookmark writes (TECH_SPEC §3.2 / PRD §3.2).
pub const WRITE_DEBOUNCE: Duration = Duration::from_secs(2);
/// Maximum number of entries shown in the recent-reading card.
pub const RECENT_LIMIT: usize = 20;

const READER_DEVICE_ID: &str = "conireader-desktop";

/// Parsed command line request.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchRequest {
    Uri(BookOpenUri),
    File(PathBuf),
    Recent,
}

/// Parses command line arguments (`skip(1)`) into a launch request.
pub fn parse_launch_args(args: &[String]) -> Result<LaunchRequest, String> {
    let Some(raw) = args.iter().find(|arg| !arg.trim().is_empty()) else {
        return Ok(LaunchRequest::Recent);
    };
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.starts_with("conireader:") {
        return BookOpenUri::parse(trimmed)
            .map(LaunchRequest::Uri)
            .map_err(|err| err.to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(format!("不支持的命令行参数：{trimmed}"));
    }
    Ok(LaunchRequest::File(path))
}

/// Managed books directory (`%LOCALAPPDATA%\ConiLibrary\books`).
fn default_books_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join(db::APP_DATA_DIR)
            .join("books");
    }
    PathBuf::from("books")
}

/// Fast path for the cold-start budget: read a known Windows CJK font file
/// directly instead of scanning the whole font catalog with `fontdb`.
fn load_fast_system_cjk_font(started: Instant) -> Option<platform::win_fonts::SystemCjkFont> {
    const CANDIDATES: &[(&str, u32)] = &[
        (r"C:\Windows\Fonts\simhei.ttf", 0),
        (r"C:\Windows\Fonts\simsun.ttc", 0),
        (r"C:\Windows\Fonts\Deng.ttf", 0),
        (r"C:\Windows\Fonts\msyh.ttf", 0),
        (r"C:\Windows\Fonts\msyh.ttc", 0),
    ];
    for (path, face_index) in CANDIDATES {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        if data.len() < 4 {
            continue;
        }
        eprintln!(
            "[ConiReader] fast CJK font {} loaded in {} ms",
            path,
            started.elapsed().as_millis()
        );
        return Some(platform::win_fonts::SystemCjkFont {
            family: String::new(),
            preferred_family: String::new(),
            data,
            face_index: *face_index,
            source_path: Some(PathBuf::from(path)),
        });
    }
    None
}

/// Loads a system CJK font into egui without bundling font files.
fn install_system_cjk_font(ctx: &Context, started: Instant) {
    let Some(font) = load_fast_system_cjk_font(started)
        .or_else(platform::win_fonts::load_system_cjk_font)
    else {
        return;
    };
    let mut definitions = FontDefinitions::default();
    let mut data = FontData::from_owned(font.data);
    data.index = font.face_index;
    definitions
        .font_data
        .insert("conireader-cjk".to_owned(), Arc::new(data));
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        definitions
            .families
            .entry(family)
            .or_default()
            .push("conireader-cjk".to_owned());
    }
    ctx.set_fonts(definitions);
}

/// Streams a file through BLAKE3 without loading it fully into memory.
fn hash_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Copies `source` to `destination` through a temporary sibling and atomic
/// rename so interrupted copies never corrupt an existing managed file.
fn atomic_copy(source: &Path, destination: &Path) -> Result<(), String> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut tmp = destination.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::copy(source, &tmp).map_err(|err| err.to_string())?;
    {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .map_err(|err| err.to_string())?;
        file.sync_all().map_err(|err| err.to_string())?;
    }
    std::fs::rename(&tmp, destination).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        err.to_string()
    })
}

struct ConiReaderApp {
    started: Instant,
    window: Option<Arc<Window>>,
    state: WindowState,
    store: WindowStateStore,
    gpu: Option<GpuHost>,
    context: Context,
    winit_state: Option<egui_winit::State>,
    renderer: Option<egui_wgpu::Renderer>,
    hud: ReaderHud,
    database: Database,
    device_id: String,
    books_dir: PathBuf,
    pending_launch: Option<LaunchRequest>,
    recent: Vec<BookEntity>,
    open_request: Option<i64>,
    notice: Option<String>,
    cursor_logical: Option<[f32; 2]>,
    dragging: bool,
    wheel_accum: f32,
    modifiers: Modifiers,
    /// Anchor snapshot of the last persisted/observed position.
    last_anchor: Option<(i64, usize, u64)>,
    progress_dirty_since: Option<Instant>,
    bookmark_dirty_since: Option<Instant>,
    first_frame_logged: bool,
}

impl ConiReaderApp {
    fn new(
        state: WindowState,
        store: WindowStateStore,
        launch: LaunchRequest,
        started: Instant,
    ) -> Result<Self, Box<dyn Error>> {
        let database = Database::open_default()?;
        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(paths::default_reader_cache_dir());
        hud.attach_settings_store(ReaderSettingsStore::new(
            paths::default_reader_settings_path(),
        ));
        let context = Context::default();
        context.set_visuals(egui::Visuals::light());
        install_system_cjk_font(&context, started);
        let mut app = Self {
            started,
            window: None,
            state: state.sanitized(),
            store,
            gpu: None,
            context,
            winit_state: None,
            renderer: None,
            hud,
            database,
            device_id: READER_DEVICE_ID.to_owned(),
            books_dir: default_books_dir(),
            pending_launch: Some(launch),
            recent: Vec::new(),
            open_request: None,
            notice: None,
            cursor_logical: None,
            dragging: false,
            wheel_accum: 0.0,
            modifiers: Modifiers::default(),
            last_anchor: None,
            progress_dirty_since: None,
            bookmark_dirty_since: None,
            first_frame_logged: false,
        };
        // ConiReader queues bookmark mutations and flushes after 2 s.
        app.database.begin_deferred_bookmark_writes();
        app.reload_recent();
        Ok(app)
    }

    fn build_window_attributes(&self, event_loop: &ActiveEventLoop) -> WindowAttributes {
        let mut attributes = Window::default_attributes()
            .with_title("ConiReader · 纯阅读软件")
            .with_inner_size(self.state.logical_size())
            .with_min_inner_size(WindowState::minimum_logical_size());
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
                "[ConiReader] warning: could not persist window state to {}: {error}",
                self.store.path().display()
            );
        }
    }

    fn toggle_fullscreen(&mut self) {
        self.state.toggle_fullscreen();
        if let Some(window) = self.window.as_ref() {
            if self.state.fullscreen {
                window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
            } else {
                window.set_fullscreen(None);
            }
            window.request_redraw();
        }
        self.capture_and_save();
    }

    /// Reloads the recent-reading list (active books with reading progress,
    /// newest first, at most [`RECENT_LIMIT`]).
    fn reload_recent(&mut self) {
        match self.database.load_books() {
            Ok(mut books) => {
                books.retain(|book| {
                    !book.is_deleted
                        && (book.status == "READING"
                            || book.status == "FINISHED"
                            || book.progress > 0.0)
                });
                books.sort_by(|a, b| {
                    b.updated_at
                        .cmp(&a.updated_at)
                        .then_with(|| a.book_id.cmp(&b.book_id))
                });
                books.truncate(RECENT_LIMIT);
                self.recent = books;
            }
            Err(error) => {
                eprintln!("[ConiReader] failed to load recent books: {error}");
                self.recent.clear();
            }
        }
    }

    /// Persists the current reading position immediately (debounce flush,
    /// book switch, toolbar back and window close).
    fn save_progress_now(&mut self) {
        self.progress_dirty_since = None;
        let Some(summary) = self.hud.session_summary() else {
            return;
        };
        let now_ms = unix_time_ms();
        match persist_reading_progress(
            &mut self.database,
            &self.device_id,
            summary.book_id,
            summary.chapter_index.min(i32::MAX as usize) as i32,
            summary.char_offset.min(i32::MAX as u64) as i32,
            summary.progress,
            now_ms,
        ) {
            Ok(_) => {
                // T-V2-09: notify a running ConiLibrary over the named pipe.
                // If the library is not running the error is silently ignored.
                let book_id = summary.book_id.to_string();
                let progress = summary.progress.clamp(0.0, 1.0) as f32;
                let _ = std::thread::spawn(move || {
                    let _ = vplib_common::ipc::send_progress_update(
                        &book_id, progress, now_ms,
                    );
                });
            }
            Err(error) => {
                eprintln!("[ConiReader] warning: failed to save progress: {error}");
            }
        }
        self.last_anchor = Some((
            summary.book_id,
            summary.chapter_index,
            summary.char_offset,
        ));
    }

    fn flush_bookmarks_now(&mut self) {
        self.bookmark_dirty_since = None;
        if let Err(error) = self.database.flush_deferred_bookmark_writes() {
            eprintln!("[ConiReader] warning: failed to flush bookmarks: {error}");
        }
    }

    fn tick_debounce(&mut self) {
        if let Some(since) = self.progress_dirty_since {
            if since.elapsed() >= WRITE_DEBOUNCE {
                self.save_progress_now();
            }
        }
        if let Some(since) = self.bookmark_dirty_since {
            if since.elapsed() >= WRITE_DEBOUNCE {
                self.flush_bookmarks_now();
            }
        }
    }

    fn observe_position(&mut self) {
        let current = self
            .hud
            .session_summary()
            .map(|summary| (summary.book_id, summary.chapter_index, summary.char_offset));
        if current.is_some() && current != self.last_anchor {
            if let Some(anchor) = current {
                self.last_anchor = Some(anchor);
                self.progress_dirty_since = Some(Instant::now());
            }
        }
    }

    /// Closes the current reading session, flushes pending writes and returns
    /// to the recent-reading card.
    fn close_current_book(&mut self) {
        self.save_progress_now();
        self.flush_bookmarks_now();
        self.hud.close_session();
        self.last_anchor = None;
        self.progress_dirty_since = None;
        self.bookmark_dirty_since = None;
        self.dragging = false;
        self.reload_recent();
    }

    /// Opens a book given an optional requested book id and either a managed
    /// or external file path. External files are hashed, registered in the
    /// shared database (only when missing) and copied into the managed books
    /// directory without modifying the source file.
    fn open_path(&mut self, file: &Path, requested_id: Option<i64>, notice: Option<String>) {
        if self.hud.is_active() {
            self.save_progress_now();
            self.flush_bookmarks_now();
        }
        self.notice = notice;
        let Some(format) = EbookFormat::detect_path(file) else {
            let message = format!("不支持的文件格式：{}", file.display());
            self.notice = Some(message.clone());
            self.hud.report_error(message);
            return;
        };
        if !file.is_file() {
            let message = format!("找不到电子书文件：{}", file.display());
            self.notice = Some(message.clone());
            self.hud.report_error(message);
            return;
        }
        let hash = match hash_file(file) {
            Ok(hash) => hash,
            Err(error) => {
                let message = format!("读取电子书失败：{error}");
                self.notice = Some(message.clone());
                self.hud.report_error(message);
                return;
            }
        };
        let now_ms = unix_time_ms();
        let existing = match requested_id {
            Some(id) if self.database.load_book(id).ok().flatten().is_some() => {
                self.database.load_book(id).ok().flatten()
            }
            _ => self
                .database
                .load_books()
                .unwrap_or_default()
                .into_iter()
                .find(|book| book.content_hash == hash),
        };
        let book = match existing {
            Some(book) => book,
            None => {
                let stem = file
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "未命名书籍".to_owned());
                let mut book = BookEntity {
                    book_id: book_id_from_hash(&hash, 0),
                    title: stem,
                    content_hash: hash.clone(),
                    source_device: self.device_id.clone(),
                    imported_at: now_ms,
                    updated_at: now_ms,
                    sync_version: 1,
                    ..BookEntity::default()
                };
                // Avoid id collisions with an unrelated hash.
                while let Ok(Some(conflict)) = self.database.load_book(book.book_id) {
                    if conflict.content_hash == hash {
                        break;
                    }
                    book.book_id = book.book_id.wrapping_add(1).max(1);
                }
                if let Err(error) = self.database.upsert_book(&book, &self.device_id, now_ms) {
                    let message = format!("登记外部书籍失败：{error}");
                    self.notice = Some(message.clone());
                    self.hud.report_error(message);
                    return;
                }
                book
            }
        };
        let managed = managed_book_path(&self.books_dir, &book.content_hash, format);
        if !managed.is_file() {
            if let Err(error) = atomic_copy(file, &managed) {
                let message = format!("复制电子书到书库失败：{error}");
                self.notice = Some(message.clone());
                self.hud.report_error(message);
                return;
            }
        }
        if let Err(error) = self.hud.open_book(book.book_id, &self.books_dir, &self.database) {
            let message = format!("打开书籍失败：{error}");
            eprintln!("[ConiReader] open failed: {message}");
            self.notice = Some(message);
            return;
        }
        self.last_anchor = self
            .hud
            .session_summary()
            .map(|summary| (summary.book_id, summary.chapter_index, summary.char_offset));
        self.progress_dirty_since = None;
        self.notice = None;
    }

    fn open_book_by_id(&mut self, book_id: i64) {
        let Some(book) = self.database.load_book(book_id).ok().flatten() else {
            self.notice = Some(format!("未找到图书 {book_id}"));
            return;
        };
        let Some(path) = importer::managed_book_path_for_hash(&self.books_dir, &book.content_hash)
        else {
            self.notice = Some(format!("未找到《{}》的本地文件", book.title));
            return;
        };
        self.open_path(&path, Some(book_id), None);
    }

    fn process_pending_launch(&mut self) {
        let Some(launch) = self.pending_launch.take() else {
            return;
        };
        match launch {
            LaunchRequest::Uri(uri) => {
                let file = PathBuf::from(&uri.file);
                let book_id = uri.book_id.parse::<i64>().ok();
                self.open_path(&file, book_id, None);
            }
            LaunchRequest::File(path) => self.open_path(&path, None, None),
            LaunchRequest::Recent => {
                self.reload_recent();
            }
        }
    }


    fn render_frame(&mut self, event_loop: &ActiveEventLoop, window: &Arc<Window>) {
        self.tick_debounce();
        self.observe_position();
        if self.hud.take_exit_requested() {
            self.close_current_book();
        }
        if let Some(book_id) = self.open_request.take() {
            self.open_book_by_id(book_id);
        }

        let (Some(gpu), Some(renderer), Some(winit_state)) = (
            self.gpu.as_ref(),
            self.renderer.as_mut(),
            self.winit_state.as_mut(),
        ) else {
            return;
        };
        let raw_input = winit_state.take_egui_input(window);
        let context = self.context.clone();
        let recent = self.recent.clone();
        let notice = self.notice.clone();
        let mut open_id: Option<i64> = None;
        let full_output = context.run(raw_input, |ui_ctx| {
            if self.hud.is_active() {
                self.hud.draw(ui_ctx, &mut self.database, &self.device_id);
            } else {
                open_id = draw_recent_card_ui(ui_ctx, &recent, notice.as_deref());
            }
        });
        if let Some(book_id) = open_id {
            self.open_request = Some(book_id);
        }
        if let Some(state) = self.winit_state.as_mut() {
            state.handle_platform_output(window, full_output.platform_output);
        }

        let paint_jobs = context.tessellate(full_output.shapes, full_output.pixels_per_point);
        let pixels_per_point = window.scale_factor() as f32;
        let config = gpu.config();
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [config.width, config.height],
            pixels_per_point,
        };
        let output_frame = match gpu.surface().get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.reconfigure();
                }
                window.request_redraw();
                return;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                eprintln!("[ConiReader] wgpu surface out of memory; exiting");
                event_loop.exit();
                return;
            }
            Err(_) => {
                window.request_redraw();
                return;
            }
        };
        let view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("conireader-desktop-encoder"),
            });
        for (id, image_delta) in &full_output.textures_delta.set {
            renderer.update_texture(gpu.device(), gpu.queue(), *id, image_delta);
        }
        let user_command_buffers = renderer.update_buffers(
            gpu.device(),
            gpu.queue(),
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );
        {
            let clear_color = wgpu::Color {
                r: 0.96,
                g: 0.93,
                b: 0.86,
                a: 1.0,
            };
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("conireader-desktop-clear-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }
        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("conireader-desktop-egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut render_pass = render_pass.forget_lifetime();
            renderer.render(&mut render_pass, &paint_jobs, &screen_descriptor);
        }
        let encoded = encoder.finish();
        gpu.queue()
            .submit(user_command_buffers.into_iter().chain([encoded]));
        for id in &full_output.textures_delta.free {
            renderer.free_texture(id);
        }
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            eprintln!(
                "[ConiReader] first frame rendered in {} ms",
                self.started.elapsed().as_millis()
            );
        }
        output_frame.present();

        let now = Instant::now();
        let debounce_next = [self.progress_dirty_since, self.bookmark_dirty_since]
            .into_iter()
            .flatten()
            .map(|since| {
                let remaining = WRITE_DEBOUNCE.saturating_sub(since.elapsed());
                now + remaining
            })
            .min();
        if let Some(next) = debounce_next {
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        } else {
            let repaint_after = full_output
                .viewport_output
                .values()
                .map(|output| output.repaint_delay)
                .filter(|delay| *delay < Duration::from_secs(3600))
                .min();
            match repaint_after {
                Some(delay) if delay.is_zero() => window.request_redraw(),
                Some(delay) => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + delay));
                }
                None => event_loop.set_control_flow(ControlFlow::Wait),
            }
        }
    }

    fn on_key_event(&mut self, event: winit::event::KeyEvent, window: &Arc<Window>) {
        if event.state != ElementState::Pressed {
            return;
        }
        let ctrl = self.modifiers.state().control_key();
        let key = event.logical_key;
        if self.hud.is_editing_note() {
            if !event.repeat && matches!(key, Key::Named(NamedKey::Escape)) {
                self.hud.cancel_note_editor();
                window.request_redraw();
            }
            return;
        }
        if ctrl && matches!(&key, Key::Character(s) if s.eq_ignore_ascii_case("b")) {
            if !event.repeat {
                let now_ms = unix_time_ms();
                match self
                    .hud
                    .toggle_bookmark(&mut self.database, &self.device_id, now_ms)
                {
                    Ok(_) => self.bookmark_dirty_since = Some(Instant::now()),
                    Err(error) => {
                        eprintln!("[ConiReader] bookmark toggle failed: {error}");
                    }
                }
                window.request_redraw();
            }
            return;
        }
        if event.repeat {
            return;
        }
        match key {
            Key::Named(NamedKey::ArrowRight)
            | Key::Named(NamedKey::ArrowDown)
            | Key::Named(NamedKey::Space)
            | Key::Named(NamedKey::PageDown) => {
                if self.hud.is_active() {
                    self.hud.next_page();
                    window.request_redraw();
                }
            }
            Key::Named(NamedKey::ArrowLeft)
            | Key::Named(NamedKey::ArrowUp)
            | Key::Named(NamedKey::PageUp) => {
                if self.hud.is_active() {
                    self.hud.prev_page();
                    window.request_redraw();
                }
            }
            Key::Named(NamedKey::Escape) => {
                if self.hud.dismiss_reader_menu() {
                    window.request_redraw();
                } else if self.hud.dismiss_selection() {
                    window.request_redraw();
                } else if self.hud.is_active() {
                    self.close_current_book();
                    window.request_redraw();
                }
            }
            Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
            _ => {}
        }
    }
}

impl ApplicationHandler<()> for ConiReaderApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = self.build_window_attributes(event_loop);
        match event_loop.create_window(attributes) {
            Ok(window) => {
                let window = Arc::new(window);
                let size = window.inner_size();
                let scale = window.scale_factor().max(f64::EPSILON) as f32;
                self.hud.resize(
                    (size.width as f32 / scale).max(1.0),
                    (size.height as f32 / scale).max(1.0),
                );
                if self.state.fullscreen {
                    window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
                }
                match GpuHost::new(window.clone()) {
                    Ok(gpu) => {
                        eprintln!(
                            "[ConiReader] wgpu ready at {} ms: backend={:?} adapter={}",
                            self.started.elapsed().as_millis(),
                            gpu.backend(),
                            gpu.adapter_name()
                        );
                        let winit_state = egui_winit::State::new(
                            self.context.clone(),
                            egui::ViewportId::ROOT,
                            &window,
                            Some(scale),
                            None,
                            None,
                        );
                        let renderer = egui_wgpu::Renderer::new(
                            gpu.device(),
                            gpu.surface_format(),
                            None,
                            1,
                            true,
                        );
                        self.gpu = Some(gpu);
                        self.winit_state = Some(winit_state);
                        self.renderer = Some(renderer);
                        self.window = Some(window.clone());
                        self.process_pending_launch();
                        window.request_redraw();
                    }
                    Err(error) => {
                        eprintln!("[ConiReader] failed to initialize wgpu: {error}");
                        event_loop.exit();
                    }
                }
            }
            Err(error) => {
                eprintln!("[ConiReader] failed to create main window: {error}");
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
        if let Some(state) = self.winit_state.as_mut() {
            let _ = state.on_window_event(&window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                self.save_progress_now();
                self.flush_bookmarks_now();
                self.capture_and_save();
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !position.x.is_finite() || !position.y.is_finite() {
                    return;
                }
                let scale = window.scale_factor().max(f64::EPSILON);
                let logical = [
                    (position.x / scale) as f32,
                    (position.y / scale) as f32,
                ];
                self.cursor_logical = Some(logical);
                if self.dragging {
                    self.hud.pointer_move(logical[0], logical[1]);
                }
                window.request_redraw();
            }
            WindowEvent::CursorLeft { .. } => {
                if self.dragging {
                    self.dragging = false;
                    if let Some([x, y]) = self.cursor_logical {
                        self.hud.pointer_up(x, y);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if !self.hud.is_active() {
                    return;
                }
                let cursor = self.cursor_logical.unwrap_or([681.0, 455.0]);
                if self
                    .hud
                    .wheel_turns_pages_at(cursor[0], cursor[1])
                {
                    let shift = self.modifiers.state().shift_key();
                    match delta {
                        MouseScrollDelta::LineDelta(x, y) => {
                            if self.hud.handle_code_wheel(x, y, shift) {
                                window.request_redraw();
                                return;
                            }
                            if y.abs() > 0.05 {
                                self.hud.handle_wheel_zoom_lines(y, cursor[0], cursor[1]);
                            }
                        }
                        MouseScrollDelta::PixelDelta(position) => {
                            let dx_lines = position.x as f32 / 32.0;
                            let dy_lines = position.y as f32 / 32.0;
                            if self.hud.handle_code_wheel(dx_lines, dy_lines, shift) {
                                window.request_redraw();
                                return;
                            }
                            self.wheel_accum += position.y as f32;
                            if self.wheel_accum.abs() >= 24.0 {
                                let delta = self.wheel_accum;
                                self.wheel_accum = 0.0;
                                self.hud.handle_wheel_zoom_pixels(
                                    delta, cursor[0], cursor[1],
                                );
                            }
                        }
                    }
                }
                window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !self.hud.is_active() {
                    return;
                }
                if button == MouseButton::Right && state == ElementState::Pressed {
                    if let Some([x, y]) = self.cursor_logical {
                        if !self.hud.is_editing_note() && !self.hud.pointer_over_ui(x, y) {
                            self.hud.copy_code_block_at(x, y);
                            window.request_redraw();
                        }
                    }
                    return;
                }
                if button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            if let Some([x, y]) = self.cursor_logical {
                                if !self.hud.is_editing_note() && !self.hud.pointer_over_ui(x, y) {
                                    self.dragging = true;
                                    self.hud.pointer_down(x, y);
                                }
                            }
                        }
                        ElementState::Released => {
                            if self.dragging {
                                self.dragging = false;
                                if let Some([x, y]) = self.cursor_logical {
                                    self.hud.pointer_up(x, y);
                                }
                            }
                        }
                    }
                    window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.on_key_event(event, &window);
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let size = window.inner_size();
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size.width, size.height);
                }
                let scale = window.scale_factor().max(f64::EPSILON) as f32;
                self.hud.resize(
                    (size.width as f32 / scale).max(1.0),
                    (size.height as f32 / scale).max(1.0),
                );
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop, &window);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.save_progress_now();
        self.flush_bookmarks_now();
        self.capture_and_save();
    }
}

/// Draws the minimal recent-reading card and returns a clicked book id.
fn draw_recent_card_ui(
    ctx: &Context,
    recent: &[BookEntity],
    notice: Option<&str>,
) -> Option<i64> {
    let mut open_id: Option<i64> = None;
    let mut open_now = false;
    egui::Window::new("最近阅读")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(Frame::window(&ctx.style()).inner_margin(18.0))
        .show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.heading("最近阅读（最多 20 本）");
            ui.add_space(8.0);
            if recent.is_empty() {
                ui.label("暂无最近阅读记录。请从 ConiLibrary 触发阅读，或打开本地电子书文件。");
            }
            for book in recent {
                let percent = (book.progress.clamp(0.0, 1.0) * 100.0).round() as i32;
                let label = format!("{}  ·  {}%", book.title, percent);
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(15.0))
                            .min_size(egui::vec2(400.0, 30.0)),
                    )
                    .clicked()
                {
                    open_id = Some(book.book_id);
                }
            }
            if let Some(notice) = notice {
                ui.add_space(8.0);
                ui.label(RichText::new(notice).color(Color32::from_rgb(180, 40, 40)));
                open_now = true;
            }
        });
    let _ = open_now;
    open_id
}

fn main() {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = match parse_launch_args(&args) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("[ConiReader] invalid arguments: {error}");
            LaunchRequest::Recent
        }
    };
    if let Err(error) = run(launch, started) {
        eprintln!("[ConiReader] fatal error: {error}");
        std::process::exit(1);
    }
}

fn run(launch: LaunchRequest, started: Instant) -> Result<(), Box<dyn Error>> {
    let store = WindowStateStore::new(default_state_path());
    let state = store.load();
    let event_loop = EventLoop::<()>::with_user_event().build()?;
    let mut app = ConiReaderApp::new(state, store, launch, started)?;
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_protocol_uri_file_path_and_empty_args() {
        let uri = "conireader://open?book_id=7&file=C%3A%5CBooks%5C%E4%B8%AD%E6%96%87%E4%B9%A6.epub&progress=0.5&page=0&caller=library";
        match parse_launch_args(&[uri.to_owned()]).unwrap() {
            LaunchRequest::Uri(parsed) => {
                assert_eq!(parsed.book_id, "7");
                assert_eq!(parsed.file, r"C:\Books\中文书.epub");
            }
            other => panic!("expected uri, got {other:?}"),
        }
        match parse_launch_args(&[r"C:\Books\a.txt".to_owned()]).unwrap() {
            LaunchRequest::File(path) => assert_eq!(path, PathBuf::from(r"C:\Books\a.txt")),
            other => panic!("expected file, got {other:?}"),
        }
        assert_eq!(parse_launch_args(&[]).unwrap(), LaunchRequest::Recent);
        assert!(parse_launch_args(&["relative.epub".to_owned()]).is_err());
    }

    #[test]
    fn hash_is_deterministic_and_book_id_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.txt");
        std::fs::write(&path, b"hello reader").unwrap();
        let first = hash_file(&path).unwrap();
        let second = hash_file(&path).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
        assert_eq!(book_id_from_hash(&first, 0) as u64, book_id_from_hash(&first, 0) as u64);
        assert!(book_id_from_hash(&first, 0) > 0);
    }

    #[test]
    fn atomic_copy_writes_target_and_removes_temp() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.epub");
        let target = dir.path().join("books").join("target.epub");
        std::fs::write(&source, b"epub-bytes").unwrap();
        atomic_copy(&source, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"epub-bytes");
        assert_eq!(std::fs::read(&source).unwrap(), b"epub-bytes");
        let tmp = target.with_extension("epub.tmp");
        assert!(!tmp.exists());
    }
}
