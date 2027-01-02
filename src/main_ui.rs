//! Main-window presentation only. Business state and frame/input arbitration stay in `main.rs`.

use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub wide: bool,
    pub padding: f32,
    pub gap: f32,
}

impl Layout {
    pub fn new(width: f32, height: f32) -> Self {
        let dense = width < 800.0 || height < 600.0;
        Self {
            wide: width >= 800.0,
            padding: if dense { 12.0 } else { 16.0 },
            // Short windows also need room for Windows' taller native text metrics.
            // Tighten only the workspace gaps, not controls or the fixed 64px image rows.
            gap: if height < 600.0 {
                4.0
            } else if dense {
                8.0
            } else {
                12.0
            },
        }
    }
}

// Geometry observation is test-only; production has no stored layout or scroll state here.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) struct ScrollProbe {
    pub response: cpui::Response,
    pub viewport: Rect,
    pub metrics: cpui::ScrollMetrics,
}

#[cfg(test)]
impl ScrollProbe {
    fn read(ui: &mut Ui<'_>, response: &cpui::Response) -> Option<Self> {
        Some(Self {
            response: *response,
            viewport: ui.scroll_viewport(response)?,
            metrics: ui.scroll_metrics(response)?,
        })
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct Probe {
    pub settings: Option<ScrollProbe>,
    pub queue: Option<ScrollProbe>,
}

impl AnyPicApp {
    pub(super) fn main_header_ui(&mut self, ui: &mut Ui<'_>, busy: bool) {
        ui.row().w_fill().items_center().gap(12).children(|ui| {
            ui.heading("AnyPic").w_fill().tooltip(self.header_hint());
            ui.row().gap(8).items_center().children(|ui| {
                let shooting = !matches!(self.shot, ShotPhase::Idle);
                if ui.key("capture-open", |ui| {
                    ui.button("截图")
                        .outline()
                        .disabled(busy || shooting)
                        .tooltip(self.shot_button_tooltip())
                        .clicked()
                }) {
                    self.start_capture(ui);
                }
                if ui.key("add-images", |ui| {
                    ui.button("添加图片…").outline().disabled(busy).clicked()
                }) {
                    let dialog = FileDialog::open_files()
                        .title("添加图片")
                        .filter("图片 (JPEG / PNG)", &["jpg", "jpeg", "png"]);
                    ui.show_file_dialog(ADD_DIALOG, dialog);
                }
                let frame_label = if self.frame_enabled {
                    "美化：开"
                } else {
                    "美化…"
                };
                if ui.key("frame-open", |ui| {
                    ui.button(frame_label)
                        .outline()
                        .w(90)
                        .disabled(busy || shooting)
                        .tooltip("设置纯色背景、留白、圆角和边框；仅作用于处理后的复制 / 导出")
                        .clicked()
                }) && self.open_frame_settings()
                {
                    ui.open_dialog(FRAME_DIALOG);
                }
            });
        });
    }

    pub(super) fn main_settings_ui(&mut self, ui: &mut Ui<'_>, layout: Layout, busy: bool) {
        // The hierarchy is identical on both sides of the breakpoint. Only sizing/direction
        // changes, so the parent-scoped keys of editors and scroll areas remain stable.
        let mut panel = ui.column().gap(8);
        if layout.wide {
            panel = panel.w(232).h_fill();
        } else {
            panel = panel.w_fill();
        }
        panel.children(|ui| {
            ui.key("processing-settings", |ui| {
                let theme = ui.theme();
                let mut scroll = ui
                    .scroll()
                    .w_fill()
                    .p(if layout.wide { 12 } else { 8 })
                    .gap(8)
                    .bg(theme.surface)
                    .border(1, theme.border)
                    .rounded(theme.radius_lg)
                    .disabled(busy);
                if layout.wide {
                    scroll = scroll.h_fill();
                } else {
                    scroll = scroll.max_h(112);
                }
                let (_, _area) = scroll.children_with_response(|ui| {
                    if layout.wide {
                        ui.text("处理设置").text_sm().font_medium().muted();
                    }
                    ui.key("processing-fields", |ui| {
                        self.processing_fields_ui(ui, layout.wide, busy);
                    });
                    if self.target_choice == TargetChoice::Custom {
                        ui.key("custom-target-editor", |ui| {
                            self.custom_target_ui(ui, busy);
                        });
                    }
                    ui.key("export-destination", |ui| {
                        self.export_destination_ui(ui, layout.wide, busy);
                    });
                });
                #[cfg(test)]
                {
                    self.layout_probe.settings = ScrollProbe::read(ui, &_area);
                }
            });
            ui.key("application-settings", |ui| {
                self.application_settings_ui(ui, layout.wide);
            });
        });
    }

    fn processing_fields_ui(&mut self, ui: &mut Ui<'_>, wide: bool, busy: bool) {
        let mut fields = ui.column().w_fill().gap(8);
        if !wide {
            fields = fields.flex_row().items_start();
        }
        fields.children(|ui| {
            ui.key("format-field", |ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    let hint = if self.frame_enabled {
                        frame_format_hint(self.format)
                    } else {
                        format_hint(self.format)
                    };
                    ui.text("输出格式").text_sm().muted().tooltip(hint);
                    ui.key("output-format", |ui| {
                        ui.select(&mut self.format, FORMAT_OPTIONS)
                            .w_fill()
                            .aria_label("输出格式")
                            .tooltip(hint)
                            .disabled_options(&[OutputFormat::Webp])
                            .disabled(busy);
                    });
                });
            });
            ui.key("resize-field", |ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text("缩放").text_sm().muted();
                    ui.key("resize-edge", |ui| {
                        ui.select(&mut self.resize_edge, RESIZE_OPTIONS)
                            .w_fill()
                            .aria_label("缩放")
                            .disabled(busy);
                    });
                });
            });
            ui.key("target-field", |ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text("目标体积").text_sm().muted();
                    let before = self.target_choice;
                    ui.key("target-choice", |ui| {
                        ui.select(&mut self.target_choice, TARGET_OPTIONS)
                            .w_fill()
                            .aria_label("目标体积")
                            .disabled(busy);
                    });
                    if before != self.target_choice {
                        self.select_target(self.target_choice);
                    }
                });
            });
        });
    }

    fn custom_target_ui(&mut self, ui: &mut Ui<'_>, busy: bool) {
        ui.column().w_fill().gap(4).children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let submitted = ui.key("custom-target-input", |ui| {
                    ui.text_input(&mut self.custom_target_input)
                        .placeholder("正整数")
                        .aria_label("自定义目标 KB")
                        .w_fill()
                        .disabled(busy)
                        .submitted()
                });
                ui.text("KB").text_sm().muted();
                let apply = ui.key("custom-target-apply", |ui| {
                    ui.button("应用").outline().small().disabled(busy).clicked()
                });
                if submitted || apply {
                    self.apply_custom_target();
                }
            });
            let current = if self.target_kib == 0 {
                "当前：关闭".to_owned()
            } else {
                format!("当前：{} KB", self.target_kib)
            };
            ui.text(current)
                .text_sm()
                .muted()
                .tooltip("应用或按 Enter 后生效；1 KB = 1024 字节");
            if let Some(error) = &self.custom_target_error {
                let danger = ui.theme().danger;
                ui.text(error).text_sm().text_color(danger).w_fill();
            }
        });
    }

    fn export_destination_ui(&mut self, ui: &mut Ui<'_>, wide: bool, busy: bool) {
        ui.column().w_fill().gap(6).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("导出到")
                    .text_sm()
                    .muted()
                    .tooltip("原图旁或指定文件夹；文件名加 -anypic，不覆盖原图");
                ui.key("export-location", |ui| {
                    ui.segmented(&mut self.dest_kind).small().children(|group| {
                        group.item(DestKind::Beside, "原图旁");
                        group.item(DestKind::Folder, "指定文件夹");
                    });
                });
            });
            if self.dest_kind == DestKind::Folder {
                let mut folder = ui.column().w_fill().gap(4);
                if !wide {
                    folder = folder.flex_row().items_center().gap(8);
                }
                folder.children(|ui| {
                    if ui.key("export-folder-picker", |ui| {
                        ui.button("选择文件夹…")
                            .outline()
                            .small()
                            .disabled(busy)
                            .clicked()
                    }) {
                        let dialog = FileDialog::open_folder().title("选择导出文件夹");
                        ui.show_file_dialog(EXPORT_DIR_DIALOG, dialog);
                    }
                    let path = self
                        .dest_folder
                        .as_ref()
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_else(|| "尚未选择".to_owned());
                    ui.text(&path)
                        .text_sm()
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(&path);
                });
            }
        });
    }

    fn application_settings_ui(&mut self, ui: &mut Ui<'_>, wide: bool) {
        ui.column().w_fill().gap(8).children(|ui| {
            if wide {
                ui.text("应用行为").text_sm().font_medium().muted();
            }
            ui.key("screenshot-settings", |ui| {
                let mut shots = ui.column().w_fill().gap(8);
                if !wide {
                    shots = shots.flex_row().items_center().gap(16);
                }
                shots.children(|ui| {
                    ui.key("shot-shortcut-setting", |ui| {
                        let mut setting = ui.column().gap(4);
                        if !wide {
                            setting = setting.flex_row().items_center().gap(8);
                        }
                        setting.children(|ui| {
                            let shortcut = self.shot_shortcut;
                            let tip = if self.shot_shortcut_enabled {
                                format!(
                                    "在任何窗口按 {shortcut} 都能开始截图；关闭后不再注册全局快捷键"
                                )
                            } else {
                                "已关闭：不注册全局快捷键，右上角「截图」按钮照常可用".to_owned()
                            };
                            let changed = ui.key("shot-shortcut-toggle", |ui| {
                                ui.switch(&mut self.shot_shortcut_enabled, "启用截图快捷键")
                                    .disabled(!matches!(self.shot, ShotPhase::Idle))
                                    .tooltip(tip)
                                    .changed()
                            });
                            if changed {
                                self.shot_shortcut_switched(open_shot_shortcut, ui.waker());
                            }
                            ui.row().gap(6).items_center().children(|ui| {
                                self.shortcut_recorder_ui(ui, wide);
                            });
                        });
                    });
                    ui.key("shot-copy-setting", |ui| {
                        if ui.key("shot-copy-toggle", |ui| {
                            ui.switch(&mut self.shot_copy_to_clipboard, "截图后复制到剪贴板")
                                .tooltip(
                                    "截图保存并加入队列后，把这张 PNG 放到系统剪贴板，可以直接粘贴",
                                )
                                .changed()
                        }) {
                            self.save_prefs();
                        }
                    });
                });
            });
            ui.key("startup-setting", |ui| {
                self.startup_settings_ui(ui, wide);
            });
        });
    }

    pub(super) fn main_queue_ui(&mut self, ui: &mut Ui<'_>) {
        let visible = self.queue_view.visible_indices(self.queue_facts());
        let busy = self.busy();
        let hovering = ui.files_hovering();
        if self.items.is_empty() {
            let border = ui.theme().border;
            ui.column()
                .fill()
                .p(16)
                .items_center()
                .justify_center()
                .gap(6)
                .rounded(10)
                .border(1, border)
                .border_dashed()
                .children(|ui| {
                    if hovering {
                        ui.text("松开鼠标，把图片 / 文件夹加入队列").font_medium();
                    } else {
                        ui.text("把图片或文件夹拖到这里").font_medium();
                        ui.text(self.empty_hint())
                            .text_sm()
                            .muted()
                            .w_fill()
                            .text_align(cpui::Align::Center);
                    }
                });
        } else {
            ui.card().fill().p(12).gap(8).children(|ui| {
                if hovering {
                    ui.text("松开鼠标，把新文件加入队列").text_sm().muted();
                }
                let mut actions = Vec::new();
                {
                    let items = &self.items;
                    let copying = self.copying_item();
                    if visible.is_empty() {
                        ui.column()
                            .fill()
                            .items_center()
                            .justify_center()
                            .gap(6)
                            .children(|ui| {
                                ui.text("没有匹配图片").font_medium();
                                ui.text("调整文件名搜索或状态筛选；队列中的图片没有被移出。")
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .text_align(cpui::Align::Center);
                            });
                    } else {
                        ui.key("queue-list", |ui| {
                            let _area = ui
                                .list(visible.len())
                                .row_height(ROW_HEIGHT)
                                .fill()
                                .row_key(|view_index| items[visible[view_index]].id)
                                .show(|ui, view_index| {
                                    let item = &items[visible[view_index]];
                                    let selected = self.queue_view.is_selected(item.id);
                                    if let Some(action) =
                                        item_row(ui, item, selected, busy, copying)
                                    {
                                        actions.push(action);
                                    }
                                });
                            #[cfg(test)]
                            {
                                self.layout_probe.queue = ScrollProbe::read(ui, &_area);
                            }
                        });
                    }
                }
                // Apply stable-ID actions only after the virtual list releases its row borrow.
                for action in actions {
                    if self.modal_active() {
                        break;
                    }
                    match action {
                        RowAction::Select(id, selected) => {
                            self.queue_view.set_selected(id, selected);
                            ui.request_repaint();
                        }
                        RowAction::Preview(id) => {
                            if self.open_preview(id) {
                                self.modal_frame = Some(ui.elapsed());
                            }
                        }
                        RowAction::Copy(id) => {
                            self.start_delivery_copy(id, ui.waker());
                        }
                        RowAction::Retry(id) => {
                            self.start_compress_scope(CompressScope::FailedItem(id), ui.waker());
                        }
                        RowAction::Remove(id) => {
                            self.remove_item(id);
                        }
                    }
                }
            });
        }
    }

    pub(super) fn main_footer_ui(&mut self, ui: &mut Ui<'_>, modal_blocked: bool) {
        // Header/list callbacks may have just started work or opened a dialog.
        let busy = self.busy();
        let modal_blocked = modal_blocked || self.modal_active();
        ui.column().w_fill().gap(8).disabled(modal_blocked).children(|ui| {
            ui.key("delivery-feedback", |ui| {
                ui.row().w_fill().h(20).gap(8).items_center().children(|ui| {
                    if let Stage::Compressing { total, remaining, .. } = &self.stage {
                        let fraction = (total - remaining) as f64 / (*total).max(1) as f64;
                        ui.progress(fraction).w(112);
                    }
                    if let Some(notice) = &self.notice {
                        let (message, warning) = match notice {
                            Notice::Info(message) => (message, false),
                            Notice::Warn(message) => (message, true),
                        };
                        let danger = ui.theme().danger;
                        let text = ui.text(message).text_sm().w_fill().truncate().tooltip(message);
                        if warning { text.text_color(danger); } else { text.muted(); }
                    }
                });
            });
            let summary = self.footer_summary();
            let pending = self.pending_count();
            let failed = self.failed_count();
            let can_export = self.can_deliver_export();
            let has_items = !self.items.is_empty();
            let label = match &self.stage {
                Stage::Compressing { .. } => "处理中…",
                Stage::Exporting { .. } => "导出中…",
                _ => "导出全部",
            };
            ui.key("delivery-actions", |ui| {
                ui.row().w_fill().h(40).items_center().gap(12).children(|ui| {
                    ui.text(&summary).text_sm().muted().w_fill().truncate().tooltip(&summary);
                    ui.row().gap(8).items_center().children(|ui| {
                        if failed > 0 && ui.key("retry-failed", |ui| {
                            ui.button(format!("重试失败（{failed}）"))
                                .outline().small().disabled(busy).clicked()
                        }) {
                            self.start_compress_scope(CompressScope::Failed, ui.waker());
                        }
                        if pending > 0 && ui.key("compress-all", |ui| {
                            ui.button("压缩全部").outline().small().disabled(busy)
                                .tooltip("仅处理全队列，不复制或导出；也可直接点击导出全部")
                                .clicked()
                        }) {
                            self.start_compress(ui.waker());
                        }
                        if has_items && !busy && ui.key("clear-queue", |ui| {
                            ui.button("清空").ghost().small().clicked()
                        }) {
                            self.clear_queue();
                        }
                        if ui.key("primary-action", |ui| {
                            ui.button(label).primary().large().w(132)
                                .tooltip("导出完整队列，不受搜索、筛选或当前选择限制；未完成项先处理")
                                .disabled(busy || !can_export).loading(busy).clicked()
                        }) {
                            self.start_export(ui.waker());
                        }
                    });
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{
        batch_click, batch_frame, batch_ui_fixture, labeled_control_rect, save_offscreen_qa_frame,
    };

    fn fixture(tag: &str) -> (PathBuf, AnyPicApp) {
        let (dir, mut app, _) = batch_ui_fixture(tag);
        app.startup = startup::Controller::with_backend(startup::test_support::FakeBackend::new(
            startup::Status::Off,
        ));
        startup::test_support::finish(&mut app.startup);
        (dir, app)
    }

    fn theme(dark: bool) -> cpui::Theme {
        let mut theme = if dark {
            cpui::Theme::dark()
        } else {
            cpui::Theme::light()
        };
        theme.motion = 0.0;
        theme
    }

    fn frame(ctx: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut AnyPicApp) {
        // Responses/scroll metrics describe the preceding layout; settle real native UI passes.
        for _ in 0..3 {
            assert!(batch_frame(ctx, target, app).clipboard_image.is_none());
            startup::test_support::finish(&mut app.startup);
        }
    }

    fn save(name: &str, target: &cpui::Offscreen) {
        save_offscreen_qa_frame("ANYPIC_LAYOUT_SNAPSHOTS", name, target);
    }

    fn has_control(ctx: &cpui::Context, label: &str) -> bool {
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label))
    }

    fn has_value(ctx: &cpui::Context, value: &str) -> bool {
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, node)| node.value() == Some(value))
    }

    fn assert_inside(inner: Rect, outer: Rect, name: &str) {
        assert!(
            inner.w > 0.0
                && inner.h > 0.0
                && inner.x >= outer.x - 0.5
                && inner.y >= outer.y - 0.5
                && inner.x + inner.w <= outer.x + outer.w + 0.5
                && inner.y + inner.h <= outer.y + outer.h + 0.5,
            "{name}: {inner:?} outside {outer:?}"
        );
    }

    fn grow_queue(app: &mut AnyPicApp) {
        while app.items.len() < queue::MAX_BATCH {
            let index = app.items.len();
            let id = app.next_id;
            app.next_id += 1;
            app.items.push(Item {
                id,
                path: PathBuf::from(format!("synthetic-shot-{index}.png")),
                name: String::new(),
                original_bytes: 128,
                status: Status::Pending,
                exported: Exported::No,
                thumb: Thumb::Failed,
            });
        }
        for (index, item) in app.items.iter_mut().enumerate() {
            item.name = format!("synthetic-shot-{index:03}.png");
        }
    }

    fn scroll(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        area: Rect,
        amount: f32,
    ) {
        ctx.input.pointer = Some((area.x + area.w / 2.0, area.y + area.h / 2.0));
        ctx.input.scroll = amount;
        frame(ctx, target, app);
    }

    #[test]
    fn layout_breakpoint_depends_on_width_not_aspect_ratio() {
        for (width, height, wide) in [
            (640.0, 800.0, false),
            (980.0, 520.0, true),
            (799.0, 680.0, false),
            (800.0, 520.0, true),
        ] {
            assert_eq!(Layout::new(width, height).wide, wide);
        }
        assert_eq!(Layout::new(860.0, 680.0).padding, 16.0);
        assert_eq!(Layout::new(980.0, 520.0).padding, 12.0);
        assert_eq!(Layout::new(640.0, 520.0).gap, 4.0);
        assert_eq!(Layout::new(980.0, 520.0).gap, 4.0);
        assert_eq!(Layout::new(640.0, 800.0).gap, 8.0);
        assert_eq!(Layout::new(860.0, 680.0).gap, 12.0);
    }

    #[test]
    fn layout_workspaces_keep_two_rows_and_controls_in_bounds() {
        for (width, height) in [
            (640.0, 520.0),
            (860.0, 680.0),
            (640.0, 800.0),
            (980.0, 520.0),
            (799.0, 520.0),
            (800.0, 520.0),
        ] {
            for dark in [false, true] {
                for dpp in [1.0, 2.0] {
                    let name = format!(
                        "layout-{width}x{height}-{}-{dpp}x",
                        if dark { "dark" } else { "light" }
                    );
                    let (dir, mut app) = fixture(&name);
                    let mut ctx = cpui::Context::new(theme(dark));
                    let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
                    frame(&mut ctx, &mut target, &mut app);
                    let window = Rect::new(0.0, 0.0, width, height);
                    let settings = app.layout_probe.settings.unwrap();
                    let queue = app.layout_probe.queue.unwrap();
                    assert_inside(settings.viewport, window, &name);
                    assert_inside(queue.viewport, window, &name);
                    assert!(
                        queue.metrics.viewport >= 2.0 * ROW_HEIGHT,
                        "{name}: expected two complete 64px rows, got {queue:?}"
                    );
                    for label in [
                        "截图",
                        "添加图片…",
                        "美化…",
                        "输出格式",
                        "缩放",
                        "目标体积",
                        "启用截图快捷键",
                        "截图后复制到剪贴板",
                        "开机启动",
                        "搜索队列文件名",
                        "全选当前可见结果",
                        "导出全部",
                    ] {
                        assert_inside(
                            labeled_control_rect(&ctx, label),
                            window,
                            &format!("{name}: {label}"),
                        );
                    }
                    for item in &app.items[..2] {
                        let thumbnail =
                            labeled_control_rect(&ctx, &format!("缩略图：{}", item.name));
                        assert_inside(
                            Rect::new(thumbnail.x, thumbnail.y - 8.0, thumbnail.w, ROW_HEIGHT),
                            queue.viewport,
                            &format!("{name}: complete row {}", item.id),
                        );
                    }
                    let startup = labeled_control_rect(&ctx, "开机启动");
                    let export = labeled_control_rect(&ctx, "导出全部");
                    assert!(
                        queue.viewport.y + queue.viewport.h <= export.y - 28.0,
                        "{name}: queue overlaps feedback"
                    );
                    if Layout::new(width, height).wide {
                        assert!((settings.response.rect().w - 232.0).abs() < 0.5, "{name}");
                        assert!(
                            queue.viewport.x
                                >= settings.response.rect().x + settings.response.rect().w,
                            "{name}"
                        );
                        assert!(
                            startup.y >= settings.response.rect().y + settings.response.rect().h,
                            "{name}"
                        );
                        assert!(
                            startup.x + startup.w <= settings.response.rect().x + 232.5,
                            "{name}"
                        );
                    } else {
                        assert!(settings.response.rect().h <= 112.5, "{name}");
                        assert!(
                            startup.y >= settings.response.rect().y + settings.response.rect().h,
                            "{name}"
                        );
                        assert!(queue.viewport.y >= startup.y + startup.h, "{name}");
                    }
                    assert!(!has_control(&ctx, "取消选择"));
                    assert!(!has_control(&ctx, "移出所选 0"));
                    save(&name, &target);
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
        }
    }

    #[test]
    fn layout_selection_actions_are_conditional_and_hidden_scope_is_explicit() {
        for width in [640.0, 860.0] {
            let (dir, mut app) = fixture(&format!("layout-selection-{width}"));
            let mut ctx = cpui::Context::new(theme(false));
            let mut target = cpui::Offscreen::new(width, 680.0, 1.0).unwrap();
            frame(&mut ctx, &mut target, &mut app);
            let first_id = app.items[0].id;
            let second_id = app.items[1].id;
            for label in [
                "压缩所选 0",
                "重试所选 0",
                "导出所选 0",
                "移出所选 0",
                "取消选择",
            ] {
                assert!(!has_control(&ctx, label));
            }
            batch_click(&mut ctx, &mut target, &mut app, "选择 source.png");
            frame(&mut ctx, &mut target, &mut app);
            assert!(has_control(&ctx, "导出所选 1"));
            assert!(has_control(&ctx, "移出所选 1"));
            assert!(has_control(&ctx, "取消选择"));
            app.queue_view.set_filter(queue_view::Filter::Pending);
            app.queue_view.set_selected(first_id, true);
            app.queue_view.set_selected(second_id, true);
            frame(&mut ctx, &mut target, &mut app);
            assert!(has_value(&ctx, "已选 2 · 隐藏 1"));
            assert!(has_control(&ctx, "导出所选 2"));
            assert!(has_control(&ctx, "压缩所选 1"));
            assert!(has_control(&ctx, "导出全部"));
            assert!(!has_control(&ctx, "导出 2"));
            save(&format!("layout-hidden-selection-{width}"), &target);
            batch_click(&mut ctx, &mut target, &mut app, "取消选择");
            frame(&mut ctx, &mut target, &mut app);
            assert!(app.queue_view.selected_ids().is_empty());
            assert!(!has_control(&ctx, "移出所选 2"));
            assert!(app.items.len() == 6 && !app.busy());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn layout_empty_and_zero_match_views_have_no_management_actions() {
        for empty in [false, true] {
            let (dir, mut app) = fixture(&format!("layout-empty-{empty}"));
            if empty {
                app.clear_queue();
            } else {
                app.queue_view.set_query("no-such-file");
            }
            let mut ctx = cpui::Context::new(theme(false));
            let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
            frame(&mut ctx, &mut target, &mut app);
            assert!(app.layout_probe.queue.is_none());
            assert!(has_value(
                &ctx,
                if empty {
                    "把图片或文件夹拖到这里"
                } else {
                    "没有匹配图片"
                }
            ));
            assert!(!has_control(&ctx, "取消选择"));
            assert!(!has_control(&ctx, "移出所选 0"));
            assert_eq!(has_control(&ctx, "全选当前可见结果"), !empty);
            assert_inside(
                labeled_control_rect(&ctx, "导出全部"),
                Rect::new(0.0, 0.0, 640.0, 520.0),
                "empty export",
            );
            assert_eq!(app.items.len(), if empty { 0 } else { 6 });
            save(
                if empty {
                    "layout-empty"
                } else {
                    "layout-zero-matches"
                },
                &target,
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn layout_long_settings_errors_and_progress_keep_a_row_and_fixed_footer() {
        for (width, height, dark, dpp) in [(640.0, 520.0, false, 1.0), (860.0, 680.0, true, 2.0)] {
            let (dir, mut app) = fixture(&format!("layout-combination-{width}"));
            let mut ctx = cpui::Context::new(theme(dark));
            let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
            frame(&mut ctx, &mut target, &mut app);
            let footer_before = labeled_control_rect(&ctx, "导出全部");
            app.select_target(TargetChoice::Custom);
            app.custom_target_input = "0".to_owned();
            assert!(!app.apply_custom_target());
            app.dest_kind = DestKind::Folder;
            let folder = dir.join("很长的导出文件夹/".repeat(16));
            app.dest_folder = Some(folder.clone());
            app.checked_folder = Some((folder, true)); // Controlled metadata, not a real folder lookup.
            let diagnostic = format!("无法开机启动：{}", "请检查安装位置与系统授权；".repeat(40));
            app.startup =
                startup::Controller::with_backend(startup::test_support::FakeBackend::new(
                    startup::Status::Unavailable(diagnostic.clone()),
                ));
            startup::test_support::finish(&mut app.startup);
            app.last_settings = app.settings();
            for item in &app.items {
                app.queue_view.set_selected(item.id, true);
            }
            let notice = format!(
                "处理失败：{}",
                "错误说明不能挤走图片队列和导出按钮。".repeat(40)
            );
            app.notice = Some(Notice::Warn(notice.clone()));
            let (_tx, rx) = mpsc::channel();
            app.stage = Stage::Compressing {
                rx,
                total: 6,
                remaining: 3,
                indices: vec![0, 1, 2],
                selected: None,
            };
            frame(&mut ctx, &mut target, &mut app);
            let queue = app.layout_probe.queue.unwrap();
            assert!(
                queue.metrics.viewport >= ROW_HEIGHT,
                "combination at {width}: {queue:?}"
            );
            let footer_after = labeled_control_rect(&ctx, "处理中…");
            assert_eq!(
                footer_before, footer_after,
                "feedback or progress changed footer geometry"
            );
            assert_inside(
                labeled_control_rect(&ctx, "开机启动"),
                Rect::new(0.0, 0.0, width, height),
                "long startup error",
            );
            assert!(has_value(&ctx, &diagnostic));
            assert!(has_value(&ctx, &notice));
            assert!(
                app.layout_probe.settings.unwrap().response.rect().h
                    <= if width < 800.0 { 112.5 } else { height }
            );
            assert!(queue.viewport.y + queue.viewport.h <= footer_after.y - 28.0);
            save(
                &format!(
                    "layout-combination-{width}x{height}-{}-{dpp}x",
                    if dark { "dark" } else { "light" }
                ),
                &target,
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn layout_settings_and_queue_scroll_independently() {
        let (dir, mut app) = fixture("layout-independent-scroll");
        grow_queue(&mut app);
        app.select_target(TargetChoice::Custom);
        app.custom_target_error = Some("自定义目标错误：请输入正整数 KB。".repeat(32));
        let mut ctx = cpui::Context::new(theme(false));
        let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
        frame(&mut ctx, &mut target, &mut app);
        let settings = app.layout_probe.settings.unwrap();
        let queue = app.layout_probe.queue.unwrap();
        let startup = labeled_control_rect(&ctx, "开机启动");
        let footer = labeled_control_rect(&ctx, "导出全部");
        assert!(settings.metrics.max_offset() > 80.0);
        scroll(&mut ctx, &mut target, &mut app, queue.viewport, 640.0);
        let moved_queue = app.layout_probe.queue.unwrap();
        assert!(moved_queue.metrics.offset > 0.0);
        assert_eq!(
            app.layout_probe.settings.unwrap().metrics.offset,
            settings.metrics.offset
        );
        save("layout-queue-scrolled", &target);
        scroll(&mut ctx, &mut target, &mut app, settings.viewport, 80.0);
        let moved_settings = app.layout_probe.settings.unwrap();
        assert!(moved_settings.metrics.offset > settings.metrics.offset);
        assert_eq!(
            app.layout_probe.queue.unwrap().metrics.offset,
            moved_queue.metrics.offset
        );
        assert_eq!(labeled_control_rect(&ctx, "开机启动"), startup);
        assert_eq!(labeled_control_rect(&ctx, "导出全部"), footer);
        assert_eq!(moved_settings.response.id(), settings.response.id());
        assert_eq!(
            app.layout_probe.queue.unwrap().response.id(),
            queue.response.id()
        );
        save("layout-settings-scrolled", &target);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_search_caret_and_scroll_survive_breakpoint_changes() {
        let (dir, mut app) = fixture("layout-breakpoint-search");
        grow_queue(&mut app);
        let ids: Vec<_> = app.items.iter().map(|item| item.id).collect();
        let mut ctx = cpui::Context::new(theme(false));
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
        ctx.input.text = "shot".to_owned();
        frame(&mut ctx, &mut target, &mut app);
        ctx.input.push_key(Key::Left);
        frame(&mut ctx, &mut target, &mut app);
        let queue = app.layout_probe.queue.unwrap();
        scroll(&mut ctx, &mut target, &mut app, queue.viewport, 400.0);
        let queue = app.layout_probe.queue.unwrap();
        let settings_id = app.layout_probe.settings.unwrap().response.id();
        let focus = ctx.accessibility().focus;
        assert!(queue.metrics.offset > 0.0);
        for (width, height) in [
            (799.0, 520.0),
            (800.0, 520.0),
            (640.0, 800.0),
            (980.0, 520.0),
            (860.0, 680.0),
        ] {
            target = cpui::Offscreen::new(width, height, 1.0).unwrap();
            ctx.input.pointer = None;
            frame(&mut ctx, &mut target, &mut app);
            let after = app.layout_probe.queue.unwrap();
            assert_eq!(after.response.id(), queue.response.id());
            assert_eq!(after.metrics.offset, queue.metrics.offset);
            assert_eq!(
                app.layout_probe.settings.unwrap().response.id(),
                settings_id
            );
            assert_eq!(ctx.accessibility().focus, focus);
            assert_eq!(app.queue_view.query(), "shot");
        }
        save("layout-breakpoint-search", &target);
        ctx.input.text = "X".to_owned();
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.queue_view.query(), "shoXt", "caret reset during reflow");
        assert_eq!(
            app.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            ids
        );
        assert!(app.copy_task.is_none() && app.delivery.is_none() && app.remove_draft.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_custom_target_editor_keeps_focus_and_enter_apply_across_breakpoints() {
        let (dir, mut app) = fixture("layout-breakpoint-custom");
        app.select_target(TargetChoice::Custom);
        let effective_before = app.target_kib;
        let mut ctx = cpui::Context::new(theme(false));
        let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
        frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "自定义目标 KB");
        ctx.input.push_shortcut(Shortcut::command('a'));
        frame(&mut ctx, &mut target, &mut app);
        ctx.input.text = "750".to_owned();
        frame(&mut ctx, &mut target, &mut app);
        let focus = ctx.accessibility().focus;
        for width in [860.0, 799.0, 800.0, 640.0] {
            target = cpui::Offscreen::new(width, 680.0, 1.0).unwrap();
            ctx.input.pointer = None;
            frame(&mut ctx, &mut target, &mut app);
            assert_eq!(ctx.accessibility().focus, focus);
            assert_eq!(app.custom_target_input, "750");
            assert_eq!(
                app.target_kib, effective_before,
                "draft applied during resize"
            );
        }
        ctx.input.push_key(Key::Enter);
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.target_kib, 750);
        assert!(app.custom_target_error.is_none());
        ctx.input.push_shortcut(Shortcut::command('a'));
        frame(&mut ctx, &mut target, &mut app);
        ctx.input.text = "0".to_owned();
        ctx.input.push_key(Key::Enter);
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.target_kib, 750);
        assert!(app.custom_target_error.is_some());
        ctx.input.push_shortcut(Shortcut::command('a'));
        frame(&mut ctx, &mut target, &mut app);
        ctx.input.text = "900".to_owned();
        frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "应用");
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.target_kib, 900);
        assert!(app.custom_target_error.is_none());
        save("layout-custom-target-applied", &target);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_collapsing_selection_bar_keeps_scrolled_list_and_never_activates_neighbor() {
        let (dir, mut app) = fixture("layout-selection-collapse");
        grow_queue(&mut app);
        app.queue_view.set_selected(app.items[0].id, true);
        let mut ctx = cpui::Context::new(theme(false));
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        frame(&mut ctx, &mut target, &mut app);
        let queue = app.layout_probe.queue.unwrap();
        scroll(&mut ctx, &mut target, &mut app, queue.viewport, 640.0);
        let queue = app.layout_probe.queue.unwrap();
        assert!(queue.metrics.offset > 0.0);
        batch_click(&mut ctx, &mut target, &mut app, "取消选择");
        frame(&mut ctx, &mut target, &mut app);
        let after = app.layout_probe.queue.unwrap();
        assert_eq!(after.response.id(), queue.response.id());
        assert_eq!(after.metrics.offset, queue.metrics.offset);
        assert!(after.metrics.viewport >= queue.metrics.viewport + 28.0);
        assert!(!has_control(&ctx, "取消选择"));
        assert!(!has_control(&ctx, "移出所选 1"));
        for key in [Key::Enter, Key::Space] {
            ctx.input.push_key(key);
            frame(&mut ctx, &mut target, &mut app);
            assert_eq!(app.items.len(), queue::MAX_BATCH);
            assert!(
                app.copy_task.is_none() && app.delivery.is_none() && app.remove_draft.is_none()
            );
            assert!(!app.preview.is_open() && app.frame_draft.is_none() && !app.busy());
        }
        save("layout-selection-collapsed", &target);
        let _ = std::fs::remove_dir_all(dir);
    }
}
