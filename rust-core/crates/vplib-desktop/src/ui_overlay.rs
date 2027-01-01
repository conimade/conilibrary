//! egui overlay mounted as a transparent top RenderPass over the 3D scene.
//!
//! Provides the top window control bar (service-desk search, nearby device
//! badge, import button and fullscreen toggle) plus global shortcut routing
//! for F11, Ctrl+F and Esc.

use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align2, Color32, Context, FontData, FontDefinitions, FontFamily, Frame, Id, RichText, Stroke,
};
use winit::event::WindowEvent;
use winit::window::Window;

use crate::gpu_host::GpuHost;
use crate::scene_pass::ScenePass;
use crate::ui::l2_shelf::L2SpineTextCache;
use crate::ui::settings_dialog::StorageLocations;
use crate::ui::{
    BookDetailState, CategoryPanelState, ServiceDeskState, SyncDialogAction,
    SyncDialogState, WorkspaceAction, WorkspaceController,
};
use vplib_renderer::RenderMode;
use vplib_scene::{HitTarget, LibraryTopology, SceneState};

/// Actions emitted by the overlay or global shortcut router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    ToggleFullscreen,
    OpenSearch,
    OpenSyncDialog,
    OpenSettings,
    RequestImport,
    RequestImportFolder,
    Sync(SyncDialogAction),
    /// Switches the PBR material tier at runtime (T49).
    SetMaterialPreset(vplib_renderer::MaterialPreset),
    SetUiFontFamily(Option<String>),
}

/// Snapshot of host state rendered by the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayState {
    pub fullscreen: bool,
    pub nearby_devices: usize,
    pub search_open: bool,
    pub sync_open: bool,
    pub settings_open: bool,
    /// Resolved user-data paths displayed by the settings dialog.
    pub storage: StorageLocations,
    /// Selected material preset shown by the settings dialog (T49).
    pub material_preset: vplib_renderer::MaterialPreset,
    /// True while a material preset bake/cache load is running off-thread.
    pub material_bake_pending: bool,
    /// Selected ConiLibrary UI font family (`None` = bundled WenJin).
    pub ui_font_family: Option<String>,
    /// Lazily scanned installed Windows font families for the picker.
    pub available_ui_fonts: Vec<String>,
    pub status_message: Option<String>,
    /// Service-desk search field state (query, search scope, focus request).
    pub search: ServiceDeskState,
    /// Right-bottom 21-category legend + pinned-book quick-list state.
    pub category_panel: CategoryPanelState,
    /// Pulled-book detail overlay state (including category reassignment).
    pub book_detail: BookDetailState,
    /// Nearby-device / multi-device sync panel and conflict modal state.
    pub sync: SyncDialogState,
    /// Fallback prompt shown when `ConiReader.exe` is not installed.
    pub reader_missing: Option<ReaderMissingDialog>,
}

/// Data for the "reader component not installed" fallback dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderMissingDialog {
    pub uri: String,
    pub file_path: String,
    pub detail: String,
}

impl OverlayState {
    /// Opens the service-desk search panel and requests immediate text focus.
    pub fn open_search(&mut self) {
        self.search_open = true;
        self.sync_open = false;
        self.settings_open = false;
        self.search.open();
        self.book_detail.close_reclassify();
        self.status_message = None;
    }

    /// Opens the nearby-device / multi-device sync panel.
    pub fn open_sync(&mut self) {
        self.sync_open = true;
        self.search_open = false;
        self.settings_open = false;
        self.search.close();
        self.book_detail.close_reclassify();
        self.status_message = None;
        self.sync.open();
    }

    /// Opens the read-only user-data location settings dialog.
    pub fn open_settings(&mut self) {
        self.settings_open = true;
        self.search_open = false;
        self.sync_open = false;
        self.search.close();
        self.book_detail.close_reclassify();
        self.status_message = None;
    }

    /// Scans the Windows font catalog once for the settings font picker.
    pub fn ensure_available_ui_fonts(&mut self) {
        if self.available_ui_fonts.is_empty() {
            self.available_ui_fonts = crate::platform::win_fonts::SystemFontCatalog::load()
                .available_families();
        }
    }

