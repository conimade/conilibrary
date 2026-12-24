//! "附近设备与多端同步" panel: LAN device list, pairing QR/code, sync policy
//! selection, live sync report and the reading-progress conflict modal.
//!
//! The module keeps a pure, serializable [`SyncDialogState`] (stored inside
//! `OverlayState`) and exposes typed [`SyncDialogAction`] values that the host
//! forwards to the background [`crate::sync::SyncService`].

use egui::{Align2, Color32, Context, Frame, Id, RichText, Stroke};
use qrcode::types::{Color as QrColor, EcLevel};
use qrcode::QrCode;
use vplib_sync::merge_engine::{MergeConflict, ProgressPolicy};
use vplib_sync::security::parse_pairing_code;
use vplib_sync::udp_fallback::parse_pairing_qr;

use crate::sync::bridge::{parse_conflict_position, ReadingPosition};
use crate::sync::types::{
    PairingOfferInfo, SyncDeviceInfo, SyncEvent, SyncReport,
};

/// Reading-progress conflict policy selectable in the sync panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncPolicy {
    #[default]
    MaxProgress,
    LatestReadTime,
    AskUser,
}

impl SyncPolicy {
    pub const OPTIONS: [SyncPolicy; 3] = [
        SyncPolicy::MaxProgress,
        SyncPolicy::LatestReadTime,
        SyncPolicy::AskUser,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::MaxProgress => "保留最大进度",
            Self::LatestReadTime => "保留最近阅读时间",
            Self::AskUser => "发现分歧时询问我",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::MaxProgress => "同一本书的进度不一致时，自动取阅读进度较远的一方。",
            Self::LatestReadTime => "同一本书的进度不一致时，保留最近一次阅读时间较新的一方。",
            Self::AskUser => "两侧进度都变化且不一致时弹出裁决框，由您选择保留哪一侧。",
        }
    }

    pub const fn to_progress_policy(self) -> ProgressPolicy {
        match self {
            Self::MaxProgress => ProgressPolicy::MaxProgress,
            Self::LatestReadTime => ProgressPolicy::LatestReadTime,
            Self::AskUser => ProgressPolicy::AskUser,
        }
    }
}

/// Which side of a reading-progress conflict the user chose to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    Local,
    Remote,
}

/// Validated local pairing submission forwarded to the sync worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingSubmission {
    pub input: String,
    pub target_device_id: Option<String>,
}

/// Commands emitted by the sync dialog that the host maps to [`SyncCommand`]
/// or local conflict adjudication.
///
/// [`SyncCommand`]: crate::sync::SyncCommand
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncDialogAction {
    Close,
    RefreshDevices,
    RefreshPairing,
    PairPeer {
        input: String,
        target_device_id: Option<String>,
    },
    StartSync {
        peer_device_id: String,
        policy: SyncPolicy,
    },
    ResolveConflict {
        book_id: u64,
        side: ConflictSide,
    },
    DeferConflicts,
}

/// UI state of the nearby-device / multi-device sync dialog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncDialogState {
    pub devices: Vec<SyncDeviceInfo>,
    pub selected_device_id: Option<String>,
    pub pairing_offer: Option<PairingOfferInfo>,
    pub pair_input: String,
    pub policy: SyncPolicy,
    pub syncing_device_id: Option<String>,
    pub last_error: Option<String>,
    pub last_report: Option<SyncReport>,
    pub pending_conflicts: Vec<MergeConflict>,
}

impl SyncDialogState {
    /// Number of currently online LAN peers.
    pub fn online_count(&self) -> usize {
        self.devices.iter().filter(|device| device.online).count()
    }

    /// Initializes transient UI state when the panel is opened.
    pub fn open(&mut self) {
        self.last_error = None;
    }

    /// Applies a device list snapshot while keeping the user's selection when
    /// that device is still present.
    pub fn on_devices_updated(&mut self, devices: Vec<SyncDeviceInfo>) {
        self.devices = devices;
        if let Some(selected) = self.selected_device_id.as_deref() {
            if self.devices.iter().any(|device| device.device_id == selected) {
                return;
            }
        }
        self.selected_device_id = self
            .devices
            .iter()
            .find(|device| device.trusted && device.online)
            .or_else(|| self.devices.iter().find(|device| device.online))
            .or_else(|| self.devices.first())
            .map(|device| device.device_id.clone());
    }

