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
mod soft_present;
mod ui;
mod window_state;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Context, Frame, RichText};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Icon, Window, WindowAttributes, WindowId};

fn window_icon() -> Option<Icon> {
    let bytes = include_bytes!("../../../assets/icons/reader.png");
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).ok()
}

use db::{BookEntity, Database};
use gpu_host::GpuHost;
use importer::{book_id_from_hash, managed_book_path, EbookFormat};
use ui::reader_hud::{
    build_reader_session, ReaderError, ReaderHud, ReaderSession, ReaderSettingsStore,
};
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

/// Number of recent rows delivered per background batch so the window can
/// repaint progressively while SQLite streams results.
const RECENT_BATCH_SIZE: usize = 4;

/// Background work results delivered to the winit event loop without ever
/// blocking the UI thread.
enum UserEvent {
    /// A batch of recent books, streamed in recency order.
    RecentBatch(Vec<BookEntity>),
    /// The opened shared database (or an error message).
    DatabaseReady(Result<Database, String>),
    /// A book finished parsing and paginating on a worker thread.
    BookReady(i64, Result<ReaderSession, ReaderError>),
    /// Control message received from ConiLibrary on the prewarm pipe.
    PrewarmCommand(vplib_common::ipc::IpcControlMessage),
}

/// Parses `--prewarm` and `--parent-pid <PID>` launch flags.
/// Returns `Some(parent_pid)` when prewarm mode was requested.
pub fn parse_prewarm_args(args: &[String]) -> Option<Option<u32>> {
    let mut prewarm = false;
    let mut parent_pid = None;
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].trim();
        if arg == "--prewarm" {
            prewarm = true;
        } else if arg == "--parent-pid" {
            parent_pid = args.get(index + 1).and_then(|value| value.parse::<u32>().ok());
            index += 1;
        } else if let Some(value) = arg.strip_prefix("--parent-pid=") {
            parent_pid = value.parse::<u32>().ok();
        }
        index += 1;
    }
    if prewarm {
        Some(parent_pid)
    } else {
        None
    }
}

/// Returns true while `pid` is still a running process (Windows).
#[cfg(target_os = "windows")]
fn process_alive(pid: u32) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let status = unsafe { WaitForSingleObject(handle, 0) };
    unsafe {
        CloseHandle(handle);
    }
    status == WAIT_TIMEOUT
}

#[cfg(not(target_os = "windows"))]
fn process_alive(_pid: u32) -> bool {
    true
}

/// Maximum idle time before an unactivated prewarm instance exits.
pub const PREWARM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Parent liveness heartbeat interval for prewarm instances.
pub const PREWARM_PARENT_HEARTBEAT: Duration = Duration::from_secs(5);

/// Parsed command line request.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchRequest {
    Uri(BookOpenUri),
    File(PathBuf),
    Recent,
}