    /// Closes the sync panel (the background worker keeps syncing).
    pub fn close_sync(&mut self) {
        self.sync_open = false;
    }

    /// Closes the topmost floating popup; returns true when one was closed.
    pub fn close_top_popup(&mut self) -> bool {
        if self.book_detail.reclassify_open {
            self.book_detail.close_reclassify();
            return true;
        }
        if self.search_open {
            self.search_open = false;
            self.search.close();
            return true;
        }
        if self.sync_open {
            self.sync_open = false;
            return true;
        }
        if self.settings_open {
            self.settings_open = false;
            return true;
        }
        false
    }
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            fullscreen: false,
            nearby_devices: 0,
            search_open: false,
            sync_open: false,
            settings_open: false,
            storage: StorageLocations::default(),
            material_preset: vplib_renderer::MaterialPreset::HighPbr,
            material_bake_pending: false,
            ui_font_family: None,
            available_ui_fonts: Vec::new(),
            status_message: None,
            search: ServiceDeskState::default(),
            category_panel: CategoryPanelState::default(),
            book_detail: BookDetailState::default(),
            sync: SyncDialogState::default(),
            reader_missing: None,
        }
    }
}

/// Result of one rendered overlay frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayOutcome {
    pub actions: Vec<OverlayAction>,
    pub workspace_actions: Vec<WorkspaceAction>,
    pub repaint_after: Option<Duration>,
}

#[derive(Debug)]
pub enum OverlayRenderError {
    Surface(wgpu::SurfaceError),
}

/// Warm light egui theme shared by every desktop overlay so dark text stays
/// crisp on the parchment panels.
fn light_visuals() -> egui::Visuals {
    use crate::ui::{BUTTON_ACTIVE_BG, BUTTON_BG, CARD_BG, INK, PANEL_BG, PANEL_BORDER};
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = PANEL_BG;
    visuals.window_fill = PANEL_BG;
    visuals.window_stroke = Stroke::new(1.0_f32, PANEL_BORDER);
    visuals.faint_bg_color = CARD_BG;
    visuals.extreme_bg_color = Color32::from_rgb(0xFF, 0xFD, 0xF9);
    visuals.override_text_color = Some(INK);
    visuals.selection.bg_fill = Color32::from_rgb(0xF2, 0xD2, 0x9C);
    visuals.selection.stroke = Stroke::new(1.0_f32, crate::ui::ACCENT);
    visuals.widgets.noninteractive.bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.inactive.bg_fill = BUTTON_BG;
    visuals.widgets.inactive.weak_bg_fill = BUTTON_BG;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.hovered.bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.hovered.weak_bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.active.bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.active.weak_bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.open.bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.open.weak_bg_fill = BUTTON_ACTIVE_BG;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals
}

/// Loads the bundled common/assets WenJin Mincho fonts as the default egui
/// font, optionally placing a selected installed Windows family first for UI
/// chrome, and falling back to an available system CJK face when the common
/// component is missing.
pub fn install_system_cjk_font(ctx: &Context, selected_family: Option<&str>) {
    let bundled = vplib_reader::load_bundled_cjk_fonts(vplib_reader::default_asset_locator());
    let mut definitions = FontDefinitions::default();
    let mut installed = Vec::new();
    if !bundled.is_empty() {
        let names = [
            "conilibrary-wenjin-p0",
            "conilibrary-wenjin-p2",
            "conilibrary-wenjin-p3",
        ];
        for (index, data) in bundled.into_iter().enumerate().take(names.len()) {
            let name = names[index];
            definitions
                .font_data
                .insert(name.to_owned(), Arc::new(FontData::from_owned(data)));
            installed.push(name.to_owned());
        }
        let proportional = definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default();
        for name in installed.iter().rev() {
            proportional.insert(0, name.clone());
        }
        definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .extend(installed.iter().cloned());
    }

    let selected = selected_family.and_then(|family| {
        let family = family.trim();
        if family.is_empty() {
            return None;
        }
        crate::platform::win_fonts::SystemFontCatalog::load().select_family(family)
    });
    if let Some(font) = selected {
        let mut data = FontData::from_owned(font.data);
        data.index = font.face_index;
        let name = "conilibrary-selected-ui-font".to_owned();
        definitions
            .font_data
            .insert(name.clone(), Arc::new(data));
        definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
        if installed.is_empty() {
            definitions
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name);
        }
        ctx.set_fonts(definitions);
        return;
    }

    if installed.is_empty() {
        let Some(font) = crate::platform::win_fonts::load_system_cjk_font() else {
            return;
        };
        let mut data = FontData::from_owned(font.data);
        data.index = font.face_index;
        definitions
            .font_data
            .insert("conilibrary-cjk".to_owned(), Arc::new(data));
        for font_family in [FontFamily::Proportional, FontFamily::Monospace] {
            definitions
                .families
                .entry(font_family)
                .or_default()
                .push("conilibrary-cjk".to_owned());
        }
    }
    ctx.set_fonts(definitions);
}

