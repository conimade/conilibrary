#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! ConiLibrary Windows desktop host (T35 shell).
//!
//! Pure Rust host window sized to the 1360 x 910 (3:2) default logical viewport
//! with a 960 x 640 minimum, F11 / Esc borderless fullscreen state machine and
//! crash-safe atomic window-state persistence.

mod window_state;

use std::error::Error;

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

use window_state::{
    centered_window_position, default_state_path, logical_to_physical, WindowState,
    WindowStateStore, APP_DATA_DIR, DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH,
};

struct DesktopApp {
    window: Option<Window>,
    state: WindowState,
    store: WindowStateStore,
}

impl DesktopApp {
    fn new(state: WindowState, store: WindowStateStore) -> Self {
        Self {
            window: None,
            state: state.sanitized(),
            store,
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
        self.state.capture_windowed_geometry(
            position,
            Some(inner_size),
            scale_factor,
        );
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
        }
        self.capture_and_save();
    }

    fn exit_fullscreen(&mut self) {
        if self.state.fullscreen {
            self.state.fullscreen = false;
            if let Some(window) = self.window.as_ref() {
                self.apply_fullscreen(window);
            }
            self.capture_and_save();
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
                self.apply_fullscreen(&window);
                window.request_redraw();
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
        match event {
            WindowEvent::CloseRequested => {
                self.capture_and_save();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                match event.logical_key {
                    Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                    Key::Named(NamedKey::Escape) => self.exit_fullscreen(),
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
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
    // Validate the declared window contract before creating the event loop.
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