    /// Stores a freshly generated local pairing QR/code offer.
    pub fn on_pairing_offer(&mut self, offer: PairingOfferInfo) {
        self.pairing_offer = Some(offer);
        self.last_error = None;
    }

    /// Updates the selection after a successful pairing handshake.
    pub fn on_pairing_completed(&mut self, device_id: &str, _device_name: &str) {
        self.selected_device_id = Some(device_id.to_owned());
        self.pair_input.clear();
        self.last_error = None;
    }

    /// Stores the latest sync report and queues any conflicts for adjudication.
    pub fn on_sync_finished(&mut self, report: SyncReport) {
        self.syncing_device_id = None;
        self.last_error = None;
        self.pending_conflicts = report.conflicts.clone();
        self.last_report = Some(report);
    }

    /// Records a worker error and clears the busy flag for sync/pair failures.
    pub fn on_operation_failed(&mut self, context: &str, message: &str) {
        if context.contains("同步") || context.contains("配对") || context.contains("文件") {
            self.syncing_device_id = None;
        }
        self.last_error = Some(format!("{context}：{message}"));
    }

    /// Applies a `SyncEvent` to the pure UI state (used by the host and tests).
    pub fn apply_event(&mut self, event: &SyncEvent) {
        match event {
            SyncEvent::DevicesUpdated { devices } => {
                self.on_devices_updated(devices.clone());
            }
            SyncEvent::PairingOfferReady(offer) => {
                self.on_pairing_offer(offer.clone());
            }
            SyncEvent::PairingCompleted {
                device_id,
                device_name,
            } => {
                self.on_pairing_completed(device_id, device_name);
            }
            SyncEvent::SyncFinished(report) => {
                self.on_sync_finished(report.clone());
            }
            SyncEvent::OperationFailed { context, message } => {
                self.on_operation_failed(context, message);
            }
        }
    }

    /// Validates the pairing input before forwarding it to the worker.
    ///
    /// A full `vplib://pair?...` QR payload is self-contained. A bare 6-digit
    /// code needs a selected discovered device whose pinned certificate can be
    /// trusted.
    pub fn validate_pairing_input(&self, raw: &str) -> Result<PairingSubmission, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("请输入 6 位配对码或粘贴配对二维码内容".to_owned());
        }
        if parse_pairing_qr(trimmed).is_ok() {
            return Ok(PairingSubmission {
                input: trimmed.to_owned(),
                target_device_id: None,
            });
        }
        if let Ok(code) = parse_pairing_code(trimmed) {
            let Some(target_id) = self.selected_device_id.as_deref() else {
                return Err("输入 6 位配对码时，请先在附近设备列表中选择对端设备".to_owned());
            };
            if !self
                .devices
                .iter()
                .any(|device| device.device_id == target_id)
            {
                return Err("所选设备已不在附近设备列表中，请刷新后重试".to_owned());
            }
            return Ok(PairingSubmission {
                input: code,
                target_device_id: Some(target_id.to_owned()),
            });
        }
        Err("配对码需为 6 位数字，或粘贴完整的 vplib://pair?... 配对二维码内容".to_owned())
    }

    /// Removes a conflict after its chosen side has been persisted.
    pub fn remove_conflict(&mut self, book_id: u64) {
        self.pending_conflicts
            .retain(|conflict| conflict.book_id != book_id);
    }

    /// Returns a conflict by book id, if still pending.
    pub fn conflict(&self, book_id: u64) -> Option<&MergeConflict> {
        self.pending_conflicts
            .iter()
            .find(|conflict| conflict.book_id == book_id)
    }
}

/// Grouped device snapshot for rendering (Android phones/tablets first).
pub fn grouped_devices(devices: &[SyncDeviceInfo]) -> Vec<(&'static str, Vec<SyncDeviceInfo>)> {
    let mut android = Vec::new();
    let mut desktop = Vec::new();
    let mut other = Vec::new();
    for device in devices {
        if device.is_android() {
            android.push(device.clone());
        } else if device.is_desktop() {
            desktop.push(device.clone());
        } else {
            other.push(device.clone());
        }
    }
    let mut groups = Vec::new();
    if !android.is_empty() {
        groups.push(("Android 手机 / 平板", android));
    }
    if !desktop.is_empty() {
        groups.push(("电脑节点", desktop));
    }
    if !other.is_empty() {
        groups.push(("其他局域网设备", other));
    }
    groups
}

