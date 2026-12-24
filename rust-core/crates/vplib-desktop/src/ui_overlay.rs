//! egui overlay mounted as a transparent top RenderPass over the 3D scene.
//!
//! Provides the top window control bar (service-desk search, nearby device
//! badge, import button and fullscreen toggle) plus global shortcut routing
//! for F11, Ctrl+F and Esc.

use std::sync::Arc;
use std::time::Duration;

use egui::{Align2, Color32, Context, FontData, FontDefinitions, FontFamily, Frame, Id, Stroke};
use winit::event::WindowEvent;
use winit::keyboard::{Key, NamedKey};
use winit::window::Window;

use crate::gpu_host::{GpuHost, WARM_WOOD_BACKGROUND};

/// Actions emitted by the overlay or global shortcut router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayAction {
    ToggleFullscreen,
    OpenSearch,
    Back,
    RequestImport,
}

/// Snapshot of host state rendered by the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayState {
    pub fullscreen: bool,
    pub nearby_devices: usize,
    pub search_open: bool,
    pub status_message: Option<String>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            fullscreen: false,
            nearby_devices: 0,
            search_open: false,
            status_message: None,
        }
    }
}

/// Result of one rendered overlay frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayOutcome {
    pub actions: Vec<OverlayAction>,
    pub repaint_after: Option<Duration>,
}

#[derive(Debug)]
pub enum OverlayRenderError {
    Surface(wgpu::SurfaceError),
}

/// Maps a keyboard event to a global desktop shortcut action.
pub fn shortcut_action(logical_key: &Key, ctrl_pressed: bool) -> Option<OverlayAction> {
    match logical_key {
        Key::Named(NamedKey::F11) => Some(OverlayAction::ToggleFullscreen),
        Key::Named(NamedKey::Escape) => Some(OverlayAction::Back),
        Key::Character(text) if ctrl_pressed && text.eq_ignore_ascii_case("f") => {
            Some(OverlayAction::OpenSearch)
        }
        _ => None,
    }
}

/// Loads an available system CJK font as an egui fallback so Chinese labels
/// render crisply without bundling a multi-megabyte font in the executable.
pub fn install_system_cjk_font(ctx: &Context) {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    let preferred = [
        "Microsoft YaHei",
        "Microsoft YaHei UI",
        "DengXian",
        "SimSun",
        "Noto Sans CJK SC",
        "Noto Sans SC",
        "PingFang SC",
    ];
    let mut loaded = None;
    for family in preferred {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            ..fontdb::Query::default()
        };
        if let Some(face_id) = database.query(&query) {
            if let Some((bytes, index)) =
                database.with_face_data(face_id, |data, index| (data.to_vec(), index))
            {
                loaded = Some((bytes, index));
                break;
            }
        }
    }
    let Some((bytes, index)) = loaded else {
        return;
    };

    let mut definitions = FontDefinitions::default();
    let mut data = FontData::from_owned(bytes);
    data.index = index;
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
    ctx.set_fonts(definitions);
}

/// Owns egui state and the wgpu renderer used for the transparent overlay.
pub struct UiOverlay {
    context: Context,
    winit_state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
}

impl UiOverlay {
    pub fn new(device: &wgpu::Device, window: &Window, surface_format: wgpu::TextureFormat) -> Self {
        let context = Context::default();
        context.set_visuals(egui::Visuals::dark());
        install_system_cjk_font(&context);
        let winit_state = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let renderer = egui_wgpu::Renderer::new(device, surface_format, None, 1, true);
        Self {
            context,
            winit_state,
            renderer,
        }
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
        state: &OverlayState,
    ) -> Result<OverlayOutcome, OverlayRenderError> {
        let raw_input = self.winit_state.take_egui_input(window);
        let mut actions = Vec::new();
        let ctx = self.context.clone();
        let full_output = ctx.run(raw_input, |_ui| {
            draw_overlay_static(&ctx, state, &mut actions);
        });
        self.winit_state
            .handle_platform_output(window, full_output.platform_output);

        let paint_jobs = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let pixels_per_point = window.scale_factor() as f32;
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config().width, gpu.config().height],
            pixels_per_point,
        };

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
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("conilibrary-desktop-surface-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: WARM_WOOD_BACKGROUND[0] as f64,
                            g: WARM_WOOD_BACKGROUND[1] as f64,
                            b: WARM_WOOD_BACKGROUND[2] as f64,
                            a: WARM_WOOD_BACKGROUND[3] as f64,
                        }),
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
            repaint_after,
        })
    }
}