/// Parses command line arguments (`skip(1)`) into a launch request.
pub fn parse_launch_args(args: &[String]) -> Result<LaunchRequest, String> {
    let mut skip_next = false;
    let mut raw = None;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let trimmed = arg.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "--parent-pid" {
            skip_next = true;
            continue;
        }
        if trimmed.starts_with("--") {
            // Prewarm/profiling flags are not a launch target.
            continue;
        }
        raw = Some(arg);
        break;
    }
    let Some(raw) = raw else {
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

/// Opens the shared database and streams the recent-reading rows on a
/// background thread. Nothing in this function touches the UI thread.
fn spawn_initial_load(proxy: EventLoopProxy<UserEvent>) {
    std::thread::Builder::new()
        .name("conireader-db-load".to_owned())
        .spawn(move || {
            let mut database = match Database::open_default() {
                Ok(database) => database,
                Err(error) => {
                    eprintln!("[ConiReader] failed to open shared database: {error}");
                    let _ = proxy.send_event(UserEvent::DatabaseReady(Err(error.to_string())));
                    return;
                }
            };
            // ConiReader queues bookmark mutations and flushes after 2 s.
            database.begin_deferred_bookmark_writes();
            let mut batch: Vec<BookEntity> = Vec::with_capacity(RECENT_BATCH_SIZE);
            let result = database.load_recent_books_streaming(RECENT_LIMIT, |book| {
                batch.push(book);
                if batch.len() >= RECENT_BATCH_SIZE {
                    let chunk = std::mem::take(&mut batch);
                    let _ = proxy.send_event(UserEvent::RecentBatch(chunk));
                }
            });
            if !batch.is_empty() {
                let _ = proxy.send_event(UserEvent::RecentBatch(batch));
            }
            if let Err(error) = result {
                eprintln!("[ConiReader] failed to stream recent books: {error}");
            }
            let _ = proxy.send_event(UserEvent::DatabaseReady(Ok(database)));
        })
        .ok();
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
    /// Opened on a worker thread; `None` while startup is still loading.
    database: Option<Database>,
    /// Event-loop proxy used by background loaders to stream results back.
    proxy: EventLoopProxy<UserEvent>,
    /// True until the initial background database/recent load completes.
    recent_loading: bool,
    database_error: Option<String>,
    /// True while a book is being parsed/paginated on a worker thread.
    opening_book: bool,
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
    /// True when launched with `--prewarm` (hidden until `ActivateBook`).
    prewarm: bool,
    prewarm_parent_pid: Option<u32>,
    prewarm_activated: bool,
    prewarm_activated_flag: Arc<AtomicBool>,
    prewarm_visible_logged: bool,
    /// Stage-one softbuffer presentation channel (released after GPU takeover).
    soft: Option<soft_present::SoftPresenter>,
    /// Set after the first GPU frame is presented; the softbuffer surface is
    /// dropped at the start of the next event-loop iteration.
    pending_soft_release: bool,
    /// Shader modules (`page_curl.wgsl` / `quad.wgsl`) plus glyphon pipeline
    /// activated once the GPU host is ready.
    reader_pipelines: Option<vplib_reader::ReaderGpuPipelines>,
    /// Shared page-curl state feeding the `page_curl.wgsl` turn effect.
    #[allow(dead_code)]
    page_curl: vplib_reader::PageCurlState,
}

impl ConiReaderApp {
    fn new(
        state: WindowState,
        store: WindowStateStore,
        launch: LaunchRequest,
        started: Instant,
        proxy: EventLoopProxy<UserEvent>,
        prewarm_parent: Option<Option<u32>>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(paths::default_reader_cache_dir());
        hud.attach_settings_store(ReaderSettingsStore::new(
            paths::default_reader_settings_path(),
        ));
        let context = Context::default();
        context.set_visuals(egui::Visuals::light());
        // Load only a small system CJK face for the recent-reading UI first.
        // The bundled WenJin reader fonts are installed lazily on the first
        // book draw, so standalone startup does not read ~57 MB of fonts.
        ui::reader_hud::install_startup_ui_fonts(&context);
        eprintln!(
            "[ConiReader] startup UI font ready in {} ms",
            started.elapsed().as_millis()
        );
        let app = Self {
            started,
            window: None,
            state: state.sanitized(),
            store,
            gpu: None,
            context,
            winit_state: None,
            renderer: None,
            hud,
            database: None,
            proxy,
            recent_loading: true,
            database_error: None,
            opening_book: false,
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
            prewarm: prewarm_parent.is_some(),
            prewarm_parent_pid: prewarm_parent.flatten(),
            prewarm_activated: false,
            prewarm_activated_flag: Arc::new(AtomicBool::new(false)),
            prewarm_visible_logged: false,
            soft: None,
            pending_soft_release: false,
            reader_pipelines: None,
            page_curl: vplib_reader::PageCurlState::new(
                vplib_reader::PageTurnMode::Curl3D,
                0.0,
            ),
        };
        // Open SQLite and stream the recent list off the UI thread. The
        // window appears immediately with a loading state, then fills in as
        // batches arrive via the event-loop proxy.
        spawn_initial_load(app.proxy.clone());
        if let Some(parent_pid) = prewarm_parent {
            // Prewarmed reader: listen for ActivateBook/ShutdownPrewarm.
            let ipc_proxy = app.proxy.clone();
            vplib_common::ipc::spawn_control_server(move |message| {
                let _ = ipc_proxy.send_event(UserEvent::PrewarmCommand(message));
            });
            let watchdog_proxy = app.proxy.clone();
            let activated = Arc::clone(&app.prewarm_activated_flag);
            let prewarm_started = started;
            let parent_pid = parent_pid;
            let _ = std::thread::Builder::new()
                .name("conireader-prewarm-watchdog".to_owned())
                .spawn(move || {
                    loop {
                        std::thread::sleep(Duration::from_secs(1));
                        if activated.load(Ordering::Acquire) {
                            return;
                        }
                        if prewarm_started.elapsed() >= PREWARM_IDLE_TIMEOUT {
                            let _ = watchdog_proxy.send_event(
                                UserEvent::PrewarmCommand(
                                    vplib_common::ipc::IpcControlMessage::ShutdownPrewarm,
                                ),
                            );
                            return;
                        }
                        if let Some(pid) = parent_pid {
                            let _ = PREWARM_PARENT_HEARTBEAT;
                            if !process_alive(pid) {
                                let _ = watchdog_proxy.send_event(
                                    UserEvent::PrewarmCommand(
                                        vplib_common::ipc::IpcControlMessage::ShutdownPrewarm,
                                    ),
                                );
                                return;
                            }
                        }
                    }
                });
        }
        Ok(app)
    }

    fn build_window_attributes(&self, event_loop: &ActiveEventLoop) -> WindowAttributes {
        let mut attributes = Window::default_attributes()
            .with_title("ConiReader · 纯阅读软件")
            .with_inner_size(self.state.logical_size())
            .with_min_inner_size(WindowState::minimum_logical_size())
            .with_window_icon(window_icon())
            // Stay hidden until the first frame is rendered and presented so
            // Windows never flashes a blank white client area on startup.
            .with_visible(false);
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
    /// newest first, at most [`RECENT_LIMIT`]). Uses a single LIMIT query
    /// instead of loading the whole library.
    fn reload_recent(&mut self) {
        let Some(database) = self.database.as_ref() else {
            self.recent.clear();
            return;
        };
        let mut books = Vec::with_capacity(RECENT_LIMIT);
        match database.load_recent_books_streaming(RECENT_LIMIT, |book| books.push(book)) {
            Ok(()) => self.recent = books,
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
        let Some(database) = self.database.as_mut() else {
            return;
        };
        match persist_reading_progress(
            database,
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
        if let Some(database) = self.database.as_mut() {
            if let Err(error) = database.flush_deferred_bookmark_writes() {
                eprintln!("[ConiReader] warning: failed to flush bookmarks: {error}");
            }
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

    /// Validates, registers in the shared database (when missing) and copies an
    /// external ebook into the managed books directory without modifying the
    /// source file. Returns the book row and whether it was newly registered.
    fn ensure_managed_book(
        &mut self,
        file: &Path,
        requested_id: Option<i64>,
    ) -> Result<(BookEntity, bool), String> {
        let format = EbookFormat::detect_path(file)
            .ok_or_else(|| format!("不支持的文件格式：{}", file.display()))?;
        if !file.is_file() {
            return Err(format!("找不到电子书文件：{}", file.display()));
        }
        let hash = hash_file(file).map_err(|error| format!("读取电子书失败：{error}"))?;
        let now_ms = unix_time_ms();
        let device_id = self.device_id.clone();
        let books_dir = self.books_dir.clone();
        let database = self
            .database
            .as_mut()
            .ok_or_else(|| "书库正在加载，请稍候…".to_owned())?;
        let existing = match requested_id {
            Some(id) if database.load_book(id).ok().flatten().is_some() => {
                database.load_book(id).ok().flatten()
            }
            _ => database
                .load_books()
                .unwrap_or_default()
                .into_iter()
                .find(|book| book.content_hash == hash),
        };
        let (book, created) = match existing {
            Some(book) => (book, false),
            None => {
                let stem = file
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "未命名书籍".to_owned());
                let mut book = BookEntity {
                    book_id: book_id_from_hash(&hash, 0),
                    title: stem,
                    content_hash: hash.clone(),
                    source_device: device_id.clone(),
                    imported_at: now_ms,
                    updated_at: now_ms,
                    sync_version: 1,
                    ..BookEntity::default()
                };
                // Avoid id collisions with an unrelated hash.
                while let Ok(Some(conflict)) = database.load_book(book.book_id) {
                    if conflict.content_hash == hash {
                        break;
                    }
                    book.book_id = book.book_id.wrapping_add(1).max(1);
                }
                database
                    .upsert_book(&book, &device_id, now_ms)
                    .map_err(|error| format!("登记外部书籍失败：{error}"))?;
                (book, true)
            }
        };
        let managed = managed_book_path(&books_dir, &book.content_hash, format);
        if !managed.is_file() {
            atomic_copy(file, &managed)
                .map_err(|error| format!("复制电子书到书库失败：{error}"))?;
        }
        Ok((book, created))
    }

    /// Starts parsing an already-registered/managed book on a worker thread.
    fn open_book_entity(&mut self, book: BookEntity, notice: Option<String>) {
        let book_id = book.book_id;
        let title = book.title.clone();
        let Some(database) = self.database.as_ref() else {
            self.notice = Some("书库正在加载，请稍候…".to_owned());
            return;
        };
        let context = match self.hud.begin_open_book(book_id, &self.books_dir, database) {
            Ok(context) => context,
            Err(error) => {
                let message = format!("打开书籍失败：{error}");
                eprintln!("[ConiReader] open failed: {message}");
                self.notice = Some(message);
                return;
            }
        };
        // Parse, cache and paginate off the UI thread so the window stays
        // responsive and keeps repainting while the book loads.
        self.opening_book = true;
        self.notice = Some(notice.unwrap_or_else(|| format!("正在打开《{title}》…")));
        let proxy = self.proxy.clone();
        let spawn_result = std::thread::Builder::new()
            .name("conireader-book-open".to_owned())
            .spawn(move || {
                let result = build_reader_session(context);
                let _ = proxy.send_event(UserEvent::BookReady(book_id, result));
            });
        if let Err(error) = spawn_result {
            self.opening_book = false;
            let message = format!("打开书籍失败：{error}");
            eprintln!("[ConiReader] open failed: {message}");
            self.notice = Some(message);
        }
    }

    /// Opens a book given an optional requested book id and either a managed
    /// or external file path.
    fn open_path(&mut self, file: &Path, requested_id: Option<i64>, notice: Option<String>) {
        if self.opening_book {
            self.notice = Some("正在打开书籍，请稍候…".to_owned());
            return;
        }
        if self.hud.is_active() {
            self.save_progress_now();
            self.flush_bookmarks_now();
        }
        self.notice = notice;
        match self.ensure_managed_book(file, requested_id) {
            Ok((book, _)) => self.open_book_entity(book, None),
            Err(message) => {
                self.notice = Some(message.clone());
                self.hud.report_error(message);
            }
        }
    }

    /// Batch-imports local ebook files (or every supported ebook collected from
    /// a folder), keeping duplicate/failed items isolated, then opens the first
    /// successfully registered book.
    fn import_local_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        if self.opening_book {
            self.notice = Some("正在打开书籍，请稍候…".to_owned());
            return;
        }
        if self.hud.is_active() {
            self.save_progress_now();
            self.flush_bookmarks_now();
        }
        let mut first_book: Option<BookEntity> = None;
        let mut imported_count = 0usize;
        let mut duplicate_count = 0usize;
        let mut failed_count = 0usize;
        let mut first_error: Option<String> = None;
        for path in paths {
            match self.ensure_managed_book(path, None) {
                Ok((book, created)) => {
                    if created {
                        imported_count += 1;
                    } else {
                        duplicate_count += 1;
                    }
                    if first_book.is_none() {
                        first_book = Some(book);
                    }
                }
                Err(message) => {
                    failed_count += 1;
                    if first_error.is_none() {
                        first_error = Some(message);
                    }
                }
            }
        }
        if let Some(book) = first_book {
            let title = book.title.clone();
            let mut summary = format!("已导入 {imported_count} 本");
            if duplicate_count > 0 {
                summary.push_str(&format!("，跳过重复 {duplicate_count} 本"));
            }
            if failed_count > 0 {
                summary.push_str(&format!("，失败 {failed_count} 个"));
            }
            let notice = format!("{summary}，正在打开《{title}》…");
            self.open_book_entity(book, Some(notice));
        } else {
            let message = first_error.unwrap_or_else(|| "没有可导入的电子书".to_owned());
            self.notice = Some(message.clone());
            self.hud.report_error(message);
        }
    }

    /// Opens the native Windows file browser for multi-file local ebook import.
    fn pick_local_file(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_title("选择电子书（可多选）")
            .add_filter("电子书", &["epub", "txt", "pdf"])
            .pick_files()
        else {
            return;
        };
        self.import_local_paths(&paths);
    }

    /// Opens the native Windows folder browser for recursive ebook import.
    fn pick_local_folder(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("选择电子书文件夹")
            .pick_folder()
        else {
            return;
        };
        let files = importer::collect_ebook_files_in_folder(&folder);
        if files.is_empty() {
            let message = format!("文件夹中没有支持的电子书：{}", folder.display());
            self.notice = Some(message.clone());
            self.hud.report_error(message);
            return;
        }
        self.import_local_paths(&files);
    }

    fn open_book_by_id(&mut self, book_id: i64) {
        let book = match self.database.as_ref() {
            Some(database) => database.load_book(book_id).ok().flatten(),
            None => {
                self.notice = Some("书库正在加载，请稍候…".to_owned());
                return;
            }
        };
        let Some(book) = book else {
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
        // Release the stage-one softbuffer surface only on the event-loop
        // iteration after the first GPU frame has been presented.
        if self.pending_soft_release {
            self.pending_soft_release = false;
            self.soft = None;
        }
        self.tick_debounce();
        self.observe_position();
        if self.hud.take_exit_requested() {
            self.close_current_book();
        }
        if self.database.is_some() && !self.opening_book {
            if let Some(book_id) = self.open_request.take() {
                self.open_book_by_id(book_id);
            }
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
        if self.hud.is_active() {
            // Load bundled reader fonts lazily, before the egui pass starts.
            self.hud.ensure_reader_fonts(&context);
        }
        let recent = self.recent.clone();
        let notice = self.notice.clone();
        let recent_loading = self.recent_loading;
        let database_error = self.database_error.clone();
        let mut recent_action: Option<RecentAction> = None;
        let full_output = context.run(raw_input, |ui_ctx| {
            if self.hud.is_active() {
                if let Some(database) = self.database.as_mut() {
                    self.hud.draw(ui_ctx, database, &self.device_id);
                } else {
                    recent_action = draw_recent_card_ui(
                        ui_ctx,
                        &recent,
                        notice.as_deref(),
                        recent_loading,
                        database_error.as_deref(),
                    );
                }
            } else {
                recent_action = draw_recent_card_ui(
                    ui_ctx,
                    &recent,
                    notice.as_deref(),
                    recent_loading,
                    database_error.as_deref(),
                );
            }
        });
        let mut pick_file_requested = false;
        let mut pick_folder_requested = false;
        match recent_action {
            Some(RecentAction::OpenBook(book_id)) => self.open_request = Some(book_id),
            Some(RecentAction::PickFile) => pick_file_requested = true,
            Some(RecentAction::PickFolder) => pick_folder_requested = true,
            None => {}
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
        if self.soft.is_some() {
            // GPU frame is on screen; release softbuffer on the next loop.
            self.pending_soft_release = true;
            window.request_redraw();
        }
        if (!self.prewarm || self.prewarm_activated) && !self.prewarm_visible_logged {
            self.prewarm_visible_logged = true;
            vplib_common::profiler::mark(vplib_common::StartupPhase::T2);
            vplib_common::profiler::print_report();
        }

        if pick_file_requested {
            self.pick_local_file();
            window.request_redraw();
        }
        if pick_folder_requested {
            self.pick_local_folder();
            window.request_redraw();
        }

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
                if let Some(database) = self.database.as_mut() {
                    match self.hud.toggle_bookmark(database, &self.device_id, now_ms) {
                        Ok(_) => self.bookmark_dirty_since = Some(Instant::now()),
                        Err(error) => {
                            eprintln!("[ConiReader] bookmark toggle failed: {error}");
                        }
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

impl ApplicationHandler<UserEvent> for ConiReaderApp {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::PrewarmCommand(message) => match message {
                vplib_common::ipc::IpcControlMessage::PingPrewarm => {}
                vplib_common::ipc::IpcControlMessage::ActivateBook { book_uri, .. } => {
                    if self.prewarm && !self.prewarm_activated {
                        self.prewarm_activated = true;
                        self.prewarm_activated_flag.store(true, Ordering::Release);
                        vplib_common::profiler::mark(
                            vplib_common::StartupPhase::IpcActivate,
                        );
                        if let Ok(uri) = BookOpenUri::parse(&book_uri) {
                            self.pending_launch = Some(LaunchRequest::Uri(uri));
                            if self.database.is_some() {
                                self.process_pending_launch();
                            }
                        }
                        if let Some(window) = self.window.as_ref() {
                            window.set_visible(true);
                            window.request_redraw();
                        }
                    }
                }
                vplib_common::ipc::IpcControlMessage::ShutdownPrewarm => {
                    self.save_progress_now();
                    self.flush_bookmarks_now();
                    event_loop.exit();
                }
            },
            UserEvent::RecentBatch(batch) => {
                self.recent.extend(batch);
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            UserEvent::DatabaseReady(result) => {
                self.recent_loading = false;
                match result {
                    Ok(database) => {
                        self.database = Some(database);
                        self.database_error = None;
                        // Apply any launch target now that the DB is available.
                        self.process_pending_launch();
                    }
                    Err(error) => {
                        self.database_error = Some(format!("书库加载失败：{error}"));
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            UserEvent::BookReady(book_id, result) => {
                self.opening_book = false;
                match self.hud.finish_open_book(result) {
                    Ok(()) => {
                        eprintln!(
                            "[ConiReader] book {book_id} ready at {} ms",
                            self.started.elapsed().as_millis()
                        );
                        self.last_anchor = self
                            .hud
                            .session_summary()
                            .map(|summary| {
                                (summary.book_id, summary.chapter_index, summary.char_offset)
                            });
                        self.progress_dirty_since = None;
                        self.notice = None;
                    }
                    Err(error) => {
                        let message = format!("打开书籍失败：{error}");
                        eprintln!("[ConiReader] open failed: {message}");
                        self.notice = Some(message);
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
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
                vplib_common::profiler::mark(vplib_common::StartupPhase::T1);
                let size = window.inner_size();
                let scale = window.scale_factor().max(f64::EPSILON) as f32;
                self.hud.resize(
                    (size.width as f32 / scale).max(1.0),
                    (size.height as f32 / scale).max(1.0),
                );
                if self.state.fullscreen {
                    window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
                }
                // Stage one: CPU-first frame through softbuffer within ~30 ms
                // of window creation, before any wgpu initialization blocks.
                if let Ok(mut soft) = soft_present::SoftPresenter::new(window.clone()) {
                    let mut cpu = vplib_reader::CpuSoftwareRenderer::new(
                        soft.width(),
                        soft.height(),
                        vplib_reader::CpuPixelFormat::Bgra8888,
                    );
                    let theme = vplib_reader::ReaderTheme::parchment();
                    let _ = cpu.render_plain_text("正在打开书页…", &theme, 20.0);
                    if soft
                        .present_rgba_bytes(cpu.pixels(), soft.width(), soft.height())
                        .is_ok()
                    {
                        eprintln!(
                            "[ConiReader] CPU softbuffer first frame presented at {} ms",
                            self.started.elapsed().as_millis()
                        );
                        if !self.prewarm {
                            window.set_visible(true);
                            vplib_common::profiler::mark(vplib_common::StartupPhase::T2);
                        }
                        self.soft = Some(soft);
                    }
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
                        // Activate the 3D page-curl shader pipeline for the
                        // reader's turn animation.
                        match vplib_reader::ReaderGpuPipelines::compile(
                            gpu.device(),
                            gpu.queue(),
                            gpu.surface_format(),
                        ) {
                            Ok(pipelines) => {
                                eprintln!(
                                    "[ConiReader] page_curl.wgsl pipeline active (turn mode: {})",
                                    self.page_curl.mode.label()
                                );
                                self.reader_pipelines = Some(pipelines);
                            }
                            Err(error) => {
                                eprintln!(
                                    "[ConiReader] page_curl pipeline unavailable: {error}"
                                );
                            }
                        }
                        self.gpu = Some(gpu);
                        self.winit_state = Some(winit_state);
                        self.renderer = Some(renderer);
                        self.window = Some(window.clone());
                        vplib_common::profiler::mark(vplib_common::StartupPhase::T3);
                        // Show the loading/recent UI immediately; the
                        // database and recent list stream in asynchronously
                        // via `user_event` and trigger repaints.
                        self.render_frame(event_loop, &window);
                        if self.prewarm && !self.prewarm_activated {
                            eprintln!(
                                "[ConiReader] prewarm ready hidden at {} ms",
                                self.started.elapsed().as_millis()
                            );
                        } else {
                            window.set_visible(true);
                            eprintln!(
                                "[ConiReader] window shown at {} ms",
                                self.started.elapsed().as_millis()
                            );
                        }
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
                if let Some(soft) = self.soft.as_mut() {
                    soft.resize(size.width.max(1), size.height.max(1));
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

/// User action emitted by the recent-reading card.
enum RecentAction {
    OpenBook(i64),
    PickFile,
    PickFolder,
}

/// Draws the minimal recent-reading card and returns the clicked action.
fn draw_recent_card_ui(
    ctx: &Context,
    recent: &[BookEntity],
    notice: Option<&str>,
    loading: bool,
    database_error: Option<&str>,
) -> Option<RecentAction> {
    let mut action: Option<RecentAction> = None;
    egui::Window::new("最近阅读")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(Frame::window(&ctx.style()).inner_margin(18.0))
        .show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.heading("最近阅读（最多 20 本）");
            ui.add_space(8.0);
            if let Some(error) = database_error {
                ui.label(RichText::new(error).color(Color32::from_rgb(180, 40, 40)));
            } else if recent.is_empty() {
                if loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在加载最近阅读…");
                    });
                } else {
                    ui.label("暂无最近阅读记录");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("打开本地电子书…（可多选）").size(14.0),
                                )
                                .min_size(egui::vec2(196.0, 32.0)),
                            )
                            .clicked()
                        {
                            action = Some(RecentAction::PickFile);
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("导入文件夹…").size(14.0))
                                    .min_size(egui::vec2(180.0, 32.0)),
                            )
                            .clicked()
                        {
                            action = Some(RecentAction::PickFolder);
                        }
                    });
                }
            } else {
                egui::ScrollArea::vertical()
                    .max_height(480.0)
                    .show(ui, |ui| {
                        for book in recent {
                            let percent =
                                (book.progress.clamp(0.0, 1.0) * 100.0).round() as i32;
                            let label = format!("{}  ·  {}%", book.title, percent);
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(label).size(15.0))
                                        .min_size(egui::vec2(400.0, 30.0)),
                                )
                                .clicked()
                            {
                                action = Some(RecentAction::OpenBook(book.book_id));
                            }
                        }
                        if loading {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("正在加载…");
                            });
                        }
                    });
                if !loading {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("打开本地电子书…（可多选）").size(14.0),
                                )
                                .min_size(egui::vec2(196.0, 32.0)),
                            )
                            .clicked()
                        {
                            action = Some(RecentAction::PickFile);
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("导入文件夹…").size(14.0))
                                    .min_size(egui::vec2(180.0, 32.0)),
                            )
                            .clicked()
                        {
                            action = Some(RecentAction::PickFolder);
                        }
                    });
                }
            }
            if let Some(notice) = notice {
                ui.add_space(8.0);
                ui.label(RichText::new(notice).color(Color32::from_rgb(180, 40, 40)));
            }
        });
    action
}

fn main() {
    let started = Instant::now();
    vplib_common::profiler::init_from_env_and_args();
    vplib_common::profiler::mark_t0(started);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let prewarm_parent = parse_prewarm_args(&args);
    let launch = match parse_launch_args(&args) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("[ConiReader] invalid arguments: {error}");
            LaunchRequest::Recent
        }
    };
    if let Err(error) = run(launch, started, prewarm_parent) {
        eprintln!("[ConiReader] fatal error: {error}");
        std::process::exit(1);
    }
}