/// Parses the chosen side of a conflict into a concrete reading position.
pub fn conflict_position(
    conflict: &MergeConflict,
    side: ConflictSide,
) -> Option<ReadingPosition> {
    let value = match side {
        ConflictSide::Local => &conflict.local_value,
        ConflictSide::Remote => &conflict.remote_value,
    };
    parse_conflict_position(value)
}

/// User-facing summary for a `progress=...;chapter=...;offset=...;status=...`
/// conflict value.
pub fn position_summary(value: &str) -> String {
    let Some(position) = parse_conflict_position(value) else {
        return value.to_owned();
    };
    let percent = position.progress * 100.0;
    let status_label = match position.status.as_str() {
        "READING" => "在读",
        "FINISHED" => "已读完",
        _ => "未读",
    };
    format!(
        "进度 {:.1}% · 第 {} 章 · 字符偏移 {} · {}",
        percent, position.chapter_index, position.char_offset, status_label
    )
}

/// Rendered QR module matrix (true = dark module).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.width
            && y < self.width
            && self
                .modules
                .get(y * self.width + x)
                .copied()
                .unwrap_or(false)
    }
}

/// Encodes a pairing payload into a QR module matrix.
pub fn qr_matrix(payload: &str) -> Option<QrMatrix> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M).ok()?;
    let width = code.width();
    let modules: Vec<bool> = code
        .into_colors()
        .into_iter()
        .map(|color| matches!(color, QrColor::Dark))
        .collect();
    if width == 0 || modules.len() != width * width {
        return None;
    }
    Some(QrMatrix { width, modules })
}

fn format_pairing_code(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    if chars.len() == 6 {
        format!(
            "{} {}",
            chars[..3].iter().collect::<String>(),
            chars[3..].iter().collect::<String>()
        )
    } else {
        code.to_owned()
    }
}

fn draw_qr(ui: &mut egui::Ui, matrix: &QrMatrix, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, Color32::WHITE);
    let quiet = 2usize;
    let total = (matrix.width + quiet * 2) as f32;
    let cell = size / total;
    let dark = Color32::from_rgb(22, 17, 13);
    for y in 0..matrix.width {
        for x in 0..matrix.width {
            if matrix.is_dark(x, y) {
                let min = rect.min
                    + egui::vec2(
                        (x + quiet) as f32 * cell,
                        (y + quiet) as f32 * cell,
                    );
                let module_rect =
                    egui::Rect::from_min_size(min, egui::vec2(cell + 0.35, cell + 0.35));
                painter.rect_filled(module_rect, 0.0, dark);
            }
        }
    }
}

/// Renders the "附近设备与多端同步" panel and the conflict adjudication modal.
pub fn draw(
    ctx: &Context,
    open: bool,
    state: &mut SyncDialogState,
    actions: &mut Vec<SyncDialogAction>,
) {
    if open {
        draw_main_window(ctx, state, actions);
    }
    if !state.pending_conflicts.is_empty() {
        draw_conflict_modal(ctx, state, actions);
    }
}

fn draw_main_window(
    ctx: &Context,
    state: &mut SyncDialogState,
    actions: &mut Vec<SyncDialogAction>,
) {
    egui::Window::new("附近设备与多端同步")
        .id(Id::new("conilibrary_sync_dialog"))
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(720.0)
        .show(ctx, |ui| {
            ui.set_width(720.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("局域网多端同步").size(18.0).strong());
                ui.label(
                    RichText::new(format!("在线设备 {} 台", state.online_count())).weak(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭  Esc").clicked() {
                        actions.push(SyncDialogAction::Close);
                    }
                    if ui.button("刷新设备").clicked() {
                        actions.push(SyncDialogAction::RefreshDevices);
                    }
                });
            });
            ui.label(
                RichText::new(
                    "自动发现同一局域网内的 Android 手机/平板与电脑节点；配对后双向同步书目、阅读进度、书签、划线笔记与电子书文件。",
                )
                .weak(),
            );
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("conilibrary_sync_dialog_body")
                .max_height(460.0)
                .show(ui, |ui| {
                    draw_pairing_section(ui, state, actions);
                    ui.separator();
                    draw_devices_section(ui, state, actions);
                    ui.separator();
                    draw_policy_section(ui, state);
                    if let Some(error) = &state.last_error {
                        ui.add_space(6.0);
                        Frame::group(ui.style())
                            .fill(Color32::from_rgba_unmultiplied(70, 26, 22, 210))
                            .stroke(Stroke::new(
                                1.0_f32,
                                Color32::from_rgba_unmultiplied(230, 120, 105, 170),
                            ))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("操作失败：{error}"))
                                        .color(Color32::from_rgb(255, 170, 150)),
                                );
                            });
                    }
                    if let Some(report) = &state.last_report {
                        ui.add_space(6.0);
                        Frame::group(ui.style())
                            .fill(Color32::from_rgba_unmultiplied(38, 54, 38, 210))
                            .show(ui, |ui| {
                                ui.label(RichText::new("最近一次同步").strong());
                                ui.label(&report.summary);
                                ui.label(
                                    RichText::new(format!(
                                        "书目 {} 项 · 划线笔记 {} 项 · 书签 {} 项 · 文件 {} 个 · 发送 {} / 接收 {} 条增量",
                                        report.books_changed,
                                        report.notes_changed,
                                        report.bookmarks_changed,
                                        report.files_downloaded,
                                        report.entries_sent,
                                        report.entries_received
                                    ))
                                    .weak(),
                                );
                            });
                    }
                });
        });
}