/// Draws the control bar and optional service-desk window.
fn draw_overlay_static(ctx: &Context, state: &OverlayState, actions: &mut Vec<OverlayAction>) {
    let frame = Frame::window(&ctx.style())
        .fill(Color32::from_rgba_unmultiplied(26, 18, 12, 224))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(210, 165, 110, 110),
        ))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .corner_radius(10.0);

    egui::Area::new(Id::new("conilibrary_top_control_bar"))
        .anchor(Align2::RIGHT_TOP, [-14.0, 14.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let search_button = egui::Button::new("搜索  Ctrl+F")
                        .fill(Color32::from_rgba_unmultiplied(70, 48, 30, 210));
                    if ui.add(search_button).clicked() {
                        actions.push(OverlayAction::OpenSearch);
                    }

                    ui.separator();

                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    let dot_color = if state.nearby_devices > 0 {
                        Color32::from_rgb(96, 200, 120)
                    } else {
                        Color32::from_rgb(150, 140, 125)
                    };
                    ui.painter().circle_filled(dot_rect.center(), 4.0, dot_color);
                    ui.label(format!("附近设备 {} 台", state.nearby_devices));

                    ui.separator();

                    if ui
                        .add(
                            egui::Button::new("导入")
                                .fill(Color32::from_rgba_unmultiplied(70, 48, 30, 210)),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::RequestImport);
                    }

                    let fullscreen_label = if state.fullscreen {
                        "退出全屏  F11"
                    } else {
                        "全屏  F11"
                    };
                    if ui
                        .add(
                            egui::Button::new(fullscreen_label)
                                .fill(Color32::from_rgba_unmultiplied(70, 48, 30, 210)),
                        )
                        .clicked()
                    {
                        actions.push(OverlayAction::ToggleFullscreen);
                    }
                });
            });
        });

    if state.search_open {
        egui::Window::new("服务台检索")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, [0.0, 96.0])
            .show(ctx, |ui| {
                ui.label("输入书名、作者或笔记关键词进行全局检索");
                ui.label("按 Esc 逐级返回");
            });
    }

    if let Some(message) = &state.status_message {
        egui::Area::new(Id::new("conilibrary_status_toast"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -22.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::window(&ctx.style())
                    .fill(Color32::from_rgba_unmultiplied(26, 18, 12, 224))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .corner_radius(8.0)
                    .show(ui, |ui| {
                        ui.label(message);
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_shortcuts_route_f11_ctrl_f_and_escape() {
        assert_eq!(
            shortcut_action(&Key::Named(NamedKey::F11), false),
            Some(OverlayAction::ToggleFullscreen)
        );
        assert_eq!(
            shortcut_action(&Key::Named(NamedKey::Escape), false),
            Some(OverlayAction::Back)
        );
        assert_eq!(
            shortcut_action(&Key::Character("f".into()), true),
            Some(OverlayAction::OpenSearch)
        );
        assert_eq!(
            shortcut_action(&Key::Character("F".into()), true),
            Some(OverlayAction::OpenSearch)
        );
        assert_eq!(shortcut_action(&Key::Character("f".into()), false), None);
    }

    #[test]
    fn overlay_state_defaults_to_zero_devices_and_closed_search() {
        let state = OverlayState::default();
        assert_eq!(state.nearby_devices, 0);
        assert!(!state.search_open);
        assert!(!state.fullscreen);
        assert!(state.status_message.is_none());
    }
}
