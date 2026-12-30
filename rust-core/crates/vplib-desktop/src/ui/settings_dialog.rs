//! Settings overlay showing where desktop user data is stored.
//!
//! Read-only: the dialog only displays the resolved paths for the SQLite
//! database, imported ebook copies, thumbnails, sync certificates and JSON
//! preference files. It never deletes or rewrites any user data.

use std::path::PathBuf;

use egui::{Align2, Context, RichText};
use vplib_renderer::MaterialPreset;

/// Resolved on-disk locations of every desktop user-data artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLocations {
    pub data_root: String,
    pub database: String,
    pub books_dir: String,
    pub covers_dir: String,
    pub reader_cache_dir: String,
    pub certs_dir: String,
    pub reader_settings: String,
    pub window_state: String,
}

impl Default for StorageLocations {
    fn default() -> Self {
        let database = crate::db::default_db_path();
        let root = database
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let appdata_root = crate::window_state::default_state_path()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| root.clone());
        Self {
            data_root: root.display().to_string(),
            database: database.display().to_string(),
            books_dir: root.join("books").display().to_string(),
            covers_dir: root.join("covers").display().to_string(),
            reader_cache_dir: crate::ui::paths::default_reader_cache_dir()
                .display()
                .to_string(),
            certs_dir: root.join("certs").display().to_string(),
            reader_settings: crate::ui::paths::default_reader_settings_path()
                .display()
                .to_string(),
            window_state: appdata_root
                .join(crate::window_state::WINDOW_STATE_FILE)
                .display()
                .to_string(),
        }
    }
}

/// Labels the bundled default font in the ConiLibrary UI font picker.
pub const BUNDLED_UI_FONT_LABEL: &str = "文津宋体（内置）";

/// Actions emitted by the settings dialog for the host to apply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsDialogOutcome {
    pub material_preset: Option<MaterialPreset>,
    /// `Some(None)` selects the bundled default font, `Some(Some(family))`
    /// selects an installed system family, `None` means no change.
    pub ui_font_family: Option<Option<String>>,
}

/// Draws the user-data location settings window while `open` is true.
///
/// Returns newly selected material/font choices; the host applies the
/// material switch asynchronously and persists the UI font preference.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    ctx: &Context,
    open: &mut bool,
    locations: &StorageLocations,
    material_preset: MaterialPreset,
    material_bake_pending: bool,
    ui_font_family: Option<&str>,
    available_fonts: &[String],
) -> SettingsDialogOutcome {
    if !*open {
        return SettingsDialogOutcome::default();
    }
    let mut is_open = true;
    let mut close_clicked = false;
    let mut outcome = SettingsDialogOutcome::default();
    egui::Window::new("设置 · 用户数据位置")
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .open(&mut is_open)
        .show(ctx, |ui| {
            ui.label("导入的电子书会复制到 books 目录，数据库保存书籍元数据、阅读进度、书签与笔记。");
            ui.label("导入时按 BLAKE3 内容哈希去重，同一本书重复导入会自动跳过。");
            ui.add_space(8.0);
            ui.label(RichText::new("材质档位（3D 书架 / 书脊）").strong());
            ui.horizontal(|ui| {
                for preset in MaterialPreset::all() {
                    if ui
                        .selectable_label(material_preset == preset, preset.label())
                        .clicked()
                        && material_preset != preset
                    {
                        outcome.material_preset = Some(preset);
                    }
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new("界面字体").strong());
            let current_label = ui_font_family.unwrap_or(BUNDLED_UI_FONT_LABEL);
            egui::ComboBox::from_id_salt("conilibrary_ui_font")
                .width(280.0)
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(ui_font_family.is_none(), BUNDLED_UI_FONT_LABEL)
                        .clicked()
                    {
                        outcome.ui_font_family = Some(None);
                    }
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for family in available_fonts {
                                let selected = ui_font_family == Some(family.as_str());
                                if ui.selectable_label(selected, family).clicked() {
                                    outcome.ui_font_family = Some(Some(family.clone()));
                                }
                            }
                        });
                });
            ui.label(
                RichText::new("选择已安装的 Windows 字体作为界面字体；不可用时自动回退内置文津宋体。")
                    .small(),
            );
            ui.add_space(8.0);
            if material_bake_pending {
                ui.label(
                    RichText::new("正在后台准备材质纹理，画面继续使用当前档位，完成后无缝替换。")
                        .small(),
                );
            } else {
                ui.label(
                    RichText::new("切换在后台完成，不阻塞首帧；纯色极速不烘焙也不写缓存。")
                        .small(),
                );
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    let rows = [
                        ("数据根目录", &locations.data_root),
                        ("数据库（元数据/进度/笔记）", &locations.database),
                        ("导入的电子书文件", &locations.books_dir),
                        ("书籍封面缩略图", &locations.covers_dir),
                        ("阅读解析缓存（可安全删除重建）", &locations.reader_cache_dir),
                        ("多端同步证书", &locations.certs_dir),
                        ("阅读器设置", &locations.reader_settings),
                        ("窗口状态", &locations.window_state),
                    ];
                    for (label, path) in rows {
                        ui.label(egui::RichText::new(label).strong());
                        ui.add(
                            egui::Label::new(egui::RichText::new(path).monospace()).wrap(),
                        );
                        ui.add_space(6.0);
                    }
                });
            ui.add_space(4.0);
            if ui.button("关闭").clicked() {
                close_clicked = true;
            }
        });
    if close_clicked {
        is_open = false;
    }
    *open = is_open;
    outcome
}