fn draw_pairing_section(
    ui: &mut egui::Ui,
    state: &mut SyncDialogState,
    actions: &mut Vec<SyncDialogAction>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("本机配对码").strong());
        ui.label(RichText::new("让对端扫描二维码，或在选中本机后输入 6 位配对码").weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("刷新配对码").clicked() {
                actions.push(SyncDialogAction::RefreshPairing);
            }
        });
    });
    if let Some(offer) = state.pairing_offer.clone() {
        Frame::group(ui.style())
            .fill(Color32::from_rgba_unmultiplied(44, 32, 23, 190))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(matrix) = qr_matrix(&offer.qr_payload) {
                        draw_qr(ui, &matrix, 168.0);
                    } else {
                        ui.label("二维码生成失败，请直接使用 6 位配对码");
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("6 位配对码").weak());
                        ui.label(
                            RichText::new(format_pairing_code(&offer.code))
                                .size(32.0)
                                .monospace()
                                .strong()
                                .color(Color32::from_rgb(255, 205, 130)),
                        );
                        ui.add_space(4.0);
                        ui.label(format!(
                            "局域网地址：{}:{}",
                            offer.lan_ip, offer.port
                        ));
                        ui.label(
                            RichText::new(format!(
                                "证书指纹：{}",
                                preview_fingerprint(&offer.cert_fp)
                            ))
                            .weak()
                            .monospace(),
                        );
                        ui.label(
                            RichText::new(format!(
                                "配对码约 {} 秒内有效；对端需与本机处于同一局域网",
                                offer.expires_in_secs
                            ))
                            .weak(),
                        );
                    });
                });
            });
    } else {
        ui.label(RichText::new("正在生成配对二维码与 6 位配对码...").weak());
    }

    ui.add_space(6.0);
    ui.label(RichText::new("配对附近设备").strong());
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.pair_input)
                .hint_text("输入对端 6 位配对码，或粘贴对端配对二维码内容")
                .desired_width(520.0),
        );
        let syncing = state.syncing_device_id.is_some();
        if ui
            .add_enabled(!syncing && !state.pair_input.trim().is_empty(), egui::Button::new("配对"))
            .clicked()
        {
            let raw = state.pair_input.clone();
            match state.validate_pairing_input(&raw) {
                Ok(submission) => {
                    state.last_error = None;
                    actions.push(SyncDialogAction::PairPeer {
                        input: submission.input,
                        target_device_id: submission.target_device_id,
                    });
                }
                Err(message) => {
                    state.last_error = Some(message);
                }
            }
        }
    });
    if let Some(selected) = state
        .selected_device_id
        .as_deref()
        .and_then(|id| state.devices.iter().find(|device| device.device_id == id))
    {
        ui.label(
            RichText::new(format!(
                "当前选中：{}（{}）；也可直接粘贴对端二维码完整内容完成配对",
                selected.device_name,
                selected.kind_label()
            ))
            .weak(),
        );
    } else {
        ui.label(RichText::new("请先在下方选择要配对的设备，再输入该设备显示的 6 位配对码。").weak());
    }
}

