//! Window geometry, fullscreen state and atomic persistence.
//!
//! Default logical window size is `1360 x 910` (3:2 dual-page aspect ratio
//! matching the unfolded Surface Duo) and the minimum is `960 x 640`.
//! State is persisted to `%APPDATA%\ConiLibrary\window_state.json` through the
//! shared crash-safe `vplib-sync` atomic writer (`.tmp` -> verify/fsync ->
//! `.bak` -> rename), never by overwriting the file in place.

use std::env;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};

pub const DEFAULT_WIDTH: f64 = 1360.0;
pub const DEFAULT_HEIGHT: f64 = 910.0;
pub const MIN_WIDTH: f64 = 960.0;
pub const MIN_HEIGHT: f64 = 640.0;
pub const WINDOW_STATE_FILE: &str = "window_state.json";
pub const APP_DATA_DIR: &str = "ConiLibrary";

fn default_width() -> f64 {
    DEFAULT_WIDTH
}

fn default_height() -> f64 {
    DEFAULT_HEIGHT
}

/// Serializable desktop window state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    /// Physical outer X coordinate in virtual-screen pixels.
    #[serde(default)]
    pub x: Option<i32>,
    /// Physical outer Y coordinate in virtual-screen pixels.
    #[serde(default)]
    pub y: Option<i32>,
    /// Logical inner width.
    #[serde(default = "default_width")]
    pub width: f64,
    /// Logical inner height.
    #[serde(default = "default_height")]
    pub height: f64,
    /// Whether the window was in borderless fullscreen mode.
    #[serde(default)]
    pub fullscreen: bool,
    /// Optional installed Windows font family selected for ConiLibrary UI
    /// chrome; `None` keeps the bundled WenJin Mincho default. Older JSON
    /// files without this field load losslessly with `None`.
    #[serde(default)]
    pub ui_font_family: Option<String>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            fullscreen: false,
            ui_font_family: None,
        }
    }
}

impl WindowState {
    /// Returns a sanitized copy: invalid or too-small sizes fall back to the
    /// minimum constraints so a corrupted state file can never create an
    /// unusable tiny or NaN window.
    pub fn sanitized(mut self) -> Self {
        // Windows reports minimized/off-screen windows at roughly (-32000, -32000).
        // Never persist or restore such a sentinel as a real window position.
        if let (Some(x), Some(y)) = (self.x, self.y) {
            if x <= -30000 || y <= -30000 {
                self.x = None;
                self.y = None;
            }
        }
        if !self.width.is_finite() || self.width < MIN_WIDTH {
            self.width = if self.width.is_finite() {
                MIN_WIDTH
            } else {
                DEFAULT_WIDTH
            };
        }
        if !self.height.is_finite() || self.height < MIN_HEIGHT {
            self.height = if self.height.is_finite() {
                MIN_HEIGHT
            } else {
                DEFAULT_HEIGHT
            };
        }
        self.ui_font_family = self
            .ui_font_family
            .map(|family| family.trim().to_owned())
            .filter(|family| !family.is_empty());
        self
    }

    /// Logical default size as winit's `LogicalSize`.
    pub fn logical_size(&self) -> LogicalSize<f64> {
        LogicalSize::new(self.width, self.height)
    }

    pub fn minimum_logical_size() -> LogicalSize<f64> {
        LogicalSize::new(MIN_WIDTH, MIN_HEIGHT)
    }

    /// Toggles between windowed and borderless fullscreen.
    pub fn toggle_fullscreen(&mut self) -> bool {
        self.fullscreen = !self.fullscreen;
        self.fullscreen
    }

    /// Updates the remembered windowed geometry when not fullscreen.
    pub fn capture_windowed_geometry(
        &mut self,
        position: Option<PhysicalPosition<i32>>,
        inner_size: Option<PhysicalSize<u32>>,
        scale_factor: f64,
    ) {
        if self.fullscreen {
            return;
        }
        if let Some(position) = position {
            // Skip minimized sentinel coordinates; keep the last real position.
            if position.x > -30000 && position.y > -30000 {
                self.x = Some(position.x);
                self.y = Some(position.y);
            }
        }
        if let Some(size) = inner_size {
            if size.width > 0 && size.height > 0 {
                let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
                    scale_factor
                } else {
                    1.0
                };
                self.width = size.width as f64 / scale;
                self.height = size.height as f64 / scale;
            }
        }
        let sane = std::mem::take(self).sanitized();
        *self = sane;
    }
}

