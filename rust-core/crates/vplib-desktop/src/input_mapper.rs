//! Desktop keyboard/mouse/trackpad input mapping (T37).
//!
//! Translates winit pointer, wheel and keyboard events into the `vplib-scene`
//! state machine (`L1Camera` overview pan/zoom, `L2ShelfDeck` shelf switching,
//! spine hover/pick and `SceneTransition` L1/L2/L3 transitions) and the shared
//! `egui` overlay state. Esc implements the graded back chain from the desktop
//! spec:
//! `close floating popup -> leave L3 reading -> leave L2 shelf -> exit fullscreen`.

use std::collections::HashSet;

use glam::{Vec2, Vec3};
use vplib_scene::{
    CameraPose, HitTarget, HorizontalDirection, L1Camera, L2ShelfDeck, LibraryTopology, Ray,
    SceneState, SceneTransition, TransitionDirection, LANDMARK_SERVICE_DESK,
};
use winit::event::{ElementState, MouseButton, MouseScrollDelta};
use winit::keyboard::{Key, NamedKey};

use crate::ui_overlay::OverlayState;

/// Wheel zoom factor per line in the L1 overview (positive scroll zooms in).
pub const WHEEL_ZOOM_PER_LINE: f32 = 1.12;
/// Exponential zoom factor per scroll pixel for precision touchpads.
pub const PIXEL_WHEEL_ZOOM_SENSITIVITY: f32 = 0.0025;
/// Maximum horizontal/vertical scroll value accepted from a single event.
pub const MAX_SCROLL_STEP: f32 = 10.0;
/// Keyboard pan speed in physical pixels per second in the L1 overview.
pub const KEY_PAN_SPEED_PX_PER_SEC: f32 = 640.0;
/// Horizontal wheel line threshold to switch L2 shelves.
pub const L2_SCROLL_LINE_THRESHOLD: f32 = 0.5;
/// Horizontal trackpad pixel threshold to switch L2 shelves.
pub const L2_SCROLL_PIXEL_THRESHOLD: f32 = 24.0;
/// Total travel under which an L1 left press counts as a click (not a drag).
pub const L1_CLICK_DRAG_THRESHOLD_PX: f32 = 4.0;
/// Default frame duration used when flushing pending drag on release.
const DEFAULT_FRAME_DT: f32 = 1.0 / 60.0;

/// Semantic desktop keys after winit keyboard mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MappedKey {
    F11,
    Escape,
    KeyA,
    KeyD,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Space,
    PageUp,
    PageDown,
    CtrlF,
    CtrlB,
}