fn preview_fingerprint(fp: &str) -> String {
    let trimmed = fp.trim();
    let preview: String = trimmed.chars().take(20).collect();
    if trimmed.chars().count() > 20 {
        format!("{preview}…")
    } else if preview.is_empty() {
        "未知".to_owned()
    } else {
        preview
    }
}

fn draw_devices_section(
    ui: &mut egui::Ui,
    state: &mut SyncDialogState,
    actions: &mut Vec<SyncDialogAction>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("发现的附近设备").strong());
        ui.label(RichText::new(format!("共 {} 台", state.devices.len())).weak());
    });
    if state.devices.is_empty() {
        ui.label(
            RichText::new("暂未发现附近设备。请确认对端已打开同步面板并与本机连接同一局域网，然后点击“刷新设备”。")
                .weak(),
        );
        return;
    }
    let groups = grouped_devices(&state.devices);
    for (group_label, devices) in groups {
        ui.add_space(4.0);
        ui.label(RichText::new(group_label).weak());
        for device in devices {
            let selected = state.selected_device_id.as_deref() == Some(device.device_id.as_str());
            let fill = if selected {
                Color32::from_rgba_unmultiplied(80, 58, 38, 180)
            } else {
                Color32::from_rgba_unmultiplied(38, 29, 22, 150)
            };
            Frame::group(ui.style()).fill(fill).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(selected, RichText::new(&device.device_name).strong())
                        .clicked()
                    {
                        state.selected_device_id = Some(device.device_id.clone());
                    }
                    ui.label(RichText::new(device.kind_label()).weak());
                    if device.online {
                        ui.label(
                            RichText::new("● 在线").color(Color32::from_rgb(96, 200, 120)),
                        );
                    } else {
                        ui.label(RichText::new("离线").weak());
                    }
                    if device.trusted {
                        ui.label(RichText::new("已配对").color(Color32::from_rgb(255, 205, 130)));
                    } else {
                        ui.label(RichText::new("未配对").weak());
                    }
                    ui.label(
                        RichText::new(format!("{}:{}", device.ip_address, device.port))
                            .monospace()
                            .weak(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let syncing_this =
                            state.syncing_device_id.as_deref() == Some(device.device_id.as_str());
                        let any_syncing = state.syncing_device_id.is_some();
                        let ready = device.trusted
                            && device.online
                            && !any_syncing
                            && device.socket_addr().is_some();
                        let label = if syncing_this {
                            "同步中..."
                        } else {
                            "立即同步"
                        };
                        if ui
                            .add_enabled(ready, egui::Button::new(label))
                            .clicked()
                        {
                            state.selected_device_id = Some(device.device_id.clone());
                            state.last_error = None;
                            actions.push(SyncDialogAction::StartSync {
                                peer_device_id: device.device_id.clone(),
                                policy: state.policy,
                            });
                        }
                    });
                });
                if !device.trusted {
                    ui.label(
                        RichText::new("尚未配对：在上方输入该设备显示的 6 位配对码或二维码内容")
                            .weak(),
                    );
                }
            });
        }
    }
}

fn draw_policy_section(ui: &mut egui::Ui, state: &mut SyncDialogState) {
    ui.label(RichText::new("阅读进度冲突策略").strong());
    ui.horizontal_wrapped(|ui| {
        for option in SyncPolicy::OPTIONS {
            if ui
                .selectable_label(state.policy == option, option.label())
                .clicked()
            {
                state.policy = option;
            }
        }
    });
    ui.label(RichText::new(state.policy.description()).weak());
}