/// Computes a centered physical position within the given monitor bounds.
pub fn centered_window_position(
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    window_size: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let monitor_w = i64::from(monitor_size.width);
    let monitor_h = i64::from(monitor_size.height);
    let window_w = i64::from(window_size.width);
    let window_h = i64::from(window_size.height);
    let x = i64::from(monitor_position.x) + (monitor_w - window_w).max(0) / 2;
    let y = i64::from(monitor_position.y) + (monitor_h - window_h).max(0) / 2;
    PhysicalPosition::new(x as i32, y as i32)
}

/// Converts the logical window size to physical pixels at the given scale.
pub fn logical_to_physical(size: LogicalSize<f64>, scale_factor: f64) -> PhysicalSize<u32> {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    PhysicalSize::new(
        (size.width * scale).round().max(1.0) as u32,
        (size.height * scale).round().max(1.0) as u32,
    )
}

/// Default `%APPDATA%\ConiLibrary\window_state.json` path with XDG/home
/// fallbacks for non-Windows development hosts.
pub fn default_state_path() -> PathBuf {
    if let Some(appdata) = env::var_os("APPDATA") {
        return PathBuf::from(appdata)
            .join(APP_DATA_DIR)
            .join(WINDOW_STATE_FILE);
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg)
            .join(APP_DATA_DIR)
            .join(WINDOW_STATE_FILE);
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        return PathBuf::from(home)
            .join(".config")
            .join(APP_DATA_DIR)
            .join(WINDOW_STATE_FILE);
    }
    env::temp_dir()
        .join(APP_DATA_DIR)
        .join(WINDOW_STATE_FILE)
}