/// Maps a winit logical key and Ctrl state to a desktop shortcut key.
pub fn map_winit_key(logical_key: &Key, ctrl_pressed: bool) -> Option<MappedKey> {
    match logical_key {
        Key::Named(NamedKey::F11) => Some(MappedKey::F11),
        Key::Named(NamedKey::Escape) => Some(MappedKey::Escape),
        Key::Named(NamedKey::ArrowUp) => Some(MappedKey::ArrowUp),
        Key::Named(NamedKey::ArrowDown) => Some(MappedKey::ArrowDown),
        Key::Named(NamedKey::ArrowLeft) => Some(MappedKey::ArrowLeft),
        Key::Named(NamedKey::ArrowRight) => Some(MappedKey::ArrowRight),
        Key::Named(NamedKey::Space) => Some(MappedKey::Space),
        Key::Named(NamedKey::PageUp) => Some(MappedKey::PageUp),
        Key::Named(NamedKey::PageDown) => Some(MappedKey::PageDown),
        Key::Character(text) => {
            if ctrl_pressed && text.eq_ignore_ascii_case("f") {
                Some(MappedKey::CtrlF)
            } else if ctrl_pressed && text.eq_ignore_ascii_case("b") {
                Some(MappedKey::CtrlB)
            } else if !ctrl_pressed && text.eq_ignore_ascii_case("a") {
                Some(MappedKey::KeyA)
            } else if !ctrl_pressed && text.eq_ignore_ascii_case("d") {
                Some(MappedKey::KeyD)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Host-visible outcome of one mapped input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEffect {
    None,
    ToggleFullscreen,
    ExitFullscreen,
    OpenSearch,
    ClosePopup,
    FlyToShelf(u64),
    SwitchShelf(u64),
    PullBook(u64),
    CloseBook,
    ReshelveBook,
    ReturnToOverview,
}

#[derive(Debug, Clone, Copy)]
struct L1Drag {
    last: Vec2,
    travelled: f32,
}

/// Stateful desktop input mapper shared by the winit event loop.
#[derive(Debug, Clone)]
pub struct InputMapper {
    viewport_width: f32,
    viewport_height: f32,
    cursor: Option<Vec2>,
    l1_drag: Option<L1Drag>,
    pending_l1_pan: Vec2,
    held_keys: HashSet<MappedKey>,
    hovered_book_id: Option<u64>,
}

impl InputMapper {
    pub fn new(viewport_width: f32, viewport_height: f32) -> Self {
        Self {
            viewport_width: sanitize_dimension(viewport_width),
            viewport_height: sanitize_dimension(viewport_height),
            cursor: None,
            l1_drag: None,
            pending_l1_pan: Vec2::ZERO,
            held_keys: HashSet::new(),
            hovered_book_id: None,
        }
    }

    /// Updates the physical viewport size; zero/NaN sizes (minimised windows)
    /// are ignored so raycasts and camera anchors never divide by zero.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.viewport_width = width as f32;
            self.viewport_height = height as f32;
        }
    }

    #[cfg(test)]
    pub fn viewport(&self) -> (f32, f32) {
        (self.viewport_width, self.viewport_height)
    }

    pub fn hovered_book_id(&self) -> Option<u64> {
        self.hovered_book_id
    }

    #[cfg(test)]
    pub fn is_dragging_l1(&self) -> bool {
        self.l1_drag.is_some()
    }

    fn aspect(&self) -> f32 {
        self.viewport_width / self.viewport_height
    }

    /// Updates the cursor position, accumulating L1 drag translation and
    /// refreshing the L2 hovered spine highlight.
    pub fn on_cursor_moved(
        &mut self,
        x: f32,
        y: f32,
        scene: &SceneTransition,
        deck: &L2ShelfDeck,
    ) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let position = Vec2::new(x, y);
        self.cursor = Some(position);
        if let Some(drag) = self.l1_drag.as_mut() {
            if scene.state() == SceneState::OverviewL1 {
                let delta = position - drag.last;
                if delta.is_finite() {
                    self.pending_l1_pan += delta;
                    drag.travelled += delta.length();
                    drag.last = position;
                }
            } else {
                drag.last = position;
            }
        }
        self.refresh_hover(scene, deck);
    }

    /// Clears cursor-dependent hover state when the pointer leaves the window.
    pub fn on_cursor_left(&mut self) {
        self.cursor = None;
        self.hovered_book_id = None;
    }

    fn refresh_hover(&mut self, scene: &SceneTransition, deck: &L2ShelfDeck) {
        self.hovered_book_id = if scene.state() == SceneState::ShelfViewL2 {
            self.cursor
                .and_then(|cursor| deck.pick_current_book_id(cursor.x, cursor.y))
        } else {
            None
        };
    }

    fn flush_l1_pan(&mut self, camera: &mut L1Camera, dt_seconds: f32) {
        let delta = std::mem::take(&mut self.pending_l1_pan);
        if delta.length_squared() <= 0.0
            || !delta.is_finite()
            || !dt_seconds.is_finite()
            || dt_seconds <= 0.0
        {
            return;
        }
        camera.pan_screen_delta(delta.x, delta.y, self.viewport_height, dt_seconds);
    }

    /// Per-frame update: applies held arrow-key panning and drag deltas in the
    /// L1 overview, advances camera inertia, mirrors the overview pose into the
    /// scene transition and refreshes L2 hover state.
    pub fn update(
        &mut self,
        dt_seconds: f32,
        scene: &mut SceneTransition,
        camera: &mut L1Camera,
        deck: &L2ShelfDeck,
    ) {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return;
        }
        let dt = dt_seconds.clamp(1.0 / 240.0, 0.1);
        if scene.state() == SceneState::OverviewL1 {
            let step = KEY_PAN_SPEED_PX_PER_SEC * dt;
            let mut pan_dx = 0.0_f32;
            let mut pan_dy = 0.0_f32;
            if self.held_keys.contains(&MappedKey::ArrowLeft) {
                pan_dx += step;
            }
            if self.held_keys.contains(&MappedKey::ArrowRight) {
                pan_dx -= step;
            }
            if self.held_keys.contains(&MappedKey::ArrowUp) {
                pan_dy += step;
            }
            if self.held_keys.contains(&MappedKey::ArrowDown) {
                pan_dy -= step;
            }
            if pan_dx != 0.0 || pan_dy != 0.0 {
                camera.pan_screen_delta(pan_dx, pan_dy, self.viewport_height, dt);
            }
            self.flush_l1_pan(camera, dt);
            camera.update(dt);
            scene.set_overview_pose(CameraPose::from_l1_camera(camera));
        } else {
            self.pending_l1_pan = Vec2::ZERO;
            if self.l1_drag.take().is_some() {
                camera.cancel_drag();
            }
            if camera.is_dragging() {
                camera.cancel_drag();
            }
        }
        self.refresh_hover(scene, deck);
    }

    /// Converts a screen pixel in the L1 overview into a world-space ray.
    pub fn screen_ray_l1(
        camera: &L1Camera,
        x_px: f32,
        y_px: f32,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Option<Ray> {
        if !x_px.is_finite()
            || !y_px.is_finite()
            || !viewport_width.is_finite()
            || !viewport_height.is_finite()
            || viewport_width <= 0.0
            || viewport_height <= 0.0
        {
            return None;
        }
        let aspect = viewport_width / viewport_height;
        let ndc_x = (x_px / viewport_width) * 2.0 - 1.0;
        let ndc_y = 1.0 - (y_px / viewport_height) * 2.0;
        let inverse = camera.view_projection(aspect).inverse();
        let near = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        let direction = far - near;
        if !near.is_finite()
            || !direction.is_finite()
            || direction.length_squared() <= 1.0e-8
        {
            return None;
        }
        Some(Ray::new(near, direction.normalize()))
    }

    /// Handles a mouse button event.
    #[allow(clippy::too_many_arguments)]
    pub fn on_mouse_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        topology: &LibraryTopology,
        scene: &mut SceneTransition,
        camera: &mut L1Camera,
        deck: &mut L2ShelfDeck,
        overlay: &mut OverlayState,
    ) -> InputEffect {
        if button == MouseButton::Back {
            return if state == ElementState::Pressed {
                self.handle_back(scene, overlay)
            } else {
                InputEffect::None
            };
        }
        if button != MouseButton::Left {
            return InputEffect::None;
        }
        match state {
            ElementState::Pressed => match scene.state() {
                SceneState::OverviewL1 => {
                    let Some(cursor) = self.cursor else {
                        return InputEffect::None;
                    };
                    self.l1_drag = Some(L1Drag {
                        last: cursor,
                        travelled: 0.0,
                    });
                    self.pending_l1_pan = Vec2::ZERO;
                    camera.stop_inertia();
                    camera.begin_drag();
                    InputEffect::None
                }
                SceneState::ShelfViewL2 => {
                    let Some(cursor) = self.cursor else {
                        return InputEffect::None;
                    };
                    let Some(pick) = deck.select_current_at(cursor.x, cursor.y) else {
                        return InputEffect::None;
                    };
                    if scene.pull_book(pick.book_id).is_err() {
                        deck.clear_pull();
                        return InputEffect::None;
                    }
                    self.hovered_book_id = Some(pick.book_id);
                    InputEffect::PullBook(pick.book_id)
                }
                _ => InputEffect::None,
            },
            ElementState::Released => {
                let Some(drag) = self.l1_drag.take() else {
                    return InputEffect::None;
                };
                if scene.state() != SceneState::OverviewL1 {
                    self.pending_l1_pan = Vec2::ZERO;
                    camera.cancel_drag();
                    return InputEffect::None;
                }
                if drag.travelled <= L1_CLICK_DRAG_THRESHOLD_PX {
                    // A click should not drift the camera by a pixel.
                    self.pending_l1_pan = Vec2::ZERO;
                    camera.cancel_drag();
                    return self.click_l1(topology, scene, camera, overlay);
                }
                self.flush_l1_pan(camera, DEFAULT_FRAME_DT);
                camera.end_drag();
                InputEffect::None
            }
        }
    }

    fn click_l1(
        &mut self,
        topology: &LibraryTopology,
        scene: &mut SceneTransition,
        camera: &L1Camera,
        overlay: &mut OverlayState,
    ) -> InputEffect {
        let Some(cursor) = self.cursor else {
            return InputEffect::None;
        };
        let Some(ray) = Self::screen_ray_l1(
            camera,
            cursor.x,
            cursor.y,
            self.viewport_width,
            self.viewport_height,
        ) else {
            return InputEffect::None;
        };
        let Some(hit) = topology.raycast(&ray) else {
            return InputEffect::None;
        };
        match hit.target {
            HitTarget::Shelf(shelf_id) => {
                if scene
                    .fly_to_shelf(topology, shelf_id, self.aspect())
                    .is_ok()
                {
                    self.hovered_book_id = None;
                    InputEffect::FlyToShelf(shelf_id)
                } else {
                    InputEffect::None
                }
            }
            HitTarget::Landmark(LANDMARK_SERVICE_DESK) => {
                overlay.open_search();
                InputEffect::OpenSearch
            }
            HitTarget::Landmark(_) => InputEffect::None,
        }
    }

    /// Handles mouse wheel and precision touchpad scroll deltas. In L1 the
    /// wheel zooms around the pointer; in L2 horizontal scroll switches to the
    /// adjacent same-zone shelf.
    pub fn on_mouse_wheel(
        &mut self,
        delta: MouseScrollDelta,
        topology: &LibraryTopology,
        scene: &mut SceneTransition,
        camera: &mut L1Camera,
        deck: &mut L2ShelfDeck,
    ) -> InputEffect {
        let (delta_x, delta_y, is_lines) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x, y, true),
            MouseScrollDelta::PixelDelta(position) => {
                (position.x as f32, position.y as f32, false)
            }
        };
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return InputEffect::None;
        }
        match scene.state() {
            SceneState::OverviewL1 => {
                let scale = if is_lines {
                    WHEEL_ZOOM_PER_LINE.powf(delta_y.clamp(-MAX_SCROLL_STEP, MAX_SCROLL_STEP))
                } else {
                    (delta_y.clamp(-360.0, 360.0) * PIXEL_WHEEL_ZOOM_SENSITIVITY).exp()
                };
                if !scale.is_finite() || (scale - 1.0).abs() <= 1.0e-6 {
                    return InputEffect::None;
                }
                let cursor = self.cursor.unwrap_or(Vec2::new(
                    self.viewport_width * 0.5,
                    self.viewport_height * 0.5,
                ));
                camera.pinch(
                    scale,
                    cursor.x,
                    cursor.y,
                    self.viewport_width,
                    self.viewport_height,
                );
                scene.set_overview_pose(CameraPose::from_l1_camera(camera));
                InputEffect::None
            }
            SceneState::ShelfViewL2 => {
                let horizontal = if is_lines {
                    delta_x.abs() >= L2_SCROLL_LINE_THRESHOLD && delta_x.abs() >= delta_y.abs()
                } else {
                    delta_x.abs() >= L2_SCROLL_PIXEL_THRESHOLD && delta_x.abs() > delta_y.abs()
                };
                if !horizontal {
                    return InputEffect::None;
                }
                let direction = if delta_x < 0.0 {
                    HorizontalDirection::Next
                } else {
                    HorizontalDirection::Previous
                };
                self.switch_l2_shelf(direction, topology, scene, deck)
            }
            _ => InputEffect::None,
        }
    }

    /// Handles two-finger pinch magnification (when the platform delivers it).
    pub fn on_pinch_gesture(
        &mut self,
        delta: f64,
        scene: &mut SceneTransition,
        camera: &mut L1Camera,
    ) -> InputEffect {
        if scene.state() != SceneState::OverviewL1 || !delta.is_finite() {
            return InputEffect::None;
        }
        let scale = (1.0 + delta as f32).clamp(0.1, 10.0);
        if (scale - 1.0).abs() <= 1.0e-6 {
            return InputEffect::None;
        }
        let cursor = self.cursor.unwrap_or(Vec2::new(
            self.viewport_width * 0.5,
            self.viewport_height * 0.5,
        ));
        camera.pinch(
            scale,
            cursor.x,
            cursor.y,
            self.viewport_width,
            self.viewport_height,
        );
        scene.set_overview_pose(CameraPose::from_l1_camera(camera));
        InputEffect::None
    }

    fn switch_l2_shelf(
        &mut self,
        direction: HorizontalDirection,
        topology: &LibraryTopology,
        scene: &mut SceneTransition,
        deck: &mut L2ShelfDeck,
    ) -> InputEffect {
        if scene.state() != SceneState::ShelfViewL2 {
            return InputEffect::None;
        }
        let Some(switched) = deck.switch_adjacent(direction) else {
            return InputEffect::None;
        };
        if scene
            .fly_to_shelf(topology, switched.to_shelf_id, self.aspect())
            .is_err()
        {
            let _ = deck.set_current_shelf(switched.from_shelf_id);
            return InputEffect::None;
        }
        self.hovered_book_id = None;
        InputEffect::SwitchShelf(switched.to_shelf_id)
    }

    /// Handles a mapped key press (including key repeat events from winit).
    #[allow(clippy::too_many_arguments)]
    pub fn on_key_pressed(
        &mut self,
        key: MappedKey,
        repeat: bool,
        topology: &LibraryTopology,
        scene: &mut SceneTransition,
        deck: &mut L2ShelfDeck,
        overlay: &mut OverlayState,
    ) -> InputEffect {
        match key {
            MappedKey::ArrowLeft
            | MappedKey::ArrowRight
            | MappedKey::ArrowUp
            | MappedKey::ArrowDown => {
                self.held_keys.insert(key);
            }
            _ => {}
        }
        if repeat {
            return InputEffect::None;
        }
        match key {
            MappedKey::F11 => InputEffect::ToggleFullscreen,
            MappedKey::Escape => self.handle_back(scene, overlay),
            MappedKey::CtrlF => {
                overlay.open_search();
                InputEffect::OpenSearch
            }
            MappedKey::KeyA => {
                self.switch_l2_shelf(HorizontalDirection::Previous, topology, scene, deck)
            }
            MappedKey::KeyD => {
                self.switch_l2_shelf(HorizontalDirection::Next, topology, scene, deck)
            }
            MappedKey::ArrowLeft => {
                self.switch_l2_shelf(HorizontalDirection::Previous, topology, scene, deck)
            }
            MappedKey::ArrowRight => {
                self.switch_l2_shelf(HorizontalDirection::Next, topology, scene, deck)
            }
            MappedKey::ArrowUp
            | MappedKey::ArrowDown
            | MappedKey::Space
            | MappedKey::PageUp
            | MappedKey::PageDown
            | MappedKey::CtrlB => InputEffect::None,
        }
    }

    /// Releases a held navigation key.
    pub fn on_key_released(&mut self, key: MappedKey) {
        self.held_keys.remove(&key);
    }

    /// Graded Esc / mouse-side-Back handling:
    /// popup -> L3 reading -> L2 shelf -> fullscreen.
    pub fn handle_back(
        &mut self,
        scene: &mut SceneTransition,
        overlay: &mut OverlayState,
    ) -> InputEffect {
        if overlay.close_top_popup() {
            return InputEffect::ClosePopup;
        }

        match scene.state() {
            SceneState::ReadingL3 => {
                if scene.request_back().is_ok() {
                    return InputEffect::CloseBook;
                }
            }
            SceneState::OpeningBook => {
                if scene.direction() == TransitionDirection::Forward && scene.request_back().is_ok()
                {
                    return InputEffect::CloseBook;
                }
                return InputEffect::None;
            }
            SceneState::BookPulledOut => {
                if scene.direction() == TransitionDirection::Forward && scene.request_back().is_ok()
                {
                    return InputEffect::ReshelveBook;
                }
                return InputEffect::None;
            }
            SceneState::FlyingToShelf => {
                if scene.direction() == TransitionDirection::Forward && scene.request_back().is_ok()
                {
                    return InputEffect::ReturnToOverview;
                }
                return InputEffect::None;
            }
            SceneState::ShelfViewL2 => {
                if scene.request_back().is_ok() {
                    return InputEffect::ReturnToOverview;
                }
            }
            SceneState::OverviewL1 => {}
        }

        if scene.state() == SceneState::OverviewL1 && overlay.fullscreen {
            overlay.fullscreen = false;
            return InputEffect::ExitFullscreen;
        }
        InputEffect::None
    }
}