/// Owns egui state and the wgpu renderer used for the transparent overlay.
pub struct UiOverlay {
    context: Context,
    winit_state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    scene: ScenePass,
    l2_spine_cache: L2SpineTextCache,
    /// Last UI font family installed into the egui context.
    installed_ui_font: Option<Option<String>>,
}

impl UiOverlay {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        window: &Window,
        surface_format: wgpu::TextureFormat,
        topology: &LibraryTopology,
        width: u32,
        height: u32,
    ) -> Self {
        let context = Context::default();
        context.set_visuals(light_visuals());
        install_system_cjk_font(&context, None);
        let winit_state = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let renderer = egui_wgpu::Renderer::new(device, surface_format, None, 1, true);
        let scene = ScenePass::new(
            device,
            queue,
            surface_format,
            topology,
            width,
            height,
        );
        Self {
            context,
            winit_state,
            renderer,
            scene,
            l2_spine_cache: L2SpineTextCache::default(),
            installed_ui_font: Some(None),
        }
    }

    /// Binds the procedurally baked PBR material textures (T48).
    pub fn set_library_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &vplib_renderer::LibraryMaterials,
    ) {
        if let Err(error) = self.scene.set_library_materials(device, queue, materials) {
            eprintln!("[ConiLibrary] warning: PBR material upload failed: {error}");
        }
    }

    /// True once the progressive 3D scene stages have finished streaming.
    pub fn scene_streaming_complete(&self) -> bool {
        self.scene.streaming_complete()
    }

    /// Routes native window events into egui.
    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) {
        let _ = self.winit_state.on_window_event(window, event);
    }

    /// Runs egui and paints the transparent overlay over the warm-wood scene.
    pub fn render(
        &mut self,
        gpu: &GpuHost,
        window: &Window,
        controller: &WorkspaceController,
        state: &mut OverlayState,
    ) -> Result<OverlayOutcome, OverlayRenderError> {
        let desired_font = state.ui_font_family.clone();
        if self.installed_ui_font.as_ref() != Some(&desired_font) {
            install_system_cjk_font(&self.context, desired_font.as_deref());
            self.installed_ui_font = Some(desired_font);
        }
        let raw_input = self.winit_state.take_egui_input(window);
        let mut actions = Vec::new();
        let mut workspace_actions = Vec::new();
        let ctx = self.context.clone();
        let l2_spine_cache = &mut self.l2_spine_cache;
        let full_output = ctx.run(raw_input, |ui_ctx| {
            draw_overlay_static(
                ui_ctx,
                state,
                controller,
                &mut actions,
                &mut workspace_actions,
                l2_spine_cache,
            );
        });
        self.winit_state
            .handle_platform_output(window, full_output.platform_output);

        let paint_jobs = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let pixels_per_point = window.scale_factor() as f32;
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config().width, gpu.config().height],
            pixels_per_point,
        };

        let scene_state = controller.scene.state();
        let mode = RenderMode::Library3D;
        // The L1 3D overview is only shown in L1 and during the fly-to-shelf
        // camera flight; L2 and the pulled-book detail use the frontal 2D
        // bookshelf screen drawn by egui.
        let draw_l1 = matches!(
            scene_state,
            SceneState::OverviewL1 | SceneState::FlyingToShelf
        );
        let config = gpu.config();
        self.scene.resize(gpu.device(), config.width, config.height);
        self.scene.poll_streaming(gpu.device(), gpu.queue());
        let aspect = config.width as f32 / config.height.max(1) as f32;
        if draw_l1 {
            let highlight = controller
                .highlighted_category_id
                .and_then(|category_id| u32::try_from(category_id).ok())
                .and_then(|category_id| controller.topology.shelf_for_category(category_id))
                .map(|group| HitTarget::Shelf(group.id))
                .or_else(|| controller.scene.shelf_id().map(HitTarget::Shelf));
            self.scene.prepare(
                gpu.queue(),
                &controller.topology,
                controller.scene.camera_pose().view_projection(aspect),
                highlight,
            );
        }

        let output_frame = gpu
            .surface()
            .get_current_texture()
            .map_err(OverlayRenderError::Surface)?;
        let view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("conilibrary-desktop-encoder"),
            });

        for (id, image_delta) in &full_output.textures_delta.set {
            self.renderer
                .update_texture(gpu.device(), gpu.queue(), *id, image_delta);
        }
        let user_command_buffers = self.renderer.update_buffers(
            gpu.device(),
            gpu.queue(),
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );

        {
            let clear_color = mode.clear_color(config.format.is_srgb());
            let mut scene_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("conilibrary-desktop-scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: self.scene.depth_view(),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if draw_l1 {
                self.scene.render(&mut scene_pass);
            }
        }

        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("conilibrary-desktop-overlay-pass"),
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
            self.renderer
                .render(&mut render_pass, &paint_jobs, &screen_descriptor);
        }

        let encoded = encoder.finish();
        gpu.queue()
            .submit(user_command_buffers.into_iter().chain([encoded]));
        for id in &full_output.textures_delta.free {
            self.renderer.free_texture(id);
        }
        output_frame.present();

        let repaint_after = full_output
            .viewport_output
            .values()
            .map(|output| output.repaint_delay)
            .filter(|delay| *delay < Duration::from_secs(3600))
            .min();

        Ok(OverlayOutcome {
            actions,
            workspace_actions,
            repaint_after,
        })
    }
}