/// Errors produced when persisting window state.
#[derive(Debug, thiserror::Error)]
pub enum WindowStateError {
    #[error("failed to serialize window state: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("failed to atomically write window state: {0}")]
    Atomic(#[from] vplib_sync::atomic_fs::AtomicFsError),
}

/// Atomic JSON store for [`WindowState`].
#[derive(Debug, Clone)]
pub struct WindowStateStore {
    path: PathBuf,
}

impl WindowStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Loads the saved state. Missing, unreadable or corrupted files fall back
    /// to the safe default without deleting or rewriting the old file.
    pub fn load(&self) -> WindowState {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<WindowState>(&text).ok())
            .map(WindowState::sanitized)
            .unwrap_or_default()
    }

    /// Persists the state atomically (`.tmp` -> verify/fsync -> `.bak` ->
    /// rename) so a crash during save can never corrupt the previous state.
    pub fn save(&self, state: &WindowState) -> Result<(), WindowStateError> {
        let bytes = serde_json::to_vec_pretty(state)?;
        vplib_sync::atomic_fs::atomic_write(&self.path, &bytes)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_window_is_exactly_1360x910_with_matching_bounds() {
        let state = WindowState::default();
        assert_eq!(state.width, 1360.0);
        assert_eq!(state.height, 910.0);
        assert!(!state.fullscreen);
        assert_eq!(state.x, None);
        assert_eq!(state.y, None);
        assert!((state.width / state.height - 1360.0 / 910.0).abs() < 1e-12);
        assert_eq!(WindowState::minimum_logical_size().width, 960.0);
        assert_eq!(WindowState::minimum_logical_size().height, 640.0);
    }

    #[test]
    fn sanitize_clamps_invalid_and_small_sizes() {
        let tiny = WindowState {
            width: 100.0,
            height: 50.0,
            ..WindowState::default()
        }
        .sanitized();
        assert_eq!(tiny.width, MIN_WIDTH);
        assert_eq!(tiny.height, MIN_HEIGHT);

        let invalid = WindowState {
            width: f64::NAN,
            height: f64::INFINITY,
            ..WindowState::default()
        }
        .sanitized();
        assert_eq!(invalid.width, DEFAULT_WIDTH);
        assert_eq!(invalid.height, DEFAULT_HEIGHT);
    }

    #[test]
    fn centered_position_places_window_in_middle_of_monitor() {
        let pos = centered_window_position(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1080),
            PhysicalSize::new(1360, 910),
        );
        assert_eq!(pos, PhysicalPosition::new(280, 85));

        let offset = centered_window_position(
            PhysicalPosition::new(-1920, 100),
            PhysicalSize::new(2560, 1440),
            PhysicalSize::new(2040, 1365),
        );
        assert_eq!(offset, PhysicalPosition::new(-1660, 137));
    }

    #[test]
    fn logical_to_physical_scales_with_dpi() {
        assert_eq!(
            logical_to_physical(LogicalSize::new(1360.0, 910.0), 1.0),
            PhysicalSize::new(1360, 910)
        );
        assert_eq!(
            logical_to_physical(LogicalSize::new(1360.0, 910.0), 1.5),
            PhysicalSize::new(2040, 1365)
        );
    }

    #[test]
    fn fullscreen_toggle_roundtrips_without_losing_windowed_geometry() {
        let mut state = WindowState::default();
        assert!(state.toggle_fullscreen());
        assert!(state.fullscreen);
        state.capture_windowed_geometry(
            Some(PhysicalPosition::new(10, 20)),
            Some(PhysicalSize::new(3000, 2000)),
            1.5,
        );
        assert_eq!(state.width, DEFAULT_WIDTH);
        assert_eq!(state.height, DEFAULT_HEIGHT);
        assert!(!state.toggle_fullscreen());
        assert!(!state.fullscreen);
        state.capture_windowed_geometry(
            Some(PhysicalPosition::new(100, 80)),
            Some(PhysicalSize::new(2400, 1500)),
            1.5,
        );
        assert_eq!(state.x, Some(100));
        assert_eq!(state.y, Some(80));
        assert_eq!(state.width, 1600.0);
        assert_eq!(state.height, 1000.0);
    }

    #[test]
    fn sanitize_rejects_minimized_offscreen_position_and_keeps_real_one() {
        let minimized = WindowState {
            x: Some(-32000),
            y: Some(-32000),
            width: 1360.0,
            height: 910.0,
            fullscreen: false,
            ui_font_family: None,
        }
        .sanitized();
        assert_eq!(minimized.x, None);
        assert_eq!(minimized.y, None);

        let mut state = WindowState {
            x: Some(120),
            y: Some(80),
            width: 1360.0,
            height: 910.0,
            fullscreen: false,
            ui_font_family: None,
        };
        state.capture_windowed_geometry(
            Some(PhysicalPosition::new(-32000, -32000)),
            Some(PhysicalSize::new(1360, 910)),
            1.0,
        );
        assert_eq!(state.x, Some(120));
        assert_eq!(state.y, Some(80));
    }

    #[test]
    fn atomic_store_roundtrip_keeps_backup_and_ignores_corrupt_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ConiLibrary").join(WINDOW_STATE_FILE);
        let store = WindowStateStore::new(&path);
        assert_eq!(store.load(), WindowState::default());

        let first = WindowState {
            x: Some(120),
            y: Some(80),
            width: 1600.0,
            height: 1000.0,
            fullscreen: true,
            ui_font_family: Some("Microsoft YaHei".to_owned()),
        };
        store.save(&first).unwrap();
        assert_eq!(store.load(), first);
        assert!(!path.with_extension("json.tmp").exists());

        let second = WindowState {
            x: Some(240),
            y: Some(160),
            width: 1360.0,
            height: 910.0,
            fullscreen: false,
            ui_font_family: None,
        };
        store.save(&second).unwrap();
        assert_eq!(store.load(), second);
        let backup = std::fs::read_to_string(
            dir.path()
                .join("ConiLibrary")
                .join("window_state.json.bak"),
        )
        .unwrap();
        let backup_state: WindowState = serde_json::from_str(&backup).unwrap();
        assert_eq!(backup_state, first);

        std::fs::write(&path, b"{ not valid json").unwrap();
        assert_eq!(store.load(), WindowState::default());

        // Legacy files without `ui_font_family` still load losslessly.
        let legacy = r#"{"width":1360.0,"height":910.0,"fullscreen":false}"#;
        std::fs::write(&path, legacy).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.ui_font_family, None);
        assert_eq!(loaded.width, 1360.0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);
    }

    #[test]
    fn default_state_path_uses_expected_directory_and_filename() {
        let path = default_state_path();
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some(WINDOW_STATE_FILE));
        assert!(path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some(APP_DATA_DIR));
    }
}
