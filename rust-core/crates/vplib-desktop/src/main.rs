#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! ConiLibrary Windows desktop host.
//!
//! T35: 1360 x 910 (3:2) default logical window, 960 x 640 minimum, F11/Esc
//! borderless fullscreen state machine and crash-safe atomic window state.
//! T36: shared wgpu context (DX12 -> VULKAN -> GL), warm-wood clear surface
//! and egui top control bar mounted as a transparent overlay.

mod gpu_host;
mod ui_overlay;
mod window_state;

use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Modifiers, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

use gpu_host::GpuHost;
use ui_overlay::{shortcut_action, OverlayAction, OverlayState, UiOverlay};
use window_state::{
    centered_window_position, default_state_path, logical_to_physical, WindowState,
    WindowStateStore, APP_DATA_DIR, DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH,
};

struct DesktopApp {
    window: Option<Arc<Window>>,
    state: WindowState,
    store: WindowStateStore,
    gpu: Option<GpuHost>,
    ui: Option<UiOverlay>,
    overlay_state: OverlayState,
    modifiers: Modifiers,
}

impl DesktopApp {
    fn new(state: WindowState, store: WindowStateStore) -> Self {
        Self {
            window: None,
            state: state.sanitized(),
            store,
            gpu: None,
            ui: None,
            overlay_state: OverlayState::default(),
            modifiers: Modifiers::default(),
        }
    }

    fn build_window_attributes(&self, event_loop: &ActiveEventLoop) -> WindowAttributes {
        let mut attributes = Window::default_attributes()
            .with_title("ConiLibrary · 虚拟3D个人图书馆")
            .with_inner_size(self.state.logical_size())
            .with_min_inner_size(WindowState::minimum_logical_size());

        if let (Some(x), Some(y)) = (self.state.x, self.state.y) {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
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
        if let Some(window) = self.window.as_ref() {
            self.apply_fullscreen(window);
            window.request_redraw();
        }
        self.capture_and_save();
    }

    fn exit_fullscreen(&mut self) {
        if self.state.fullscreen {
            self.state.fullscreen = false;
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
                self.overlay_state.search_open = true;
                self.overlay_state.status_message = None;
                window.request_redraw();
            }
            OverlayAction::Back => {
                if self.overlay_state.search_open {
                    self.overlay_state.search_open = false;
                } else if self.state.fullscreen {
                    self.exit_fullscreen();
                }
                window.request_redraw();
            }
            OverlayAction::RequestImport => {
                self.overlay_state.status_message =
                    Some("导入功能将在文件选择模块接入后开放".to_owned());
                window.request_redraw();
            }
        }
    }

    fn sync_surface_size(&mut self, window: &Window) {
        let size = window.inner_size();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(size.width, size.height);
        }
        window.request_redraw();
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop, window: &Arc<Window>) {
        self.overlay_state.fullscreen = self.state.fullscreen;
        let render_result = match (self.gpu.as_mut(), self.ui.as_mut()) {
            (Some(gpu), Some(ui)) => ui.render(gpu, window, &self.overlay_state),
            _ => return,
        };

        match render_result {
            Ok(outcome) => {
                for action in outcome.actions {
                    self.apply_action(action);
                }
                match outcome.repaint_after {
                    Some(delay) if delay.is_zero() => window.request_redraw(),
                    Some(delay) if delay < Duration::from_secs(3600) => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + delay));
                    }
                    _ => event_loop.set_control_flow(ControlFlow::Wait),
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
}

impl ApplicationHandler for DesktopApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = self.build_window_attributes(event_loop);
        match event_loop.create_window(attributes) {
            Ok(window) => {
                let window = Arc::new(window);
                self.apply_fullscreen(&window);
                match GpuHost::new(window.clone()) {
                    Ok(gpu) => {
                        eprintln!(
                            "[ConiLibrary] wgpu ready: backend={:?} adapter={}",
                            gpu.backend(),
                            gpu.adapter_name()
                        );
                        let ui = UiOverlay::new(gpu.device(), &window, gpu.surface_format());
                        self.gpu = Some(gpu);
                        self.ui = Some(ui);
                        self.overlay_state.fullscreen = self.state.fullscreen;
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
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                let ctrl = self.modifiers.state().control_key();
                if let Some(action) = shortcut_action(&event.logical_key, ctrl) {
                    self.apply_action(action);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.sync_surface_size(&window);
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop, &window);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.capture_and_save();
    }
}

fn main() {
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

    let event_loop = EventLoop::new()?;
    let mut app = DesktopApp::new(state, store);
    event_loop.run_app(&mut app)?;
    Ok(())
}