fn draw_conflict_modal(
    ctx: &Context,
    state: &mut SyncDialogState,
    actions: &mut Vec<SyncDialogAction>,
) {
    let pending = state.pending_conflicts.clone();
    egui::Window::new("阅读进度冲突裁决")
        .id(Id::new("conilibrary_sync_conflicts"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(600.0)
        .show(ctx, |ui| {
            ui.set_width(600.0);
            ui.label(
                RichText::new(format!(
                    "发现 {} 项阅读进度分歧，请选择要保留的阅读位置：",
                    pending.len()
                ))
                .strong(),
            );
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("conilibrary_sync_conflicts_list")
                .max_height(360.0)
                .show(ui, |ui| {
                    for conflict in &pending {
                        Frame::group(ui.style())
                            .fill(Color32::from_rgba_unmultiplied(44, 32, 23, 200))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("《{}》", conflict.book_title))
                                        .strong(),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "本机（{}）：{}",
                                        conflict.local_device,
                                        position_summary(&conflict.local_value)
                                    ))
                                    .weak(),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "对端（{}）：{}",
                                        conflict.remote_device,
                                        position_summary(&conflict.remote_value)
                                    ))
                                    .weak(),
                                );
                                ui.horizontal(|ui| {
                                    if ui.button("采用本机阅读位置").clicked() {
                                        actions.push(SyncDialogAction::ResolveConflict {
                                            book_id: conflict.book_id,
                                            side: ConflictSide::Local,
                                        });
                                    }
                                    if ui.button("采用对端阅读位置").clicked() {
                                        actions.push(SyncDialogAction::ResolveConflict {
                                            book_id: conflict.book_id,
                                            side: ConflictSide::Remote,
                                        });
                                    }
                                });
                            });
                    }
                });
            ui.separator();
            if ui.button("稍后处理（暂保留最大进度）").clicked() {
                actions.push(SyncDialogAction::DeferConflicts);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use vplib_sync::merge_engine::MergeConflict;
    use vplib_sync::udp_fallback::PairingQrPayload;

    fn device(id: &str, name: &str, kind: &str, trusted: bool, online: bool) -> SyncDeviceInfo {
        SyncDeviceInfo {
            device_id: id.to_owned(),
            device_name: name.to_owned(),
            device_type: kind.to_owned(),
            ip_address: "192.168.1.20".to_owned(),
            port: 47891,
            cert_fp: "ab".repeat(32),
            trusted,
            online,
        }
    }

    fn conflict(book_id: u64) -> MergeConflict {
        MergeConflict {
            book_id,
            book_title: "同步冲突测试书".to_owned(),
            field_name: "progress".to_owned(),
            local_value: "progress=75.000000%;chapter=4;offset=880;status=READING".to_owned(),
            remote_value: "progress=25.000000%;chapter=1;offset=120;status=READING".to_owned(),
            local_device: "windows-desktop".to_owned(),
            remote_device: "android-pixel".to_owned(),
            local_updated_at: 1_700_000_300_000,
            remote_updated_at: 1_700_000_100_000,
        }
    }

    #[test]
    fn policy_options_map_to_merge_engine_policies() {
        assert_eq!(SyncPolicy::default(), SyncPolicy::MaxProgress);
        assert_eq!(
            SyncPolicy::MaxProgress.to_progress_policy(),
            ProgressPolicy::MaxProgress
        );
        assert_eq!(
            SyncPolicy::LatestReadTime.to_progress_policy(),
            ProgressPolicy::LatestReadTime
        );
        assert_eq!(
            SyncPolicy::AskUser.to_progress_policy(),
            ProgressPolicy::AskUser
        );
        for option in SyncPolicy::OPTIONS {
            assert!(!option.label().is_empty());
            assert!(!option.description().is_empty());
        }
    }

    #[test]
    fn pairing_input_accepts_qr_payload_or_code_with_selected_device() {
        let mut state = SyncDialogState::default();
        state.on_devices_updated(vec![device(
            "android-pixel",
            "Pixel 9",
            "android",
            false,
            true,
        )]);
        assert_eq!(state.selected_device_id.as_deref(), Some("android-pixel"));

        let qr_payload = PairingQrPayload::new(
            "192.168.1.20",
            47891,
            "ab".repeat(32),
            "654321",
        )
        .unwrap()
        .to_qr_string();
        let submission = state.validate_pairing_input(&format!("  {qr_payload}  ")).unwrap();
        assert_eq!(submission.input, qr_payload);
        assert!(submission.target_device_id.is_none());

        let submission = state.validate_pairing_input(" 123456 ").unwrap();
        assert_eq!(submission.input, "123456");
        assert_eq!(
            submission.target_device_id.as_deref(),
            Some("android-pixel")
        );

        assert!(state.validate_pairing_input("12345").is_err());
        assert!(state.validate_pairing_input("").is_err());
        state.selected_device_id = None;
        let err = state.validate_pairing_input("123456").unwrap_err();
        assert!(err.contains("选择"));
    }

    #[test]
    fn device_events_refresh_selection_online_count_and_groups() {
        let mut state = SyncDialogState::default();
        state.apply_event(&SyncEvent::DevicesUpdated {
            devices: vec![
                device("android-pixel", "Pixel 9", "android", true, true),
                device("win-2", "Windows 工作站", "windows", false, false),
                device("nas", "书房 NAS", "lan", true, true),
            ],
        });
        assert_eq!(state.online_count(), 2);
        assert_eq!(state.selected_device_id.as_deref(), Some("android-pixel"));

        state.selected_device_id = Some("win-2".to_owned());
        state.on_devices_updated(vec![device(
            "android-pixel",
            "Pixel 9",
            "android",
            true,
            true,
        )]);
        assert_eq!(state.selected_device_id.as_deref(), Some("android-pixel"));

        let groups = grouped_devices(&[
            device("win-2", "Windows 工作站", "windows", true, true),
            device("android-pixel", "Pixel 9", "android", true, true),
            device("nas", "书房 NAS", "lan", true, true),
        ]);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].0, "Android 手机 / 平板");
        assert_eq!(groups[1].0, "电脑节点");
        assert_eq!(groups[2].0, "其他局域网设备");
    }

    #[test]
    fn sync_report_queues_conflicts_and_conflict_helpers_parse_both_sides() {
        let mut state = SyncDialogState::default();
        state.syncing_device_id = Some("android-pixel".to_owned());
        let report = SyncReport {
            peer_device_id: "android-pixel".to_owned(),
            peer_device_name: "Pixel 9".to_owned(),
            conflicts: vec![conflict(9201)],
            summary: "同步完成，1 项冲突".to_owned(),
            succeeded: true,
            ..SyncReport::default()
        };
        state.apply_event(&SyncEvent::SyncFinished(report));
        assert!(state.syncing_device_id.is_none());
        assert!(state.last_report.is_some());
        assert_eq!(state.pending_conflicts.len(), 1);

        let pending = state.conflict(9201).unwrap().clone();
        let payload = "progress=75.000000%;chapter=4;offset=880;status=READING";
        let remote_payload = "progress=25.000000%;chapter=1;offset=120;status=READING";
        let local = conflict_position(&pending, ConflictSide::Local).unwrap();
        let remote = conflict_position(&pending, ConflictSide::Remote).unwrap();
        assert!((local.progress - 0.75).abs() < 1e-9);
        assert_eq!(local.chapter_index, 4);
        assert!((remote.progress - 0.25).abs() < 1e-9);
        assert_eq!(remote.char_offset, 120);
        assert!(position_summary(payload).contains("75.0%"));
        assert!(position_summary(remote_payload).contains("25.0%"));

        state.remove_conflict(9201);
        assert!(state.pending_conflicts.is_empty());
    }

    #[test]
    fn operation_failed_clears_busy_for_sync_and_keeps_message() {
        let mut state = SyncDialogState::default();
        state.syncing_device_id = Some("android-pixel".to_owned());
        state.on_operation_failed("同步", "连接超时");
        assert!(state.syncing_device_id.is_none());
        assert_eq!(state.last_error.as_deref(), Some("同步：连接超时"));
    }

    #[test]
    fn qr_matrix_encodes_pairing_payload_with_scannable_dark_modules() {
        let payload = PairingQrPayload::new(
            "192.168.1.20",
            47891,
            "ab".repeat(32),
            "123456",
        )
        .unwrap()
        .to_qr_string();
        let matrix = qr_matrix(&payload).expect("QR payload encodes");
        assert!(matrix.width >= 21);
        assert_eq!(matrix.modules.len(), matrix.width * matrix.width);
        assert!(matrix.modules.iter().any(|dark| *dark));
        assert!(matrix.is_dark(0, 0), "top-left finder pattern is dark");
    }

    #[test]
    fn pairing_offer_event_stores_offer_for_rendering() {
        let mut state = SyncDialogState::default();
        let offer = PairingOfferInfo {
            session_id: "session-1".to_owned(),
            code: "123456".to_owned(),
            qr_payload: "vplib://pair?ip=127.0.0.1&port=47891".to_owned(),
            lan_ip: "127.0.0.1".to_owned(),
            port: 47891,
            cert_fp: "ab".repeat(32),
            expires_in_secs: 120,
        };
        state.apply_event(&SyncEvent::PairingOfferReady(offer.clone()));
        assert_eq!(state.pairing_offer, Some(offer));
        assert_eq!(format_pairing_code("123456"), "123 456");
    }
}