fn run(
    launch: LaunchRequest,
    started: Instant,
    prewarm_parent: Option<Option<u32>>,
) -> Result<(), Box<dyn Error>> {
    let store = WindowStateStore::new(default_state_path());
    let state = store.load();
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = ConiReaderApp::new(state, store, launch, started, proxy, prewarm_parent)?;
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
    fn prewarm_watchdog_constants_match_spec() {
        assert_eq!(PREWARM_IDLE_TIMEOUT, Duration::from_secs(60));
        assert_eq!(PREWARM_PARENT_HEARTBEAT, Duration::from_secs(5));
        #[cfg(target_os = "windows")]
        {
            assert!(process_alive(std::process::id()));
            assert!(!process_alive(u32::MAX - 7));
        }
    }

    #[test]
    fn parses_prewarm_and_parent_pid_flags() {
        let args = vec![
            "--prewarm".to_owned(),
            "--parent-pid".to_owned(),
            "4321".to_owned(),
        ];
        assert_eq!(parse_prewarm_args(&args), Some(Some(4321)));
        assert_eq!(parse_launch_args(&args).unwrap(), LaunchRequest::Recent);
        assert_eq!(parse_prewarm_args(&[]), None);
        assert_eq!(
            parse_prewarm_args(&["--prewarm".to_owned(), "--parent-pid=77".to_owned()]),
            Some(Some(77))
        );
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