/// Draws the control bar and all workspace overlays (service desk, category
/// legend, pinned shelf and pulled-book detail card).
fn draw_overlay_static(
    ctx: &Context,
    state: &mut OverlayState,
    controller: &WorkspaceController,
    actions: &mut Vec<OverlayAction>,
    workspace_actions: &mut Vec<WorkspaceAction>,
    l2_spine_cache: &mut L2SpineTextCache,
) {
    if matches!(
        controller.scene.state(),
        SceneState::ShelfViewL2 | SceneState::BookPulledOut | SceneState::OpeningBook
    ) {
        crate::ui::l2_shelf::draw(ctx, controller, l2_spine_cache);
    }

    let frame = Frame::window(&ctx.style())
        .fill(crate::ui::PANEL_BG)
        .stroke(Stroke::new(1.0_f32, crate::ui::PANEL_BORDER))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .corner_radius(10.0);

    egui::Area::new(Id::new("conilibrary_top_control_bar"))
        .anchor(Align2::RIGHT_TOP, [-14.0, 14.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let button_fill = crate::ui::BUTTON_BG;
                    let active_fill = crate::ui::BUTTON_ACTIVE_BG;
                    let ink = crate::ui::INK;
                    let search_button =
                        egui::Button::new(RichText::new("搜索  Ctrl+F").color(ink))
                            .fill(button_fill);
                    if ui.add(search_button).clicked() {
                        actions.push(OverlayAction::OpenSearch);
                    }

                    ui.separator();

                    let nearby_fill = if state.sync_open {
                        active_fill
                    } else {
                        button_fill
                    };
                    let nearby_label = format!("附近设备 {} 台 · 多端同步", state.nearby_devices);
                    if ui
                        .add(
                            egui::Button::new(RichText::new(nearby_label).color(ink))
                                .fill(nearby_fill),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::OpenSyncDialog);
                    }

                    ui.separator();

                    if ui
                        .add(
                            egui::Button::new(RichText::new("导入").color(ink))
                                .fill(button_fill),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::RequestImport);
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("导入文件夹").color(ink))
                                .fill(button_fill),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::RequestImportFolder);
                    }

                    let settings_fill = if state.settings_open {
                        active_fill
                    } else {
                        button_fill
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new("设置").color(ink))
                                .fill(settings_fill),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::OpenSettings);
                    }

                    let fullscreen_label = if state.fullscreen {
                        "退出全屏  F11"
                    } else {
                        "全屏  F11"
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(fullscreen_label).color(ink))
                                .fill(button_fill),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::ToggleFullscreen);
                    }
                });
            });
        });

    crate::ui::draw_overlays(ctx, controller, state, workspace_actions);

    let mut sync_actions = Vec::new();
    crate::ui::sync_dialog::draw(ctx, state.sync_open, &mut state.sync, &mut sync_actions);
    actions.extend(sync_actions.into_iter().map(OverlayAction::Sync));

    let settings_outcome = crate::ui::settings_dialog::draw(
        ctx,
        &mut state.settings_open,
        &state.storage,
        state.material_preset,
        state.material_bake_pending,
        state.ui_font_family.as_deref(),
        &state.available_ui_fonts,
    );
    if let Some(preset) = settings_outcome.material_preset {
        actions.push(OverlayAction::SetMaterialPreset(preset));
    }
    if let Some(font_family) = settings_outcome.ui_font_family {
        actions.push(OverlayAction::SetUiFontFamily(font_family));
    }

    if let Some(dialog) = state.reader_missing.clone() {
        egui::Window::new("未安装 ConiReader 阅读器")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.label(format!("无法打开《{}》。", dialog.file_path));
                ui.label(&dialog.detail);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("运行安装程序补装阅读器").clicked() {
                        match crate::reader_launch::find_installer() {
                            Some(installer) => {
                                if let Err(error) = crate::reader_launch::launch_shell_program(
                                    &installer.to_string_lossy(),
                                    None,
                                ) {
                                    state.status_message =
                                        Some(format!("无法启动安装程序：{error}"));
                                }
                            }
                            None => {
                                state.status_message = Some(
                                    "未找到 ConiLibrary-V2.0-Setup.exe，请重新运行安装程序勾选“纯阅读软件”组件。"
                                        .to_owned(),
                                );
                            }
                        }
                        state.reader_missing = None;
                    }
                    if ui.button("使用系统默认程序打开").clicked() {
                        if let Err(error) =
                            crate::reader_launch::open_with_system_default(&dialog.file_path)
                        {
                            state.status_message = Some(format!("无法用系统默认程序打开：{error}"));
                        }
                        state.reader_missing = None;
                    }
                    if ui.button("取消").clicked() {
                        state.reader_missing = None;
                    }
                });
            });
    }

    if let Some(message) = &state.status_message {
        egui::Area::new(Id::new("conilibrary_status_toast"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -22.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::window(&ctx.style())
                    .fill(crate::ui::PANEL_BG)
                    .stroke(Stroke::new(1.0_f32, crate::ui::PANEL_BORDER))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .corner_radius(8.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(message).color(crate::ui::INK));
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_state_defaults_to_zero_devices_and_closed_search() {
        let mut state = OverlayState::default();
        assert_eq!(state.nearby_devices, 0);
        assert!(!state.search_open);
        assert!(!state.settings_open);
        assert!(!state.fullscreen);
        assert!(state.status_message.is_none());
        assert!(state.reader_missing.is_none());
        state.open_settings();
        assert!(state.settings_open);
        assert!(state.close_top_popup());
        assert!(!state.settings_open);
        assert!(!state.close_top_popup());
        state.search_open = true;
        assert!(state.close_top_popup());
        assert!(!state.search_open);

        state.open_sync();
        assert!(state.sync_open);
        assert!(!state.search_open);
        assert!(state.close_top_popup());
        assert!(!state.sync_open);
    }
}