fn sanitize_dimension(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vplib_scene::{
        ShelfLayoutConfig, SpineBook, BOOK_PULL_DURATION, FLY_TO_SHELF_DURATION,
        OPEN_BOOK_DURATION, RETURN_TO_OVERVIEW_DURATION,
    };

    fn setup() -> (LibraryTopology, InputMapper, SceneTransition, L1Camera, L2ShelfDeck) {
        let topology = LibraryTopology::generate_l1();
        let mut camera = L1Camera::new(topology.bounds);
        let input = InputMapper::new(1360.0, 910.0);
        camera.fit_overview(&topology.bounds, 1360.0 / 910.0);
        let scene = SceneTransition::from_l1_camera(&camera);
        let deck = L2ShelfDeck::new(&topology, ShelfLayoutConfig::default()).unwrap();
        (topology, input, scene, camera, deck)
    }

    fn enter_l2(
        scene: &mut SceneTransition,
        camera: &L1Camera,
        topology: &LibraryTopology,
        shelf_id: u64,
    ) {
        scene
            .fly_to_shelf(topology, shelf_id, 1360.0 / 910.0)
            .unwrap();
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        let _ = camera;
    }

    fn drive_to_reading(scene: &mut SceneTransition, topology: &LibraryTopology) {
        let shelf_id = topology.shelf_for_category(1).unwrap().id;
        scene
            .fly_to_shelf(topology, shelf_id, 1360.0 / 910.0)
            .unwrap();
        scene.update(FLY_TO_SHELF_DURATION);
        scene.pull_book(7701).unwrap();
        scene.update(BOOK_PULL_DURATION);
        scene.open_book().unwrap();
        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::ReadingL3);
    }

    fn shelf_books(count: usize) -> Vec<SpineBook> {
        (0..count)
            .map(|index| SpineBook::new(5000 + index as u64, 28.0, 200.0))
            .collect()
    }

    fn screen_position_of_world(
        camera: &L1Camera,
        point: Vec3,
        width: f32,
        height: f32,
    ) -> (f32, f32) {
        let vp = camera.view_projection(width / height);
        let ndc = vp.project_point3(point);
        (
            (ndc.x * 0.5 + 0.5) * width,
            (0.5 - ndc.y * 0.5) * height,
        )
    }

    #[test]
    fn winit_keys_map_to_all_spec_shortcuts() {
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::F11), false),
            Some(MappedKey::F11)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::Escape), false),
            Some(MappedKey::Escape)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::ArrowLeft), false),
            Some(MappedKey::ArrowLeft)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::ArrowRight), false),
            Some(MappedKey::ArrowRight)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::ArrowUp), false),
            Some(MappedKey::ArrowUp)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::ArrowDown), false),
            Some(MappedKey::ArrowDown)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::Space), false),
            Some(MappedKey::Space)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::PageUp), false),
            Some(MappedKey::PageUp)
        );
        assert_eq!(
            map_winit_key(&Key::Named(NamedKey::PageDown), false),
            Some(MappedKey::PageDown)
        );
        assert_eq!(
            map_winit_key(&Key::Character("f".into()), true),
            Some(MappedKey::CtrlF)
        );
        assert_eq!(
            map_winit_key(&Key::Character("F".into()), true),
            Some(MappedKey::CtrlF)
        );
        assert_eq!(
            map_winit_key(&Key::Character("b".into()), true),
            Some(MappedKey::CtrlB)
        );
        assert_eq!(
            map_winit_key(&Key::Character("a".into()), false),
            Some(MappedKey::KeyA)
        );
        assert_eq!(
            map_winit_key(&Key::Character("D".into()), false),
            Some(MappedKey::KeyD)
        );
        assert_eq!(map_winit_key(&Key::Character("f".into()), false), None);
        assert_eq!(map_winit_key(&Key::Character("a".into()), true), None);
    }

    #[test]
    fn l1_wheel_zooms_around_pointer_anchor() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        input.on_cursor_moved(980.0, 260.0, &scene, &deck);
        let before_distance = camera.distance();
        let before_focus = camera.focus_xz();
        let before_ray = InputMapper::screen_ray_l1(&camera, 980.0, 260.0, 1360.0, 910.0).unwrap();

        let effect = input.on_mouse_wheel(
            MouseScrollDelta::LineDelta(0.0, 2.0),
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
        );
        assert_eq!(effect, InputEffect::None);
        assert!(camera.distance() < before_distance);
        assert_ne!(camera.focus_xz(), before_focus);
        // The point under the cursor should stay anchored on the same ground spot.
        let after_ray = InputMapper::screen_ray_l1(&camera, 980.0, 260.0, 1360.0, 910.0).unwrap();
        let ground_hit = |ray: &Ray| -> Vec3 {
            // camera looks downward, so t = -origin.y / dir.y
            ray.at(-ray.origin.y / ray.direction.y)
        };
        let before_hit = ground_hit(&before_ray);
        let after_hit = ground_hit(&after_ray);
        assert!(
            before_hit.distance(after_hit) < 1.0,
            "zoom anchor drifted: {before_hit:?} vs {after_hit:?}"
        );

        // Scrolling back down zooms out.
        let zoomed_in = camera.distance();
        input.on_mouse_wheel(
            MouseScrollDelta::LineDelta(0.0, -1.0),
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
        );
        assert!(camera.distance() > zoomed_in);

        // Invalid deltas leave the camera untouched.
        let stable = camera.distance();
        input.on_mouse_wheel(
            MouseScrollDelta::LineDelta(f32::NAN, f32::INFINITY),
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
        );
        assert_eq!(camera.distance(), stable);
    }

    #[test]
    fn l1_left_drag_pans_with_inertia_and_does_not_fly_to_shelf() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState::default();
        let start_focus = camera.focus_xz();
        input.on_cursor_moved(700.0, 420.0, &scene, &deck);
        let press = input.on_mouse_button(
            ElementState::Pressed,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(press, InputEffect::None);
        assert!(input.is_dragging_l1());

        input.on_cursor_moved(760.0, 450.0, &scene, &deck);
        input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        let moved_focus = camera.focus_xz();
        assert!(moved_focus != start_focus);
        // Dragging right moves the map right, so the camera focus moves west.
        assert!(moved_focus.x < start_focus.x);
        // While the button is held the map stays locked to the pointer; the
        // sampled inertia velocity must not be integrated yet.
        input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        assert_eq!(camera.focus_xz(), moved_focus);

        let release = input.on_mouse_button(
            ElementState::Released,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(release, InputEffect::None);
        assert!(!input.is_dragging_l1());
        assert_eq!(scene.state(), SceneState::OverviewL1);

        // Inertia keeps the camera drifting after release, then decays to rest.
        let before_inertia = camera.focus_xz();
        camera.update(1.0 / 60.0);
        assert!(camera.focus_xz() != before_inertia);
        for _ in 0..600 {
            input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        }
        assert!(camera.velocity().length() < 0.05);
    }

    #[test]
    fn l1_arrow_keys_pan_and_update_scene_overview_pose() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState::default();
        let _ = &topology;
        let start = camera.focus_xz();

        let effect = input.on_key_pressed(
            MappedKey::ArrowRight,
            false,
            &topology,
            &mut scene,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::None);
        for _ in 0..10 {
            input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        }
        let panned = camera.focus_xz();
        assert!(panned.x > start.x, "Right arrow should pan the camera east");
        assert_eq!(
            scene.overview_pose().eye,
            CameraPose::from_l1_camera(&camera).eye
        );

        input.on_key_released(MappedKey::ArrowRight);
        for _ in 0..300 {
            input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        }
        let rest = camera.focus_xz();
        input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        let drift = (camera.focus_xz() - rest).length();
        assert!(drift < 1.0e-3, "released arrow should settle, drift={drift}");

        // Up arrow pans north (negative Z).
        input.on_key_pressed(
            MappedKey::ArrowUp,
            false,
            &topology,
            &mut scene,
            &mut deck,
            &mut overlay,
        );
        let before_up = camera.focus_xz();
        for _ in 0..10 {
            input.update(1.0 / 60.0, &mut scene, &mut camera, &deck);
        }
        assert!(camera.focus_xz().y < before_up.y);
        input.on_key_released(MappedKey::ArrowUp);
    }

    #[test]
    fn l1_click_on_shelf_group_flies_to_l2_and_click_on_desk_opens_search() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState::default();
        let group = topology.shelf_for_category(13).unwrap();
        let target = group.aabb.center();
        let (sx, sy) = screen_position_of_world(&camera, target, 1360.0, 910.0);
        input.on_cursor_moved(sx, sy, &scene, &deck);
        assert_eq!(
            input.on_mouse_button(
                ElementState::Pressed,
                MouseButton::Left,
                &topology,
                &mut scene,
                &mut camera,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::None
        );
        input.on_cursor_moved(sx + 1.5, sy + 0.5, &scene, &deck);
        let effect = input.on_mouse_button(
            ElementState::Released,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::FlyToShelf(group.id));
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.shelf_id(), Some(group.id));
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);

        // Return to L1 and click the service desk landmark to open search.
        scene.request_back().unwrap();
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        let desk = topology.landmark(LANDMARK_SERVICE_DESK).unwrap();
        let (dx, dy) = screen_position_of_world(&camera, desk.aabb.center(), 1360.0, 910.0);
        input.on_cursor_moved(dx, dy, &scene, &deck);
        input.on_mouse_button(
            ElementState::Pressed,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        let effect = input.on_mouse_button(
            ElementState::Released,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::OpenSearch);
        assert!(overlay.search_open);
        assert_eq!(scene.state(), SceneState::OverviewL1);
    }

    #[test]
    fn l2_hover_highlights_spine_and_click_pulls_it_out() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState::default();
        let shelf_id = topology.shelf_for_category(1).unwrap().id;
        deck.load_books(shelf_id, &shelf_books(8)).unwrap();
        enter_l2(&mut scene, &camera, &topology, shelf_id);

        let layout = deck.current_layout().unwrap().clone();
        let slot = layout.slots.iter().find(|s| !s.books.is_empty()).unwrap();
        let span = slot.books[1].clone();
        let x = slot.origin_x_px + span.start_px + span.width_px() * 0.5;
        let y = slot.origin_y_px + slot.height_px * 0.5;

        input.on_cursor_moved(x, y, &scene, &deck);
        assert_eq!(input.hovered_book_id(), Some(span.book_id));

        // Empty wood to the right of the last spine clears the highlight.
        let empty_x = slot.origin_x_px + slot.used_width_px + 10.0;
        input.on_cursor_moved(empty_x, y, &scene, &deck);
        assert_eq!(input.hovered_book_id(), None);

        input.on_cursor_moved(x, y, &scene, &deck);
        let effect = input.on_mouse_button(
            ElementState::Pressed,
            MouseButton::Left,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::PullBook(span.book_id));
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        assert_eq!(scene.book_id(), Some(span.book_id));
        assert_eq!(deck.pull_animation().unwrap().book_id(), span.book_id);

        // Both deck and scene pull animations complete after 250 ms.
        for _ in 0..20 {
            scene.update(BOOK_PULL_DURATION / 15.0);
            deck.update(BOOK_PULL_DURATION / 15.0);
        }
        assert!(deck.pull_pose().unwrap().completed);
        assert!(scene.book_pull_progress() >= 1.0 - 1.0e-4);
        assert!(!scene.is_animating());
        scene.open_book().unwrap();
        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::ReadingL3);
    }

    #[test]
    fn l2_switches_adjacent_shelf_with_a_d_arrows_and_horizontal_wheel() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState::default();
        enter_l2(&mut scene, &camera, &topology, 100);
        assert_eq!(deck.current_shelf_id(), 100);

        let effect = input.on_key_pressed(
            MappedKey::KeyD,
            false,
            &topology,
            &mut scene,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::SwitchShelf(101));
        assert_eq!(deck.current_shelf_id(), 101);
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.shelf_id(), Some(101));
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);

        // ArrowRight also advances, ArrowLeft and A go back.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::ArrowRight,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::SwitchShelf(102)
        );
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(
            input.on_key_pressed(
                MappedKey::KeyA,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::SwitchShelf(101)
        );
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(
            input.on_key_pressed(
                MappedKey::ArrowLeft,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::SwitchShelf(100)
        );
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);

        // At the first shelf of zone A there is no previous neighbor.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::KeyA,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::None
        );
        assert_eq!(deck.current_shelf_id(), 100);

        // Horizontal wheel scroll left switches to the next shelf.
        let effect = input.on_mouse_wheel(
            MouseScrollDelta::LineDelta(-1.0, 0.2),
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
        );
        assert_eq!(effect, InputEffect::SwitchShelf(101));
        assert_eq!(deck.current_shelf_id(), 101);
        scene.update(FLY_TO_SHELF_DURATION);

        // Vertical wheel does not switch shelves in L2.
        assert_eq!(
            input.on_mouse_wheel(
                MouseScrollDelta::LineDelta(0.0, 2.0),
                &topology,
                &mut scene,
                &mut camera,
                &mut deck,
            ),
            InputEffect::None
        );
        assert_eq!(deck.current_shelf_id(), 101);

        // Key repeat does not re-trigger discrete shelf switching.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::KeyD,
                true,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::None
        );
        assert_eq!(deck.current_shelf_id(), 101);
    }

    #[test]
    fn esc_closes_popup_then_exits_l3_l2_then_fullscreen_in_order() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState {
            fullscreen: true,
            ..OverlayState::default()
        };
        input.on_cursor_moved(600.0, 400.0, &scene, &deck);

        // 1. A floating popup consumes the first Esc.
        overlay.search_open = true;
        let effect = input.on_key_pressed(
            MappedKey::Escape,
            false,
            &topology,
            &mut scene,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::ClosePopup);
        assert!(!overlay.search_open);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert!(overlay.fullscreen);

        // Ctrl+F opens the search popup globally.
        let effect = input.on_key_pressed(
            MappedKey::CtrlF,
            false,
            &topology,
            &mut scene,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::OpenSearch);
        assert!(overlay.search_open);
        assert_eq!(
            input.on_key_pressed(
                MappedKey::Escape,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::ClosePopup
        );
        assert!(!overlay.search_open);

        // 2. From L3 reading, Esc reverses the open-book animation back to L2.
        drive_to_reading(&mut scene, &topology);
        assert_eq!(scene.state(), SceneState::ReadingL3);
        assert_eq!(
            input.on_key_pressed(
                MappedKey::Escape,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::CloseBook
        );
        assert_eq!(scene.state(), SceneState::OpeningBook);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        assert!(overlay.fullscreen, "fullscreen must stay until overview");
        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);

        // 3. From L2, Esc flies back to the L1 overview.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::Escape,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::ReturnToOverview
        );
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        assert!(overlay.fullscreen, "still fullscreen while flying back");
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        assert_eq!(scene.state(), SceneState::OverviewL1);

        // 4. Only in L1 does Esc exit borderless fullscreen.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::Escape,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::ExitFullscreen
        );
        assert!(!overlay.fullscreen);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert_eq!(
            input.on_key_pressed(
                MappedKey::Escape,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::None
        );

        // F11 is routed globally to the host fullscreen toggle.
        assert_eq!(
            input.on_key_pressed(
                MappedKey::F11,
                false,
                &topology,
                &mut scene,
                &mut deck,
                &mut overlay,
            ),
            InputEffect::ToggleFullscreen
        );
        let _ = &mut camera;
    }

    #[test]
    fn esc_reshelves_pulled_book_and_cancels_shelf_flight() {
        let (topology, mut input, mut scene, camera, _deck) = setup();
        let mut overlay = OverlayState::default();
        enter_l2(&mut scene, &camera, &topology, 100);
        scene.pull_book(42).unwrap();
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(
            input.handle_back(&mut scene, &mut overlay),
            InputEffect::ReshelveBook
        );
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        assert!(scene.is_animating());
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert_eq!(scene.book_id(), None);

        // Back during the L1 -> L2 flight cancels back to overview.
        scene.request_back().unwrap();
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        let shelf_id = topology.shelf_for_category(2).unwrap().id;
        scene
            .fly_to_shelf(&topology, shelf_id, 1360.0 / 910.0)
            .unwrap();
        scene.update(FLY_TO_SHELF_DURATION * 0.3);
        assert_eq!(
            input.handle_back(&mut scene, &mut overlay),
            InputEffect::ReturnToOverview
        );
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        assert_eq!(scene.state(), SceneState::OverviewL1);
    }

    #[test]
    fn mouse_side_back_button_routes_through_graded_back_chain() {
        let (topology, mut input, mut scene, mut camera, mut deck) = setup();
        let mut overlay = OverlayState {
            fullscreen: true,
            ..OverlayState::default()
        };
        overlay.search_open = true;
        let effect = input.on_mouse_button(
            ElementState::Pressed,
            MouseButton::Back,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::ClosePopup);
        assert!(!overlay.search_open);
        let effect = input.on_mouse_button(
            ElementState::Pressed,
            MouseButton::Back,
            &topology,
            &mut scene,
            &mut camera,
            &mut deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::ExitFullscreen);
        assert!(!overlay.fullscreen);
    }

    #[test]
    fn resize_ignores_zero_dimensions_and_preserves_raycasts() {
        let (topology, mut input, _scene, camera, _deck) = setup();
        let before = input.viewport();
        input.resize(0, 0);
        assert_eq!(input.viewport(), before);
        input.resize(1920, 1080);
        assert_eq!(input.viewport(), (1920.0, 1080.0));
        let group = topology.shelf_for_category(1).unwrap();
        let (sx, sy) = screen_position_of_world(&camera, group.aabb.center(), 1920.0, 1080.0);
        let ray = InputMapper::screen_ray_l1(&camera, sx, sy, 1920.0, 1080.0).unwrap();
        assert!(topology.raycast(&ray).is_some());
    }
}
