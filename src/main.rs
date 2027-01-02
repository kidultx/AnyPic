//! AnyPic v2 (M9): one-click delivery, responsive workspace and native login startup.
//!
//! - Queue: JPEG / PNG, up to 500 de-duplicated items, via the file dialog, drop, image paste or
//!   screenshot. Selection uses stable IDs; search/filter never narrow the all-queue action.
//! - Settings: Auto / JPG / PNG, Lanczos downscale and a size target, including an applied custom
//!   KB value. JPEG quality is automatic, aiming for SSIM >= 0.98 with target-size trade-offs.
//!   WebP is shown disabled; there is no quality knob, preset library or template manager.
//! - Delivery: row copy, preview copy/export, selected export and 「导出全部」 process Pending /
//!   Failed on explicit click, then deliver the complete result. Done reuses `Arc<Output>`.
//!   Processing stays on workers; failures never substitute originals or stale clipboard data.
//! - Export: `name-anypic.ext` beside the source or in a chosen folder, with collision avoidance
//!   and partial-write cleanup. Copy prepares PNG without changing the encoded queue result.
//! - Screenshot: hide the main window, freeze the primary display (macOS screencapture / Windows
//!   GDI), then select a rectangle in a borderless overlay. Esc/right click cancels. Original PNG
//!   screenshots and pasted images are saved under the platform Pictures / AnyPic directory.
//! - Presentation: a 232px settings sidebar at widths >= 800px, a compact settings strip below
//!   that; independent parameter and virtual-queue scrolling, selection-only batch actions, and
//!   fixed feedback / all-queue delivery rows. The frame/input arbitration remains here.
//! - Thumbnails: stable 64 x 48 tiles of original pictures, decoded on workers; processing and
//!   export leave them unchanged. The modal preview presents the complete result, no comparison.
//! - Application behavior: screenshot switches and the editable binding persist in `settings.json`.
//!   Recording is inline; a candidate is acquired and saved before the old key is released. Login startup
//!   instead reads native system registration; only an explicit switch change writes it, never
//!   redraw, other parameter saves or exit. Startup does not cancel accepted copy/export work.

#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

mod capture;
mod clipboard;
mod compress;
mod frame;
mod main_ui;
mod paths;
mod prefs;
mod preview;
mod queue;
mod queue_view;
mod selection;
mod shot_shortcut;
mod ssim;
mod startup;
mod thumb;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use cpui::{
    App, AppControl, Bitmap, ClipboardImage, Color, CursorIcon, FileDialog, Font, Frame, IconName,
    Key, Options, Rect, Shortcut, Sizing, Ui, Waker, Window,
};
use cpui_desktop::{Error as ShortcutError, Event as ShortcutEvent, GlobalShortcuts};

use compress::{Codec, CompressError, Output, OutputFormat, Settings};
use prefs::{DestKind, Prefs};
use selection::{LogicalRect, to_pixel_rect};

const ADD_DIALOG: &str = "anypic-add-images";
const EXPORT_DIR_DIALOG: &str = "anypic-export-folder";
const FRAME_DIALOG: &str = "anypic-card-settings";
const PREVIEW_DIALOG: &str = "anypic-image-preview";
const REMOVE_DIALOG: &str = "anypic-remove-selected";
/// Bundle identifier (`Info.plist` CFBundleIdentifier); the system also knows global shortcuts
/// by it.
const APP_ID: &str = "com.anypic.desktop";
/// How long the main window gets to leave the screen before `screencapture` runs: `hide_window`
/// takes effect at the end of the frame, and the window server needs a moment more.
const HIDE_SETTLE: Duration = Duration::from_millis(180);
/// `App::paint` tag for the overlay's screenshot and selection layer.
const PAINT_OVERLAY: u32 = 1;
const PAINT_FRAME_PREVIEW: u32 = 2;
const PAINT_IMAGE_PREVIEW: u32 = 3;
/// Opacity of the dark mask outside the selection.
const DIM_ALPHA: f32 = 0.45;
/// Height of one queue row: the 48 pt thumbnail plus 8 pt above and below. The list is virtual
/// and places its rows from this one number.
const ROW_HEIGHT: f32 = 64.0;

const FORMAT_OPTIONS: &[(OutputFormat, &str)] = &[
    (OutputFormat::Auto, "自动"),
    (OutputFormat::Jpg, "JPG"),
    (OutputFormat::Png, "PNG"),
    (OutputFormat::Webp, "WebP（暂不支持）"),
];
const FRAME_BACKGROUND_OPTIONS: &[(frame::Background, &str)] = &[
    (frame::Background::Mist, "雾白"),
    (frame::Background::Ink, "墨灰"),
    (frame::Background::Lavender, "浅紫"),
    (frame::Background::Blue, "浅蓝"),
];
const FRAME_PADDING_OPTIONS: &[(frame::Padding, &str)] = &[
    (frame::Padding::Compact, "紧凑"),
    (frame::Padding::Standard, "标准"),
    (frame::Padding::Wide, "宽松"),
];
const FRAME_CORNER_OPTIONS: &[(frame::Corners, &str)] = &[
    (frame::Corners::Off, "关闭"),
    (frame::Corners::Small, "小圆角"),
    (frame::Corners::Medium, "中圆角"),
];
const RESIZE_OPTIONS: &[(u32, &str)] = &[
    (0, "不缩放"),
    (3840, "长边 3840"),
    (2560, "长边 2560"),
    (1920, "长边 1920"),
    (1600, "长边 1600"),
    (1280, "长边 1280"),
    (800, "长边 800"),
];
/// `0` is off; the others are KiB so `1024` means 1 MB (1,048,576 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetChoice {
    Off,
    Preset(u64),
    Custom,
}

impl TargetChoice {
    fn from_kib(kib: u64) -> Self {
        match kib {
            0 => Self::Off,
            500 | 1024 | 2048 => Self::Preset(kib),
            _ => Self::Custom,
        }
    }
}

const TARGET_OPTIONS: &[(TargetChoice, &str)] = &[
    (TargetChoice::Off, "关"),
    (TargetChoice::Preset(500), "500 KB"),
    (TargetChoice::Preset(1024), "1 MB"),
    (TargetChoice::Preset(2048), "2 MB"),
    (TargetChoice::Custom, "自定义（KB）"),
];

/// A normal batch preserves M4's unfinished-item behavior; explicit retries never include pending
/// rows. Both paths share the same worker and result channel.
#[derive(Clone, Copy)]
enum CompressScope<'a> {
    Unfinished,
    Failed,
    FailedItem(u64),
    Selected(&'a [u64]),
    FailedSelected(&'a [u64]),
}

#[derive(Clone, Copy)]
enum ExportScope<'a> {
    All,
    Item(u64),
    Selected(&'a [u64]),
}

impl ExportScope<'_> {
    fn includes(self, id: u64) -> bool {
        match self {
            Self::All => true,
            Self::Item(item_id) => item_id == id,
            Self::Selected(ids) => ids.contains(&id),
        }
    }
}

/// Frozen at the delivery click, never read back from live destination controls.
enum ExportDestination {
    Beside,
    Folder(PathBuf),
}

impl ExportDestination {
    fn label(&self) -> String {
        match self {
            Self::Beside => "原图旁（后缀 -anypic）".to_owned(),
            Self::Folder(folder) => folder.display().to_string(),
        }
    }

    fn directory_for(&self, source: &Path) -> PathBuf {
        match self {
            Self::Beside => source
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
            Self::Folder(folder) => folder.clone(),
        }
    }
}

type ExportJob = (usize, PathBuf, String, Arc<Output>);

/// One accepted continuation; the existing workers still own all processing and writing.
enum Delivery {
    Copy {
        id: u64,
        intent: u64,
        settings: Settings,
    },
    Export {
        ids: Vec<u64>,
        destination: ExportDestination,
        selected: Option<usize>,
        settings: Settings,
        processing_failed: usize,
        export_started: bool,
    },
}

#[derive(Clone, Copy)]
enum RowAction {
    Select(u64, bool),
    Preview(u64),
    Copy(u64),
    Retry(u64),
    Remove(u64),
}

#[derive(Clone, Copy)]
enum BatchAction {
    Compress,
    Retry,
    Export,
    Remove,
}

struct RemoveDraft {
    entries: Vec<(u64, String)>,
}

#[derive(Clone, Copy)]
enum RemoveAction {
    Confirm,
    Cancel,
}

#[derive(Debug)]
enum Status {
    Pending,
    Working,
    Done(Arc<Output>),
    Failed(String),
}

#[derive(Debug)]
enum Exported {
    No,
    Yes(PathBuf),
    Failed(String),
}

/// A row's thumbnail. Made once on a worker thread and kept in the item: the UI never decodes
/// an image while drawing.
enum Thumb {
    /// Decoding is queued or running: the row shows a plain tile.
    Pending,
    /// The finished 128 × 96 rounded bitmap of the original picture.
    Ready(Bitmap),
    /// The file could not be decoded as an image: the row shows a file icon.
    Failed,
}

struct Item {
    /// Unique for the app's lifetime, so a late thumbnail result finds its row or no row.
    id: u64,
    path: PathBuf,
    name: String,
    original_bytes: u64,
    status: Status,
    exported: Exported,
    thumb: Thumb,
}

#[derive(Debug)]
enum Notice {
    Info(String),
    Warn(String),
}

struct JobDone {
    index: usize,
    result: Result<Output, CompressError>,
}

struct ExportDone {
    index: usize,
    result: Result<PathBuf, String>,
}

/// A finished background PNG encode for 「复制」.
struct CopyDone {
    result: Result<ClipboardImage, String>,
    original_bytes: u64,
    output_bytes: u64,
}

struct CopyTask {
    rx: Receiver<CopyDone>,
    item_id: u64,
    intent: u64,
}

struct PendingCopy {
    image: ClipboardImage,
    item_id: Option<u64>,
    intent: u64,
    /// Announced only when this intent is actually handed to the clipboard at frame end.
    notice: Option<Notice>,
}

struct CopyFrame {
    at: Duration,
    had_input: bool,
}

struct FolderCheck {
    folder: PathBuf,
    rx: Receiver<bool>,
    stale: bool,
}

fn overlay_window() -> Window {
    Window::named("anypic-overlay")
}

/// The display the overlay covers and the screenshot is taken from.
#[derive(Clone, Copy)]
struct TargetMonitor {
    bounds: Rect,
}

impl TargetMonitor {
    /// Main display first, matching `screencapture -D 1`; never assumes a single screen.
    fn primary(ui: &Ui<'_>) -> Self {
        let monitors = ui.monitors();
        let monitor = monitors
            .iter()
            .find(|m| m.primary)
            .copied()
            // On macOS the main display owns the global origin (0, 0).
            .or_else(|| {
                monitors
                    .iter()
                    .find(|m| m.bounds.x == 0.0 && m.bounds.y == 0.0)
                    .copied()
            })
            .or_else(|| ui.window_monitor());
        match monitor {
            Some(m) => TargetMonitor { bounds: m.bounds },
            None => {
                let (w, h) = ui.window_size();
                TargetMonitor {
                    bounds: Rect::new(0.0, 0.0, w.max(1.0), h.max(1.0)),
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Drag {
    start: (f32, f32),
    current: (f32, f32),
}

struct OverlayState {
    capture: Bitmap,
    target: TargetMonitor,
    drag: Option<Drag>,
    /// Set once the selection has been settled (saved, cancelled, …); any later input pass in the
    /// same or following frames does nothing. CPUI may run several input passes per frame and
    /// clears `pressed` / `released` between them, so settling must happen exactly once.
    ended: bool,
}

/// Where the screenshot flow is.
enum ShotPhase {
    Idle,
    /// Main window hidden, waiting for `screencapture`.
    Capturing {
        target: TargetMonitor,
    },
    /// Full-screen overlay open with the frozen screenshot.
    Overlay(OverlayState),
}

/// How one drag selection ended.
enum OverlayEnd {
    Saved(capture::SavedShot),
    Cancelled,
    TooSmall,
    Failed(String),
}

enum Stage {
    Idle,
    Compressing {
        rx: Receiver<JobDone>,
        total: usize,
        remaining: usize,
        /// Original indices, never filtered-view positions; structure is locked while busy.
        indices: Vec<usize>,
        /// Selection size frozen at submission; None for existing all / single-item actions.
        selected: Option<usize>,
    },
    Done,
    Exporting {
        rx: Receiver<ExportDone>,
        total: usize,
        remaining: usize,
        destination: String,
        /// Original queue indices submitted by this operation, protected by the busy lock.
        indices: Vec<usize>,
        selected: Option<usize>,
    },
    Exported,
}

/// The system side of the screenshot hot key; tests inject a stand-in, never the host registry.
trait HotKey {
    fn wake_with(&self, waker: Waker);
    fn events(&self) -> Vec<ShortcutEvent>;
    /// Acquire a candidate while still holding the current binding.
    fn register(&self, shortcut: Shortcut) -> Result<(), Notice>;
    fn unregister(&self, shortcut: Shortcut);
}

fn shortcut_registration_warning(shortcut: Shortcut, error: ShortcutError) -> Notice {
    eprintln!("[anypic] register {shortcut}: {error}");
    let reason = match error {
        ShortcutError::Taken => "已被其它应用占用".to_owned(),
        ShortcutError::Unsupported => "系统不支持这组按键".to_owned(),
        _ => error.to_string(),
    };
    Notice::Warn(format!("全局快捷键 {shortcut} 注册失败（{reason}）"))
}

impl HotKey for GlobalShortcuts {
    fn wake_with(&self, waker: Waker) {
        GlobalShortcuts::wake_with(self, waker);
    }

    fn events(&self) -> Vec<ShortcutEvent> {
        GlobalShortcuts::events(self).collect()
    }

    fn register(&self, shortcut: Shortcut) -> Result<(), Notice> {
        GlobalShortcuts::register(self, shortcut, "AnyPic 截图")
            .map_err(|error| shortcut_registration_warning(shortcut, error))
    }

    fn unregister(&self, shortcut: Shortcut) {
        GlobalShortcuts::unregister(self, shortcut);
    }
}

/// Carbon registration stays on the main thread. No new manager is needed for a rebind.
fn open_shot_shortcut(shortcut: Shortcut) -> Result<Box<dyn HotKey>, Notice> {
    let shortcuts = GlobalShortcuts::new(APP_ID).map_err(|error| {
        eprintln!("[anypic] global shortcuts unavailable: {error}");
        Notice::Warn(format!("全局快捷键不可用（{error}），请用「截图」按钮。"))
    })?;
    HotKey::register(&shortcuts, shortcut)?;
    Ok(Box::new(shortcuts))
}

/// Inline keyboard ownership, not a modal or a second shortcut registry.
#[derive(Default)]
struct ShortcutRecorder {
    active: bool,
    focused: bool,
    response: Option<cpui::Response>,
    entered_frame: Option<Duration>,
    blocked_frame: Option<Duration>,
    handled_frame: Option<Duration>,
    input: Option<Shortcut>,
    native_press: Option<Shortcut>,
    /// Covers an update between the terminal input frame and its requested quiet repaint.
    block_native: bool,
    error: Option<String>,
}

/// Modal drafts never affect the active batch until Apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameDraft {
    enabled: bool,
    options: frame::Options,
}

struct FramePreview {
    style: Option<frame::Options>,
    image: Result<Bitmap, String>,
}

#[derive(Clone, Copy)]
enum FrameDialogAction {
    Apply,
    Cancel,
}

#[derive(Clone, Copy)]
enum PreviewAction {
    Previous,
    Next,
    Fit,
    Actual,
    Copy,
    Export,
    Close,
}

fn selection_suffix(selected: Option<usize>, submitted: usize) -> String {
    selected.map_or_else(String::new, |selected| {
        format!(
            " · 本次已选 {selected} 张，跳过 {} 张",
            selected.saturating_sub(submitted)
        )
    })
}

fn delivery_export_notice(
    saved: usize,
    processing_failed: usize,
    save_failed: usize,
    selected: Option<usize>,
    targets: usize,
    destination: &str,
) -> Notice {
    let mut message = format!("已导出 {saved} 张");
    if processing_failed > 0 {
        message.push_str(&format!("，{processing_failed} 张处理失败"));
    }
    if save_failed > 0 {
        message.push_str(&format!("，{save_failed} 张导出失败"));
    }
    message.push_str(&selection_suffix(selected, targets));
    message.push_str(&format!(" → {destination}"));
    if processing_failed > 0 || save_failed > 0 {
        Notice::Warn(message)
    } else {
        Notice::Info(message)
    }
}

#[cfg(test)]
std::thread_local! {
    static PASTE_IMAGE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Keep keyboard-paste routing tests away from the host clipboard even if routing regresses.
fn clipboard_image_for_paste(ui: &Ui<'_>) -> Option<ClipboardImage> {
    #[cfg(not(test))]
    {
        ui.clipboard_image()
    }
    #[cfg(test)]
    {
        let _ = ui;
        PASTE_IMAGE_READS.with(|reads| reads.set(reads.get() + 1));
        None
    }
}

struct AnyPicApp {
    #[cfg(test)]
    layout_probe: main_ui::Probe,
    items: Vec<Item>,
    queue_view: queue_view::View,
    remove_draft: Option<RemoveDraft>,
    remove_open_pending: bool,
    remove_open_frame: Option<Duration>,
    remove_close_pending: bool,
    focus_search_pending: bool,
    // Settings controls' backing state uses stable semantic values.
    format: OutputFormat,
    resize_edge: u32,
    /// Effective target; typing into the custom field never changes it until Apply / Enter.
    target_kib: u64,
    target_choice: TargetChoice,
    custom_target_input: String,
    custom_target_error: Option<String>,
    frame_enabled: bool,
    frame_options: frame::Options,
    frame_draft: Option<FrameDraft>,
    /// Only the fixed illustrative sample is cached, never a decoded full-sized queue image.
    frame_preview: Option<FramePreview>,
    preview: preview::Controller,
    preview_colors: (Color, Color),
    preview_open_pending: bool,
    preview_close_pending: bool,
    preview_navigation_frame: Option<Duration>,
    /// Include closing/fading native panels in app-level input guards.
    modal_visible: bool,
    modal_frame: Option<Duration>,
    /// Snapshot of `settings()` last frame; a difference means the user changed a control and
    /// existing results are stale.
    last_settings: Settings,
    dest_kind: DestKind,
    dest_folder: Option<PathBuf>,
    /// Metadata can block on a disconnected network mount. Never query it from a UI pass.
    folder_check: Option<FolderCheck>,
    checked_folder: Option<(PathBuf, bool)>,
    stage: Stage,
    /// Keeps the accepted scope and busy lock across compression and final delivery.
    delivery: Option<Delivery>,
    notice: Option<Notice>,
    /// 「启用截图快捷键」: hold the configured system-wide key. Off means nothing is registered
    /// with the system at all.
    shot_shortcut_enabled: bool,
    /// Saved user intent, kept even if startup registration is temporarily refused.
    shot_shortcut_requested: bool,
    /// 「截图后复制到剪贴板」: put every saved screenshot on the clipboard as PNG.
    shot_copy_to_clipboard: bool,
    /// Native login registration, independent of queue settings and clipboard intents.
    startup: startup::Controller,
    /// No path in tests or when the environment names no home folder.
    prefs_path: Option<PathBuf>,
    /// Last submitted snapshot, including failed saves, so drawing never repeats disk writes.
    last_prefs: Prefs,
    /// System-wide screenshot hot key, while the switch is on and the system let us register it.
    shortcuts: Option<Box<dyn HotKey>>,
    /// Configured binding; runtime registration and saved enable intent remain separate.
    shot_shortcut: Shortcut,
    shortcut_recorder: ShortcutRecorder,
    /// Set by `update` when the hot key fired; the next main-window frame starts the capture,
    /// exactly as the 「截图」 button does.
    hotkey_pending: bool,
    shot: ShotPhase,
    /// Result channel of the capture worker while `shot` is `Capturing`.
    shot_inbox: Option<Receiver<Result<capture::Capture, String>>>,
    /// Set when the overlay closed itself (saved / cancelled); lets `update` tell that apart
    /// from a system close such as Cmd+W.
    overlay_finished: bool,
    /// Whether the overlay's NSWindow was raised above the menu bar and Dock this time.
    overlay_raised: bool,
    /// Kept until the worker finishes, even after its intent becomes stale: truly single-flight.
    copy_task: Option<CopyTask>,
    /// Latest accepted clipboard intent. Older workers and pending images cannot commit.
    copy_intent: u64,
    /// Checked and handed to `ui.copy_image` in a separate input-free main-window frame.
    pending_copy: Option<PendingCopy>,
    /// A frame can contain multiple UI passes; an input-bearing frame stays blocked in all of them.
    copy_frame: Option<CopyFrame>,
    /// Focus-changing input may be replayed to an editor only in a later UI pass.
    paste_transition_frame: Option<Duration>,
    /// Next item id (see [`Item::id`]).
    next_id: u64,
    /// Bumped by `clear_queue`: thumbnail jobs from before are then skipped undecoded.
    thumb_epoch: Arc<AtomicU64>,
    /// Thumbnail jobs not yet handed to the workers (see `pump_thumbnails`).
    thumb_queue: Vec<(u64, PathBuf)>,
    /// Background thumbnail decoders, started by the first job.
    thumb_workers: Option<thumb::Pool>,
}

impl AnyPicApp {
    fn new() -> Self {
        let initial = Settings {
            format: OutputFormat::Auto,
            resize_long_edge: None,
            target_bytes: None,
            frame: None,
        };
        let shot_shortcut = shot_shortcut::default_shortcut();
        Self {
            #[cfg(test)]
            layout_probe: main_ui::Probe::default(),
            items: Vec::new(),
            queue_view: queue_view::View::default(),
            remove_draft: None,
            remove_open_pending: false,
            remove_open_frame: None,
            remove_close_pending: false,
            focus_search_pending: false,
            format: initial.format,
            resize_edge: 0,
            target_kib: 0,
            target_choice: TargetChoice::Off,
            custom_target_input: "500".to_owned(),
            custom_target_error: None,
            frame_enabled: false,
            frame_options: frame::Options::default(),
            frame_draft: None,
            frame_preview: None,
            preview: preview::Controller::default(),
            preview_colors: (Color::hex(0xf4f4f6), Color::hex(0xe3e3e8)),
            preview_open_pending: false,
            preview_close_pending: false,
            preview_navigation_frame: None,
            modal_visible: false,
            modal_frame: None,
            last_settings: initial,
            dest_kind: DestKind::Beside,
            dest_folder: None,
            folder_check: None,
            checked_folder: None,
            stage: Stage::Idle,
            delivery: None,
            notice: None,
            shot_shortcut_enabled: true,
            shot_shortcut_requested: true,
            shot_copy_to_clipboard: true,
            startup: startup::Controller::default(),
            prefs_path: None,
            last_prefs: Prefs::default(),
            shortcuts: None,
            shot_shortcut,
            shortcut_recorder: ShortcutRecorder::default(),
            hotkey_pending: false,
            shot: ShotPhase::Idle,
            shot_inbox: None,
            overlay_finished: false,
            overlay_raised: false,
            copy_task: None,
            copy_intent: 0,
            pending_copy: None,
            copy_frame: None,
            paste_transition_frame: None,
            next_id: 1,
            thumb_epoch: Arc::new(AtomicU64::new(0)),
            thumb_queue: Vec::new(),
            thumb_workers: None,
        }
    }

    /// Loads without writing. Initial snapshots already match the restored values, so the
    /// first frame cannot invalidate results or rewrite a shared / damaged settings file.
    fn with_prefs(path: PathBuf) -> Self {
        let saved = prefs::load(&path);
        let mut app = Self::new();
        app.prefs_path = Some(path);
        app.shot_shortcut_enabled = saved.shot_shortcut;
        app.shot_shortcut_requested = saved.shot_shortcut;
        app.shot_shortcut = saved.shot_shortcut_binding;
        app.shot_copy_to_clipboard = saved.shot_copy_to_clipboard;
        app.format = saved.format;
        app.resize_edge = saved.resize_edge;
        app.target_kib = saved.target_bytes / 1024;
        app.target_choice = TargetChoice::from_kib(app.target_kib);
        if app.target_kib > 0 {
            app.custom_target_input = app.target_kib.to_string();
        }
        app.dest_kind = saved.dest_kind;
        app.dest_folder = saved.dest_folder;
        app.frame_enabled = saved.frame_enabled;
        app.frame_options = saved.frame_options;
        app.last_settings = app.settings();
        app.last_prefs = app.prefs();
        if app.dest_kind == DestKind::Folder && app.dest_folder.is_none() {
            app.notice = Some(Notice::Warn(
                "保存的导出目录不可用，请重新选择文件夹。".to_owned(),
            ));
        }
        app
    }

    fn startup_switched(&mut self, enabled: bool, waker: Waker) -> bool {
        if self.modal_active() || !matches!(self.shot, ShotPhase::Idle) {
            return false;
        }
        self.startup.change(enabled, waker)
    }

    fn startup_settings_ui(&mut self, ui: &mut Ui<'_>, wide: bool) {
        let mut layout = ui.column().w_fill().gap(4);
        if !wide {
            layout = layout.flex_row().items_center().gap(12);
        }
        layout.children(|ui| {
            let mut checked = self.startup.checked();
            let disabled = !self.startup.can_change() || !matches!(self.shot, ShotPhase::Idle);
            let tooltip = self.startup.tooltip();
            if ui.key("startup-toggle", |ui| {
                ui.switch(&mut checked, "开机启动")
                    .disabled(disabled)
                    .tooltip(tooltip)
                    .changed()
            }) {
                self.startup_switched(checked, ui.waker());
            }
            let message = self.startup.message();
            ui.text(&message)
                .text_sm()
                .muted()
                .w_fill()
                .truncate()
                .tooltip(&message);
        });
    }

    fn prefs(&self) -> Prefs {
        Prefs {
            shot_shortcut: self.shot_shortcut_requested,
            shot_shortcut_binding: self.shot_shortcut,
            shot_copy_to_clipboard: self.shot_copy_to_clipboard,
            format: self.format,
            resize_edge: self.resize_edge,
            target_bytes: self.settings().target_bytes.unwrap_or(0),
            dest_kind: self.dest_kind,
            dest_folder: self.dest_folder.clone(),
            frame_enabled: self.frame_enabled,
            frame_options: self.frame_options,
        }
    }

    /// One attempt per explicit change, including failed attempts. Drawing a frame never retries
    /// a failed save indefinitely; another user change can try again.
    fn save_prefs(&mut self) {
        let prefs = self.prefs();
        self.last_prefs = prefs.clone();
        let Some(path) = &self.prefs_path else {
            return;
        };
        if let Err(error) = prefs::save(path, &prefs) {
            eprintln!("[anypic] save settings: {error}");
            self.notice = Some(Notice::Warn(format!("设置保存失败：{error}")));
        }
    }

    fn sync_prefs(&mut self) {
        if self.prefs() != self.last_prefs {
            self.save_prefs();
        }
    }

    /// Brings the global hot key in line with the 「启用截图快捷键」 switch: registers it when
    /// the switch is on and nothing is held yet, gives it back when the switch is off. When the
    /// system refuses, the switch goes back off and the reason becomes the notice. `open` asks
    /// the system for the hot key: `open_shot_shortcut` in the app, a recorder in tests.
    fn apply_shot_shortcut(
        &mut self,
        open: impl FnOnce(Shortcut) -> Result<Box<dyn HotKey>, Notice>,
    ) {
        if !self.shot_shortcut_enabled {
            self.release_shot_shortcut();
            return;
        }
        if self.shortcuts.is_some() {
            return;
        }
        match open(self.shot_shortcut) {
            Ok(hot_key) => self.shortcuts = Some(hot_key),
            Err(notice) => {
                self.shot_shortcut_enabled = false;
                self.notice = Some(notice);
            }
        }
    }

    /// The 「启用截图快捷键」 switch was clicked: the hot key follows the switch and the switch
    /// is saved. A hot key that was just registered is handed the waker at once — `main_ui` is a
    /// frame, and frames do not run `App::update`, where the hot key is normally given it;
    /// without the waker a press would sit in the hot key's inbox with nothing waking the app
    /// to read it.
    fn shot_shortcut_switched(
        &mut self,
        open: impl FnOnce(Shortcut) -> Result<Box<dyn HotKey>, Notice>,
        waker: Waker,
    ) {
        self.shortcut_recorder.error = None;
        self.shot_shortcut_requested = self.shot_shortcut_enabled;
        self.apply_shot_shortcut(open);
        // An explicit failed toggle retains M4's off-on-refusal behavior. A startup refusal,
        // which calls apply_shot_shortcut directly, must not alter the saved user's intent.
        self.shot_shortcut_requested = self.shot_shortcut_enabled;
        if let Some(shortcuts) = &self.shortcuts {
            shortcuts.wake_with(waker);
        }
        self.save_prefs();
    }

    /// Stops holding the global hot key: the system gets the shortcut back and a press that
    /// was waiting to start a capture is dropped.
    fn release_shot_shortcut(&mut self) {
        if let Some(shortcuts) = self.shortcuts.take() {
            shortcuts.unregister(self.shot_shortcut);
        }
        self.hotkey_pending = false;
    }

    /// Acquire, persist, then release: a failed edit never gives up the working shortcut.
    fn change_shot_shortcut(
        &mut self,
        candidate: Shortcut,
        open: impl FnOnce(Shortcut) -> Result<Box<dyn HotKey>, Notice>,
        waker: Waker,
    ) -> Result<(), Notice> {
        if self.modal_active() || !matches!(self.shot, ShotPhase::Idle) {
            return Err(Notice::Warn("当前无法修改截图快捷键。".to_owned()));
        }
        let candidate = shot_shortcut::normalize(candidate).map_err(Notice::Warn)?;
        let previous = self.shot_shortcut;
        let should_register =
            self.shot_shortcut_requested && (candidate != previous || self.shortcuts.is_none());
        if candidate == previous && !should_register {
            return Ok(());
        }
        let mut new_manager = None;
        if should_register {
            if let Some(shortcuts) = &self.shortcuts {
                shortcuts.register(candidate)?;
            } else {
                new_manager = Some(open(candidate)?);
            }
        }
        let mut saved = self.prefs();
        saved.shot_shortcut_binding = candidate;
        if let Some(path) = &self.prefs_path
            && let Err(error) = prefs::save(path, &saved)
        {
            if should_register
                && let Some(shortcuts) = new_manager.as_ref().or(self.shortcuts.as_ref())
            {
                shortcuts.unregister(candidate);
            }
            return Err(Notice::Warn(format!(
                "快捷键保存失败：{error}；仍使用 {previous}。"
            )));
        }
        if let Some(shortcuts) = new_manager {
            shortcuts.wake_with(waker);
            self.shortcuts = Some(shortcuts);
        } else if should_register
            && candidate != previous
            && let Some(shortcuts) = &self.shortcuts
        {
            shortcuts.unregister(previous);
        }
        self.shot_shortcut = candidate;
        self.shot_shortcut_enabled = self.shot_shortcut_requested && self.shortcuts.is_some();
        self.last_prefs = saved;
        self.hotkey_pending = false;
        Ok(())
    }

    fn begin_shortcut_recording(&mut self, frame: Duration) {
        self.shortcut_recorder.active = true;
        self.shortcut_recorder.entered_frame = Some(frame);
        self.shortcut_recorder.blocked_frame = Some(frame);
        self.shortcut_recorder.block_native = true;
        self.shortcut_recorder.input = None;
        self.shortcut_recorder.native_press = None;
        self.shortcut_recorder.error = None;
        self.hotkey_pending = false;
    }

    fn cancel_shortcut_recording(&mut self, frame: Duration) {
        self.shortcut_recorder.active = false;
        self.shortcut_recorder.blocked_frame = Some(frame);
        self.shortcut_recorder.block_native = true;
        self.shortcut_recorder.input = None;
        self.shortcut_recorder.native_press = None;
        self.shortcut_recorder.error = None;
        self.hotkey_pending = false;
    }

    fn shortcut_input_blocked(&self, frame: Duration) -> bool {
        self.shortcut_recorder.active || self.shortcut_recorder.blocked_frame == Some(frame)
    }

    /// Capture raw chords before consuming named keys. A native button never runs text editing
    /// or clipboard commands, unlike a read-only text input (which still supports Copy).
    fn prepare_shortcut_recording(&mut self, ui: &mut Ui<'_>) {
        let frame = ui.elapsed();
        self.shortcut_recorder.input = None;
        if !self.shortcut_recorder.active && self.shortcut_recorder.blocked_frame != Some(frame) {
            self.shortcut_recorder.block_native = false;
        }
        if self.modal_active() || !matches!(self.shot, ShotPhase::Idle) || !ui.window_focused() {
            if self.shortcut_recorder.active {
                self.cancel_shortcut_recording(frame);
                ui.request_repaint();
            }
            return; // Existing modals still own their Escape and other input.
        }
        let pointer_entry = ui.input().pressed
            && self.shortcut_recorder.response.is_some_and(|response| {
                ui.input()
                    .pointer
                    .is_some_and(|point| response.rect().contains(point.0, point.1))
            });
        if pointer_entry && !self.shortcut_recorder.active {
            self.begin_shortcut_recording(frame);
            ui.request_repaint();
        }
        if self.shortcut_recorder.active {
            self.shortcut_recorder.blocked_frame = Some(frame);
            if ui.input().keys.contains(&Key::Escape) || ui.input().keys.contains(&Key::Tab) {
                self.cancel_shortcut_recording(frame);
                ui.request_repaint();
            } else if self.shortcut_recorder.entered_frame != Some(frame)
                && self.shortcut_recorder.handled_frame != Some(frame)
            {
                self.shortcut_recorder.input = ui.input().shortcuts.first().copied();
                if self.shortcut_recorder.input.is_none() && !ui.input().text.is_empty() {
                    self.shortcut_recorder.error =
                        Some("请按组合键，不能输入文字作为截图快捷键。".to_owned());
                }
            } else {
                self.shortcut_recorder.native_press = None;
            }
        }
        if self.shortcut_input_blocked(frame) {
            Self::consume_shortcut_keys(ui);
        }
    }

    fn consume_shortcut_keys(ui: &mut Ui<'_>) {
        // Tab is allowed to move focus after cancelling. Other named keys cannot activate a
        // neighbor, even in later passes of the terminal frame.
        for key in ui.input().keys.clone() {
            if key != Key::Tab {
                ui.take_key(key);
            }
        }
    }

    fn shortcut_recorder_ui(&mut self, ui: &mut Ui<'_>, wide: bool) {
        let frame = ui.elapsed();
        let allowed = !self.modal_active()
            && self.modal_frame != Some(frame)
            && matches!(self.shot, ShotPhase::Idle)
            && ui.window_focused();
        let label = if self.shortcut_recorder.active && self.shortcut_recorder.error.is_none() {
            "请按组合键…".to_owned()
        } else {
            self.shot_shortcut.to_string()
        };
        let tooltip = self.shortcut_recorder.error.clone().unwrap_or_else(|| {
            format!(
                "点击修改截图快捷键（当前 {}）；按组合键自动保存，Esc / Tab 取消。关闭时只保存，不登记系统。",
                self.shot_shortcut
            )
        });
        let response = ui.key("shot-shortcut-input", |ui| {
            ui.button(label)
                .small()
                .outline()
                .w(if wide { 140 } else { 136 })
                .aria_label("修改截图快捷键")
                .tooltip(tooltip)
                .disabled(!allowed)
                .response()
        });
        let focused = response.focused() && allowed;
        if self.shortcut_recorder.active
            && !focused
            && self.shortcut_recorder.entered_frame != Some(frame)
        {
            self.cancel_shortcut_recording(frame);
            ui.request_repaint();
        } else if !self.shortcut_recorder.active
            && allowed
            && self.shortcut_recorder.blocked_frame != Some(frame)
            && (response.clicked() || (focused && !self.shortcut_recorder.focused))
        {
            self.begin_shortcut_recording(frame);
            ui.request_repaint();
        }
        self.shortcut_recorder.focused = focused;
        self.shortcut_recorder.response = Some(response);
        if self.shortcut_recorder.active
            && self.shortcut_recorder.entered_frame != Some(frame)
            && self.shortcut_recorder.handled_frame != Some(frame)
            && let Some(candidate) = self
                .shortcut_recorder
                .native_press
                .take()
                .or(self.shortcut_recorder.input.take())
        {
            self.shortcut_recorder.handled_frame = Some(frame);
            match self.change_shot_shortcut(candidate, open_shot_shortcut, ui.waker()) {
                Ok(()) => {
                    self.shortcut_recorder.active = false;
                    self.shortcut_recorder.error = None;
                    self.notice = Some(Notice::Info(if self.shot_shortcut_requested {
                        format!("截图快捷键已生效：{}", self.shot_shortcut)
                    } else {
                        format!("截图快捷键已保存：{}（未启用）", self.shot_shortcut)
                    }));
                }
                Err(Notice::Warn(message) | Notice::Info(message)) => {
                    self.shortcut_recorder.error = Some(message.clone());
                    self.notice = Some(Notice::Warn(message));
                }
            }
            ui.request_repaint();
        }
        if self.shortcut_input_blocked(frame) {
            Self::consume_shortcut_keys(ui);
        }
        if self.shortcut_recorder.error.is_some() {
            let color = ui.theme().danger;
            ui.text(
                if !self.shot_shortcut_enabled && self.shot_shortcut_requested {
                    "未启用"
                } else {
                    "未修改"
                },
            )
            .text_sm()
            .text_color(color);
        }
    }

    /// Returns whether the native event should reveal the main window. Recording never does.
    fn handle_shortcut_event(&mut self, event: ShortcutEvent) -> bool {
        match event {
            ShortcutEvent::Pressed(shortcut)
                if shortcut == self.shot_shortcut && self.shot_shortcut_enabled =>
            {
                if self.shortcut_recorder.active {
                    self.shortcut_recorder.native_press = Some(shortcut);
                } else if self.shortcut_recorder.block_native {
                    // Terminal frame: do not replay the chord as a screenshot.
                } else if matches!(self.shot, ShotPhase::Idle) {
                    if self.modal_active() {
                        self.notice = Some(Notice::Warn(self.modal_capture_warning()));
                    } else if self.busy() {
                        self.notice =
                            Some(Notice::Warn("正在压缩 / 导出，完成后再截图。".to_owned()));
                    } else if !self.hotkey_pending {
                        self.hotkey_pending = true;
                        return true;
                    }
                }
            }
            ShortcutEvent::Rejected(shortcut)
                if shortcut == self.shot_shortcut && self.shortcuts.is_some() =>
            {
                let message = format!(
                    "全局快捷键 {shortcut} 被系统拒绝，尚未启用；请修改组合键或用「截图」按钮。"
                );
                self.release_shot_shortcut();
                self.shot_shortcut_enabled = false;
                self.shortcut_recorder.native_press = None;
                self.shortcut_recorder.error = Some(message.clone());
                self.notice = Some(Notice::Warn(message));
            }
            _ => {}
        }
        false
    }

    fn dispatch_pending_shortcut(&mut self, ui: &mut Ui<'_>, modal_blocked: bool) {
        if std::mem::take(&mut self.hotkey_pending) {
            if self.shortcut_input_blocked(ui.elapsed()) {
                return;
            }
            if modal_blocked || self.modal_active() {
                self.notice = Some(Notice::Warn(self.modal_capture_warning()));
            } else {
                self.start_capture(ui);
            }
        }
    }

    /// Also protect the gap between necessary processing and the accepted final action.
    fn busy(&self) -> bool {
        self.delivery.is_some() || self.worker_busy()
    }

    fn worker_busy(&self) -> bool {
        matches!(
            &self.stage,
            Stage::Compressing { .. } | Stage::Exporting { .. }
        )
    }

    fn settings(&self) -> Settings {
        Settings {
            format: self.format,
            resize_long_edge: (self.resize_edge > 0).then_some(self.resize_edge),
            target_bytes: self.target_kib.checked_mul(1024).filter(|bytes| *bytes > 0),
            frame: self.frame_enabled.then_some(self.frame_options),
        }
    }

    fn select_target(&mut self, choice: TargetChoice) {
        if self.busy() {
            return;
        }
        self.target_choice = choice;
        self.custom_target_error = None;
        match choice {
            TargetChoice::Off => self.target_kib = 0,
            TargetChoice::Preset(kib) => self.target_kib = kib,
            TargetChoice::Custom => {
                if self.target_kib > 0 {
                    self.custom_target_input = self.target_kib.to_string();
                }
            }
        }
    }

    fn apply_custom_target(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        match parse_target_kib(&self.custom_target_input) {
            Ok(kib) => {
                self.target_kib = kib;
                self.custom_target_error = None;
                true
            }
            Err(error) => {
                self.custom_target_error = Some(error);
                false
            }
        }
    }

    fn failed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item.status, Status::Failed(_)))
            .count()
    }

    fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item.status, Status::Pending))
            .count()
    }

    fn can_export(&self) -> bool {
        let has_result = self
            .items
            .iter()
            .any(|item| matches!(item.status, Status::Done(_)));
        has_result && self.has_export_destination()
    }

    fn has_export_destination(&self) -> bool {
        self.dest_kind == DestKind::Beside
            || self.dest_folder.as_ref().is_some_and(|folder| {
                !matches!(&self.checked_folder, Some((checked, false)) if checked == folder)
            })
    }

    fn export_destination(&self) -> Option<ExportDestination> {
        if !self.has_export_destination() {
            return None;
        }
        match self.dest_kind {
            DestKind::Beside => Some(ExportDestination::Beside),
            DestKind::Folder => self.dest_folder.clone().map(ExportDestination::Folder),
        }
    }

    fn can_deliver_export(&self) -> bool {
        self.has_export_destination()
            && self
                .items
                .iter()
                .any(|item| !matches!(item.status, Status::Working))
    }

    /// Only a current preview may own an action through its own modal panel.
    fn delivery_modal_allowed(&self, id: Option<u64>) -> bool {
        matches!(self.shot, ShotPhase::Idle)
            && self.frame_draft.is_none()
            && self.remove_draft.is_none()
            && (!self.modal_active()
                || id.is_some_and(|id| {
                    self.preview
                        .current()
                        .is_some_and(|current| current.id == id)
                }))
    }

    fn copying_item(&self) -> Option<u64> {
        self.copy_task
            .as_ref()
            .map(|task| task.item_id)
            .or(match &self.delivery {
                Some(Delivery::Copy { id, .. }) => Some(*id),
                _ => None,
            })
    }

    fn set_export_folder(&mut self, folder: PathBuf) {
        if self.busy() {
            return;
        }
        self.dest_folder = Some(folder);
        self.checked_folder = None;
        if let Some(check) = &mut self.folder_check {
            check.stale = true;
        }
    }

    /// One metadata worker at a time, once per selected path; redraws never query the filesystem.
    /// While an old mount is slow, a newly selected folder can still export through its worker.
    fn request_folder_check(&mut self, waker: Waker) {
        if self.dest_kind != DestKind::Folder || self.folder_check.is_some() {
            return;
        }
        let Some(folder) = &self.dest_folder else {
            return;
        };
        if self
            .checked_folder
            .as_ref()
            .is_some_and(|(checked, _)| checked == folder)
        {
            return;
        }
        let folder = folder.clone();
        let path = folder.clone();
        let (tx, rx) = mpsc::channel();
        self.folder_check = Some(FolderCheck {
            folder,
            rx,
            stale: false,
        });
        std::thread::spawn(move || {
            let available = path.is_dir();
            let _ = tx.send(available);
            waker.wake();
        });
    }

    fn drain_folder_check(&mut self) {
        let Some(check) = &self.folder_check else {
            return;
        };
        let available = match check.rx.try_recv() {
            Ok(available) => available,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        let folder = check.folder.clone();
        let stale = check.stale;
        self.folder_check = None;
        if !stale
            && self.dest_kind == DestKind::Folder
            && self.dest_folder.as_ref() == Some(&folder)
        {
            self.checked_folder = Some((folder, available));
            if !available {
                self.notice = Some(Notice::Warn(
                    "保存的导出目录不可用，请重新选择文件夹。".to_owned(),
                ));
            }
        }
    }

    /// Drains the file dialog results and dropped files for this frame.
    fn take_inputs(&mut self, ui: &mut Ui<'_>, busy: bool) {
        let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
        if let Some(paths) = ui.file_dialog_result(ADD_DIALOG) {
            let paths = paths.to_vec();
            if !busy && !paths.is_empty() {
                self.add_paths(&paths);
            }
        }
        if let Some(paths) = ui.file_dialog_result(EXPORT_DIR_DIALOG)
            && !busy
            && let Some(dir) = paths.first()
        {
            self.set_export_folder(dir.clone());
        }
        if !dropped.is_empty() {
            if busy {
                self.notice = Some(Notice::Warn(
                    "正在压缩 / 导出，完成后再添加新的图片。".to_owned(),
                ));
            } else {
                self.add_paths(&dropped);
            }
        }
    }

    fn add_paths(&mut self, paths: &[PathBuf]) -> queue::AddReport {
        if self.busy() {
            self.notice = Some(Notice::Warn(
                "正在压缩 / 导出，完成后再添加新的图片。".to_owned(),
            ));
            return queue::AddReport::default();
        }
        let existing: Vec<PathBuf> = self.items.iter().map(|item| item.path.clone()).collect();
        let report = queue::collect_paths(paths, &existing, queue::MAX_BATCH);

        for path in &report.added {
            let original_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let id = self.next_id;
            self.next_id += 1;
            self.items.push(Item {
                id,
                path: path.clone(),
                name,
                original_bytes,
                status: Status::Pending,
                exported: Exported::No,
                thumb: Thumb::Pending,
            });
            // Every source (drop, dialog, paste, screenshot) ends up here, so every row gets a
            // thumbnail: decoded on a worker thread from the next `update`.
            self.thumb_queue.push((id, path.clone()));
        }
        if !report.added.is_empty() && matches!(self.stage, Stage::Done | Stage::Exported) {
            // New pending rows exist again: the main button goes back to 「压缩」.
            self.stage = Stage::Idle;
        }

        let mut parts: Vec<String> = Vec::new();
        if !report.added.is_empty() {
            parts.push(format!("已添加 {} 张", report.added.len()));
        }
        if report.skipped_duplicates > 0 {
            parts.push(format!("跳过 {} 张重复", report.skipped_duplicates));
        }
        if report.skipped_unsupported > 0 {
            parts.push(format!(
                "忽略 {} 个不支持的文件（只支持 JPEG / PNG）",
                report.skipped_unsupported
            ));
        }
        if report.skipped_over_limit > 0 {
            parts.push(format!(
                "{} 张超出单批 {} 张上限，未加入",
                report.skipped_over_limit,
                queue::MAX_BATCH
            ));
        }
        let skipped = report.skipped_unsupported + report.skipped_over_limit;
        self.notice = if parts.is_empty() {
            None
        } else if skipped > 0 {
            Some(Notice::Warn(parts.join(" · ")))
        } else {
            Some(Notice::Info(parts.join(" · ")))
        };
        report
    }

    /// ⌘V: save the clipboard image as `~/Pictures/AnyPic/paste-<stamp>.png` and queue it; a
    /// clipboard without an image only says so.
    fn paste_from_clipboard(&mut self, ui: &Ui<'_>) {
        // The clipboard is read only on the user's paste action, as CPUI asks: reading it every
        // frame is slow and can prompt on other platforms.
        let Some(image) = clipboard_image_for_paste(ui) else {
            self.notice = Some(Notice::Info("剪贴板里没有图片".to_owned()));
            return;
        };
        let (width, height) = image.size();
        let saved = paths::pictures_dir()
            .and_then(|dir| clipboard::save_pasted(image.png(), &dir, &paths::timestamp()));
        match saved {
            Ok(path) => {
                let report = self.add_paths(std::slice::from_ref(&path));
                if report.added.iter().any(|added| added == &path) {
                    self.notice = Some(Notice::Info(format!(
                        "已粘贴剪贴板图片 · {width} × {height} px → {}",
                        paths::tilde(&path)
                    )));
                }
            }
            Err(error) => self.notice = Some(Notice::Warn(format!("粘贴失败：{error}"))),
        }
    }

    /// A click may request processing, but never queues another clipboard worker behind one.
    fn start_delivery_copy(&mut self, id: u64, waker: Waker) -> bool {
        if self.copying_item().is_some() || !self.delivery_modal_allowed(Some(id)) {
            return false;
        }
        let Some(item) = self.items.iter().find(|item| item.id == id) else {
            return false;
        };
        if matches!(item.status, Status::Done(_)) {
            // A complete result can still be copied while an unrelated queue worker runs.
            let started = self.start_copy(id, waker);
            if started {
                self.notice = Some(Notice::Info("正在复制成品…".to_owned()));
            }
            return started;
        }
        if self.busy() || !matches!(item.status, Status::Pending | Status::Failed(_)) {
            return false;
        }
        let settings = self.settings();
        let jobs = self.compression_jobs(CompressScope::Selected(&[id]));
        self.invalidate_copy();
        self.delivery = Some(Delivery::Copy {
            id,
            intent: self.copy_intent,
            settings,
        });
        self.submit_compress_jobs(jobs, settings, None, waker);
        self.notice = Some(Notice::Info("正在处理并复制成品…".to_owned()));
        true
    }

    fn start_delivery_export(&mut self, scope: ExportScope<'_>, waker: Waker) -> bool {
        let item_id = match scope {
            ExportScope::Item(id) => Some(id),
            _ => None,
        };
        if self.busy() || !self.delivery_modal_allowed(item_id) {
            return false;
        }
        let Some(destination) = self.export_destination() else {
            return false;
        };
        let selected = match scope {
            ExportScope::Selected(ids) => Some(ids.len()),
            _ => None,
        };
        let ids: Vec<_> = self
            .items
            .iter()
            .filter(|item| scope.includes(item.id) && !matches!(item.status, Status::Working))
            .map(|item| item.id)
            .collect();
        if ids.is_empty() {
            if let Some(selected) = selected {
                self.notice = Some(Notice::Info(format!(
                    "已选 {selected} 张 · 本次可交付 0 张，跳过 {selected} 张"
                )));
            }
            return false;
        }
        let settings = self.settings();
        let jobs = self.compression_jobs(CompressScope::Selected(&ids));
        let export_started = jobs.is_empty();
        if export_started {
            if !self.start_export_scope(scope, waker) {
                return false;
            }
        } else {
            self.submit_compress_jobs(jobs, settings, selected, waker);
            self.notice = Some(Notice::Info("正在处理图片，完成后导出成品…".to_owned()));
        }
        self.delivery = Some(Delivery::Export {
            ids,
            destination,
            selected,
            settings,
            processing_failed: 0,
            export_started,
        });
        true
    }

    /// Run after preview synchronization, before accepting new UI input. Never wait or do IO here.
    fn advance_delivery(&mut self, waker: Waker) {
        if self.worker_busy() {
            return;
        }
        let Some(delivery) = self.delivery.take() else {
            return;
        };
        match delivery {
            Delivery::Copy {
                id,
                intent,
                settings,
            } => {
                if !self.copy_is_current(id, intent) {
                    return;
                }
                if settings != self.settings() {
                    self.invalidate_copy();
                    self.notice = Some(Notice::Warn("复制已取消：处理参数已改变。".to_owned()));
                    return;
                }
                if self.copy_task.is_some() {
                    self.delivery = Some(Delivery::Copy {
                        id,
                        intent,
                        settings,
                    });
                    return;
                }
                let item = self
                    .items
                    .iter()
                    .find(|item| item.id == id)
                    .expect("checked above");
                match &item.status {
                    Status::Done(_) => {
                        if self.start_copy(id, waker) {
                            self.notice = Some(Notice::Info("正在复制成品…".to_owned()));
                        }
                    }
                    Status::Failed(error) => {
                        self.notice = Some(Notice::Warn(format!(
                            "复制失败：图片处理失败（{error}），剪贴板未更改。"
                        )));
                    }
                    _ => {
                        self.notice = Some(Notice::Warn(
                            "复制失败：没有可交付的成品，剪贴板未更改。".to_owned(),
                        ));
                    }
                }
            }
            Delivery::Export {
                ids,
                destination,
                selected,
                settings,
                processing_failed,
                export_started,
            } => {
                if export_started {
                    let (mut saved, mut save_failed) = (0, 0);
                    for item in &self.items {
                        if !ids.contains(&item.id) || !matches!(item.status, Status::Done(_)) {
                            continue;
                        }
                        match item.exported {
                            Exported::Yes(_) => saved += 1,
                            Exported::Failed(_) => save_failed += 1,
                            Exported::No => {}
                        }
                    }
                    self.notice = Some(delivery_export_notice(
                        saved,
                        processing_failed,
                        save_failed,
                        selected,
                        ids.len(),
                        &destination.label(),
                    ));
                } else {
                    if settings != self.settings() {
                        self.notice = Some(Notice::Warn("导出已取消：处理参数已改变。".to_owned()));
                        return;
                    }
                    let jobs = self.export_jobs(ExportScope::Selected(&ids), &destination);
                    let processing_failed = ids.len().saturating_sub(jobs.len());
                    if jobs.is_empty() {
                        self.notice = Some(delivery_export_notice(
                            0,
                            processing_failed,
                            0,
                            selected,
                            ids.len(),
                            &destination.label(),
                        ));
                    } else {
                        self.submit_export_jobs(jobs, destination.label(), None, waker);
                        self.delivery = Some(Delivery::Export {
                            ids,
                            destination,
                            selected,
                            settings,
                            processing_failed,
                            export_started: true,
                        });
                    }
                }
            }
        }
        self.reconcile_queue_stage();
    }

    /// 「复制」: encode the compressed result as PNG on a worker thread (JPEG results are decoded
    /// and re-encoded; PNG results are already done), then hand it to `ui.copy_image` on the next
    /// frame.
    fn start_copy(&mut self, id: u64, waker: Waker) -> bool {
        if self.copy_task.is_some() {
            return false;
        }
        let Some(item) = self.items.iter().find(|item| item.id == id) else {
            return false;
        };
        let Status::Done(output) = &item.status else {
            return false;
        };
        let output = Arc::clone(output);
        let original_bytes = item.original_bytes;
        let output_bytes = output.bytes.len() as u64;
        self.invalidate_copy();
        let (tx, rx) = mpsc::channel();
        self.copy_task = Some(CopyTask {
            rx,
            item_id: id,
            intent: self.copy_intent,
        });
        std::thread::spawn(move || {
            let result = clipboard::clipboard_image(&output);
            let _ = tx.send(CopyDone {
                result,
                original_bytes,
                output_bytes,
            });
            waker.wake();
        });
        true
    }

    /// Cancel the intent, not the worker. Its receiver remains until it completes, preventing
    /// an invalidation followed by another click from creating parallel PNG transcodes.
    fn invalidate_copy(&mut self) {
        let cancelled = matches!(&self.delivery, Some(Delivery::Copy { intent, .. }) if *intent == self.copy_intent)
            || self
                .copy_task
                .as_ref()
                .is_some_and(|task| task.intent == self.copy_intent)
            || self.pending_copy.as_ref().is_some_and(|pending| {
                pending.item_id.is_some() && pending.intent == self.copy_intent
            });
        self.copy_intent = self.copy_intent.wrapping_add(1);
        self.pending_copy = None;
        if matches!(&self.delivery, Some(Delivery::Copy { .. })) {
            self.delivery = None;
        }
        if let Some(frame) = &mut self.copy_frame {
            frame.had_input = true;
        }
        if cancelled {
            self.notice = Some(Notice::Info("已取消这次复制。".to_owned()));
        }
    }

    fn copy_is_current(&self, item_id: u64, intent: u64) -> bool {
        self.copy_intent == intent && self.items.iter().any(|item| item.id == item_id)
    }

    fn drain_copy(&mut self) {
        let Some(task) = &self.copy_task else {
            return;
        };
        let (id, intent) = (task.item_id, task.intent);
        match task.rx.try_recv() {
            Ok(done) => {
                self.copy_task = None;
                if !self.copy_is_current(id, intent) {
                    return;
                }
                match done.result {
                    Ok(image) => {
                        self.pending_copy = Some(PendingCopy {
                            image,
                            item_id: Some(id),
                            intent,
                            notice: Some(Notice::Info(format!(
                                "已复制成品 · 原 {} → {}",
                                format_bytes(done.original_bytes),
                                format_bytes(done.output_bytes)
                            ))),
                        });
                    }
                    Err(error) => self.notice = Some(Notice::Warn(format!("复制失败：{error}"))),
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.copy_task = None;
                if self.copy_is_current(id, intent) {
                    self.notice = Some(Notice::Warn("复制失败：编码线程意外退出".to_owned()));
                }
            }
        }
    }

    /// Returns only the latest still-valid image. Kept separate from UI submission for tests.
    fn take_pending_copy(&mut self) -> Option<PendingCopy> {
        self.pending_copy.take().filter(|pending| {
            pending.intent == self.copy_intent
                && pending
                    .item_id
                    .is_none_or(|id| self.items.iter().any(|item| item.id == id))
        })
    }

    /// CPUI can hold Enter for a later pass after Tab. Remember input for the whole frame,
    /// rather than committing in an early pass before that later action can invalidate it.
    fn begin_copy_frame(&mut self, ui: &Ui<'_>) {
        let at = ui.elapsed();
        let input = ui.input();
        let had_input = input.pressed
            || input.released
            || input.down
            || input.secondary
            || input.middle_pressed
            || input.middle_released
            || input.cancel
            || !input.keys.is_empty()
            || !input.shortcuts.is_empty()
            || !input.text.is_empty()
            || !input.dropped.is_empty()
            || input.file_dialog.is_some()
            || input.scroll != 0.0
            || input.scroll_x != 0.0
            || self.shortcut_recorder.native_press.is_some();
        match &mut self.copy_frame {
            Some(frame) if frame.at == at => frame.had_input |= had_input,
            frame => *frame = Some(CopyFrame { at, had_input }),
        }
    }

    fn commit_copy(&mut self, ui: &mut Ui<'_>) {
        if self.pending_copy.is_some()
            && self
                .copy_frame
                .as_ref()
                .is_some_and(|frame| frame.had_input)
        {
            ui.request_repaint();
            return;
        }
        if let Some(pending) = self.take_pending_copy() {
            ui.copy_image(pending.image);
            if let Some(notice) = pending.notice {
                self.notice = Some(notice);
                // The notice is drawn before this final commit, so show it on the next frame.
                ui.waker().wake();
            }
        }
    }

    /// Off means no clipboard intent at all. A successful screenshot supersedes an older row
    /// copy, without dropping that worker's receiver or launching another worker.
    fn copy_screenshot(&mut self, png: Vec<u8>) -> Option<Result<(), String>> {
        if !self.shot_copy_to_clipboard {
            return None;
        }
        self.invalidate_copy();
        match ClipboardImage::from_png(png) {
            Some(image) => {
                self.pending_copy = Some(PendingCopy {
                    image,
                    item_id: None,
                    intent: self.copy_intent,
                    notice: None,
                });
                Some(Ok(()))
            }
            None => {
                eprintln!("[anypic] screenshot PNG rejected for the clipboard");
                Some(Err("PNG 数据无效".to_owned()))
            }
        }
    }

    /// Header line under the title. It names the screenshot hot key only while the switch is on.
    fn header_hint(&self) -> String {
        let paste = Shortcut::command('v');
        if self.shot_shortcut_enabled {
            format!(
                "拖入、粘贴（{paste}）或截图（{}）图片，直接复制成品或导出。支持 JPEG / PNG。",
                self.shot_shortcut
            )
        } else {
            format!("拖入、粘贴（{paste}）或截图图片，直接复制成品或导出。支持 JPEG / PNG。")
        }
    }

    /// Hover text of the 「截图」 button: mentions the global hot key only while it is enabled.
    fn shot_button_tooltip(&self) -> String {
        if self.shot_shortcut_enabled {
            format!("框选截图（全局快捷键 {}）", self.shot_shortcut)
        } else {
            "框选截图".to_owned()
        }
    }

    /// Second line of the empty drop zone: names the screenshot hot key only while it is on.
    fn empty_hint(&self) -> String {
        let paste = Shortcut::command('v');
        if self.shot_shortcut_enabled {
            format!(
                "或点右上角「添加图片…」 · 粘贴 {paste} · 截图 {} · 单批最多 {} 张",
                self.shot_shortcut,
                queue::MAX_BATCH
            )
        } else {
            format!(
                "或点右上角「添加图片…」 · 粘贴 {paste} · 点「截图」 · 单批最多 {} 张",
                queue::MAX_BATCH
            )
        }
    }

    /// Hands queued thumbnail jobs to the background workers, starting them on first use.
    /// Called from `App::update`, which has the waker the workers wake when a bitmap is ready.
    fn pump_thumbnails(&mut self, waker: Waker) {
        if self.thumb_queue.is_empty() {
            return;
        }
        let epoch = Arc::clone(&self.thumb_epoch);
        let pool = self
            .thumb_workers
            .get_or_insert_with(|| thumb::Pool::start(waker, epoch));
        for (id, path) in std::mem::take(&mut self.thumb_queue) {
            if !pool.submit(id, path) {
                // No worker is left to take it: show the file icon rather than a tile forever.
                if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                    item.thumb = Thumb::Failed;
                }
            }
        }
    }

    /// Applies finished thumbnail decodes (called from `App::update` whenever a worker wakes us).
    fn drain_thumbs(&mut self) {
        let Some(pool) = &self.thumb_workers else {
            return;
        };
        let mut done = Vec::new();
        let mut gone = false;
        loop {
            match pool.try_recv() {
                Ok(result) => done.push(result),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        if gone {
            // Every worker exited (bad files give `None`, not a panic): stop waiting on them and
            // let the rows that still had a tile show the file icon.
            self.thumb_workers = None;
            for item in &mut self.items {
                if matches!(item.thumb, Thumb::Pending) {
                    item.thumb = Thumb::Failed;
                }
            }
        }
        for result in done {
            let Some(item) = self.items.iter_mut().find(|item| item.id == result.id) else {
                continue; // the row was cleared while its thumbnail decoded
            };
            item.thumb = match result.bitmap {
                Some(bitmap) => Thumb::Ready(bitmap),
                None => Thumb::Failed,
            };
        }
    }

    /// Starts a screenshot: hides the main window, lets a worker wait for it to leave the screen
    /// and capture the main display, then opens the overlay. Shared by the 「截图」 button and
    /// the global hot key.
    fn start_capture(&mut self, ui: &mut Ui<'_>) {
        if !matches!(self.shot, ShotPhase::Idle) || self.busy() || self.modal_active() {
            return;
        }
        let target = TargetMonitor::primary(ui);
        let (sender, receiver) = mpsc::channel();
        let waker = ui.waker();
        self.shot_inbox = Some(receiver);
        self.shot = ShotPhase::Capturing { target };
        self.notice = None;
        // The hide is applied after this frame; the worker waits HIDE_SETTLE before capturing.
        ui.hide_window();
        eprintln!(
            "[anypic] capture start: target bounds=({:.0},{:.0} {:.0}x{:.0})",
            target.bounds.x, target.bounds.y, target.bounds.w, target.bounds.h
        );
        std::thread::spawn(move || {
            // Offscreen tests must never read the host desktop, even if input routing regresses.
            let result = if cfg!(test) {
                Err("测试中禁止真实屏幕捕获".to_owned())
            } else {
                capture::capture_primary_display(HIDE_SETTLE)
            };
            let _ = sender.send(result);
            waker.wake();
        });
    }

    /// One frame of the overlay window: input state machine plus the custom paint area.
    fn overlay_ui(&mut self, ui: &mut Ui<'_>) {
        // CPUI's `always_on_top` maps to the floating level (3), which is below the menu bar (24)
        // and Dock (20). One message to the native NSWindow raises the overlay above both.
        if !self.overlay_raised {
            self.overlay_raised = raise_overlay_window(ui);
            if self.overlay_raised {
                eprintln!("[anypic] overlay raised above menu bar and Dock");
            }
        }
        let (mut window_w, mut window_h) = ui.window_size();
        if (window_w <= 0.0 || window_h <= 0.0)
            && let ShotPhase::Overlay(overlay) = &self.shot
        {
            window_w = overlay.target.bounds.w;
            window_h = overlay.target.bounds.h;
        }
        let input = ui.input();
        let pointer = input.pointer;
        let pressed = input.pressed;
        let released = input.released;
        let secondary = input.secondary;
        let input_cancelled = input.cancel;
        let escape = ui.key_pressed(Key::Escape);

        // Fills the overlay window and asks for a frame on every pointer move (for the crosshair
        // and the live size readout).
        ui.custom_area(PAINT_OVERLAY, Sizing::FILL, Sizing::FILL)
            .track_pointer();
        ui.set_cursor(CursorIcon::Crosshair);

        let mut end: Option<OverlayEnd> = None;
        if let ShotPhase::Overlay(overlay) = &mut self.shot
            && !overlay.ended
        {
            let clamp = |p: (f32, f32)| {
                (
                    p.0.clamp(0.0, window_w.max(0.0)),
                    p.1.clamp(0.0, window_h.max(0.0)),
                )
            };
            if escape || secondary || input_cancelled {
                end = Some(OverlayEnd::Cancelled);
            } else {
                if pressed && let Some(p) = pointer {
                    let p = clamp(p);
                    overlay.drag = Some(Drag {
                        start: p,
                        current: p,
                    });
                }
                if let Some(drag) = &mut overlay.drag {
                    if let Some(p) = pointer {
                        drag.current = clamp(p);
                    }
                    if released {
                        let selection =
                            LogicalRect::from_drag(drag.start, drag.current, (window_w, window_h));
                        if !selection.is_drag() {
                            end = Some(OverlayEnd::TooSmall);
                        } else {
                            match to_pixel_rect(
                                selection,
                                (window_w, window_h),
                                overlay.capture.size(),
                            ) {
                                Some(rect) => {
                                    let stamp = paths::timestamp();
                                    let saved = paths::pictures_dir().and_then(|dir| {
                                        capture::save_crop(&overlay.capture, rect, &dir, &stamp)
                                    });
                                    end = Some(match saved {
                                        Ok(saved) => OverlayEnd::Saved(saved),
                                        Err(error) => OverlayEnd::Failed(error),
                                    });
                                }
                                None => end = Some(OverlayEnd::TooSmall),
                            }
                        }
                    }
                }
            }
            if end.is_some() {
                overlay.ended = true;
                overlay.drag = None;
            }
        }

        if let Some(end) = end {
            match end {
                OverlayEnd::Saved(saved) => {
                    eprintln!(
                        "[anypic] saved {} ({}x{} px, {} bytes)",
                        saved.path.display(),
                        saved.width,
                        saved.height,
                        saved.png.len()
                    );
                    // 「截图后复制到剪贴板」: the PNG that was just written goes on the
                    // clipboard, through the same `pending_copy` path as 「复制」.
                    let report = self.add_paths(std::slice::from_ref(&saved.path));
                    if report.added.iter().any(|added| added == &saved.path) {
                        let copied = self.copy_screenshot(saved.png);
                        let name = saved
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let notice =
                            saved_shot_notice(saved.width, saved.height, &name, copied.as_ref());
                        if matches!(copied, Some(Ok(()))) {
                            if let Some(pending) = &mut self.pending_copy {
                                pending.notice = Some(notice);
                            }
                            // Do not claim the clipboard write before the main-window commit.
                            self.notice =
                                Some(saved_shot_notice(saved.width, saved.height, &name, None));
                        } else {
                            self.notice = Some(notice);
                        }
                    }
                }
                OverlayEnd::Cancelled => {
                    eprintln!("[anypic] overlay cancelled");
                    self.notice = Some(Notice::Info("已取消截图。".to_owned()));
                }
                OverlayEnd::TooSmall => {
                    eprintln!("[anypic] selection too small; cancelled");
                    self.notice = Some(Notice::Info("选区太小，已取消截图。".to_owned()));
                }
                OverlayEnd::Failed(error) => {
                    eprintln!("[anypic] save failed: {error}");
                    self.notice = Some(Notice::Warn(format!("保存截图失败：{error}")));
                }
            }
            self.overlay_finished = true;
            ui.close_window();
        }
    }

    /// Custom paint for the overlay: the frozen screenshot, the dim mask outside the selection,
    /// the frame around it, the live pixel-size pill and the hint pill.
    fn paint_overlay(&self, frame: &mut Frame<'_>, rect: Rect) {
        let ShotPhase::Overlay(overlay) = &self.shot else {
            return;
        };
        let clip = frame.bounds();
        let (image_w, image_h) = overlay.capture.size();

        // Frozen screenshot, drawn 1:1 in physical pixels when image and window agree in scale.
        frame.pixels_scaled(rect, image_w, image_h, overlay.capture.rgba(), clip);

        let dim = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: DIM_ALPHA,
        };
        let selection = overlay
            .drag
            .map(|d| LogicalRect::from_drag(d.start, d.current, (rect.w, rect.h)));
        let Some(sel) = selection.filter(|s| s.w > 0.0 && s.h > 0.0) else {
            frame.rect(rect, dim);
            draw_hint(frame, rect, "拖拽框选  ·  Esc / 右键取消");
            return;
        };

        // Everything outside the selection is dimmed; inside stays at the original brightness.
        let (x, y) = (rect.x + sel.x, rect.y + sel.y);
        let (w, h) = (sel.w, sel.h);
        frame.rect(Rect::new(rect.x, rect.y, rect.w, sel.y), dim);
        frame.rect(Rect::new(rect.x, y + h, rect.w, rect.h - sel.y - h), dim);
        frame.rect(Rect::new(rect.x, y, sel.x, h), dim);
        frame.rect(Rect::new(x + w, y, rect.w - sel.x - w, h), dim);

        // A 1 px dark halo under a 2 px white frame, so the edge reads on light and dark content.
        let halo = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.35,
        };
        let white = Color::hex(0xffffff);
        frame.rect(Rect::new(x - 2.0, y - 2.0, w + 4.0, 1.0), halo);
        frame.rect(Rect::new(x - 2.0, y + h + 1.0, w + 4.0, 1.0), halo);
        frame.rect(Rect::new(x - 2.0, y - 2.0, 1.0, h + 4.0), halo);
        frame.rect(Rect::new(x + w + 1.0, y - 2.0, 1.0, h + 4.0), halo);
        let border = 2.0;
        frame.rect(Rect::new(x - 1.0, y - 1.0, w + 2.0, border), white);
        frame.rect(Rect::new(x - 1.0, y + h - 1.0, w + 2.0, border), white);
        frame.rect(Rect::new(x - 1.0, y - 1.0, border, h + 2.0), white);
        frame.rect(Rect::new(x + w - 1.0, y - 1.0, border, h + 2.0), white);

        // The size label shows the PNG's physical pixel dimensions, i.e. exactly what is saved.
        if let Some(pixels) = to_pixel_rect(sel, (rect.w, rect.h), (image_w, image_h)) {
            let label = format!("{} × {}", pixels.w, pixels.h);
            let font = Font::ui(13.0);
            let (pill_w, pill_h) = pill_size(frame, &label, font);
            let gap = 10.0;
            let mut lx = x + w + gap;
            let mut ly = y + h + gap;
            if lx + pill_w > rect.x + rect.w - 8.0 {
                lx = x + w - pill_w;
            }
            if lx < rect.x + 8.0 {
                lx = x;
            }
            if ly + pill_h > rect.y + rect.h - 8.0 {
                ly = y - pill_h - gap;
            }
            if ly < rect.y + 8.0 {
                ly = y + gap;
            }
            let max_x = (rect.x + rect.w - pill_w - 8.0).max(rect.x + 8.0);
            let max_y = (rect.y + rect.h - pill_h - 8.0).max(rect.y + 8.0);
            lx = lx.clamp(rect.x + 8.0, max_x);
            ly = ly.clamp(rect.y + 8.0, max_y);
            draw_pill(frame, Rect::new(lx, ly, pill_w, pill_h), &label, font, clip);
        }
    }

    /// Settings changed: every existing result is stale, so reset rows to pending (dropping the
    /// compressed bytes) and put the main button back to 「压缩」.
    fn on_settings_changed(&mut self) {
        if self.busy() {
            return;
        }
        self.invalidate_copy();
        self.close_preview();
        self.preview.close();
        self.last_settings = self.settings();
        for item in &mut self.items {
            if !matches!(item.status, Status::Pending) {
                item.status = Status::Pending;
                item.exported = Exported::No;
            }
        }
        if matches!(self.stage, Stage::Done | Stage::Exported) {
            self.stage = Stage::Idle;
            self.notice = None;
        }
    }

    fn clear_queue(&mut self) {
        if self.busy() {
            return;
        }
        self.invalidate_copy();
        self.close_preview();
        self.preview.close();
        self.items.clear();
        self.queue_view.clear_selection();
        self.close_remove_confirmation();
        // Queued and in-flight thumbnail decodes belong to rows that are gone now.
        self.thumb_queue.clear();
        self.thumb_epoch.fetch_add(1, Ordering::Relaxed);
        self.stage = Stage::Idle;
        self.notice = None;
    }

    fn remove_item(&mut self, id: u64) -> bool {
        if self.busy() {
            return false;
        }
        let Some(index) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        if self
            .copy_task
            .as_ref()
            .is_some_and(|task| task.item_id == id)
            || self
                .pending_copy
                .as_ref()
                .is_some_and(|pending| pending.item_id == Some(id))
        {
            self.invalidate_copy();
        }
        if self
            .preview
            .current()
            .is_some_and(|current| current.id == id)
        {
            self.close_preview();
        }
        self.preview.forget(id);
        let item = self.items.remove(index);
        self.queue_view.set_selected(id, false);
        if let Some(draft) = &mut self.remove_draft {
            draft.entries.retain(|(entry_id, _)| *entry_id != id);
            if draft.entries.is_empty() {
                self.close_remove_confirmation();
            }
        }
        self.thumb_queue.retain(|(job_id, _)| *job_id != id);
        // In-flight thumbnails use IDs, so they can finish safely without cancelling other rows.
        self.reconcile_queue_stage();
        self.notice = Some(Notice::Info(format!(
            "已移出队列 · {}（文件未删除）",
            item.name
        )));
        true
    }

    fn reconcile_queue_stage(&mut self) {
        if self.worker_busy() {
            return;
        }
        self.stage = if self.items.is_empty() || self.pending_count() > 0 {
            Stage::Idle
        } else if matches!(self.stage, Stage::Exported) {
            Stage::Exported
        } else {
            Stage::Done
        };
    }

    fn start_compress(&mut self, waker: Waker) {
        self.start_compress_scope(CompressScope::Unfinished, waker);
    }

    fn start_compress_scope(&mut self, scope: CompressScope<'_>, waker: Waker) -> bool {
        let selected = match scope {
            CompressScope::Selected(ids) | CompressScope::FailedSelected(ids) => Some(ids.len()),
            _ => None,
        };
        if self.busy()
            || !matches!(self.shot, ShotPhase::Idle)
            || (selected.is_some() && self.modal_active())
        {
            return false;
        }
        let jobs = self.compression_jobs(scope);
        if jobs.is_empty() {
            if let Some(selected) = selected {
                self.notice = Some(Notice::Info(format!(
                    "已选 {selected} 张 · 本次可处理 0 张，跳过 {selected} 张"
                )));
            }
            return false;
        }
        self.submit_compress_jobs(jobs, self.settings(), selected, waker);
        true
    }

    fn compression_jobs(&self, scope: CompressScope<'_>) -> Vec<(usize, PathBuf)> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| match scope {
                CompressScope::Unfinished => {
                    matches!(item.status, Status::Pending | Status::Failed(_))
                }
                CompressScope::Failed => matches!(item.status, Status::Failed(_)),
                CompressScope::FailedItem(id) => {
                    item.id == id && matches!(item.status, Status::Failed(_))
                }
                CompressScope::Selected(ids) => {
                    ids.contains(&item.id)
                        && matches!(item.status, Status::Pending | Status::Failed(_))
                }
                CompressScope::FailedSelected(ids) => {
                    ids.contains(&item.id) && matches!(item.status, Status::Failed(_))
                }
            })
            .map(|(index, item)| (index, item.path.clone()))
            .collect()
    }

    fn submit_compress_jobs(
        &mut self,
        jobs: Vec<(usize, PathBuf)>,
        settings: Settings,
        selected: Option<usize>,
        waker: Waker,
    ) {
        debug_assert!(!jobs.is_empty());
        for (index, _) in &jobs {
            self.items[*index].status = Status::Working;
            self.items[*index].exported = Exported::No;
        }
        let total = jobs.len();
        let indices = jobs.iter().map(|(index, _)| *index).collect();
        let (tx, rx) = mpsc::channel::<JobDone>();
        std::thread::spawn(move || {
            for (index, path) in jobs {
                let result = compress::compress_file(&path, &settings);
                if tx.send(JobDone { index, result }).is_err() {
                    return;
                }
                waker.wake();
            }
        });
        self.stage = Stage::Compressing {
            rx,
            total,
            remaining: total,
            indices,
            selected,
        };
        self.notice = None;
    }

    fn start_export(&mut self, waker: Waker) {
        self.start_delivery_export(ExportScope::All, waker);
    }

    fn start_export_scope(&mut self, scope: ExportScope<'_>, waker: Waker) -> bool {
        let selected = match scope {
            ExportScope::Selected(ids) => Some(ids.len()),
            _ => None,
        };
        if self.busy()
            || !self.can_export()
            || (selected.is_some()
                && (self.modal_active() || !matches!(self.shot, ShotPhase::Idle)))
        {
            return false;
        }
        let Some(destination) = self.export_destination() else {
            return false;
        };
        let jobs = self.export_jobs(scope, &destination);
        if jobs.is_empty() {
            if let Some(selected) = selected {
                self.notice = Some(Notice::Info(format!(
                    "已选 {selected} 张 · 本次可处理 0 张，跳过 {selected} 张"
                )));
            }
            return false;
        }
        self.submit_export_jobs(jobs, destination.label(), selected, waker);
        true
    }

    fn export_jobs(
        &self,
        scope: ExportScope<'_>,
        destination: &ExportDestination,
    ) -> Vec<ExportJob> {
        let mut jobs = Vec::new();
        // Enumerate before filtering: replies retain the original vector index, not a view index.
        for (index, item) in self.items.iter().enumerate() {
            if !scope.includes(item.id) {
                continue;
            }
            let Status::Done(output) = &item.status else {
                continue;
            };
            let file_name = queue::output_file_name(&item.path, output.codec.extension());
            jobs.push((
                index,
                destination.directory_for(&item.path),
                file_name,
                Arc::clone(output),
            ));
        }
        jobs
    }

    fn submit_export_jobs(
        &mut self,
        jobs: Vec<ExportJob>,
        destination: String,
        selected: Option<usize>,
        waker: Waker,
    ) {
        debug_assert!(!jobs.is_empty());
        let indices: Vec<usize> = jobs.iter().map(|(index, ..)| *index).collect();
        for &index in &indices {
            self.items[index].exported = Exported::No;
        }
        let total = jobs.len();
        let (tx, rx) = mpsc::channel::<ExportDone>();
        std::thread::spawn(move || {
            for (index, dir, file_name, output) in jobs {
                let result = queue::write_unique(&dir, &file_name, &output.bytes)
                    .map_err(|e| format!("{}：{e}", dir.display()));
                if tx.send(ExportDone { index, result }).is_err() {
                    return;
                }
                waker.wake();
            }
        });
        self.stage = Stage::Exporting {
            rx,
            total,
            remaining: total,
            destination,
            indices,
            selected,
        };
        self.notice = None;
    }

    /// Applies finished background work (called from `App::update` whenever the worker wakes us).
    fn drain_workers(&mut self) {
        let stage = std::mem::replace(&mut self.stage, Stage::Idle);
        match stage {
            Stage::Compressing {
                rx,
                total,
                mut remaining,
                indices,
                selected,
            } => {
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(done) => {
                            if !indices.contains(&done.index) {
                                continue;
                            }
                            let Some(item) = self.items.get_mut(done.index) else {
                                continue;
                            };
                            if !matches!(item.status, Status::Working) {
                                continue;
                            }
                            remaining = remaining.saturating_sub(1);
                            item.status = match done.result {
                                Ok(output) => Status::Done(Arc::new(output)),
                                Err(error) => Status::Failed(error.to_string()),
                            };
                            if remaining == 0 {
                                break;
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if disconnected && remaining > 0 {
                    for &index in &indices {
                        if let Some(item) = self.items.get_mut(index)
                            && matches!(item.status, Status::Working)
                        {
                            item.status = Status::Failed("压缩线程意外退出".to_owned());
                        }
                    }
                    remaining = 0;
                }
                if remaining == 0 {
                    self.stage = Stage::Idle;
                    self.reconcile_queue_stage();
                    if selected.is_some() {
                        let (mut ok, mut failed) = (0, 0);
                        for &index in &indices {
                            match self.items[index].status {
                                Status::Done(_) => ok += 1,
                                Status::Failed(_) => failed += 1,
                                _ => {}
                            }
                        }
                        let suffix = selection_suffix(selected, total);
                        self.notice = Some(if failed == 0 {
                            Notice::Info(format!("已压缩 {ok} 张{suffix}"))
                        } else {
                            Notice::Warn(format!("已压缩 {ok} 张，{failed} 张失败{suffix}"))
                        });
                    }
                } else {
                    self.stage = Stage::Compressing {
                        rx,
                        total,
                        remaining,
                        indices,
                        selected,
                    };
                }
            }
            Stage::Exporting {
                rx,
                total,
                mut remaining,
                destination,
                indices,
                selected,
            } => {
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(done) => {
                            if !indices.contains(&done.index) {
                                continue;
                            }
                            let Some(item) = self.items.get_mut(done.index) else {
                                continue;
                            };
                            if !matches!(item.exported, Exported::No) {
                                continue;
                            }
                            remaining = remaining.saturating_sub(1);
                            item.exported = match done.result {
                                Ok(path) => Exported::Yes(path),
                                Err(error) => Exported::Failed(error),
                            };
                            if remaining == 0 {
                                break;
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if disconnected && remaining > 0 {
                    for &index in &indices {
                        let item = &mut self.items[index];
                        if matches!(item.exported, Exported::No) {
                            item.exported = Exported::Failed("导出线程意外退出".to_owned());
                        }
                    }
                    remaining = 0;
                }
                if remaining == 0 {
                    self.stage = Stage::Exported;
                    // A single-item export may leave pending rows. Keep their Compress action.
                    self.reconcile_queue_stage();
                    let (mut ok, mut failed) = (0usize, 0usize);
                    for &index in &indices {
                        match self.items[index].exported {
                            Exported::Yes(_) => ok += 1,
                            Exported::Failed(_) => failed += 1,
                            Exported::No => {}
                        }
                    }
                    let suffix = selection_suffix(selected, total);
                    self.notice = Some(if failed == 0 {
                        Notice::Info(format!("已导出 {ok} 张{suffix} → {destination}"))
                    } else {
                        Notice::Warn(format!(
                            "已导出 {ok} 张，{failed} 张失败{suffix} → {destination}"
                        ))
                    });
                } else {
                    self.stage = Stage::Exporting {
                        rx,
                        total,
                        remaining,
                        destination,
                        indices,
                        selected,
                    };
                }
            }
            other => self.stage = other,
        }
    }

    fn footer_summary(&self) -> String {
        if let Some(delivery) = &self.delivery {
            let progress = match &self.stage {
                Stage::Compressing {
                    total, remaining, ..
                } => {
                    format!("处理中 {}/{}", total - remaining, total)
                }
                Stage::Exporting {
                    total, remaining, ..
                } => {
                    format!("导出中 {}/{}", total - remaining, total)
                }
                _ => "正在准备成品".to_owned(),
            };
            return match delivery {
                Delivery::Copy { .. } => format!("{progress} · 完成后复制成品"),
                Delivery::Export {
                    ids,
                    selected,
                    processing_failed,
                    ..
                } => {
                    let mut summary = format!(
                        "{progress} · 本次交付 {} 张{}",
                        ids.len(),
                        selection_suffix(*selected, ids.len())
                    );
                    if *processing_failed > 0 {
                        summary.push_str(&format!(" · {processing_failed} 张处理失败"));
                    }
                    summary
                }
            };
        }
        let n = self.items.len();
        if n == 0 {
            return format!("队列为空 · 单批最多 {} 张", queue::MAX_BATCH);
        }
        let total_orig: u64 = self.items.iter().map(|item| item.original_bytes).sum();
        let done_count = self
            .items
            .iter()
            .filter(|item| matches!(item.status, Status::Done(_)))
            .count();
        let failed_count = self
            .items
            .iter()
            .filter(|item| matches!(item.status, Status::Failed(_)))
            .count();
        match &self.stage {
            Stage::Idle => {
                let mut text = if done_count > 0 {
                    format!(
                        "共 {n} 张 · 原 {} · 已完成 {done_count} 张",
                        format_bytes(total_orig)
                    )
                } else {
                    format!("共 {n} 张 · 原 {}", format_bytes(total_orig))
                };
                if failed_count > 0 {
                    text.push_str(&format!(" · {failed_count} 张失败"));
                }
                text
            }
            Stage::Compressing {
                total, remaining, ..
            } => format!("压缩中 {}/{} · 共 {n} 张", total - remaining, total),
            Stage::Done | Stage::Exporting { .. } | Stage::Exported => {
                let (mut orig_done, mut out_done) = (0u64, 0u64);
                for item in &self.items {
                    if let Status::Done(output) = &item.status {
                        orig_done += item.original_bytes;
                        out_done += output.bytes.len() as u64;
                    }
                }
                let mut parts = vec![
                    format!("完成 {done_count}/{n} 张"),
                    format!("{} → {}", format_bytes(orig_done), format_bytes(out_done)),
                    size_change(orig_done, out_done),
                ];
                let framed = self
                    .items
                    .iter()
                    .filter(
                        |item| matches!(&item.status, Status::Done(output) if output.frame_applied),
                    )
                    .count();
                let missed = self
                    .items
                    .iter()
                    .filter(
                        |item| matches!(&item.status, Status::Done(output) if output.target_missed),
                    )
                    .count();
                if framed > 0 {
                    parts.push(format!("已美化 {framed} 张"));
                }
                if missed > 0 {
                    parts.push(format!("{missed} 张未达目标"));
                }
                if failed_count > 0 {
                    parts.push(format!("{failed_count} 张失败"));
                }
                match &self.stage {
                    Stage::Exporting {
                        total, remaining, ..
                    } => parts.push(format!("导出中 {}/{}", total - remaining, total)),
                    Stage::Exported => {
                        let ok = self
                            .items
                            .iter()
                            .filter(|item| matches!(item.exported, Exported::Yes(_)))
                            .count();
                        let bad = self
                            .items
                            .iter()
                            .filter(|item| matches!(item.exported, Exported::Failed(_)))
                            .count();
                        parts.push(if bad == 0 {
                            format!("已导出 {ok} 张")
                        } else {
                            format!("已导出 {ok} 张 · 导出失败 {bad} 张")
                        });
                    }
                    _ => {}
                }
                parts.join(" · ")
            }
        }
    }

    fn current_frame_draft(&self) -> FrameDraft {
        FrameDraft {
            enabled: self.frame_enabled,
            options: self.frame_options,
        }
    }

    fn open_frame_settings(&mut self) -> bool {
        if self.busy() || !matches!(self.shot, ShotPhase::Idle) || self.modal_active() {
            return false;
        }
        self.frame_draft = Some(self.current_frame_draft());
        self.frame_preview = None;
        true
    }

    fn cancel_frame_draft(&mut self) {
        self.frame_draft = None;
        self.frame_preview = None;
    }

    fn apply_frame_draft(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        let Some(draft) = self.frame_draft.take() else {
            return false;
        };
        self.frame_enabled = draft.enabled;
        self.frame_options = draft.options;
        self.frame_preview = None;
        if self.settings() != self.last_settings {
            self.on_settings_changed();
            self.notice = Some(Notice::Info(if self.frame_enabled {
                "美化已开启 · 重新压缩后复制 / 导出。".to_owned()
            } else {
                "美化已关闭 · 重新压缩以更新结果。".to_owned()
            }));
        }
        // As with M5's other controls, failed persistence warns but does not undo an applied
        // setting. sync_prefs records the attempt so the following draw does not write again.
        self.sync_prefs();
        true
    }

    fn refresh_frame_preview(&mut self, draft: FrameDraft) {
        let style = draft.enabled.then_some(draft.options);
        if self
            .frame_preview
            .as_ref()
            .is_some_and(|preview| preview.style == style)
        {
            return;
        }
        self.frame_preview = Some(FramePreview {
            style,
            image: style_preview(style),
        });
    }

    fn frame_dialog_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let mut draft = self
            .frame_draft
            .unwrap_or_else(|| self.current_frame_draft());
        let busy = self.busy();
        let mut handled = false;
        let action = ui
            .dialog(FRAME_DIALOG)
            .title("截图卡片美化")
            .children(|ui| {
                handled = true;
                let mut action = None;
                ui.column().w_fill().gap(12).children(|ui| {
                    ui.switch(&mut draft.enabled, "启用卡片美化").disabled(busy);
                    ui.row().w_fill().gap(20).items_start().children(|ui| {
                        ui.column()
                            .w(160)
                            .gap(12)
                            .disabled(busy || !draft.enabled)
                            .children(|ui| {
                                ui.column().gap(4).children(|ui| {
                                    ui.text("纯色背景").text_sm().muted();
                                    ui.select(
                                        &mut draft.options.background,
                                        FRAME_BACKGROUND_OPTIONS,
                                    )
                                    .w(160)
                                    .aria_label("纯色背景");
                                });
                                ui.column().gap(4).children(|ui| {
                                    ui.text("外围留白").text_sm().muted();
                                    ui.select(&mut draft.options.padding, FRAME_PADDING_OPTIONS)
                                        .w(160)
                                        .aria_label("外围留白");
                                });
                                ui.column().gap(4).children(|ui| {
                                    ui.text("截图圆角").text_sm().muted();
                                    ui.select(&mut draft.options.corners, FRAME_CORNER_OPTIONS)
                                        .w(160)
                                        .aria_label("截图圆角");
                                });
                                ui.switch(&mut draft.options.stroke, "细描边");
                                ui.switch(&mut draft.options.shadow, "轻阴影");
                            });
                        ui.column().w_fill().gap(8).children(|ui| {
                            self.refresh_frame_preview(draft);
                            ui.text("样式示意 · 非原图预览").text_sm().muted();
                            ui.custom_area(PAINT_FRAME_PREVIEW, Sizing::FILL, 155)
                                .aria_label("卡片样式示意，非原图预览");
                            if let Some(FramePreview {
                                image: Err(error), ..
                            }) = &self.frame_preview
                            {
                                let danger = ui.theme().danger;
                                ui.text(error).text_sm().text_color(danger);
                            }
                            ui.text("作用于处理后的复制 / 导出；原始截图与截图自动复制不加边框。")
                                .text_sm()
                                .muted()
                                .w_fill();
                            ui.text("美化可能增大体积；缩放限制最终画布，未达目标会提示。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        });
                    });
                    ui.row().w_fill().gap(8).justify_end().children(|ui| {
                        if ui.key("frame-cancel", |ui| ui.button("取消").outline().clicked()) {
                            action = Some(FrameDialogAction::Cancel);
                        }
                        if ui.key("frame-apply", |ui| {
                            ui.button("应用").primary().disabled(busy).clicked()
                        }) {
                            action = Some(FrameDialogAction::Apply);
                        }
                    });
                });
                action
            });
        if self.frame_draft.is_some() {
            self.frame_draft = Some(draft);
        }
        match action.flatten() {
            Some(FrameDialogAction::Apply) if self.apply_frame_draft() => {
                ui.close_dialog(FRAME_DIALOG)
            }
            Some(FrameDialogAction::Cancel) => {
                self.cancel_frame_draft();
                ui.close_dialog(FRAME_DIALOG);
            }
            _ => {}
        }
        // Must be checked after declaring the dialog: Escape / scrim dismissal is decided there.
        if ui.dialog_dismissed(FRAME_DIALOG) {
            self.cancel_frame_draft();
        }
        handled
    }

    fn paint_frame_preview(&self, frame: &mut Frame<'_>, rect: Rect) {
        let Some(FramePreview {
            image: Ok(bitmap), ..
        }) = &self.frame_preview
        else {
            return;
        };
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let (w, h) = bitmap.size();
        let scale = (rect.w / w as f32).min(rect.h / h as f32);
        let (dw, dh) = (w as f32 * scale, h as f32 * scale);
        let dest = Rect::new(
            rect.x + (rect.w - dw) / 2.0,
            rect.y + (rect.h - dh) / 2.0,
            dw,
            dh,
        );
        frame.pixels_scaled(dest, w, h, bitmap.rgba(), rect.intersect(frame.bounds()));
    }

    fn modal_active(&self) -> bool {
        self.frame_draft.is_some()
            || self.preview.is_open()
            || self.remove_draft.is_some()
            || self.modal_visible
    }

    fn modal_capture_warning(&self) -> String {
        if self.frame_draft.is_some() {
            "请先应用或取消美化设置，再截图。".to_owned()
        } else if self.remove_draft.is_some() {
            "请先确认或取消移出所选，再截图。".to_owned()
        } else {
            "请先关闭预览或美化设置，再截图。".to_owned()
        }
    }

    fn preview_source(&self, id: u64) -> Option<preview::Source> {
        let item = self.items.iter().find(|item| item.id == id)?;
        Some(match &item.status {
            Status::Done(output) => preview::Source::Output(Arc::clone(output)),
            _ => preview::Source::Original(item.path.clone()),
        })
    }

    fn open_preview(&mut self, id: u64) -> bool {
        if self.modal_active() || !matches!(self.shot, ShotPhase::Idle) {
            return false;
        }
        let Some(source) = self.preview_source(id) else {
            return false;
        };
        // Viewing supersedes an uncommitted clipboard intent, but its single-flight worker
        // remains until it drains. A new explicit copy can then use the full current result.
        self.invalidate_copy();
        self.preview.select(id, source);
        self.preview_open_pending = true;
        true
    }

    fn close_preview(&mut self) {
        if self.preview.is_open() {
            self.invalidate_copy();
            self.preview.close();
            self.preview_close_pending = true;
            self.preview_open_pending = false;
        }
    }

    fn navigate_preview(&mut self, direction: isize) -> bool {
        let Some(current) = self.preview.current() else {
            return false;
        };
        let Some(index) = self.items.iter().position(|item| item.id == current.id) else {
            self.close_preview();
            return false;
        };
        let Some(next) = index
            .checked_add_signed(direction)
            .and_then(|next| self.items.get(next))
        else {
            return false;
        };
        let id = next.id;
        let source = self.preview_source(id).expect("existing next item");
        self.invalidate_copy();
        self.preview.select(id, source)
    }

    fn sync_preview(&mut self) {
        if let Some((id, was_original)) = self.preview.current().map(|current| {
            (
                current.id,
                matches!(&current.source, preview::Source::Original(_)),
            )
        }) {
            match self.preview_source(id) {
                Some(source) => {
                    // Only an accepted wait for this exact Original → Output transition can
                    // rebase. Manual navigation and every other source change still cancel.
                    let waiting_copy =
                        if was_original && matches!(&source, preview::Source::Output(_)) {
                            match &self.delivery {
                                Some(Delivery::Copy {
                                    id: waiting_id,
                                    intent,
                                    settings,
                                }) if *waiting_id == id
                                    && self.copy_is_current(id, *intent)
                                    && *settings == self.settings() =>
                                {
                                    Some(*settings)
                                }
                                _ => None,
                            }
                        } else {
                            None
                        };
                    if self.preview.select(id, source) {
                        let waiting_notice = waiting_copy.and_then(|_| self.notice.take());
                        self.invalidate_copy();
                        if let Some(settings) = waiting_copy {
                            self.delivery = Some(Delivery::Copy {
                                id,
                                intent: self.copy_intent,
                                settings,
                            });
                            self.notice = waiting_notice;
                        }
                    }
                }
                None => self.close_preview(),
            }
        }
        // Queue status has already been applied; an old Original cannot masquerade as Done.
        self.preview.poll();
    }

    fn preview_action(&mut self, action: PreviewAction, waker: Waker) {
        let Some(id) = self.preview.current().map(|current| current.id) else {
            return;
        };
        match action {
            PreviewAction::Previous => {
                self.navigate_preview(-1);
            }
            PreviewAction::Next => {
                self.navigate_preview(1);
            }
            PreviewAction::Fit => {
                self.preview.view.fit();
                self.preview.drag = None;
            }
            PreviewAction::Actual => {
                self.preview.view.actual();
                self.preview.drag = None;
            }
            PreviewAction::Copy => {
                self.start_delivery_copy(id, waker);
            }
            PreviewAction::Export => {
                self.start_delivery_export(ExportScope::Item(id), waker);
            }
            PreviewAction::Close => self.close_preview(),
        }
    }

    fn preview_dialog_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let opening = std::mem::take(&mut self.preview_open_pending);
        if opening {
            ui.open_dialog(PREVIEW_DIALOG);
        }
        if std::mem::take(&mut self.preview_close_pending) {
            ui.close_dialog(PREVIEW_DIALOG);
        }
        let current = self.preview.current().cloned();
        let window_height = ui.window_size().1;
        let area_height = (window_height - 315.0).clamp(120.0, 480.0);
        let index = current
            .as_ref()
            .and_then(|current| self.items.iter().position(|item| item.id == current.id));
        let active = current.is_some() && ui.is_dialog_open(PREVIEW_DIALOG);
        let item = index.map(|index| &self.items[index]);
        let can_copy = item.is_some_and(|item| {
            !matches!(item.status, Status::Working)
                && (!self.busy() || matches!(item.status, Status::Done(_)))
        });
        let can_export = item.is_some_and(|item| !matches!(item.status, Status::Working))
            && !self.busy()
            && self.has_export_destination();
        let copying = self.copying_item().is_some();
        let preparing_copy = matches!(&self.delivery, Some(Delivery::Copy { .. }));
        let exporting = matches!(self.stage, Stage::Exporting { .. });
        let preparing_export = matches!(
            &self.delivery,
            Some(Delivery::Export {
                export_started: false,
                ..
            })
        );
        let mut handled = false;
        let result = ui
            .dialog(PREVIEW_DIALOG)
            .title("图片预览")
            .children_with_viewport(|ui, panel_clip| {
                handled = true;
                let mut action = None;
                self.preview_colors = (ui.theme().muted, ui.theme().border);
                ui.column().w_fill().gap(10).children(|ui| {
                    if let Some(item) = item {
                        ui.text(truncate_middle(&item.name, 65))
                            .font_medium()
                            .w_fill()
                            .truncate()
                            .tooltip(item.path.display().to_string());
                        let info = preview_info(item, current.as_ref());
                        let details = preview_result_details(item);
                        let tooltip = details.as_ref().map_or_else(
                            || info.clone(),
                            |details| {
                                format!(
                                    "{info} · {details} · 导入体积 {}",
                                    format_bytes(item.original_bytes)
                                )
                            },
                        );
                        ui.text(&info)
                            .text_sm()
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(&tooltip);
                        if let Some(details) = details {
                            ui.text(details)
                                .text_sm()
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(&tooltip);
                        }
                    }
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if ui.key("preview-fit", |ui| {
                            let response = ui
                                .button("适应窗口")
                                .outline()
                                .small()
                                .disabled(!active)
                                .response();
                            preview_control_clicked(ui, response, &mut action)
                        }) {
                            action = Some(PreviewAction::Fit);
                        }
                        if ui.key("preview-actual", |ui| {
                            let response = ui
                                .button("100%")
                                .outline()
                                .small()
                                .disabled(!active)
                                .response();
                            preview_control_clicked(ui, response, &mut action)
                        }) {
                            action = Some(PreviewAction::Actual);
                        }
                        ui.text("滚轮缩放 · 拖动平移").text_sm().muted();
                    });
                    let image = current.as_ref().and_then(|current| match &current.state {
                        preview::LoadState::Ready(image) => Some(Arc::clone(image)),
                        _ => None,
                    });
                    let revision = self.preview.generation().rotate_left(13)
                        ^ u64::from(image.is_some())
                        ^ self.preview.view.revision();
                    let area = ui.key("preview-viewport", |ui| {
                        ui.custom_area(PAINT_IMAGE_PREVIEW, Sizing::FILL, area_height)
                            .revision(revision)
                            .track_pointer()
                            .keys(&[Key::Left, Key::Right])
                            .aria_label("图片预览视口")
                            .response()
                    });
                    if opening {
                        ui.focus_on_open(&area);
                    }
                    if active {
                        if ui.key_pressed_on(&area, Key::Left) || ui.key_pressed(Key::Left) {
                            action = Some(PreviewAction::Previous);
                        } else if ui.key_pressed_on(&area, Key::Right) || ui.key_pressed(Key::Right)
                        {
                            action = Some(PreviewAction::Next);
                        }
                        if let Some(image) = &image {
                            ui.grab(&area);
                            let rect = area.rect();
                            let clip = panel_clip.map(|clip| rect.intersect(clip));
                            let valid = rect.w > 0.0
                                && rect.h > 0.0
                                && clip.is_some_and(|clip| clip.w > 0.0 && clip.h > 0.0);
                            let input = ui.input();
                            let pointer = input.pointer;
                            let (pressed, released, down, cancel, scroll) = (
                                input.pressed,
                                input.released,
                                input.down,
                                input.cancel,
                                input.scroll,
                            );
                            let inside = valid
                                && pointer.is_some_and(|pointer| {
                                    clip.is_some_and(|clip| point_inside(clip, pointer))
                                });
                            let viewport = preview::Viewport {
                                width: f64::from(rect.w),
                                height: f64::from(rect.h),
                                dpp: f64::from(ui.scale_factor()),
                            };
                            if inside
                                && area.hovered()
                                && scroll != 0.0
                                && let Some(pointer) = pointer
                            {
                                self.preview.view.wheel(
                                    image.size(),
                                    viewport,
                                    (pointer.0 - rect.x, pointer.1 - rect.y),
                                    scroll,
                                );
                                ui.request_repaint();
                            }
                            if pressed && area.pressed() && inside {
                                self.preview.drag = pointer;
                            }
                            if valid
                                && down
                                && let (Some(previous), Some(pointer)) =
                                    (self.preview.drag, pointer)
                            {
                                self.preview.view.pan(
                                    image.size(),
                                    viewport,
                                    (pointer.0 - previous.0, pointer.1 - previous.1),
                                );
                                self.preview.drag = Some(pointer);
                                ui.request_repaint();
                            }
                            if released || cancel || !down {
                                self.preview.drag = None;
                            }
                            if area.hovered() || self.preview.drag.is_some() {
                                ui.set_cursor(CursorIcon::Move);
                            }
                            if let Some(zoom) = self.preview.view.zoom(image.size(), viewport) {
                                ui.text(format!(
                                    "{:.0}% · {} × {} px",
                                    zoom * 100.0,
                                    image.width,
                                    image.height
                                ))
                                .text_sm()
                                .muted();
                            }
                        }
                    }
                    match current.as_ref().map(|current| &current.state) {
                        Some(preview::LoadState::Loading) => {
                            ui.text("正在后台加载图片…").text_sm().muted();
                        }
                        Some(preview::LoadState::Failed(error)) => {
                            let danger = ui.theme().danger;
                            ui.text(error).text_sm().text_color(danger).w_fill();
                        }
                        _ => {}
                    }
                    ui.row()
                        .w_fill()
                        .gap(8)
                        .items_center()
                        .justify_between()
                        .children(|ui| {
                            ui.row().gap(6).items_center().children(|ui| {
                                if ui.key("preview-previous", |ui| {
                                    let response = ui
                                        .button("上一张")
                                        .outline()
                                        .small()
                                        .disabled(!active || index.is_none_or(|index| index == 0))
                                        .response();
                                    preview_control_clicked(ui, response, &mut action)
                                }) {
                                    action = Some(PreviewAction::Previous);
                                }
                                ui.text(format!(
                                    "{} / {}",
                                    index.map_or(0, |index| index + 1),
                                    self.items.len()
                                ))
                                .text_sm()
                                .muted();
                                if ui.key("preview-next", |ui| {
                                    let response = ui
                                        .button("下一张")
                                        .outline()
                                        .small()
                                        .disabled(
                                            !active
                                                || index.is_none_or(|index| {
                                                    index + 1 >= self.items.len()
                                                }),
                                        )
                                        .response();
                                    preview_control_clicked(ui, response, &mut action)
                                }) {
                                    action = Some(PreviewAction::Next);
                                }
                            });
                            ui.row().gap(6).children(|ui| {
                                if ui.key("preview-copy", |ui| {
                                    let response = ui
                                        .button(if preparing_copy {
                                            "处理中…"
                                        } else if copying {
                                            "复制中…"
                                        } else {
                                            "复制成品"
                                        })
                                        .outline()
                                        .small()
                                        .disabled(!active || !can_copy || copying)
                                        .tooltip(
                                            "按当前参数处理并复制完整成品；已完成直接复用（PNG）",
                                        )
                                        .response();
                                    preview_control_clicked(ui, response, &mut action)
                                }) {
                                    action = Some(PreviewAction::Copy);
                                }
                                if ui.key("preview-export", |ui| {
                                    let response = ui
                                        .button(if preparing_export {
                                            "处理中…"
                                        } else if exporting {
                                            "导出中…"
                                        } else {
                                            "导出当前"
                                        })
                                        .primary()
                                        .small()
                                        .disabled(!active || !can_export)
                                        .tooltip("按当前参数处理并导出当前图片；不覆盖原图")
                                        .response();
                                    preview_control_clicked(ui, response, &mut action)
                                }) {
                                    action = Some(PreviewAction::Export);
                                }
                                if ui.key("preview-close", |ui| {
                                    let response = ui
                                        .button("关闭")
                                        .ghost()
                                        .small()
                                        .disabled(!active)
                                        .response();
                                    preview_control_clicked(ui, response, &mut action)
                                }) {
                                    action = Some(PreviewAction::Close);
                                }
                            });
                        });
                    if let Some(notice) = &self.notice {
                        let message = match notice {
                            Notice::Info(message) | Notice::Warn(message) => message,
                        };
                        ui.text(message)
                            .text_sm()
                            .w_fill()
                            .truncate()
                            .tooltip(message);
                    }
                });
                action
            });
        // Declaring a dialog handles Escape/scrim before returning its action; never act on a
        // fading child tree, or on input in the same pass that dismissed the modal.
        if ui.dialog_dismissed(PREVIEW_DIALOG) {
            self.close_preview();
        } else if let Some(action) = result.flatten()
            && active
        {
            if matches!(action, PreviewAction::Previous | PreviewAction::Next) {
                if self.preview_navigation_frame == Some(ui.elapsed()) {
                    return handled;
                }
                self.preview_navigation_frame = Some(ui.elapsed());
            }
            self.preview_action(action, ui.waker());
            if !self.preview.is_open() {
                ui.close_dialog(PREVIEW_DIALOG);
            }
            ui.request_repaint();
        }
        handled
    }

    fn paint_image_preview(&self, frame: &mut Frame<'_>, rect: Rect) {
        let Some(current) = self.preview.current() else {
            return;
        };
        let preview::LoadState::Ready(image) = &current.state else {
            return;
        };
        let viewport = preview::Viewport {
            width: f64::from(rect.w),
            height: f64::from(rect.h),
            dpp: f64::from(frame.scale()),
        };
        let Some((x, y, width, height)) = self.preview.view.destination(image.size(), viewport)
        else {
            return;
        };
        let clip = rect.intersect(frame.bounds());
        let destination = Rect::new(rect.x + x, rect.y + y, width, height);
        let image_clip = destination.intersect(clip);
        frame.within(clip, |frame| {
            frame.rect(rect, self.preview_colors.0);
            // Transparency belongs to the image, not the surrounding letterbox. Paint only
            // visible tiles, even when the zoomed destination extends far beyond the viewport.
            frame.within(image_clip, |frame| {
                let tile = 12.0;
                for row in 0..(image_clip.h / tile).ceil() as usize {
                    for col in 0..(image_clip.w / tile).ceil() as usize {
                        if (row + col) % 2 == 0 {
                            frame.rect(
                                Rect::new(
                                    image_clip.x + col as f32 * tile,
                                    image_clip.y + row as f32 * tile,
                                    tile,
                                    tile,
                                ),
                                self.preview_colors.1,
                            );
                        }
                    }
                }
            });
            frame.pixels_scaled(destination, image.width, image.height, &image.rgba, clip);
        });
    }

    fn queue_facts(&self) -> impl Iterator<Item = queue_view::Facts<'_>> {
        self.items.iter().map(|item| queue_view::Facts {
            id: item.id,
            name: &item.name,
            kind: match item.status {
                Status::Pending => queue_view::Kind::Pending,
                Status::Working => queue_view::Kind::Working,
                Status::Done(_) => queue_view::Kind::Done,
                Status::Failed(_) => queue_view::Kind::Failed,
            },
            export_failed: matches!(item.exported, Exported::Failed(_)),
        })
    }

    fn open_remove_confirmation(&mut self) -> bool {
        if self.busy() || self.modal_active() || !matches!(self.shot, ShotPhase::Idle) {
            return false;
        }
        let entries: Vec<_> = self
            .items
            .iter()
            .filter(|item| self.queue_view.is_selected(item.id))
            .map(|item| (item.id, item.name.clone()))
            .collect();
        if entries.is_empty() {
            return false;
        }
        self.remove_draft = Some(RemoveDraft { entries });
        self.remove_open_pending = true;
        true
    }

    fn close_remove_confirmation(&mut self) {
        if self.remove_draft.take().is_some() || self.remove_open_pending {
            self.remove_open_pending = false;
            self.remove_close_pending = true;
        }
    }

    fn confirm_remove(&mut self) -> bool {
        if self.busy() || !matches!(self.shot, ShotPhase::Idle) {
            return false;
        }
        let Some(draft) = self.remove_draft.take() else {
            return false;
        };
        self.remove_open_pending = false;
        self.remove_close_pending = true;
        self.focus_search_pending = true;
        let total = draft.entries.len();
        let mut removed = 0;
        for (id, _) in draft.entries {
            removed += usize::from(self.remove_item(id));
        }
        self.notice = Some(Notice::Info(format!(
            "已移出队列 {removed} 张 · 跳过 {} 张（文件未删除）",
            total - removed
        )));
        removed > 0
    }

    fn remove_dialog_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let opening = std::mem::take(&mut self.remove_open_pending);
        if opening {
            self.remove_open_frame = Some(ui.elapsed());
            ui.open_dialog(REMOVE_DIALOG);
            ui.request_repaint();
        }
        if std::mem::take(&mut self.remove_close_pending) {
            ui.close_dialog(REMOVE_DIALOG);
        }
        let active = self.remove_draft.is_some() && ui.is_dialog_open(REMOVE_DIALOG);
        let can_confirm = active && self.remove_open_frame != Some(ui.elapsed()) && !self.busy();
        let mut handled = false;
        let result = ui
            .dialog(REMOVE_DIALOG)
            .title("移出所选图片？")
            .children(|ui| {
                handled = true;
                let mut action = None;
                ui.column().w_fill().gap(10).children(|ui| {
                    if let Some(draft) = &self.remove_draft {
                        ui.text(format!("从队列移出 {} 张图片", draft.entries.len()))
                            .font_medium();
                        for (_, name) in draft.entries.iter().take(3) {
                            ui.text(name).text_sm().w_fill().truncate().tooltip(name);
                        }
                        if draft.entries.len() > 3 {
                            ui.text(format!("…另 {} 张", draft.entries.len() - 3))
                                .text_sm()
                                .muted();
                        }
                    }
                    ui.text("只移出队列，不删除原图、截图 / 粘贴文件或已导出的文件。")
                        .text_sm()
                        .w_fill();
                    ui.row().w_fill().gap(8).justify_end().children(|ui| {
                        let cancel = ui.key("remove-cancel", |ui| {
                            ui.button("取消").outline().disabled(!active).response()
                        });
                        ui.focus_on_open(&cancel);
                        if cancel.clicked() {
                            action = Some(RemoveAction::Cancel);
                        }
                        if ui.key("remove-confirm", |ui| {
                            ui.button("确认移出")
                                .primary()
                                .disabled(!can_confirm)
                                .clicked()
                        }) {
                            action = Some(RemoveAction::Confirm);
                        }
                    });
                });
                action
            });
        // Dismissal wins over actions; faded child trees may render but must never mutate state.
        if ui.dialog_dismissed(REMOVE_DIALOG) {
            self.close_remove_confirmation();
        } else if let Some(action) = result.flatten()
            && active
        {
            match action {
                RemoveAction::Confirm if can_confirm => {
                    self.confirm_remove();
                }
                RemoveAction::Cancel => self.close_remove_confirmation(),
                _ => {}
            }
            if self.remove_draft.is_none() {
                ui.close_dialog(REMOVE_DIALOG);
                self.remove_close_pending = false;
            }
            ui.request_repaint();
        }
        handled
    }

    /// Declare the editable input before checking the unclaimed application paste shortcut.
    fn queue_controls_ui(&mut self, ui: &mut Ui<'_>, modal_blocked: bool) -> bool {
        self.queue_view
            .retain_ids(self.items.iter().map(|item| item.id));
        let mut pasted = false;
        let blocked = modal_blocked || self.modal_active();
        ui.column().w_fill().gap(6).disabled(blocked).children(|ui| {
            ui.key("queue-search-controls", |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let mut query = self.queue_view.query().to_owned();
                    let response = ui.key("queue-search", |ui| {
                        ui.text_input(&mut query)
                            .placeholder("搜索文件名")
                            .aria_label("搜索队列文件名")
                            .w_fill()
                            .response()
                    });
                    pasted = response.pasted();
                    self.queue_view.set_query(query);
                    if self.focus_search_pending && !blocked {
                        ui.focus(&response);
                        self.focus_search_pending = false;
                    }
                    let mut filter = self.queue_view.filter();
                    let options = queue_view::Filter::ALL.map(|filter| (filter, filter.to_string()));
                    ui.key("queue-filter", |ui| {
                        ui.select(&mut filter, &options).w(130).aria_label("队列状态筛选");
                    });
                    self.queue_view.set_filter(filter);
                    if ui.key("queue-reset-filter", |ui| {
                        ui.button("清除").ghost().small().aria_label("清除搜索和筛选")
                            .disabled(self.queue_view.query().is_empty() && filter == queue_view::Filter::All)
                            .clicked()
                    }) {
                        self.queue_view.set_query("");
                        self.queue_view.set_filter(queue_view::Filter::All);
                    }
                    let counts = self.queue_view.counts(self.queue_facts());
                    ui.text(format!("可见 {} / 共 {}", counts.visible, counts.total)).text_sm().muted();
                });
            });
            if self.items.is_empty() {
                return;
            }
            ui.key("selection-summary", |ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let visible = self.queue_view.visible_indices(self.queue_facts());
                    let visible_ids: Vec<_> = visible.iter().map(|&index| self.items[index].id).collect();
                    let (mut all, some) = self.queue_view.visible_selection(visible_ids.iter().copied());
                    if ui.key("queue-select-visible", |ui| {
                        ui.checkbox(&mut all, "全选可见")
                            .aria_label("全选当前可见结果")
                            .indeterminate(some).disabled(visible_ids.is_empty()).changed()
                    }) {
                        self.queue_view.set_visible_selected(visible_ids, all);
                    }
                    let counts = self.queue_view.counts(self.queue_facts());
                    let selected_text = if counts.hidden_selected == 0 {
                        format!("已选 {}", counts.selected)
                    } else {
                        format!("已选 {} · 隐藏 {}", counts.selected, counts.hidden_selected)
                    };
                    ui.text(&selected_text).text_sm().muted().w_fill().truncate().tooltip(&selected_text);
                    if counts.selected > 0 && ui.key("queue-clear-selection", |ui| {
                        ui.button("取消选择").ghost().small().clicked()
                    }) {
                        self.queue_view.clear_selection();
                    }
                });
            });
            // Re-read after native select-all/cancel callbacks; a removed selection must not
            // leave an obsolete action bar or act on the counts from before that click.
            let counts = self.queue_view.counts(self.queue_facts());
            if counts.selected > 0 {
                ui.key("selection-actions", |ui| {
                    ui.row().w_fill().gap(6).flex_wrap().items_center().children(|ui| {
                        let blocked = self.busy() || self.modal_active() || !matches!(self.shot, ShotPhase::Idle);
                        let mut action = None;
                        for (key, label, eligible, next) in [
                            ("batch-compress", "压缩所选", counts.compressible, BatchAction::Compress),
                            ("batch-retry", "重试所选", counts.retryable, BatchAction::Retry),
                            ("batch-export", "导出所选", counts.exportable + counts.compressible, BatchAction::Export),
                            ("batch-remove", "移出所选", counts.selected, BatchAction::Remove),
                        ] {
                            let tooltip = format!(
                                "{label}：已选 {} 张，可处理 {eligible} 张，跳过 {} 张（含隐藏选择）",
                                counts.selected, counts.selected.saturating_sub(eligible)
                            );
                            if ui.key(key, |ui| {
                                ui.button(format!("{label} {eligible}"))
                                    .outline().small()
                                    .disabled(blocked || eligible == 0 || (matches!(next, BatchAction::Export) && !self.has_export_destination()))
                                    .tooltip(tooltip).clicked()
                            }) {
                                action = Some(next);
                            }
                        }
                        if let Some(action) = action {
                            let ids = self.queue_view.selected_ids();
                            match action {
                                BatchAction::Compress => {
                                    self.start_compress_scope(CompressScope::Selected(&ids), ui.waker());
                                }
                                BatchAction::Retry => {
                                    self.start_compress_scope(CompressScope::FailedSelected(&ids), ui.waker());
                                }
                                BatchAction::Export => {
                                    self.start_delivery_export(ExportScope::Selected(&ids), ui.waker());
                                }
                                BatchAction::Remove => {
                                    if self.open_remove_confirmation() {
                                        self.modal_frame = Some(ui.elapsed());
                                    }
                                }
                            }
                            ui.request_repaint();
                        }
                    });
                });
            }
        });
        pasted
    }

    fn main_ui(&mut self, ui: &mut Ui<'_>) {
        self.begin_copy_frame(ui);
        // Pointer, Tab and restored search focus can settle after this pass. Never read an image
        // during that transition; this guard survives all passes, even after pending focus clears.
        if ui.input().pressed || ui.input().keys.contains(&Key::Tab) || self.focus_search_pending {
            self.paste_transition_frame = Some(ui.elapsed());
        }
        self.sync_preview();
        self.advance_delivery(ui.waker());
        self.startup.observe_focus(ui.window_focused(), ui.waker());
        let busy = self.busy();
        if self.modal_active()
            || ui.is_dialog_open(PREVIEW_DIALOG)
            || ui.is_dialog_open(FRAME_DIALOG)
            || ui.is_dialog_open(REMOVE_DIALOG)
        {
            self.modal_frame = Some(ui.elapsed());
        }
        let modal_blocked = self.modal_active() || self.modal_frame == Some(ui.elapsed());
        if modal_blocked {
            if self.shortcut_recorder.active {
                self.cancel_shortcut_recording(ui.elapsed());
                ui.request_repaint();
            }
        } else {
            self.prepare_shortcut_recording(ui);
            self.take_inputs(ui, busy);
        }

        let (width, height) = ui.window_size();
        let layout = main_ui::Layout::new(width, height);
        #[cfg(test)]
        {
            self.layout_probe = main_ui::Probe::default();
        }
        ui.column()
            .fill()
            .p(layout.padding)
            .gap(layout.gap)
            .disabled(modal_blocked)
            .children(|ui| {
                self.main_header_ui(ui, busy);

                ui.key("main-workspace", |ui| {
                    let mut workspace = ui
                        .column()
                        .fill()
                        .gap(layout.gap)
                        .items_stretch()
                        .disabled(modal_blocked || self.modal_active());
                    if layout.wide {
                        workspace = workspace.flex_row();
                    }
                    workspace.children(|ui| {
                        ui.key("settings-column", |ui| {
                            self.main_settings_ui(ui, layout, busy);
                        });
                        // Resolve recording entry / terminal input before starting any screenshot.
                        self.dispatch_pending_shortcut(ui, modal_blocked);
                        ui.key("queue-column", |ui| {
                            ui.column().fill().gap(8).children(|ui| {
                                if self.settings() != self.last_settings {
                                    self.on_settings_changed();
                                }

                                let search_pasted = self.queue_controls_ui(ui, modal_blocked);
                                // Inputs claim their text paste first, including focus changes within this frame.
                                if !modal_blocked
                                    && !self.modal_active()
                                    && !search_pasted
                                    && !self.shortcut_input_blocked(ui.elapsed())
                                    && self.paste_transition_frame != Some(ui.elapsed())
                                    && ui.shortcut_pressed(Shortcut::command('v'))
                                {
                                    if self.busy() {
                                        self.notice = Some(Notice::Warn(
                                            "正在压缩 / 导出，完成后再添加新的图片。".to_owned(),
                                        ));
                                    } else {
                                        self.paste_from_clipboard(ui);
                                    }
                                }
                                // New rows still submit thumbnail work in the frame that added them.
                                self.pump_thumbnails(ui.waker());

                                ui.key("queue-body", |ui| {
                                    self.main_queue_ui(ui);
                                });
                            });
                        });
                    });
                });

                self.main_footer_ui(ui, modal_blocked);
            });
        let was_visible = self.modal_visible;
        let frame_visible = self.frame_dialog_ui(ui);
        let preview_visible = self.preview_dialog_ui(ui);
        let remove_visible = self.remove_dialog_ui(ui);
        self.modal_visible = frame_visible || preview_visible || remove_visible;
        if self.modal_visible {
            self.modal_frame = Some(ui.elapsed());
        } else if was_visible {
            ui.request_repaint();
        }
        self.preview.pump(ui.waker());
        self.sync_prefs();
        self.request_folder_check(ui.waker());
        // Input-bearing frames defer submission entirely, including their later UI passes.
        // A subsequent input-free frame rechecks the source and latest intent before copying.
        self.commit_copy(ui);
    }
}

impl App for AnyPicApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.window() == overlay_window() {
            self.overlay_ui(ui);
        } else {
            self.main_ui(ui);
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == PAINT_OVERLAY {
            self.paint_overlay(frame, rect);
        } else if tag == PAINT_FRAME_PREVIEW {
            self.paint_frame_preview(frame, rect);
        } else if tag == PAINT_IMAGE_PREVIEW {
            self.paint_image_preview(frame, rect);
        }
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        self.pump_thumbnails(app.waker());
        self.drain_thumbs();
        self.drain_workers();
        self.sync_preview();
        self.preview.pump(app.waker());
        self.drain_copy();
        self.drain_folder_check();
        self.startup.pump(app.waker());
        self.advance_delivery(app.waker());

        // Drain before mutating registration: a matching rejection can release the manager.
        let shortcut_events = self.shortcuts.as_ref().map_or_else(Vec::new, |shortcuts| {
            shortcuts.wake_with(app.waker());
            shortcuts.events()
        });
        for event in shortcut_events {
            if self.handle_shortcut_event(event) {
                app.show_window(Window::MAIN);
                app.focus_window(Window::MAIN);
            }
        }

        // 1. The overlay closed (by itself after a save/cancel, or via the system close button).
        if matches!(self.shot, ShotPhase::Overlay(_)) && !app.windows().contains(&overlay_window())
        {
            if !std::mem::take(&mut self.overlay_finished) {
                eprintln!("[anypic] overlay closed by the system; cancelled");
                self.notice = Some(Notice::Info("已取消截图。".to_owned()));
            }
            self.shot = ShotPhase::Idle;
            app.show_window(Window::MAIN);
            app.focus_window(Window::MAIN);
        }

        // 2. The capture worker finished. Its waker runs `update` even while the main window is
        //    hidden.
        let result = match &self.shot_inbox {
            Some(receiver) => match receiver.try_recv() {
                Ok(result) => {
                    self.shot_inbox = None;
                    Some(result)
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    self.shot_inbox = None;
                    Some(Err("截图线程意外退出".to_owned()))
                }
            },
            None => None,
        };
        if let Some(result) = result
            && let ShotPhase::Capturing { target } = &self.shot
        {
            let target = *target;
            match result {
                Ok(capture) => {
                    let source = capture.png_bytes.map_or_else(
                        || "native RGBA".to_owned(),
                        |bytes| format!("png {bytes} bytes"),
                    );
                    eprintln!(
                        "[anypic] captured {}x{} in {} ms ({source}); opening overlay at ({:.0},{:.0} {:.0}x{:.0})",
                        capture.bitmap.size().0,
                        capture.bitmap.size().1,
                        capture.capture_ms,
                        target.bounds.x,
                        target.bounds.y,
                        target.bounds.w,
                        target.bounds.h
                    );
                    let options = Options::new("AnyPic 截图")
                        .size(target.bounds.w, target.bounds.h)
                        .position(target.bounds.x, target.bounds.y)
                        .resizable(false)
                        .decorations(false)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .focused(true);
                    self.overlay_finished = false;
                    self.overlay_raised = false;
                    self.shot = ShotPhase::Overlay(OverlayState {
                        capture: capture.bitmap,
                        target,
                        drag: None,
                        ended: false,
                    });
                    app.open_window(overlay_window(), options);
                    // `focused(true)` asks for the keyboard, but the application itself has to be
                    // active for the overlay to be its key window: after ⌘H, or when the hot key
                    // was pressed with another app in front. Focusing activates the app and makes
                    // the overlay key, so Esc and the pointer reach it right away.
                    app.focus_window(overlay_window());
                }
                Err(error) => {
                    eprintln!("[anypic] capture failed: {error}");
                    self.shot = ShotPhase::Idle;
                    self.notice = Some(Notice::Warn(format!("截图失败：{error}")));
                    app.show_window(Window::MAIN);
                    app.focus_window(Window::MAIN);
                }
            }
        }

        // 3. Same lifetime rule as CPUI's default: quit when no window is left — except while a
        //    capture is in flight, when the main window is hidden rather than closed.
        if app.windows().is_empty()
            && matches!(self.shot, ShotPhase::Idle)
            && self.shot_inbox.is_none()
        {
            app.quit();
        }
    }
}

/// Draws one queue row. Returns true when its 「复制」 button was clicked.
fn parse_target_kib(text: &str) -> Result<u64, String> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("请输入正整数 KB（1 KB = 1024 字节）".to_owned());
    }
    let kib = text.parse::<u64>().map_err(|_| "目标体积太大".to_owned())?;
    if kib == 0 {
        return Err("目标体积必须大于 0 KB".to_owned());
    }
    kib.checked_mul(1024)
        .ok_or_else(|| "目标体积太大".to_owned())?;
    Ok(kib)
}

/// Arrow replay after Tab goes only to the focused widget in CPUI, not the app key stream.
/// Read it from every preview control as well as the viewport, without stealing Tab or Enter.
fn preview_control_clicked(
    ui: &Ui<'_>,
    response: cpui::Response,
    action: &mut Option<PreviewAction>,
) -> bool {
    if ui.key_pressed_on(&response, Key::Left) {
        *action = Some(PreviewAction::Previous);
    } else if ui.key_pressed_on(&response, Key::Right) {
        *action = Some(PreviewAction::Next);
    }
    response.clicked()
}

fn point_inside(rect: Rect, point: (f32, f32)) -> bool {
    point.0.is_finite()
        && point.1.is_finite()
        && point.0 >= rect.x
        && point.1 >= rect.y
        && point.0 < rect.x + rect.w
        && point.1 < rect.y + rect.h
}

fn preview_info(item: &Item, current: Option<&preview::Current>) -> String {
    if let Status::Done(output) = &item.status {
        let codec = match output.codec {
            Codec::Jpeg => "JPEG",
            Codec::Png => "PNG",
        };
        format!(
            "成品 · {codec} · {} × {} px · {}",
            output.width,
            output.height,
            format_bytes(output.bytes.len() as u64),
        )
    } else {
        let mut text = match &item.status {
            Status::Pending => "原图 · 待压缩".to_owned(),
            Status::Working => "原图 · 压缩中…".to_owned(),
            Status::Failed(error) => format!("原图 · 压缩失败：{error}"),
            Status::Done(_) => unreachable!(),
        };
        if let Some(preview::Current {
            state: preview::LoadState::Ready(image),
            ..
        }) = current
        {
            let codec = match image.codec {
                Codec::Jpeg => "JPEG",
                Codec::Png => "PNG",
            };
            text.push_str(&format!(
                " · {codec} · {} × {} px · {}",
                image.width,
                image.height,
                format_bytes(image.encoded_bytes)
            ));
        }
        text
    }
}

fn preview_result_details(item: &Item) -> Option<String> {
    let Status::Done(output) = &item.status else {
        return None;
    };
    let mut flags = Vec::new();
    if output.frame_applied {
        flags.push("已美化");
    }
    if output.kept_original {
        flags.push("未压小");
    }
    if output.target_missed {
        flags.push("未达目标");
    }
    if output.alpha_to_png {
        flags.push("透明 → PNG");
    }
    let change = format!(
        "{}（相对导入）",
        size_change(item.original_bytes, output.bytes.len() as u64)
    );
    flags.push(&change);
    Some(flags.join(" · "))
}

fn item_detail(item: &Item) -> String {
    let original = format_bytes(item.original_bytes);
    match &item.status {
        Status::Pending => format!("原 {original} · 待压缩"),
        Status::Working => format!("原 {original} · 压缩中…"),
        Status::Failed(error) => format!("原 {original} · 失败：{error}"),
        Status::Done(output) => {
            let mut text = if output.kept_original {
                format!("原 {original} · 保留原图 · 未压小")
            } else {
                format!(
                    "原 {original} → {} · {}",
                    format_bytes(output.bytes.len() as u64),
                    size_change(item.original_bytes, output.bytes.len() as u64)
                )
            };
            if output.frame_applied {
                text.push_str(" · 已美化");
            }
            if output.resized || output.frame_applied {
                text.push_str(&format!(" · {}×{}", output.width, output.height));
            }
            if output.alpha_to_png {
                text.push_str(" · 透明 → PNG");
            }
            if output.target_missed {
                text.push_str(" · 未达目标");
            }
            match &item.exported {
                Exported::No => {}
                Exported::Yes(_) => text.push_str(" · 已导出"),
                Exported::Failed(_) => text.push_str(" · 导出失败"),
            }
            text
        }
    }
}

fn item_row(
    ui: &mut Ui<'_>,
    item: &Item,
    mut selected: bool,
    busy: bool,
    copying: Option<u64>,
) -> Option<RowAction> {
    let danger = ui.theme().danger;
    let mut action = None;
    let detail = item_detail(item);
    let mut tooltip = detail.clone();
    if let Status::Done(output) = &item.status {
        if let Some(quality) = quality_tooltip(output) {
            tooltip.push_str(&format!("\n{quality}"));
        }
        if output.target_missed {
            tooltip.push_str(if output.codec == Codec::Png {
                "\nPNG 无损，无法按目标体积调质量"
            } else {
                "\n质量 30 仍超过目标体积"
            });
        }
    }
    match &item.exported {
        Exported::Yes(path) => tooltip.push_str(&format!("\n{}", path.display())),
        Exported::Failed(error) => tooltip.push_str(&format!("\n{error}")),
        Exported::No => {}
    }
    ui.row()
        .fill()
        .w_fill()
        .pl(12)
        .pr(20)
        .gap(12)
        .items_center()
        .children(|ui| {
            if ui.key("select-item", |ui| {
                ui.checkbox(&mut selected, "")
                    .aria_label(format!("选择 {}", item.name))
                    .changed()
            }) {
                action = Some(RowAction::Select(item.id, selected));
            }
            let (_, thumbnail) = ui.key("preview-item", |ui| {
                ui.column()
                    .size(thumb::WIDTH, thumb::HEIGHT)
                    .children_with_response(|ui| item_thumb(ui, item))
            });
            if thumbnail.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if thumbnail.clicked() {
                action = Some(RowAction::Preview(item.id));
            }
            // One flexible text column: long names and results truncate instead of pushing the
            // fixed-size actions under the scrollbar. Full details and quality remain in tooltips.
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(truncate_middle(&item.name, 80))
                    .font_medium()
                    .w_fill()
                    .truncate()
                    .tooltip(item.path.display().to_string());
                let text = ui
                    .text(&detail)
                    .text_sm()
                    .w_fill()
                    .truncate()
                    .tooltip(&tooltip);
                if matches!(item.status, Status::Failed(_))
                    || matches!(item.exported, Exported::Failed(_))
                {
                    text.text_color(danger);
                } else {
                    text.muted();
                }
            });
            ui.row().gap(6).items_center().children(|ui| {
                if ui.key("copy-result", |ui| {
                    ui.button(if copying == Some(item.id) {
                        if matches!(item.status, Status::Working) {
                            "处理中…"
                        } else {
                            "复制中…"
                        }
                    } else {
                        "复制"
                    })
                    .outline()
                    .small()
                    .disabled(
                        copying.is_some()
                            || matches!(item.status, Status::Working)
                            || (busy && !matches!(item.status, Status::Done(_))),
                    )
                    .tooltip("按当前参数处理并复制完整成品（PNG）；一次只准备一张")
                    .clicked()
                }) {
                    action = Some(RowAction::Copy(item.id));
                }
                if matches!(item.status, Status::Failed(_))
                    && ui.key("retry-item", |ui| {
                        ui.button("重试").outline().small().disabled(busy).clicked()
                    })
                {
                    action = Some(RowAction::Retry(item.id));
                }
                if ui.key("remove-item", |ui| {
                    ui.button("移出")
                        .ghost()
                        .small()
                        .disabled(busy)
                        .tooltip("移出队列，不删除原图或已导出的文件")
                        .clicked()
                }) {
                    action = Some(RowAction::Remove(item.id));
                }
            });
        });
    action
}

/// The 64 × 48 tile at the left of a row: the thumbnail itself, a plain light tile while it
/// decodes, or a file icon when the file could not be decoded as an image.
fn item_thumb(ui: &mut Ui<'_>, item: &Item) {
    match &item.thumb {
        Thumb::Ready(bitmap) => {
            // The corners are rounded in the bitmap's alpha channel; CPUI draws it as it is.
            ui.image(bitmap)
                .size(thumb::WIDTH, thumb::HEIGHT)
                .alt(format_args!("缩略图：{}", item.name));
        }
        Thumb::Pending => {
            let tile = ui.theme().muted;
            ui.column()
                .size(thumb::WIDTH, thumb::HEIGHT)
                .rounded(thumb::RADIUS)
                .bg(tile);
        }
        Thumb::Failed => {
            let tile = ui.theme().muted;
            let ink = ui.theme().muted_foreground;
            ui.column()
                .size(thumb::WIDTH, thumb::HEIGHT)
                .rounded(thumb::RADIUS)
                .bg(tile)
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.icon(IconName::FileImage)
                        .size(22)
                        .text_color(ink)
                        .tooltip("无法生成缩略图：文件不是可解码的 JPEG / PNG 图片");
                });
        }
    }
}

/// The notice after a screenshot was saved: its size, its file name, and — when the
/// 「截图后复制到剪贴板」 switch is on — whether it went to the clipboard too.
fn saved_shot_notice(
    width: u32,
    height: u32,
    name: &str,
    copied: Option<&Result<(), String>>,
) -> Notice {
    let mut message = format!("已截图 {width} × {height} px · 已加入队列（{name}）");
    match copied {
        Some(Ok(())) => message.push_str(" · 已复制到剪贴板"),
        Some(Err(error)) => {
            message.push_str(&format!(" · 复制到剪贴板失败：{error}"));
            return Notice::Warn(message);
        }
        None => {}
    }
    Notice::Info(message)
}

/// Hover text for a finished row: the quality that was used and the measured SSIM. It is only
/// shown on hover — never as a label — so the list stays free of Q numbers.
fn quality_tooltip(output: &Output) -> Option<String> {
    let quality = output.quality?;
    let metric = if output.frame_applied {
        "内容 SSIM"
    } else {
        "SSIM"
    };
    Some(match (output.auto_quality, output.ssim) {
        (Some(auto), Some(score)) if auto != quality => {
            format!("质量 Q{quality}（按目标体积从自动质量 Q{auto} 下调）· {metric} {score:.3}")
        }
        (_, Some(score)) => format!("自动质量 Q{quality} · {metric} {score:.3}"),
        _ => format!("自动质量 Q{quality}"),
    })
}

/// A fixed sharp-cornered sample, not a queue image, screen capture or clipboard read.
fn style_preview(style: Option<frame::Options>) -> Result<Bitmap, String> {
    let mut sample = image::RgbImage::new(400, 250);
    for (x, y, pixel) in sample.enumerate_pixels_mut() {
        let color = if y < 36 {
            [243, 244, 246]
        } else if (20..114).contains(&x) && (62..210).contains(&y) {
            [79, 70, 229]
        } else if (140..345).contains(&x) && ((64..78).contains(&y) || (100..114).contains(&y)) {
            [148, 163, 184]
        } else if (140..365).contains(&x)
            && ((138..148).contains(&y) || (164..174).contains(&y) || (190..200).contains(&y))
        {
            [226, 232, 240]
        } else {
            [255, 255, 255]
        };
        *pixel = image::Rgb(color);
    }
    let image = image::DynamicImage::ImageRgb8(sample);
    let image = match style {
        Some(options) => frame::apply_with_budget(image, options, None, 4 * 1024 * 1024)?.image,
        None => image,
    };
    let rgba = image.into_rgba8();
    Bitmap::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
        .ok_or_else(|| "样式示意位图无效".to_owned())
}

fn frame_format_hint(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Auto => "美化：保持源格式；JPEG 按内容区域 SSIM 选质量，PNG 无损编码成品。",
        OutputFormat::Jpg => "美化：透明源仍输出 PNG；JPEG 按内容区域 SSIM 选质量。",
        OutputFormat::Png => "美化：PNG 无损编码成品；未达目标会提示，不回退丢掉边框。",
        OutputFormat::Webp => "WebP 暂不支持（只做 JPEG / PNG）。",
    }
}

fn format_hint(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Auto => {
            "自动：JPG 保持 JPG，PNG 保持 PNG；JPG 自动选质量（SSIM ≥ 0.98 的最低质量），PNG 无损。"
        }
        OutputFormat::Jpg => {
            "选 JPG 时，带透明的图片自动改存 PNG（不铺底色）；JPG 自动选质量（SSIM ≥ 0.98）。"
        }
        OutputFormat::Png => "PNG 为无损重编码，不涉及质量；目标体积只能检查是否达标。",
        OutputFormat::Webp => "WebP 暂不支持（只做 JPEG / PNG）。",
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value < KB {
        format!("{bytes} B")
    } else if value < MB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{:.2} MB", value / MB)
    }
}

/// Signed size feedback: growth is never clamped away or mislabeled as a saving.
fn size_change(original: u64, new_size: u64) -> String {
    if original == new_size {
        return "无变化".to_owned();
    }
    if original == 0 {
        return format!("新增 {}", format_bytes(new_size));
    }
    let (label, percent) = if new_size < original {
        ("省", u128::from(saved_percent(original, new_size)))
    } else {
        let percent = (u128::from(new_size - original) * 100 + u128::from(original) / 2)
            / u128::from(original);
        ("增大", percent)
    };
    if percent == 0 {
        format!("{label} <1%")
    } else {
        format!("{label} {percent}%")
    }
}

/// Percentage saved, rounded, never negative.
fn saved_percent(original: u64, new_size: u64) -> u32 {
    if original == 0 || new_size >= original {
        return 0;
    }
    (((original - new_size) as f64 / original as f64) * 100.0).round() as u32
}

/// Shortens a long name/text to `max_chars` characters, keeping both ends around an ellipsis.
fn truncate_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Raises the current window above the menu bar and Dock.
///
/// `Options::always_on_top(true)` uses winit's floating window level, which still sits under
/// system UI. Screenshot overlays need `NSScreenSaverWindowLevel` (1000). The NSWindow comes from
/// CPUI's `raw-window-handle` support; this is the only platform-specific line in the app.
#[cfg(target_os = "macos")]
fn raise_overlay_window(ui: &Ui<'_>) -> bool {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = ui.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    let view = handle.ns_view.as_ptr().cast::<objc2::runtime::AnyObject>();
    // SAFETY: `view` is the live NSView of this CPUI window while `ui` is being built; `window`
    // is its owning NSWindow, and `setLevel:` takes an NSInteger (NSScreenSaverWindowLevel = 1000).
    unsafe {
        let window: *mut objc2::runtime::AnyObject = objc2::msg_send![view, window];
        if window.is_null() {
            return false;
        }
        let _: () = objc2::msg_send![window, setLevel: 1000isize];
    }
    true
}

#[cfg(not(target_os = "macos"))]
fn raise_overlay_window(_ui: &Ui<'_>) -> bool {
    false
}

fn pill_size(frame: &mut Frame<'_>, text: &str, font: Font) -> (f32, f32) {
    let text_w = frame.measure(font, text);
    (text_w + 20.0, 28.0)
}

fn draw_pill(frame: &mut Frame<'_>, rect: Rect, text: &str, font: Font, clip: Rect) {
    frame.rounded(
        rect,
        8.0,
        Color {
            r: 0.055,
            g: 0.075,
            b: 0.11,
            a: 0.92,
        },
    );
    let metrics = frame.metrics(font);
    let baseline = rect.y + (rect.h - (metrics.ascent + metrics.descent)) / 2.0 + metrics.ascent;
    frame.text(
        font,
        (rect.x + 10.0, baseline),
        text,
        Color::hex(0xffffff),
        clip,
    );
}

/// The hint pill centered near the top of the overlay ("drag to select · Esc / right click").
fn draw_hint(frame: &mut Frame<'_>, rect: Rect, text: &str) {
    let font = Font::ui(13.0);
    let (w, h) = pill_size(frame, text, font);
    let x = (rect.x + (rect.w - w) / 2.0).max(rect.x + 8.0);
    let y = rect.y + 24.0;
    draw_pill(frame, Rect::new(x, y, w, h), text, font, frame.bounds());
}

fn main() -> Result<(), cpui::Error> {
    let options = Options::new("AnyPic")
        .app_id(APP_ID)
        .size(860, 680)
        .min_size(640, 520)
        .centered();
    // The two switches of the settings card from the last run; without a settings file (or
    // with a damaged one) both start on.
    let mut app = match prefs::default_path() {
        Some(path) => AnyPicApp::with_prefs(path),
        None => AnyPicApp::new(),
    };
    // Paths passed on the command line (or by a file manager once file associations
    // exist) join the queue at start-up. Folders expand the same way as a drop.
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if !args.is_empty() {
        app.add_paths(&args);
    }
    // The screenshot hot key works whichever application has the keyboard, unless the switch
    // is off — then the system is not asked for it at all. On macOS it is a Carbon hot key: no
    // accessibility permission, but it must be registered on the main thread, as `main` and
    // `cpui::run` are. Without it the 「截图」 button still works, so a failure is shown in the
    // window instead of stopping the app; the switch goes back off for this run and the saved
    // setting is left as it was, so the next start tries again.
    app.apply_shot_shortcut(open_shot_shortcut);
    // Constructors and offscreen tests remain inert; only the actual runtime gets OS access.
    app.startup = startup::Controller::with_backend(startup::system_backend(APP_ID));
    cpui::run(options, app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_screenshot_shortcut_is_option_command_s() {
        let parsed = shot_shortcut::default_shortcut();
        assert_eq!(parsed, Shortcut::command('s').alt());
        #[cfg(target_os = "macos")]
        assert_eq!(parsed.to_string(), "⌥⌘S");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-main-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A solid 64 × 48 PNG file.
    fn write_png(path: &Path, color: [u8; 4]) {
        let img = image::RgbaImage::from_pixel(64, 48, image::Rgba(color));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn new_app_starts_idle_without_shortcuts_until_main_registers_them() {
        let app = AnyPicApp::new();
        assert!(matches!(app.shot, ShotPhase::Idle));
        assert!(!app.busy());
        assert!(app.shortcuts.is_none());
        assert!(!app.hotkey_pending);
        assert!(app.pending_copy.is_none());
        assert!(app.copy_task.is_none());
        assert!(app.thumb_workers.is_none());
        assert!(app.thumb_queue.is_empty());
        // Fresh switches: both on, and nothing is read or written without a settings path.
        assert!(app.shot_shortcut_enabled);
        assert!(app.shot_copy_to_clipboard);
        assert!(app.prefs_path.is_none());
        assert_eq!(app.prefs(), Prefs::default());
    }

    /// A stand-in for `GlobalShortcuts`: records what the app asks of it.
    struct FakeHotKey {
        log: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl HotKey for FakeHotKey {
        fn wake_with(&self, _waker: Waker) {
            self.log.lock().unwrap().push("wake".to_owned());
        }

        fn events(&self) -> Vec<ShortcutEvent> {
            Vec::new()
        }

        fn register(&self, shortcut: Shortcut) -> Result<(), Notice> {
            self.log
                .lock()
                .unwrap()
                .push(format!("register {shortcut}"));
            Ok(())
        }

        fn unregister(&self, shortcut: Shortcut) {
            self.log
                .lock()
                .unwrap()
                .push(format!("unregister {shortcut}"));
        }
    }

    #[test]
    fn switches_are_read_from_the_settings_file_or_default_when_missing_or_damaged() {
        let dir = temp_dir("prefs-load");
        let path = dir.join("AnyPic").join("settings.json");

        // No file yet: both switches on.
        let app = AnyPicApp::with_prefs(path.clone());
        assert!(app.shot_shortcut_enabled && app.shot_copy_to_clipboard);
        assert_eq!(app.prefs(), Prefs::default());
        assert_eq!(app.prefs_path.as_deref(), Some(path.as_path()));

        // Saved off: both come back off.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\"shot_shortcut\": false, \"shot_copy_to_clipboard\": false}",
        )
        .unwrap();
        let app = AnyPicApp::with_prefs(path.clone());
        assert!(!app.shot_shortcut_enabled && !app.shot_copy_to_clipboard);

        // One switch only: the other keeps its default.
        std::fs::write(&path, "{\"shot_copy_to_clipboard\": false}").unwrap();
        let app = AnyPicApp::with_prefs(path.clone());
        assert!(app.shot_shortcut_enabled && !app.shot_copy_to_clipboard);

        // Damaged JSON: the defaults, not an error.
        std::fs::write(&path, "{ not json").unwrap();
        let app = AnyPicApp::with_prefs(path.clone());
        assert!(app.shot_shortcut_enabled && app.shot_copy_to_clipboard);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flipping_a_switch_saves_it_and_the_next_run_reads_it_back() {
        let dir = temp_dir("prefs-save");
        let path = dir.join("settings.json");
        let mut app = AnyPicApp::with_prefs(path.clone());
        assert!(app.notice.is_none());

        app.shot_copy_to_clipboard = false;
        app.save_prefs();
        assert!(app.notice.is_none());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            prefs::to_json(&app.prefs())
        );

        let mut next = AnyPicApp::with_prefs(path.clone());
        assert!(next.shot_shortcut_enabled && !next.shot_copy_to_clipboard);
        next.shot_shortcut_enabled = false;
        next.shot_shortcut_requested = false;
        next.save_prefs();
        let again = AnyPicApp::with_prefs(path.clone());
        assert!(!again.shot_shortcut_enabled && !again.shot_copy_to_clipboard);
        assert_eq!(
            prefs::load(&path),
            Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: false,
                ..Prefs::default()
            }
        );

        // A settings file that cannot be written is reported, not swallowed.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("settings.json")).unwrap();
        let mut app = AnyPicApp::with_prefs(blocked.join("settings.json"));
        app.shot_copy_to_clipboard = false;
        app.save_prefs();
        assert!(
            matches!(&app.notice, Some(Notice::Warn(m)) if m.contains("设置保存失败")),
            "a failed save must be shown as a warning"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortcut_switch_off_never_asks_the_system_and_on_again_registers() {
        let shortcut = Shortcut::command('s').alt();

        // Saved off: startup asks nothing of the system.
        let dir = temp_dir("prefs-hotkey");
        let path = dir.join("settings.json");
        prefs::save(
            &path,
            &Prefs {
                shot_shortcut: false,
                shot_copy_to_clipboard: true,
                ..Prefs::default()
            },
        )
        .unwrap();
        let mut app = AnyPicApp::with_prefs(path);
        let mut asked = 0;
        app.apply_shot_shortcut(|_| {
            asked += 1;
            Err(Notice::Warn("must not be asked".to_owned()))
        });
        assert_eq!(asked, 0);
        assert!(app.shortcuts.is_none());
        assert!(app.notice.is_none());

        // Saved on (the default): the app asks once and holds what the system returns.
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut app = AnyPicApp::new();
        assert!(app.shot_shortcut_enabled);
        app.apply_shot_shortcut(|got| {
            asked += 1;
            assert_eq!(got, shortcut);
            Ok(Box::new(FakeHotKey {
                log: Arc::clone(&log),
            }) as Box<dyn HotKey>)
        });
        assert_eq!(asked, 1);
        assert!(app.shortcuts.is_some());
        // While held, nothing more is asked.
        app.apply_shot_shortcut(|_| {
            asked += 1;
            Err(Notice::Warn("already held".to_owned()))
        });
        assert_eq!(asked, 1);

        // Switch off: the system gets the shortcut back and nothing new is asked.
        app.shot_shortcut_enabled = false;
        app.apply_shot_shortcut(|_| {
            asked += 1;
            Err(Notice::Warn("off".to_owned()))
        });
        assert_eq!(asked, 1);
        assert!(app.shortcuts.is_none());
        assert_eq!(*log.lock().unwrap(), vec![format!("unregister {shortcut}")]);

        // Switch on again but the system refuses: notice, switch back off, nothing held.
        app.shot_shortcut_enabled = true;
        app.apply_shot_shortcut(|_| {
            asked += 1;
            Err(Notice::Warn(format!(
                "全局快捷键 {shortcut} 注册失败（taken），请用「截图」按钮。"
            )))
        });
        assert_eq!(asked, 2);
        assert!(!app.shot_shortcut_enabled);
        assert!(app.shortcuts.is_none());
        assert!(matches!(&app.notice, Some(Notice::Warn(m)) if m.contains("注册失败")));

        // A press waiting to start a capture is dropped when the switch goes off.
        app.shot_shortcut_enabled = true;
        app.hotkey_pending = true;
        app.apply_shot_shortcut(|_| {
            Ok(Box::new(FakeHotKey {
                log: Arc::clone(&log),
            }) as Box<dyn HotKey>)
        });
        app.shot_shortcut_enabled = false;
        app.apply_shot_shortcut(|_| unreachable!("the switch is off"));
        assert!(!app.hotkey_pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn turning_the_shortcut_switch_on_hands_the_new_hot_key_the_waker_at_once() {
        // A frame does not run `App::update`, where the hot key normally gets the waker: the
        // registration made from the switch must be given it right away, or the first press
        // would sit unread until something else woke the app.
        let shortcut = Shortcut::command('s').alt();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = temp_dir("prefs-hotkey-waker");
        let path = dir.join("settings.json");
        let mut app = AnyPicApp::with_prefs(path.clone());
        app.shot_shortcut_enabled = false;
        app.apply_shot_shortcut(|_| unreachable!("the switch is off"));
        assert!(app.shortcuts.is_none());

        // On: the hot key is registered, handed the waker, and the switch is saved.
        app.shot_shortcut_enabled = true;
        app.shot_shortcut_switched(
            |got| {
                assert_eq!(got, shortcut);
                Ok(Box::new(FakeHotKey {
                    log: Arc::clone(&log),
                }) as Box<dyn HotKey>)
            },
            Waker::new(|| {}),
        );
        assert!(app.shortcuts.is_some());
        assert_eq!(*log.lock().unwrap(), vec!["wake".to_owned()]);
        assert!(prefs::load(&path).shot_shortcut);

        // Off: unregistered and saved off; no waker is handed to a hot key that is gone.
        app.shot_shortcut_enabled = false;
        app.shot_shortcut_switched(|_| unreachable!("the switch is off"), Waker::new(|| {}));
        assert!(app.shortcuts.is_none());
        assert_eq!(
            *log.lock().unwrap(),
            vec!["wake".to_owned(), format!("unregister {shortcut}")]
        );
        assert!(!prefs::load(&path).shot_shortcut);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Queued native events and controlled refusals, without touching the system hot keys.
    struct QueuedHotKey {
        log: Arc<std::sync::Mutex<Vec<String>>>,
        events: Arc<std::sync::Mutex<Vec<ShortcutEvent>>>,
        refusal: Option<Shortcut>,
        release_check: Option<(PathBuf, Shortcut, Shortcut)>,
    }

    impl HotKey for QueuedHotKey {
        fn wake_with(&self, _waker: Waker) {
            self.log.lock().unwrap().push("wake".to_owned());
        }

        fn events(&self) -> Vec<ShortcutEvent> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }

        fn register(&self, shortcut: Shortcut) -> Result<(), Notice> {
            self.log
                .lock()
                .unwrap()
                .push(format!("register {shortcut}"));
            if self.refusal == Some(shortcut) {
                return Err(shortcut_registration_warning(
                    shortcut,
                    ShortcutError::Taken,
                ));
            }
            Ok(())
        }

        fn unregister(&self, shortcut: Shortcut) {
            if let Some((path, previous, candidate)) = &self.release_check
                && shortcut == *previous
            {
                assert_eq!(
                    prefs::load(path).shot_shortcut_binding,
                    *candidate,
                    "the new binding must be saved before releasing the old one"
                );
            }
            self.log
                .lock()
                .unwrap()
                .push(format!("unregister {shortcut}"));
        }
    }

    struct ShortcutFixture {
        dir: PathBuf,
        app: AnyPicApp,
        output: Arc<Output>,
        log: Arc<std::sync::Mutex<Vec<String>>>,
        events: Arc<std::sync::Mutex<Vec<ShortcutEvent>>>,
    }

    impl ShortcutFixture {
        fn new(tag: &str, refusal: Option<Shortcut>) -> Self {
            let (dir, mut app, output) = batch_ui_fixture(tag);
            let log = Arc::new(std::sync::Mutex::new(Vec::new()));
            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            app.shortcuts = Some(Box::new(QueuedHotKey {
                log: Arc::clone(&log),
                events: Arc::clone(&events),
                refusal,
                release_check: None,
            }));
            Self {
                dir,
                app,
                output,
                log,
                events,
            }
        }

        fn drain_events(&mut self) -> Vec<bool> {
            let events = self.app.shortcuts.as_ref().unwrap().events();
            events
                .into_iter()
                .map(|event| self.app.handle_shortcut_event(event))
                .collect()
        }
    }

    fn shortcut_context(
        width: f32,
        height: f32,
        dark: bool,
        dpp: f32,
    ) -> (cpui::Context, cpui::Offscreen) {
        let mut theme = if dark {
            cpui::Theme::dark()
        } else {
            cpui::Theme::light()
        };
        theme.motion = 0.0;
        (
            cpui::Context::new(theme),
            cpui::Offscreen::new(width, height, dpp).unwrap(),
        )
    }

    #[test]
    fn shortcut_binding_restores_without_registering_or_rewriting_on_first_frame() {
        let dir = temp_dir("shortcut-restore");
        let path = dir.join("settings.json");
        let original = "{\n  \"shot_shortcut\": true, \"v2_shot_shortcut_binding\": \"mod-alt-d\",\n  \"legacy\": { \"raw\" : [1, 2] }\n}\n";
        std::fs::write(&path, original).unwrap();
        let mut app = AnyPicApp::with_prefs(path.clone());
        assert_eq!(app.shot_shortcut, Shortcut::command('d').alt());
        assert!(app.shot_shortcut_requested && app.shortcuts.is_none());
        let (mut ctx, mut target) = shortcut_context(640.0, 520.0, false, 1.0);
        batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
        assert!(!app.shortcut_recorder.active);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shortcut_binding_acquires_and_persists_before_releasing_current_manager() {
        let mut fixture = ShortcutFixture::new("shortcut-order", None);
        let previous = fixture.app.shot_shortcut;
        let candidate = Shortcut::command('d').alt();
        let path = fixture.app.prefs_path.clone().unwrap();
        fixture.app.shortcuts = Some(Box::new(QueuedHotKey {
            log: Arc::clone(&fixture.log),
            events: Arc::clone(&fixture.events),
            refusal: None,
            release_check: Some((path.clone(), previous, candidate)),
        }));
        fixture
            .app
            .change_shot_shortcut(
                candidate,
                |_| unreachable!("reuse manager"),
                Waker::new(|| {}),
            )
            .unwrap();
        assert_eq!(
            *fixture.log.lock().unwrap(),
            vec![
                format!("register {candidate}"),
                format!("unregister {previous}")
            ]
        );
        assert_eq!(fixture.app.shot_shortcut, candidate);
        assert!(fixture.app.shot_shortcut_enabled && fixture.app.shot_shortcut_requested);
        assert_eq!(prefs::load(&path).shot_shortcut_binding, candidate);
        assert_eq!(AnyPicApp::with_prefs(path).shot_shortcut, candidate);
        assert!(
            matches!(&fixture.app.items[0].status, Status::Done(output) if Arc::ptr_eq(output, &fixture.output))
        );
        assert_eq!(fixture.app.settings(), fixture.app.last_settings);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_binding_refusal_and_unsupported_input_keep_old_key_and_config() {
        let candidate = Shortcut::command('x').alt();
        let mut fixture = ShortcutFixture::new("shortcut-refusal", Some(candidate));
        let path = fixture.app.prefs_path.clone().unwrap();
        let before = std::fs::read(&path).unwrap();
        let previous = fixture.app.shot_shortcut;
        let snapshot = fixture.app.last_prefs.clone();
        let error = fixture
            .app
            .change_shot_shortcut(candidate, |_| unreachable!(), Waker::new(|| {}))
            .unwrap_err();
        assert!(matches!(error, Notice::Warn(message) if message.contains("占用")));
        assert_eq!(
            *fixture.log.lock().unwrap(),
            vec![format!("register {candidate}")]
        );
        assert_eq!(fixture.app.shot_shortcut, previous);
        assert!(fixture.app.shot_shortcut_enabled && fixture.app.shortcuts.is_some());
        assert_eq!(fixture.app.last_prefs, snapshot);
        fixture.app.sync_prefs();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(
            fixture
                .app
                .change_shot_shortcut(
                    Shortcut::command('é'),
                    |_| unreachable!(),
                    Waker::new(|| {})
                )
                .is_err()
        );
        assert_eq!(fixture.log.lock().unwrap().len(), 1);
        assert_eq!(std::fs::read(path).unwrap(), before);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_binding_save_failure_releases_only_candidate_without_automatic_retry() {
        let mut fixture = ShortcutFixture::new("shortcut-save-failure", None);
        let previous = fixture.app.shot_shortcut;
        let candidate = Shortcut::command('d').alt();
        let original_path = fixture.app.prefs_path.clone().unwrap();
        let before = std::fs::read(&original_path).unwrap();
        let blocked = fixture.dir.join("directory-not-settings");
        std::fs::create_dir(&blocked).unwrap();
        fixture.app.prefs_path = Some(blocked.clone());
        let snapshot = fixture.app.last_prefs.clone();
        let error = fixture
            .app
            .change_shot_shortcut(candidate, |_| unreachable!(), Waker::new(|| {}))
            .unwrap_err();
        assert!(
            matches!(error, Notice::Warn(message) if message.contains("保存失败") && message.contains("仍使用"))
        );
        assert_eq!(
            *fixture.log.lock().unwrap(),
            vec![
                format!("register {candidate}"),
                format!("unregister {candidate}")
            ]
        );
        assert_eq!(fixture.app.shot_shortcut, previous);
        assert!(fixture.app.shot_shortcut_enabled && fixture.app.shortcuts.is_some());
        assert_eq!(fixture.app.last_prefs, snapshot);
        fixture.app.sync_prefs();
        assert_eq!(std::fs::read(original_path).unwrap(), before);
        assert!(!blocked.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_binding_off_saves_without_registration_and_next_enable_uses_new_key() {
        let mut fixture = ShortcutFixture::new("shortcut-off-edit", None);
        fixture.app.shot_shortcut_enabled = false;
        fixture.app.shot_shortcut_requested = false;
        fixture.app.release_shot_shortcut();
        fixture.app.save_prefs();
        fixture.log.lock().unwrap().clear();
        let candidate = Shortcut::command('d').alt();
        fixture
            .app
            .change_shot_shortcut(
                candidate,
                |_| unreachable!("off must not open manager"),
                Waker::new(|| {}),
            )
            .unwrap();
        assert!(fixture.log.lock().unwrap().is_empty());
        assert!(!fixture.app.shot_shortcut_enabled && fixture.app.shortcuts.is_none());
        let path = fixture.app.prefs_path.clone().unwrap();
        let saved = prefs::load(&path);
        assert!(!saved.shot_shortcut);
        assert_eq!(saved.shot_shortcut_binding, candidate);
        fixture.app.shot_shortcut_enabled = true;
        fixture.app.shot_shortcut_switched(
            |got| {
                assert_eq!(got, candidate);
                Ok(Box::new(QueuedHotKey {
                    log: Arc::clone(&fixture.log),
                    events: Arc::clone(&fixture.events),
                    refusal: None,
                    release_check: None,
                }))
            },
            Waker::new(|| {}),
        );
        assert_eq!(*fixture.log.lock().unwrap(), vec!["wake"]);
        assert!(prefs::load(&path).shot_shortcut);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_binding_explicit_edit_recovers_saved_on_refusal_and_wakes_new_manager() {
        let mut fixture = ShortcutFixture::new("shortcut-recover-on", None);
        fixture.app.release_shot_shortcut();
        fixture
            .app
            .apply_shot_shortcut(|_| Err(Notice::Warn("refused at startup".to_owned())));
        assert!(!fixture.app.shot_shortcut_enabled && fixture.app.shot_shortcut_requested);
        fixture.log.lock().unwrap().clear();
        let candidate = Shortcut::command('d').alt();
        fixture
            .app
            .change_shot_shortcut(
                candidate,
                |got| {
                    assert_eq!(got, candidate);
                    fixture.log.lock().unwrap().push(format!("open {got}"));
                    Ok(Box::new(QueuedHotKey {
                        log: Arc::clone(&fixture.log),
                        events: Arc::clone(&fixture.events),
                        refusal: None,
                        release_check: None,
                    }))
                },
                Waker::new(|| {}),
            )
            .unwrap();
        assert_eq!(
            *fixture.log.lock().unwrap(),
            vec![format!("open {candidate}"), "wake".to_owned()]
        );
        assert!(fixture.app.shot_shortcut_enabled && fixture.app.shot_shortcut_requested);
        assert!(prefs::load(fixture.app.prefs_path.as_ref().unwrap()).shot_shortcut);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_binding_same_key_is_idempotent_and_does_not_rewrite_json() {
        let mut fixture = ShortcutFixture::new("shortcut-idempotent", None);
        let before = std::fs::read(fixture.app.prefs_path.as_ref().unwrap()).unwrap();
        fixture
            .app
            .change_shot_shortcut(
                fixture.app.shot_shortcut,
                |_| unreachable!(),
                Waker::new(|| {}),
            )
            .unwrap();
        assert!(fixture.log.lock().unwrap().is_empty());
        assert_eq!(
            std::fs::read(fixture.app.prefs_path.as_ref().unwrap()).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_queue_ignores_stale_keys_and_rejection_preserves_saved_intent() {
        let mut fixture = ShortcutFixture::new("shortcut-native-events", None);
        let previous = fixture.app.shot_shortcut;
        let candidate = Shortcut::command('d').alt();
        fixture
            .app
            .change_shot_shortcut(candidate, |_| unreachable!(), Waker::new(|| {}))
            .unwrap();
        fixture.events.lock().unwrap().extend([
            ShortcutEvent::Pressed(previous),
            ShortcutEvent::Rejected(previous),
            ShortcutEvent::Pressed(candidate),
        ]);
        assert_eq!(fixture.drain_events(), vec![false, false, true]);
        assert!(fixture.app.hotkey_pending && fixture.app.shortcuts.is_some());
        fixture
            .events
            .lock()
            .unwrap()
            .push(ShortcutEvent::Rejected(candidate));
        assert_eq!(fixture.drain_events(), vec![false]);
        assert!(
            !fixture.app.hotkey_pending
                && !fixture.app.shot_shortcut_enabled
                && fixture.app.shortcuts.is_none()
        );
        assert!(fixture.app.shot_shortcut_requested);
        assert_eq!(fixture.app.shot_shortcut, candidate);
        assert_eq!(fixture.app.prefs(), fixture.app.last_prefs);
        assert!(prefs::load(fixture.app.prefs_path.as_ref().unwrap()).shot_shortcut);
        assert!(
            fixture
                .app
                .shortcut_recorder
                .error
                .as_ref()
                .unwrap()
                .contains("尚未启用")
        );
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_button_captures_chords_without_text_or_image_clipboard_side_effects() {
        for (index, candidate) in [
            Shortcut::command('d').alt(),
            Shortcut::command('v'),
            Shortcut::command('c'),
            Shortcut::command(Key::Enter).alt(),
            Shortcut::command(Key::Space).alt(),
            Shortcut::new(Key::F8),
        ]
        .into_iter()
        .enumerate()
        {
            let mut fixture = ShortcutFixture::new(&format!("shortcut-native-chord-{index}"), None);
            fixture.app.queue_view.set_query("source");
            let (mut ctx, mut target) = shortcut_context(860.0, 680.0, false, 1.0);
            PASTE_IMAGE_READS.with(|reads| reads.set(0));
            batch_frame(&mut ctx, &mut target, &mut fixture.app);
            batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
            assert!(fixture.app.shortcut_recorder.active);
            ctx.input.push_shortcut(candidate);
            let frame = batch_frame(&mut ctx, &mut target, &mut fixture.app);
            assert_eq!(fixture.app.shot_shortcut, candidate);
            assert!(!fixture.app.shortcut_recorder.active && !fixture.app.hotkey_pending);
            assert!(
                frame.clipboard.is_none()
                    && frame.clipboard_image.is_none()
                    && !frame.hide_window
                    && !frame.focus_window
            );
            assert_eq!(PASTE_IMAGE_READS.with(|reads| reads.get()), 0);
            assert_eq!(fixture.app.queue_view.query(), "source");
            assert_eq!(fixture.app.items.len(), 6);
            assert!(
                matches!(&fixture.app.items[0].status, Status::Done(output) if Arc::ptr_eq(output, &fixture.output))
            );
            assert_eq!(
                prefs::load(fixture.app.prefs_path.as_ref().unwrap()).shot_shortcut_binding,
                candidate
            );
            batch_frame(&mut ctx, &mut target, &mut fixture.app);
            assert!(
                fixture
                    .app
                    .handle_shortcut_event(ShortcutEvent::Pressed(candidate)),
                "new key still works outside recording"
            );
            fixture.app.hotkey_pending = false; // Never run a real screenshot in this fixture.
            let _ = std::fs::remove_dir_all(fixture.dir);
        }
    }

    #[test]
    fn shortcut_native_escape_tab_and_outside_click_cancel_without_changing_binding() {
        for (index, cancel) in [Some(Key::Escape), Some(Key::Tab), None]
            .into_iter()
            .enumerate()
        {
            let mut fixture = ShortcutFixture::new(&format!("shortcut-cancel-{index}"), None);
            let previous = fixture.app.shot_shortcut;
            let before = std::fs::read(fixture.app.prefs_path.as_ref().unwrap()).unwrap();
            let (mut ctx, mut target) = shortcut_context(640.0, 520.0, false, 1.0);
            batch_frame(&mut ctx, &mut target, &mut fixture.app);
            batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
            assert!(fixture.app.shortcut_recorder.active);
            if let Some(key) = cancel {
                ctx.input.push_key(key);
                let frame = batch_frame(&mut ctx, &mut target, &mut fixture.app);
                assert!(frame.clipboard_image.is_none() && !frame.hide_window);
            } else {
                batch_click(&mut ctx, &mut target, &mut fixture.app, "选择 source.png");
                assert!(
                    fixture
                        .app
                        .queue_view
                        .selected_ids()
                        .contains(&fixture.app.items[0].id),
                    "an explicit outside click must still work"
                );
            }
            assert!(!fixture.app.shortcut_recorder.active);
            assert_eq!(fixture.app.shot_shortcut, previous);
            assert!(fixture.log.lock().unwrap().is_empty());
            assert_eq!(
                std::fs::read(fixture.app.prefs_path.as_ref().unwrap()).unwrap(),
                before
            );
            let _ = std::fs::remove_dir_all(fixture.dir);
        }
    }

    #[test]
    fn shortcut_native_current_key_without_ui_chord_never_reveals_window_and_defers_accepted_copy()
    {
        let mut fixture = ShortcutFixture::new("shortcut-native-current", None);
        let (mut ctx, mut target) = shortcut_context(860.0, 680.0, false, 1.0);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
        let png = std::fs::read(&fixture.app.items[0].path).unwrap();
        assert!(matches!(fixture.app.copy_screenshot(png), Some(Ok(()))));
        let intent = fixture.app.copy_intent;
        fixture
            .events
            .lock()
            .unwrap()
            .push(ShortcutEvent::Pressed(fixture.app.shot_shortcut));
        assert_eq!(fixture.drain_events(), vec![false]);
        assert!(!fixture.app.hotkey_pending);
        let frame = batch_frame(&mut ctx, &mut target, &mut fixture.app);
        assert!(!fixture.app.shortcut_recorder.active);
        assert!(
            frame.clipboard_image.is_none()
                && frame.clipboard.is_none()
                && !frame.focus_window
                && !frame.hide_window
        );
        assert!(fixture.app.pending_copy.is_some());
        assert_eq!(fixture.app.copy_intent, intent);
        assert!(fixture.log.lock().unwrap().is_empty());
        let quiet = batch_frame(&mut ctx, &mut target, &mut fixture.app);
        assert!(
            quiet.clipboard_image.is_some(),
            "accepted copy must finish, not be cancelled"
        );
        assert!(fixture.app.pending_copy.is_none());
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_entry_commit_and_cancel_fences_survive_same_elapsed_frames() {
        let mut fixture = ShortcutFixture::new("shortcut-frame-fence", None);
        let (mut ctx, mut target) = shortcut_context(860.0, 680.0, false, 1.0);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        let previous = fixture.app.shot_shortcut;
        let candidate = Shortcut::command('v');
        let time = std::time::Instant::now() + Duration::from_secs(1);
        let point = labeled_control_center(&ctx, "修改截图快捷键");
        ctx.input.time = Some(time);
        ctx.input.pointer = Some(point);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.input.push_shortcut(candidate);
        fixture.app.hotkey_pending = true;
        PASTE_IMAGE_READS.with(|reads| reads.set(0));
        let entry = ctx.frame(&mut target, &mut fixture.app);
        assert!(fixture.app.shortcut_recorder.active);
        assert_eq!(fixture.app.shot_shortcut, previous);
        assert!(
            !fixture.app.hotkey_pending && !entry.hide_window && entry.clipboard_image.is_none()
        );
        ctx.input.time = Some(time);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.input.push_shortcut(candidate);
        ctx.frame(&mut target, &mut fixture.app);
        assert_eq!(fixture.app.shot_shortcut, previous);
        ctx.input.time = Some(time + Duration::from_millis(17));
        ctx.input.push_shortcut(candidate);
        let terminal = ctx.frame(&mut target, &mut fixture.app);
        assert_eq!(fixture.app.shot_shortcut, candidate);
        assert!(!fixture.app.shortcut_recorder.active && !terminal.hide_window);
        assert!(
            !fixture
                .app
                .handle_shortcut_event(ShortcutEvent::Pressed(candidate))
        );
        ctx.input.time = Some(time + Duration::from_millis(17));
        ctx.input.push_shortcut(candidate);
        let repeated = ctx.frame(&mut target, &mut fixture.app);
        assert!(
            repeated.clipboard.is_none()
                && repeated.clipboard_image.is_none()
                && !repeated.hide_window
        );
        assert_eq!(PASTE_IMAGE_READS.with(|reads| reads.get()), 0);
        assert_eq!(
            fixture
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|entry| entry.starts_with("register "))
                .count(),
            1
        );
        ctx.input.time = Some(time + Duration::from_millis(34));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut fixture.app);
        ctx.input.time = Some(time + Duration::from_millis(51));
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut fixture.app);
        assert!(fixture.app.shortcut_recorder.active);
        ctx.input.time = Some(time + Duration::from_millis(68));
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut target, &mut fixture.app);
        assert!(!fixture.app.shortcut_recorder.active);
        ctx.input.time = Some(time + Duration::from_millis(68));
        ctx.input.push_key(Key::Space);
        let cancelled = ctx.frame(&mut target, &mut fixture.app);
        assert!(!fixture.app.shortcut_recorder.active && !fixture.app.hotkey_pending);
        assert!(
            cancelled.clipboard_image.is_none()
                && !cancelled.hide_window
                && cancelled.file_dialog.is_none()
        );
        assert_eq!(fixture.app.shot_shortcut, candidate);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_keyboard_focus_invalid_key_and_window_blur_are_safe() {
        let mut fixture = ShortcutFixture::new("shortcut-keyboard-focus", None);
        let (mut ctx, mut target) = shortcut_context(860.0, 680.0, false, 1.0);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        let mut reached = false;
        for _ in 0..48 {
            ctx.input.push_key(Key::Tab);
            batch_frame(&mut ctx, &mut target, &mut fixture.app);
            if fixture.app.shortcut_recorder.focused {
                reached = true;
                break;
            }
        }
        assert!(reached && fixture.app.shortcut_recorder.active);
        let previous = fixture.app.shot_shortcut;
        ctx.input.push_shortcut(Shortcut::new('a'));
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        assert_eq!(fixture.app.shot_shortcut, previous);
        assert!(fixture.app.shortcut_recorder.error.is_some());
        assert!(fixture.log.lock().unwrap().is_empty());
        ctx.set_window_focused(false);
        let frame = batch_frame(&mut ctx, &mut target, &mut fixture.app);
        assert!(!fixture.app.shortcut_recorder.active && !fixture.app.hotkey_pending);
        assert!(!frame.focus_window && !frame.hide_window && frame.clipboard_image.is_none());
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_edit_during_processing_preserves_stage_results_and_startup_focus_observation()
     {
        let mut fixture = ShortcutFixture::new("shortcut-busy-edit", None);
        let (sender, receiver) = mpsc::channel();
        fixture.app.stage = Stage::Compressing {
            rx: receiver,
            total: 1,
            remaining: 1,
            indices: vec![1],
            selected: None,
        };
        let fake = startup::test_support::FakeBackend::new(startup::Status::Off);
        fixture.app.startup = startup::Controller::with_backend(fake.clone());
        startup::test_support::finish(&mut fixture.app.startup);
        let (mut ctx, mut target) = shortcut_context(860.0, 680.0, false, 1.0);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
        ctx.input.push_shortcut(Shortcut::command('d').alt());
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        assert_eq!(fixture.app.shot_shortcut, Shortcut::command('d').alt());
        assert!(matches!(
            fixture.app.stage,
            Stage::Compressing { remaining: 1, .. }
        ));
        assert!(
            matches!(&fixture.app.items[0].status, Status::Done(output) if Arc::ptr_eq(output, &fixture.output))
        );
        assert_eq!(fixture.app.settings(), fixture.app.last_settings);
        ctx.set_window_focused(false);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        ctx.set_window_focused(true);
        batch_frame(&mut ctx, &mut target, &mut fixture.app);
        startup::test_support::finish(&mut fixture.app.startup);
        assert!(!fixture.app.startup.checked());
        drop(sender);
        let _ = std::fs::remove_dir_all(fixture.dir);
    }

    #[test]
    fn shortcut_native_controls_long_binding_conflict_and_off_edit_fit_responsive_layout() {
        let candidate = Shortcut::command(Key::F12).ctrl().alt().shift();
        let conflict = Shortcut::command('x').alt();
        for (width, height) in [
            (640.0, 520.0),
            (860.0, 680.0),
            (980.0, 520.0),
            (640.0, 800.0),
            (799.0, 520.0),
            (800.0, 520.0),
        ] {
            for (dark, dpp) in [(false, 1.0), (true, 2.0)] {
                let name = format!(
                    "shortcut-{width}x{height}-{}-{dpp}x",
                    if dark { "dark" } else { "light" }
                );
                let mut fixture = ShortcutFixture::new(&name, Some(conflict));
                let (mut ctx, mut target) = shortcut_context(width, height, dark, dpp);
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
                let bounds = labeled_control_rect(&ctx, "修改截图快捷键");
                assert!(
                    bounds.x >= 0.0
                        && bounds.y >= 0.0
                        && bounds.x + bounds.w <= width + 0.5
                        && bounds.y + bounds.h <= height + 0.5,
                    "{name}: {bounds:?}"
                );
                save_offscreen_qa_frame(
                    "ANYPIC_SHORTCUT_SNAPSHOTS",
                    &format!("{name}-recording"),
                    &target,
                );
                ctx.input.push_shortcut(candidate);
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                assert_eq!(fixture.app.shot_shortcut, candidate);
                assert!(
                    fixture.app.layout_probe.queue.unwrap().metrics.viewport >= 2.0 * ROW_HEIGHT,
                    "{name}: expected two complete rows, got {:?}",
                    fixture.app.layout_probe.queue.unwrap()
                );
                save_offscreen_qa_frame(
                    "ANYPIC_SHORTCUT_SNAPSHOTS",
                    &format!("{name}-saved"),
                    &target,
                );
                batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
                ctx.input.push_shortcut(conflict);
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                assert_eq!(fixture.app.shot_shortcut, candidate);
                assert!(
                    fixture
                        .app
                        .shortcut_recorder
                        .error
                        .as_ref()
                        .unwrap()
                        .contains("占用")
                );
                save_offscreen_qa_frame(
                    "ANYPIC_SHORTCUT_SNAPSHOTS",
                    &format!("{name}-conflict"),
                    &target,
                );
                ctx.input.push_key(Key::Escape);
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                fixture.app.shot_shortcut_enabled = false;
                fixture.app.shot_shortcut_requested = false;
                fixture.app.release_shot_shortcut();
                fixture.app.save_prefs();
                fixture.log.lock().unwrap().clear();
                batch_click(&mut ctx, &mut target, &mut fixture.app, "修改截图快捷键");
                ctx.input.push_shortcut(Shortcut::command('d').alt());
                batch_frame(&mut ctx, &mut target, &mut fixture.app);
                assert!(!fixture.app.shot_shortcut_enabled && fixture.app.shortcuts.is_none());
                assert!(fixture.log.lock().unwrap().is_empty());
                save_offscreen_qa_frame(
                    "ANYPIC_SHORTCUT_SNAPSHOTS",
                    &format!("{name}-off-saved"),
                    &target,
                );
                let _ = std::fs::remove_dir_all(fixture.dir);
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_hot_key_reports_a_refusal_off_the_main_thread() {
        // Carbon hot keys must be registered on the main thread; a test thread is not it, so
        // the real opener turns the refusal into a warning instead of panicking.
        let refusal = open_shot_shortcut(Shortcut::command('s').alt())
            .err()
            .expect("must not register off the main thread");
        assert!(
            matches!(&refusal, Notice::Warn(m) if m.contains("全局快捷键不可用") && m.contains("截图")),
            "expected the unavailable warning"
        );
    }

    #[test]
    fn screenshot_copy_switch_hands_the_png_to_the_clipboard_or_not_at_all() {
        // A tiny valid PNG, the kind `capture::save_crop` hands back.
        let img = image::RgbaImage::from_pixel(6, 4, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        // Default: on. The PNG is queued for `ui.copy_image` and the notice says so.
        let mut app = AnyPicApp::new();
        assert!(app.shot_copy_to_clipboard);
        let copied = app.copy_screenshot(png.clone());
        assert!(matches!(copied, Some(Ok(()))));
        let image = app
            .take_pending_copy()
            .expect("pending clipboard image")
            .image;
        assert_eq!(image.size(), (6, 4));
        assert_eq!(image.png(), png.as_slice());
        let notice = saved_shot_notice(6, 4, "shot-20261229-120000.png", copied.as_ref());
        assert!(matches!(
            &notice,
            Notice::Info(m) if m == "已截图 6 × 4 px · 已加入队列（shot-20261229-120000.png） · 已复制到剪贴板"
        ));

        // Off: nothing pending, nothing said about the clipboard.
        let mut app = AnyPicApp::new();
        app.shot_copy_to_clipboard = false;
        let copied = app.copy_screenshot(png.clone());
        assert!(copied.is_none());
        assert!(app.pending_copy.is_none());
        let notice = saved_shot_notice(6, 4, "shot-20261229-120000.png", copied.as_ref());
        assert!(matches!(
            &notice,
            Notice::Info(m) if m == "已截图 6 × 4 px · 已加入队列（shot-20261229-120000.png）"
        ));

        // Bytes that are not a PNG: reported, nothing pending.
        let mut app = AnyPicApp::new();
        let copied = app.copy_screenshot(b"not a png".to_vec());
        assert!(matches!(copied, Some(Err(_))));
        assert!(app.pending_copy.is_none());
        let notice = saved_shot_notice(6, 4, "shot-x.png", copied.as_ref());
        assert!(
            matches!(&notice, Notice::Warn(m) if m.contains("已截图 6 × 4 px") && m.contains("复制到剪贴板失败"))
        );
    }

    #[test]
    fn hints_name_the_hot_key_only_while_the_shortcut_is_enabled() {
        let mut app = AnyPicApp::new();
        let key = Shortcut::command('s').alt().to_string();
        assert!(app.header_hint().contains(&key));
        assert!(app.shot_button_tooltip().contains(&key));
        assert!(app.empty_hint().contains(&key));

        app.shot_shortcut_enabled = false;
        for text in [
            app.header_hint(),
            app.shot_button_tooltip(),
            app.empty_hint(),
        ] {
            assert!(!text.contains(&key), "still names the hot key: {text}");
            assert!(
                !text.contains("快捷键"),
                "still mentions a shortcut: {text}"
            );
        }
        // The button keeps working and still says what it does.
        assert!(app.shot_button_tooltip().contains("截图"));
        assert!(app.header_hint().contains("截图"));
        assert!(app.empty_hint().contains("「截图」"));
    }

    #[test]
    fn row_height_leaves_room_around_the_thumbnail() {
        // 48 pt thumbnail, 8 pt above and below; the virtual list places rows by ROW_HEIGHT.
        assert_eq!(ROW_HEIGHT, thumb::HEIGHT + 16.0);
        const {
            assert!(thumb::WIDTH <= 64.0 && thumb::HEIGHT <= 48.0);
            assert!(thumb::BITMAP_W <= 128 && thumb::BITMAP_H <= 96);
        }
    }

    #[test]
    fn add_paths_queues_a_thumbnail_job_per_new_item() {
        let dir = temp_dir("thumbs-add");
        let good = dir.join("good.png");
        let bad = dir.join("bad.jpg");
        write_png(&good, [200, 40, 40, 255]);
        std::fs::write(&bad, b"not an image").unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();

        let mut app = AnyPicApp::new();
        let report = app.add_paths(&[
            good.clone(),
            bad.clone(),
            good.clone(),
            dir.join("notes.txt"),
        ]);
        assert_eq!(report.added, vec![good.clone(), bad.clone()]);
        assert_eq!(app.items.len(), 2);
        assert!(
            app.items
                .iter()
                .all(|item| matches!(item.thumb, Thumb::Pending))
        );
        // One job per new row, in row order, with the row's id.
        let ids: Vec<u64> = app.items.iter().map(|item| item.id).collect();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(
            app.thumb_queue,
            vec![(ids[0], good.clone()), (ids[1], bad.clone())]
        );

        // Adding the same file again is a duplicate: no new row, no new job.
        let again = app.add_paths(&[good]);
        assert!(again.added.is_empty());
        assert_eq!(app.thumb_queue.len(), 2);

        // 清空 drops the queued jobs and makes the ones already handed out stale.
        app.clear_queue();
        assert!(app.items.is_empty());
        assert!(app.thumb_queue.is_empty());
        assert_eq!(app.thumb_epoch.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnails_load_on_workers_and_survive_compression() {
        let dir = temp_dir("thumbs-load");
        let good = dir.join("good.png");
        let bad = dir.join("bad.jpg");
        write_png(&good, [200, 40, 40, 255]);
        std::fs::write(&bad, b"definitely not a jpeg").unwrap();

        let mut app = AnyPicApp::new();
        app.add_paths(&[good, bad]);
        assert!(matches!(app.items[0].thumb, Thumb::Pending));
        app.pump_thumbnails(Waker::new(|| {}));
        assert!(app.thumb_workers.is_some());
        assert!(app.thumb_queue.is_empty());

        // The workers decode off the UI thread; `drain_thumbs` applies what they sent back.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.drain_thumbs();
            if !app
                .items
                .iter()
                .any(|item| matches!(item.thumb, Thumb::Pending))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "thumbnails did not arrive"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let Thumb::Ready(bitmap) = &app.items[0].thumb else {
            panic!("good.png has no thumbnail");
        };
        assert_eq!(bitmap.size(), (128, 96));
        assert!(
            matches!(app.items[1].thumb, Thumb::Failed),
            "bad.jpg shows the file icon"
        );

        // Compressing changes statuses only: the thumbnails stay as they are.
        app.start_compress(Waker::new(|| {}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.drain_workers();
            if matches!(app.stage, Stage::Done) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "compression did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(app.items[0].status, Status::Done(_)));
        assert!(matches!(app.items[1].status, Status::Failed(_)));
        assert!(matches!(app.items[0].thumb, Thumb::Ready(_)));
        assert!(matches!(app.items[1].thumb, Thumb::Failed));

        // A settings change resets the results but not the thumbnails either.
        app.resize_edge = 1920;
        app.on_settings_changed();
        assert!(matches!(app.items[0].status, Status::Pending));
        assert!(matches!(app.items[0].thumb, Thumb::Ready(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_hands_new_rows_to_the_thumbnail_workers() {
        // The paste / drop / dialog path: rows added inside a frame (not in `App::update`) must
        // get their thumbnail jobs from that frame, not wait for some later update to wake.
        let dir = temp_dir("thumbs-frame");
        let good = dir.join("good.png");
        write_png(&good, [20, 120, 220, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[good]);
        assert_eq!(app.thumb_queue.len(), 1);

        // One offscreen frame of the real main window, with no `update` before it.
        let Ok(mut target) = cpui::Offscreen::new(860.0, 680.0, 1.0) else {
            return; // no renderer here: nothing to draw
        };
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        assert!(
            app.thumb_queue.is_empty(),
            "the frame did not hand the job to the workers"
        );
        assert!(app.thumb_workers.is_some());

        // The worker decodes; `drain_thumbs` is what `update` does when woken.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.drain_thumbs();
            if !matches!(app.items[0].thumb, Thumb::Pending) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "thumbnail did not arrive"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(app.items[0].thumb, Thumb::Ready(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn poll_delivery(app: &mut AnyPicApp) {
        app.drain_workers();
        app.sync_preview();
        app.drain_copy();
        app.advance_delivery(Waker::new(|| {}));
    }

    fn finish_workers(app: &mut AnyPicApp) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.busy() {
            poll_delivery(app);
            assert!(
                std::time::Instant::now() < deadline,
                "worker did not finish"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tiny_png(color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(6, 4, image::Rgba(color));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn fake_copy(app: &mut AnyPicApp, id: u64) -> mpsc::Sender<CopyDone> {
        assert!(app.copy_task.is_none());
        app.invalidate_copy();
        let (tx, rx) = mpsc::channel();
        app.copy_task = Some(CopyTask {
            rx,
            item_id: id,
            intent: app.copy_intent,
        });
        tx
    }

    fn copy_done(png: Vec<u8>) -> CopyDone {
        CopyDone {
            result: Ok(ClipboardImage::from_png(png).unwrap()),
            original_bytes: 100,
            output_bytes: 50,
        }
    }

    #[test]
    fn retry_scope_preserves_successful_results_and_does_not_process_pending_rows() {
        let dir = temp_dir("retry-scope");
        let good = dir.join("good.png");
        let failed = dir.join("failed.png");
        let pending = dir.join("pending.png");
        for path in [&good, &failed, &pending] {
            write_png(path, [60, 90, 140, 255]);
        }
        let mut app = AnyPicApp::new();
        app.add_paths(&[good.clone(), failed, pending]);
        let output = Arc::new(compress::compress_file(&good, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.items[0].exported = Exported::Yes(dir.join("good-anypic.png"));
        app.items[1].status = Status::Failed("transient read failure".to_owned());
        assert!(app.start_compress_scope(CompressScope::Failed, Waker::new(|| {})));
        assert!(matches!(app.items[1].status, Status::Working));
        assert!(matches!(app.items[2].status, Status::Pending));
        assert!(matches!(app.stage, Stage::Compressing { total: 1, .. }));
        finish_workers(&mut app);
        assert!(matches!(app.items[1].status, Status::Done(_)));
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(matches!(app.items[0].exported, Exported::Yes(_)));
        assert!(matches!(app.items[2].status, Status::Pending));
        assert!(
            matches!(app.stage, Stage::Idle),
            "pending rows still have a Compress action"
        );
        assert!(!app.start_compress_scope(CompressScope::Failed, Waker::new(|| {})));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_single_failed_row_can_be_retried_even_when_the_whole_batch_failed() {
        let dir = temp_dir("retry-one");
        let first = dir.join("first.jpg");
        let second = dir.join("second.jpg");
        std::fs::write(&first, b"bad jpeg").unwrap();
        std::fs::write(&second, b"bad jpeg").unwrap();
        let mut app = AnyPicApp::new();
        app.add_paths(&[first, second]);
        app.start_compress(Waker::new(|| {}));
        finish_workers(&mut app);
        assert_eq!(app.failed_count(), 2);
        assert!(!app.can_export());
        let id = app.items[0].id;
        assert!(app.start_compress_scope(CompressScope::FailedItem(id), Waker::new(|| {})));
        assert!(matches!(app.stage, Stage::Compressing { total: 1, .. }));
        assert!(matches!(app.items[1].status, Status::Failed(_)));
        finish_workers(&mut app);
        assert_eq!(app.failed_count(), 2);
        assert!(app.start_compress_scope(CompressScope::Failed, Waker::new(|| {})));
        finish_workers(&mut app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removal_releases_capacity_and_never_deletes_files_or_resets_other_thumbnails() {
        let dir = temp_dir("remove-capacity");
        let paths: Vec<_> = (0..queue::MAX_BATCH + 1)
            .map(|n| dir.join(format!("{n}.png")))
            .collect();
        for path in &paths {
            std::fs::write(path, b"test file").unwrap();
        }
        let mut app = AnyPicApp::new();
        let report = app.add_paths(&paths);
        assert_eq!(report.added.len(), queue::MAX_BATCH);
        let id = app.items[0].id;
        let epoch = app.thumb_epoch.load(Ordering::Relaxed);
        let exported = dir.join("already-exported.png");
        std::fs::write(&exported, b"export").unwrap();
        app.items[0].exported = Exported::Yes(exported.clone());
        assert!(app.remove_item(id));
        assert!(!app.remove_item(id));
        assert_eq!(app.items.len(), queue::MAX_BATCH - 1);
        assert_eq!(app.thumb_epoch.load(Ordering::Relaxed), epoch);
        assert!(!app.thumb_queue.iter().any(|(job_id, _)| *job_id == id));
        assert!(paths[0].exists() && exported.exists());
        assert_eq!(
            app.add_paths(std::slice::from_ref(&paths[0])).added.len(),
            1
        );
        assert_ne!(app.items.last().unwrap().id, id);
        assert_eq!(app.items.len(), queue::MAX_BATCH);
        let ids: Vec<_> = app.items.iter().map(|item| item.id).collect();
        for id in ids {
            assert!(app.remove_item(id));
        }
        assert!(app.items.is_empty());
        assert!(matches!(app.stage, Stage::Idle));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn all_mutating_queue_handlers_reject_calls_while_indexed_work_is_active() {
        let dir = temp_dir("busy-guard");
        let path = dir.join("image.png");
        write_png(&path, [50, 60, 70, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        let id = app.items[0].id;
        let (_tx, rx) = mpsc::channel();
        app.stage = Stage::Compressing {
            rx,
            total: 1,
            remaining: 1,
            indices: vec![0],
            selected: None,
        };
        assert!(!app.remove_item(id));
        app.clear_queue();
        assert_eq!(app.items.len(), 1);
        assert!(app.add_paths(std::slice::from_ref(&path)).added.is_empty());
        assert!(!app.start_compress_scope(CompressScope::Failed, Waker::new(|| {})));
        assert!(matches!(app.stage, Stage::Compressing { total: 1, .. }));
        let (_tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 1,
            remaining: 1,
            destination: "test".to_owned(),
            indices: vec![0],
            selected: None,
        };
        assert!(!app.remove_item(id));
        app.clear_queue();
        assert_eq!(app.items.len(), 1);
        app.stage = Stage::Idle;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_old_row_copy_cannot_overwrite_a_new_screenshot_copy() {
        let dir = temp_dir("copy-late-shot");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[path]);
        let tx = fake_copy(&mut app, 1);
        let latest = tiny_png([200, 150, 20, 255]);
        assert!(matches!(app.copy_screenshot(latest.clone()), Some(Ok(()))));
        tx.send(copy_done(tiny_png([10, 20, 30, 255]))).unwrap();
        app.drain_copy();
        assert!(app.copy_task.is_none());
        let pending = app.take_pending_copy().unwrap();
        assert_eq!(pending.image.png(), latest.as_slice());
        assert!(pending.item_id.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalidating_a_copy_keeps_it_single_flight_until_the_worker_finishes() {
        let dir = temp_dir("copy-single-flight");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        app.items[0].status = Status::Done(Arc::new(
            compress::compress_file(&path, &app.settings()).unwrap(),
        ));
        let tx = fake_copy(&mut app, 1);
        let intent = app.copy_intent;
        assert!(!app.start_copy(1, Waker::new(|| {})));
        assert_eq!(app.copy_intent, intent);
        app.invalidate_copy();
        assert!(app.copy_task.is_some());
        assert!(!app.start_copy(1, Waker::new(|| {})));
        tx.send(copy_done(tiny_png([10, 20, 30, 255]))).unwrap();
        app.drain_copy();
        assert!(app.pending_copy.is_none());
        assert!(app.copy_task.is_none());
        assert!(app.start_copy(1, Waker::new(|| {})));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.copy_task.is_some() {
            app.drain_copy();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(app.take_pending_copy().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removal_clear_and_encoding_changes_invalidate_a_pending_clipboard_commit() {
        for operation in 0..3 {
            let dir = temp_dir(&format!("copy-invalidate-{operation}"));
            let path = dir.join("image.png");
            write_png(&path, [20, 30, 40, 255]);
            let mut app = AnyPicApp::new();
            app.add_paths(&[path]);
            let tx = fake_copy(&mut app, 1);
            tx.send(copy_done(tiny_png([10, 20, 30, 255]))).unwrap();
            app.drain_copy();
            assert!(app.pending_copy.is_some());
            match operation {
                0 => {
                    assert!(app.remove_item(1));
                }
                1 => app.clear_queue(),
                _ => {
                    app.resize_edge = 1280;
                    app.on_settings_changed();
                }
            }
            assert!(app.take_pending_copy().is_none());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_stale_copy_error_does_not_replace_a_newer_notice() {
        let dir = temp_dir("copy-error");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[path]);
        let tx = fake_copy(&mut app, 1);
        app.invalidate_copy();
        app.notice = Some(Notice::Info("newer state".to_owned()));
        drop(tx);
        app.drain_copy();
        assert!(app.copy_task.is_none());
        assert!(matches!(&app.notice, Some(Notice::Info(text)) if text == "newer state"));
        let tx = fake_copy(&mut app, 1);
        drop(tx);
        app.drain_copy();
        assert!(
            matches!(&app.notice, Some(Notice::Warn(text)) if text.contains("编码线程意外退出"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn custom_target_drafts_only_change_effective_settings_after_a_valid_commit() {
        let mut app = AnyPicApp::new();
        app.select_target(TargetChoice::Preset(500));
        let effective = app.settings();
        app.last_settings = effective;
        app.select_target(TargetChoice::Custom);
        app.custom_target_input = "0".to_owned();
        assert!(!app.apply_custom_target());
        assert_eq!(app.settings(), effective);
        app.custom_target_input = "500".to_owned();
        assert!(app.apply_custom_target());
        assert_eq!(
            app.settings(),
            effective,
            "same target does not invalidate a result"
        );
        app.custom_target_input = "731".to_owned();
        assert!(app.apply_custom_target());
        assert_eq!(app.settings().target_bytes, Some(731 * 1024));
        app.custom_target_input = "999".to_owned();
        assert_eq!(
            app.prefs().target_bytes,
            731 * 1024,
            "never persist an unsubmitted draft"
        );
    }

    #[test]
    fn custom_targets_validate_the_integer_and_byte_conversion_boundaries() {
        assert_eq!(parse_target_kib(" 500 ").unwrap(), 500);
        assert_eq!(parse_target_kib("000500").unwrap(), 500);
        let max = u64::MAX / 1024;
        assert_eq!(parse_target_kib(&max.to_string()).unwrap(), max);
        for text in [
            "",
            " ",
            "0",
            "-1",
            "+1",
            "1.5",
            "1 KB",
            "1,000",
            "５００",
            "18446744073709551616",
        ] {
            assert!(parse_target_kib(text).is_err(), "{text}");
        }
        assert!(parse_target_kib(&(max + 1).to_string()).is_err());
        let mut app = AnyPicApp::new();
        app.target_kib = u64::MAX;
        assert_eq!(
            app.settings().target_bytes,
            None,
            "even an invalid internal value cannot overflow"
        );
    }

    fn click_frame(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        point: (f32, f32),
    ) {
        ctx.input.pointer = Some(point);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(target, app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(target, app);
    }

    pub(super) fn labeled_control_rect(ctx: &cpui::Context, label: &str) -> Rect {
        let tree = ctx.accessibility();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label) && node.bounds().is_some())
            .unwrap_or_else(|| panic!("no visible control {label:?}"));
        let bounds = node.bounds().unwrap();
        Rect::new(
            bounds.x0 as f32,
            bounds.y0 as f32,
            (bounds.x1 - bounds.x0) as f32,
            (bounds.y1 - bounds.y0) as f32,
        )
    }

    pub(super) fn labeled_control_center(ctx: &cpui::Context, label: &str) -> (f32, f32) {
        let tree = ctx.accessibility();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label) && node.bounds().is_some())
            .unwrap_or_else(|| {
                let labels: Vec<_> = tree
                    .nodes
                    .iter()
                    .filter_map(|(_, node)| node.label())
                    .collect();
                panic!("no visible control {label:?}; labels: {labels:?}");
            });
        let bounds = node.bounds().unwrap();
        (
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        )
    }

    fn click_labeled_control(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        label: &str,
    ) {
        let point = labeled_control_center(ctx, label);
        let snapshot = target.snapshot();
        assert!(point.0 >= 0.0 && point.0 < snapshot.width as f32, "{label}");
        assert!(
            point.1 >= 0.0 && point.1 < snapshot.height as f32,
            "{label}"
        );
        click_frame(ctx, target, app, point);
    }

    fn card_ui_fixture(tag: &str) -> (PathBuf, AnyPicApp, Arc<Output>) {
        let dir = temp_dir(tag);
        let source = dir.join("source.png");
        let prefs_path = dir.join("settings.json");
        write_png(&source, [79, 70, 229, 255]);
        prefs::save(&prefs_path, &Prefs::default()).unwrap();
        let mut app = AnyPicApp::with_prefs(prefs_path);
        app.add_paths(std::slice::from_ref(&source));
        app.thumb_queue.clear();
        app.items[0].thumb = Thumb::Ready(thumb::load(&source).unwrap());
        let output = Arc::new(compress::compress_file(&source, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.stage = Stage::Done;
        (dir, app, output)
    }

    // Optional evidence contains only synthetic test pixels, never the desktop or clipboard.
    // Assertions still run when no output directory is supplied.
    fn save_card_qa_png(name: &str, width: u32, height: u32, rgba: &[u8]) {
        use std::io::Write as _;
        let Some(dir) = std::env::var_os("ANYPIC_M6_SNAPSHOTS") else {
            return;
        };
        let png = cpui_render::png::encode(width, height, rgba);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(PathBuf::from(dir).join(format!("{name}.png")))
            .unwrap();
        file.write_all(&png).unwrap();
    }

    fn save_card_qa_frame(name: &str, target: &cpui::Offscreen) {
        if std::env::var_os("ANYPIC_M6_SNAPSHOTS").is_none() {
            return;
        }
        let snapshot = target.snapshot();
        let rgba: Vec<u8> = snapshot
            .pixels
            .iter()
            .flat_map(|pixel| {
                [
                    (pixel >> 16) as u8,
                    (pixel >> 8) as u8,
                    *pixel as u8,
                    (pixel >> 24) as u8,
                ]
            })
            .collect();
        save_card_qa_png(name, snapshot.width, snapshot.height, &rgba);
    }

    fn preview_ui_fixture(tag: &str) -> (PathBuf, AnyPicApp, Arc<Output>) {
        let dir = temp_dir(tag);
        let source = dir.join("preview-source.png");
        let pixels = image::RgbaImage::from_fn(800, 500, |x, y| {
            let color = if x < 160 || y < 80 {
                [20, 184, 166, 255]
            } else if x > 640 || y > 420 {
                [244, 114, 182, 255]
            } else {
                [79, 70, 229, 255]
            };
            image::Rgba(color)
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&source, png.into_inner()).unwrap();
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&source));
        app.thumb_queue.clear();
        app.items[0].thumb = Thumb::Ready(thumb::load(&source).unwrap());
        app.frame_enabled = true;
        app.last_settings = app.settings();
        let output = Arc::new(compress::compress_file(&source, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.stage = Stage::Done;
        (dir, app, output)
    }

    fn open_preview_frame(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        id: u64,
    ) {
        assert!(app.open_preview(id));
        // Hold the worker with a channel instead of racing or sleeping for a synthetic decode.
        let tx = app.preview.hold_decode();
        let source = match &app.preview.current().unwrap().source {
            preview::Source::Output(output) => output.bytes.clone(),
            preview::Source::Original(path) => std::fs::read(path).unwrap(),
        };
        tx.send(preview::decode(&source)).unwrap();
        ctx.frame(target, app);
        ctx.frame(target, app);
    }

    fn save_preview_qa_frame(name: &str, target: &cpui::Offscreen) {
        save_offscreen_qa_frame("ANYPIC_M7_SNAPSHOTS", name, target);
    }

    fn save_queue_qa_frame(name: &str, target: &cpui::Offscreen) {
        save_offscreen_qa_frame("ANYPIC_M8_SNAPSHOTS", name, target);
    }

    pub(super) fn save_offscreen_qa_frame(env: &str, name: &str, target: &cpui::Offscreen) {
        use std::io::Write as _;
        let Some(dir) = std::env::var_os(env) else {
            return;
        };
        let snapshot = target.snapshot();
        let rgba: Vec<u8> = snapshot
            .pixels
            .iter()
            .flat_map(|pixel| {
                [
                    (pixel >> 16) as u8,
                    (pixel >> 8) as u8,
                    *pixel as u8,
                    (pixel >> 24) as u8,
                ]
            })
            .collect();
        let bytes = cpui_render::png::encode(snapshot.width, snapshot.height, &rgba);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(PathBuf::from(dir).join(format!("{name}.png")))
            .unwrap();
        file.write_all(&bytes).unwrap();
    }

    fn startup_ui_fixture(
        tag: &str,
        status: startup::Status,
    ) -> (PathBuf, AnyPicApp, Arc<startup::test_support::FakeBackend>) {
        let (dir, mut app, _) = card_ui_fixture(tag);
        let fake = startup::test_support::FakeBackend::new(status);
        app.startup = startup::Controller::with_backend(fake.clone());
        startup::test_support::finish(&mut app.startup);
        (dir, app, fake)
    }

    fn startup_frame(ctx: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut AnyPicApp) {
        ctx.frame(target, app);
        startup::test_support::finish(&mut app.startup);
        ctx.frame(target, app);
        startup::test_support::finish(&mut app.startup);
        ctx.frame(target, app);
    }

    #[test]
    fn startup_native_toggle_works_with_one_click_tab_and_space_on_a_stable_control() {
        let (dir, mut app, fake) =
            startup_ui_fixture("startup-native-toggle", startup::Status::Off);
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let prefs_before = std::fs::read(app.prefs_path.as_ref().unwrap()).unwrap();
        startup_frame(&mut ctx, &mut target, &mut app);
        assert!(!app.startup.checked());
        save_offscreen_qa_frame("ANYPIC_STARTUP_SNAPSHOTS", "startup-off-before", &target);
        click_labeled_control(&mut ctx, &mut target, &mut app, "开机启动");
        startup_frame(&mut ctx, &mut target, &mut app);
        assert!(app.startup.checked());
        save_offscreen_qa_frame("ANYPIC_STARTUP_SNAPSHOTS", "startup-on-after", &target);
        ctx.input.push_key(Key::Space);
        startup_frame(&mut ctx, &mut target, &mut app);
        assert!(!app.startup.checked());

        let mut reached = false;
        for _ in 0..64 {
            ctx.input.push_key(Key::Tab);
            ctx.frame(&mut target, &mut app);
            let tree = ctx.accessibility();
            if tree
                .nodes
                .iter()
                .any(|(id, node)| *id == tree.focus && node.label() == Some("开机启动"))
            {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab must reach the enabled startup switch");
        ctx.input.push_key(Key::Space);
        startup_frame(&mut ctx, &mut target, &mut app);
        assert!(app.startup.checked());
        assert_eq!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| matches!(call, startup::Operation::Set(_)))
                .copied()
                .collect::<Vec<_>>(),
            [
                startup::Operation::Set(true),
                startup::Operation::Set(false),
                startup::Operation::Set(true)
            ]
        );
        assert_eq!(
            std::fs::read(app.prefs_path.as_ref().unwrap()).unwrap(),
            prefs_before
        );
        assert!(app.copy_task.is_none() && app.pending_copy.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_native_duplicate_clicks_keep_the_accepted_single_flight_operation() {
        let (dir, mut app, fake) =
            startup_ui_fixture("startup-native-single-flight", startup::Status::Off);
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        startup_frame(&mut ctx, &mut target, &mut app);
        let (tx, rx) = mpsc::channel();
        *fake.gate.lock().unwrap() = Some(rx);
        click_labeled_control(&mut ctx, &mut target, &mut app, "开机启动");
        assert!(!app.startup.can_change() && !app.startup.checked());
        click_labeled_control(&mut ctx, &mut target, &mut app, "开机启动");
        assert!(app.startup.message().contains("正在开启"));
        assert!(!app.startup_switched(false, Waker::new(|| {})));
        tx.send(()).unwrap();
        startup_frame(&mut ctx, &mut target, &mut app);
        assert!(app.startup.checked());
        assert_eq!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| matches!(call, startup::Operation::Set(_)))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_native_errors_and_pending_approval_are_visible_and_not_false_success() {
        for (kind, error) in [
            ("denied", Some("访问被拒绝")),
            ("signature", Some("系统签名无效")),
            ("approval", None),
        ] {
            let (dir, mut app, fake) =
                startup_ui_fixture(&format!("startup-native-{kind}"), startup::Status::Off);
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            startup_frame(&mut ctx, &mut target, &mut app);
            if let Some(error) = error {
                *fake.set_error.lock().unwrap() = Some(error.to_owned());
            } else {
                *fake.next_status.lock().unwrap() = Some(startup::Status::ApprovalRequired);
            }
            click_labeled_control(&mut ctx, &mut target, &mut app, "开机启动");
            startup_frame(&mut ctx, &mut target, &mut app);
            let needle = error.unwrap_or("尚未生效");
            assert!(app.startup.message().contains(needle));
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.value().is_some_and(|text| text.contains(needle))),
                "startup diagnosis must be visible, not only a tooltip"
            );
            assert!(!app.startup.message().contains("已开启"));
            save_offscreen_qa_frame(
                "ANYPIC_STARTUP_SNAPSHOTS",
                &format!("startup-{kind}"),
                &target,
            );
            if error.is_none() {
                assert!(app.startup.checked());
                click_labeled_control(&mut ctx, &mut target, &mut app, "开机启动");
                startup_frame(&mut ctx, &mut target, &mut app);
                assert!(!app.startup.checked());
            } else {
                assert!(!app.startup.checked());
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn startup_modal_and_native_closing_frames_cannot_change_registration() {
        for mode in ["frame", "remove", "fade"] {
            let (dir, mut app, fake) =
                startup_ui_fixture(&format!("startup-modal-{mode}"), startup::Status::Off);
            match mode {
                "frame" => app.frame_draft = Some(app.current_frame_draft()),
                "remove" => {
                    app.remove_draft = Some(RemoveDraft {
                        entries: vec![(app.items[0].id, app.items[0].name.clone())],
                    })
                }
                _ => app.modal_visible = true,
            }
            assert!(!app.startup_switched(true, Waker::new(|| {})));
            assert!(
                fake.calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|call| *call == startup::Operation::Read)
            );
            let _ = std::fs::remove_dir_all(dir);
        }
        for motion in [0.0, 1.0] {
            let (dir, mut app, fake) = startup_ui_fixture(
                &format!("startup-preview-fade-{motion}"),
                startup::Status::Off,
            );
            let mut theme = cpui::Theme::light();
            theme.motion = motion;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            startup_frame(&mut ctx, &mut target, &mut app);
            let point = labeled_control_center(&ctx, "开机启动");
            let id = app.items[0].id;
            open_preview_frame(&mut ctx, &mut target, &mut app, id);
            assert!(!app.startup_switched(true, Waker::new(|| {})));
            click_frame(&mut ctx, &mut target, &mut app, point);
            startup::test_support::finish(&mut app.startup);
            assert!(!app.startup.checked());
            assert!(
                fake.calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|call| *call == startup::Operation::Read)
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn startup_changes_preserve_prefs_outputs_copy_intent_and_an_accepted_export() {
        let (dir, mut app, fake) =
            startup_ui_fixture("startup-independent-delivery", startup::Status::Off);
        let prefs_before = std::fs::read(app.prefs_path.as_ref().unwrap()).unwrap();
        let source_before = std::fs::read(&app.items[0].path).unwrap();
        let settings = app.settings();
        let output = match &app.items[0].status {
            Status::Done(output) => output.clone(),
            _ => unreachable!(),
        };
        let id = app.items[0].id;
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        assert!(app.start_delivery_export(ExportScope::All, Waker::new(|| {})));
        let copy_intent = app.copy_intent;
        assert!(app.busy());
        assert!(app.startup_switched(true, Waker::new(|| {})));
        startup::test_support::finish(&mut app.startup);
        assert!(app.startup.checked());
        assert!(
            app.busy(),
            "startup completion must not drain or cancel an export"
        );
        assert_eq!(app.copy_intent, copy_intent);
        assert_eq!(app.settings(), settings);
        assert!(
            matches!(&app.items[0].status, Status::Done(current) if Arc::ptr_eq(current, &output))
        );
        app.sync_prefs();
        assert_eq!(
            std::fs::read(app.prefs_path.as_ref().unwrap()).unwrap(),
            prefs_before
        );
        assert_eq!(std::fs::read(&app.items[0].path).unwrap(), source_before);
        finish_batch_workers(&mut app);
        finish_copy_preparation(&mut app);
        assert!(matches!(app.items[0].exported, Exported::Yes(_)));
        assert!(app.pending_copy.is_some());
        drop(app);
        assert_eq!(*fake.status.lock().unwrap(), startup::Status::On);
        assert_eq!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| matches!(call, startup::Operation::Set(_)))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_toggle_and_diagnostics_fit_minimum_regular_dark_and_hidpi_layouts() {
        for (width, height, dpp, mut theme, status, name) in [
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::light(),
                startup::Status::Off,
                "startup-minimum-light-off",
            ),
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::dark(),
                startup::Status::ApprovalRequired,
                "startup-minimum-dark-approval",
            ),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::light(),
                startup::Status::On,
                "startup-regular-light-on",
            ),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::dark(),
                startup::Status::Off,
                "startup-regular-dark-off",
            ),
            (
                640.0,
                520.0,
                2.0,
                cpui::Theme::light(),
                startup::Status::On,
                "startup-minimum-hidpi-light-on",
            ),
            (
                860.0,
                680.0,
                2.0,
                cpui::Theme::dark(),
                startup::Status::On,
                "startup-hidpi-dark-on",
            ),
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::light(),
                startup::Status::Unavailable(
                    "请将 AnyPic.app 放入「应用程序」后开启开机启动".to_owned(),
                ),
                "startup-minimum-light-unavailable",
            ),
        ] {
            let (dir, mut app, _) = startup_ui_fixture(name, status);
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
            startup_frame(&mut ctx, &mut target, &mut app);
            for label in ["开机启动", "导出全部", "复制"] {
                let rect = labeled_control_rect(&ctx, label);
                assert!(
                    rect.x >= 0.0
                        && rect.y >= 0.0
                        && rect.x + rect.w <= width
                        && rect.y + rect.h <= height,
                    "{name}: {label} outside window: {rect:?}"
                );
            }
            save_offscreen_qa_frame("ANYPIC_STARTUP_SNAPSHOTS", name, &target);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn unfinished_delivery_fixture(tag: &str, failed: bool) -> (PathBuf, AnyPicApp) {
        let (dir, mut app, _) = card_ui_fixture(tag);
        app.items[0].status = if failed {
            Status::Failed("previous processing failure".to_owned())
        } else {
            Status::Pending
        };
        app.items[0].exported = Exported::No;
        app.stage = Stage::Idle;
        app.notice = None;
        (dir, app)
    }

    fn finish_processing_only(app: &mut AnyPicApp) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while matches!(app.stage, Stage::Compressing { .. }) {
            app.drain_workers();
            assert!(
                std::time::Instant::now() < deadline,
                "processing did not finish"
            );
            std::thread::yield_now();
        }
    }

    fn finish_copy_preparation(app: &mut AnyPicApp) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.copy_task.is_some() {
            app.drain_copy();
            assert!(std::time::Instant::now() < deadline, "copy did not finish");
            std::thread::yield_now();
        }
    }

    fn assert_no_delivery_files(dir: &Path) {
        assert!(std::fs::read_dir(dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("-anypic")
        }));
    }

    #[test]
    fn delivery_pending_copy_processes_current_beautification_without_export_destination() {
        let (dir, mut app) = unfinished_delivery_fixture("delivery-pending-copy", false);
        let id = app.items[0].id;
        let source = std::fs::read(&app.items[0].path).unwrap();
        app.frame_enabled = true;
        app.last_settings = app.settings();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = None;
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { total: 1, indices, selected: None, .. } if indices == &[0])
        );
        assert!(
            matches!(&app.delivery, Some(Delivery::Copy { id: waiting, .. }) if *waiting == id)
        );
        finish_workers(&mut app);
        let Status::Done(output) = &app.items[0].status else {
            panic!("missing result")
        };
        let output = Arc::clone(output);
        assert!(output.frame_applied);
        assert_ne!(output.bytes, source);
        assert_eq!(std::fs::read(&app.items[0].path).unwrap(), source);
        finish_copy_preparation(&mut app);
        let pending = app.take_pending_copy().unwrap();
        assert_eq!(pending.item_id, Some(id));
        assert_eq!(pending.image.png(), output.bytes);
        assert!(app.take_pending_copy().is_none());
        assert!(matches!(app.items[0].exported, Exported::No));
        assert_no_delivery_files(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_failed_copy_retries_once_per_click_and_never_falls_back_on_failure() {
        for missing in [false, true] {
            let (dir, mut app) =
                unfinished_delivery_fixture(&format!("delivery-retry-{missing}"), true);
            let id = app.items[0].id;
            if missing {
                std::fs::remove_file(&app.items[0].path).unwrap();
            }
            assert!(app.start_delivery_copy(id, Waker::new(|| {})));
            finish_workers(&mut app);
            finish_copy_preparation(&mut app);
            if missing {
                assert!(matches!(app.items[0].status, Status::Failed(_)));
                assert!(app.take_pending_copy().is_none());
                assert!(
                    matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("图片处理失败") && message.contains("剪贴板未更改"))
                );
                for _ in 0..3 {
                    poll_delivery(&mut app);
                }
                assert!(app.delivery.is_none() && app.copy_task.is_none());
                assert!(
                    matches!(app.items[0].status, Status::Failed(_)),
                    "must not retry in a loop"
                );
            } else {
                assert!(matches!(app.items[0].status, Status::Done(_)));
                assert!(app.take_pending_copy().is_some());
            }
            assert_no_delivery_files(&dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_complete_copy_reuses_output_after_original_is_deleted() {
        let (dir, mut app, output) = card_ui_fixture("delivery-complete-copy");
        let id = app.items[0].id;
        std::fs::remove_file(&app.items[0].path).unwrap();
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        assert!(matches!(app.stage, Stage::Done));
        assert!(app.delivery.is_none());
        finish_copy_preparation(&mut app);
        assert_eq!(app.take_pending_copy().unwrap().image.png(), output.bytes);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert_no_delivery_files(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_pending_copy_supersedes_an_older_prepared_copy() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-new-copy-intent");
        let old_id = app.items[0].id;
        let old = fake_copy(&mut app, old_id);
        old.send(copy_done(output.bytes.clone())).unwrap();
        app.drain_copy();
        assert!(app.pending_copy.is_some());
        let id = app.items[1].id;
        app.frame_enabled = true;
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        assert!(app.pending_copy.is_none());
        finish_workers(&mut app);
        finish_copy_preparation(&mut app);
        let Status::Done(result) = &app.items[1].status else {
            panic!("missing new result")
        };
        let result = Arc::clone(result);
        let pending = app.take_pending_copy().unwrap();
        assert_eq!(pending.item_id, Some(id));
        assert_eq!(pending.image.png(), result.bytes);
        assert_ne!(pending.image.png(), output.bytes);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_copy_refuses_running_or_stale_receiver_without_starting_processing() {
        for stale in [false, true] {
            let (dir, mut app, output) =
                batch_ui_fixture(&format!("delivery-single-flight-{stale}"));
            let old_id = app.items[0].id;
            let pending_id = app.items[1].id;
            let old = fake_copy(&mut app, old_id);
            if stale {
                app.invalidate_copy();
            }
            let intent = app.copy_intent;
            assert!(!app.start_delivery_copy(pending_id, Waker::new(|| {})));
            assert_eq!(app.copy_intent, intent);
            assert!(app.copy_task.is_some() && app.delivery.is_none());
            assert!(matches!(app.items[1].status, Status::Pending));
            app.notice = Some(Notice::Info("newer notice".to_owned()));
            old.send(copy_done(output.bytes.clone())).unwrap();
            app.drain_copy();
            assert!(
                matches!(&app.notice, Some(Notice::Info(message)) if message == "newer notice")
            );
            if stale {
                assert!(app.pending_copy.is_none());
            }
            assert!(app.start_delivery_copy(pending_id, Waker::new(|| {})));
            finish_workers(&mut app);
            finish_copy_preparation(&mut app);
            assert_eq!(app.take_pending_copy().unwrap().item_id, Some(pending_id));
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_selected_export_freezes_hidden_ids_directory_and_cross_phase_busy_lock() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-selected-snapshot");
        let destination = dir.join("accepted");
        let later = dir.join("later");
        std::fs::create_dir(&destination).unwrap();
        std::fs::create_dir(&later).unwrap();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(destination.clone());
        let ids = [app.items[3].id, app.items[1].id, app.items[2].id, 999];
        std::fs::remove_file(&app.items[2].path).unwrap();
        app.queue_view.set_query("delta");
        for id in &ids {
            app.queue_view.set_selected(*id, true);
        }
        // The explicit snapshot includes IDs hidden by the current view, not visible indices.
        assert!(app.start_delivery_export(ExportScope::Selected(&ids), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { indices, selected: Some(4), .. } if indices == &[1, 2])
        );
        app.queue_view.clear_selection();
        app.queue_view.set_selected(app.items[5].id, true);
        app.queue_view.set_filter(queue_view::Filter::Done);
        app.set_export_folder(later.clone());
        assert_eq!(app.dest_folder.as_ref(), Some(&destination));
        let settings = app.settings();
        app.select_target(TargetChoice::Preset(500));
        assert_eq!(app.settings(), settings);
        finish_processing_only(&mut app);
        assert!(
            !app.worker_busy() && app.busy(),
            "scope must stay locked between workers"
        );
        let len = app.items.len();
        app.clear_queue();
        assert_eq!(app.items.len(), len);
        assert!(!app.remove_item(app.items[0].id));
        // Defensive snapshot check even if a caller bypasses the normally disabled controls.
        app.dest_folder = Some(later.clone());
        app.advance_delivery(Waker::new(|| {}));
        assert!(matches!(&app.stage, Stage::Exporting { indices, .. } if indices == &[1, 3]));
        finish_workers(&mut app);
        for index in [1, 3] {
            let Exported::Yes(path) = &app.items[index].exported else {
                panic!("missing export")
            };
            assert_eq!(path.parent(), Some(destination.as_path()));
            let Status::Done(result) = &app.items[index].status else {
                panic!("missing result")
            };
            assert_eq!(std::fs::read(path).unwrap(), result.bytes);
        }
        assert_eq!(std::fs::read_dir(&later).unwrap().count(), 0);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(matches!(app.items[0].exported, Exported::No));
        assert!(matches!(app.items[4].status, Status::Pending));
        assert!(
            matches!(&app.items[5].status, Status::Failed(error) if error == "previous compression failure")
        );
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 2 张") && message.contains("1 张处理失败") && message.contains("已选 4 张，跳过 1 张"))
        );
        assert!(matches!(app.stage, Stage::Idle));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_all_export_processes_unfinished_items_even_with_zero_visible_results() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-all-scope");
        let originals: Vec<_> = app
            .items
            .iter()
            .map(|item| std::fs::read(&item.path).unwrap())
            .collect();
        app.queue_view.set_query("no-such-file");
        app.queue_view.set_selected(app.items[3].id, true);
        assert!(app.queue_view.visible_indices(app.queue_facts()).is_empty());
        assert!(app.start_delivery_export(ExportScope::All, Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { indices, selected: None, .. } if indices == &[1, 2, 4, 5])
        );
        finish_workers(&mut app);
        for (index, item) in app.items.iter().enumerate() {
            let Status::Done(result) = &item.status else {
                panic!("not processed")
            };
            let Exported::Yes(path) = &item.exported else {
                panic!("not exported")
            };
            assert_eq!(std::fs::read(path).unwrap(), result.bytes);
            assert_eq!(std::fs::read(&item.path).unwrap(), originals[index]);
        }
        for index in [0, 3] {
            assert!(
                matches!(&app.items[index].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
        }
        assert!(matches!(app.stage, Stage::Exported));
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.starts_with("已导出 6 张") && !message.contains("已选"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_item_export_processes_only_that_original_index() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-item-scope");
        let id = app.items[4].id;
        assert!(app.start_delivery_export(ExportScope::Item(id), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { indices, selected: None, .. } if indices == &[4])
        );
        finish_workers(&mut app);
        assert!(matches!(app.items[4].status, Status::Done(_)));
        assert!(matches!(app.items[4].exported, Exported::Yes(_)));
        assert!(matches!(app.items[1].status, Status::Pending));
        assert!(
            matches!(&app.items[2].status, Status::Failed(error) if error == "previous compression failure")
        );
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.items[3].exported, Exported::Failed(error) if error == "previous export failure")
        );
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.starts_with("已导出 1 张") && !message.contains("已选"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_done_export_reuses_complete_arcs_and_identical_prior_files() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-done-export");
        let ids = [app.items[0].id, app.items[3].id];
        std::fs::remove_file(&app.items[0].path).unwrap();
        assert!(app.start_delivery_export(ExportScope::Selected(&ids), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Exporting { indices, selected: Some(2), .. } if indices == &[0, 3])
        );
        finish_workers(&mut app);
        let paths: Vec<_> = [0, 3]
            .iter()
            .map(|&index| {
                let Exported::Yes(path) = &app.items[index].exported else {
                    panic!("no export")
                };
                assert_eq!(std::fs::read(path).unwrap(), output.bytes);
                path.clone()
            })
            .collect();
        assert!(app.start_delivery_export(ExportScope::Selected(&ids), Waker::new(|| {})));
        finish_workers(&mut app);
        for (position, index) in [0, 3].into_iter().enumerate() {
            assert!(
                matches!(&app.items[index].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
            assert!(
                matches!(&app.items[index].exported, Exported::Yes(path) if path == &paths[position])
            );
        }
        assert!(matches!(app.items[1].status, Status::Pending));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_all_processing_failures_do_not_start_any_file_or_clipboard_write() {
        let (dir, mut app) = unfinished_delivery_fixture("delivery-all-failed", false);
        std::fs::remove_file(&app.items[0].path).unwrap();
        assert!(app.start_delivery_export(ExportScope::All, Waker::new(|| {})));
        finish_processing_only(&mut app);
        app.advance_delivery(Waker::new(|| {}));
        assert!(app.delivery.is_none() && !app.worker_busy());
        assert!(matches!(app.items[0].status, Status::Failed(_)));
        assert!(matches!(app.items[0].exported, Exported::No));
        assert!(app.copy_task.is_none() && app.pending_copy.is_none());
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 0 张") && message.contains("1 张处理失败") && !message.contains("导出失败"))
        );
        assert_no_delivery_files(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_mixed_processing_and_save_failures_are_reported_separately() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-failure-counts");
        std::fs::remove_file(&app.items[2].path).unwrap();
        let blocked = dir.join("not-a-folder");
        std::fs::write(&blocked, b"keep this file").unwrap();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(blocked.clone()); // Unknown until the worker tries, no UI-thread IO.
        let ids = [app.items[0].id, app.items[1].id, app.items[2].id];
        assert!(app.start_delivery_export(ExportScope::Selected(&ids), Waker::new(|| {})));
        finish_workers(&mut app);
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 0 张") && message.contains("1 张处理失败") && message.contains("2 张导出失败") && message.contains("跳过 0 张"))
        );
        assert!(matches!(app.items[0].exported, Exported::Failed(_)));
        assert!(matches!(app.items[1].exported, Exported::Failed(_)));
        assert!(matches!(app.items[2].exported, Exported::No));
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.items[3].exported, Exported::Failed(error) if error == "previous export failure")
        );
        assert_eq!(std::fs::read(&blocked).unwrap(), b"keep this file");
        assert_no_delivery_files(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_missing_or_known_invalid_export_destination_rejects_before_processing() {
        for known_invalid in [false, true] {
            let (dir, mut app) = unfinished_delivery_fixture(
                &format!("delivery-destination-{known_invalid}"),
                false,
            );
            app.dest_kind = DestKind::Folder;
            if known_invalid {
                let folder = dir.join("missing");
                app.checked_folder = Some((folder.clone(), false));
                app.dest_folder = Some(folder);
            } else {
                app.dest_folder = None;
            }
            assert!(!app.can_deliver_export());
            assert!(!app.start_delivery_export(ExportScope::All, Waker::new(|| {})));
            assert!(app.delivery.is_none() && !app.worker_busy());
            assert!(matches!(app.items[0].status, Status::Pending));
            assert_no_delivery_files(&dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_duplicate_clicks_do_not_retarget_an_accepted_processing_request() {
        let (dir, mut app, _) = batch_ui_fixture("delivery-duplicate-click");
        let id = app.items[1].id;
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        let intent = app.copy_intent;
        assert!(!app.start_delivery_copy(app.items[0].id, Waker::new(|| {})));
        assert!(!app.start_delivery_export(ExportScope::All, Waker::new(|| {})));
        assert!(!app.start_compress_scope(CompressScope::Failed, Waker::new(|| {})));
        assert_eq!(app.copy_intent, intent);
        assert!(
            matches!(&app.stage, Stage::Compressing { total: 1, indices, .. } if indices == &[1])
        );
        finish_workers(&mut app);
        finish_copy_preparation(&mut app);
        assert_eq!(app.take_pending_copy().unwrap().item_id, Some(id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_complete_copy_can_coexist_with_an_accepted_export() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-copy-during-export");
        assert!(app.start_delivery_export(ExportScope::Item(app.items[1].id), Waker::new(|| {})));
        assert!(app.start_delivery_copy(app.items[0].id, Waker::new(|| {})));
        assert!(matches!(&app.delivery, Some(Delivery::Export { .. })));
        finish_workers(&mut app);
        finish_copy_preparation(&mut app);
        assert_eq!(app.take_pending_copy().unwrap().image.png(), output.bytes);
        assert!(matches!(app.items[1].exported, Exported::Yes(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_preview_original_to_output_rebases_only_the_waiting_copy() {
        let (dir, mut app) = unfinished_delivery_fixture("delivery-preview-rebase", false);
        let id = app.items[0].id;
        let original = std::fs::read(&app.items[0].path).unwrap();
        app.frame_enabled = true;
        app.last_settings = app.settings();
        assert!(app.open_preview(id));
        let old_preview = app.preview.hold_decode();
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        let before = app.copy_intent;
        finish_processing_only(&mut app);
        assert!(app.copy_task.is_none());
        old_preview.send(preview::decode(&original)).unwrap();
        app.sync_preview();
        let Status::Done(output) = &app.items[0].status else {
            panic!("missing result")
        };
        let output = Arc::clone(output);
        assert!(
            matches!(&app.preview.current().unwrap().source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
        );
        assert!(matches!(
            app.preview.current().unwrap().state,
            preview::LoadState::Loading
        ));
        assert_ne!(app.copy_intent, before);
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.contains("正在处理") && !message.contains("取消")),
            "automatic source rebase must not announce cancellation"
        );
        assert!(
            matches!(&app.delivery, Some(Delivery::Copy { id: waiting, intent, .. }) if *waiting == id && *intent == app.copy_intent)
        );
        app.advance_delivery(Waker::new(|| {}));
        assert!(app.copy_task.is_some() && app.delivery.is_none());
        finish_copy_preparation(&mut app);
        assert_eq!(app.take_pending_copy().unwrap().image.png(), output.bytes);
        assert_ne!(output.bytes, original);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_manual_preview_open_navigation_and_close_cancel_waiting_copy_not_processing() {
        for action in ["open", "next", "close"] {
            let (dir, mut app) =
                unfinished_delivery_fixture(&format!("delivery-cancel-{action}"), false);
            let next = dir.join("next.png");
            write_png(&next, [20, 30, 40, 255]);
            app.add_paths(std::slice::from_ref(&next));
            app.items[1].status = Status::Done(Arc::new(
                compress::compress_file(&next, &app.settings()).unwrap(),
            ));
            let id = app.items[0].id;
            if action != "open" {
                assert!(app.open_preview(id));
            }
            assert!(app.start_delivery_copy(id, Waker::new(|| {})));
            match action {
                "open" => assert!(app.open_preview(id)),
                "next" => assert!(app.navigate_preview(1)),
                _ => app.close_preview(),
            }
            assert!(app.delivery.is_none());
            assert!(
                matches!(&app.notice, Some(Notice::Info(message)) if message.contains("取消") && !message.contains("正在处理并复制")),
                "cancelled copy must not promise a future clipboard write"
            );
            assert!(
                app.worker_busy(),
                "cancellation must not lose the processing receiver"
            );
            finish_workers(&mut app);
            assert!(matches!(app.items[0].status, Status::Done(_)));
            assert!(app.copy_task.is_none() && app.pending_copy.is_none());
            assert_no_delivery_files(&dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_screenshot_intent_supersedes_waiting_copy_only_when_auto_copy_is_on() {
        for auto_copy in [false, true] {
            let (dir, mut app) =
                unfinished_delivery_fixture(&format!("delivery-shot-intent-{auto_copy}"), false);
            let id = app.items[0].id;
            assert!(app.start_delivery_copy(id, Waker::new(|| {})));
            let shot = tiny_png([240, 30, 10, 255]);
            app.shot_copy_to_clipboard = auto_copy;
            assert_eq!(app.copy_screenshot(shot.clone()).is_some(), auto_copy);
            if auto_copy {
                assert!(app.delivery.is_none());
            }
            finish_workers(&mut app);
            finish_copy_preparation(&mut app);
            let pending = app.take_pending_copy().unwrap();
            if auto_copy {
                assert_eq!(pending.item_id, None);
                assert_eq!(pending.image.png(), shot);
            } else {
                assert_eq!(pending.item_id, Some(id));
                assert_ne!(pending.image.png(), shot);
            }
            assert_no_delivery_files(&dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_changed_processing_settings_cannot_publish_a_stale_result() {
        for copy in [false, true] {
            let (dir, mut app) =
                unfinished_delivery_fixture(&format!("delivery-stale-settings-{copy}"), false);
            let id = app.items[0].id;
            assert!(if copy {
                app.start_delivery_copy(id, Waker::new(|| {}))
            } else {
                app.start_delivery_export(ExportScope::Item(id), Waker::new(|| {}))
            });
            finish_processing_only(&mut app);
            // Normal controls are locked; also verify the defensive completion check.
            app.resize_edge = 800;
            app.advance_delivery(Waker::new(|| {}));
            assert!(
                app.delivery.is_none() && app.copy_task.is_none() && app.pending_copy.is_none()
            );
            assert!(
                matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("处理参数已改变"))
            );
            assert_no_delivery_files(&dir);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_close_after_rebase_keeps_running_copy_receiver_but_discards_its_result() {
        let (dir, mut app) = unfinished_delivery_fixture("delivery-close-prepared", false);
        let id = app.items[0].id;
        assert!(app.open_preview(id));
        assert!(app.start_delivery_copy(id, Waker::new(|| {})));
        finish_processing_only(&mut app);
        app.sync_preview();
        app.advance_delivery(Waker::new(|| {}));
        assert!(app.copy_task.is_some());
        app.close_preview();
        assert!(app.copy_task.is_some(), "keep the single-flight receiver");
        app.notice = Some(Notice::Info("newer notice".to_owned()));
        finish_copy_preparation(&mut app);
        assert!(app.take_pending_copy().is_none());
        assert!(matches!(&app.notice, Some(Notice::Info(message)) if message == "newer notice"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_accepted_item_export_continues_after_preview_close_or_navigation() {
        for navigate in [false, true] {
            let (dir, mut app, output) =
                batch_ui_fixture(&format!("delivery-export-preview-{navigate}"));
            let id = app.items[1].id;
            assert!(app.open_preview(id));
            assert!(app.start_delivery_export(ExportScope::Item(id), Waker::new(|| {})));
            if navigate {
                assert!(app.navigate_preview(1));
            } else {
                app.close_preview();
            }
            assert!(matches!(&app.delivery, Some(Delivery::Export { .. })));
            finish_workers(&mut app);
            assert!(matches!(app.items[1].exported, Exported::Yes(_)));
            assert!(
                matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
            assert!(
                matches!(&app.items[2].status, Status::Failed(error) if error == "previous compression failure")
            );
            assert!(app.pending_copy.is_none());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn delivery_copy_processing_disconnect_rejects_foreign_indices_and_never_copies() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-copy-disconnect");
        let id = app.items[1].id;
        app.items[1].status = Status::Working;
        app.invalidate_copy();
        app.delivery = Some(Delivery::Copy {
            id,
            intent: app.copy_intent,
            settings: app.settings(),
        });
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Compressing {
            rx,
            total: 1,
            remaining: 1,
            indices: vec![1],
            selected: None,
        };
        for index in [0, usize::MAX] {
            tx.send(JobDone {
                index,
                result: Ok((*output).clone()),
            })
            .unwrap();
        }
        app.drain_workers();
        assert!(matches!(app.stage, Stage::Compressing { remaining: 1, .. }));
        assert!(matches!(app.items[1].status, Status::Working));
        drop(tx);
        app.drain_workers();
        app.advance_delivery(Waker::new(|| {}));
        assert!(matches!(app.items[1].status, Status::Failed(_)));
        assert!(app.delivery.is_none() && app.copy_task.is_none() && app.pending_copy.is_none());
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert_no_delivery_files(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_export_disconnect_counts_only_frozen_members_and_preserves_prior_exports() {
        let (dir, mut app, output) = batch_ui_fixture("delivery-export-disconnect");
        let prior = dir.join("prior.png");
        std::fs::write(&prior, &output.bytes).unwrap();
        app.items[0].exported = Exported::Yes(prior.clone());
        app.items[1].status = Status::Done(Arc::clone(&output));
        app.items[4].status = Status::Working; // Not part of the accepted scope.
        app.items[1].exported = Exported::No;
        app.items[3].exported = Exported::No;
        app.delivery = Some(Delivery::Export {
            ids: vec![app.items[1].id, app.items[2].id, app.items[3].id],
            destination: ExportDestination::Beside,
            selected: Some(3),
            settings: app.settings(),
            processing_failed: 1,
            export_started: true,
        });
        let saved = dir.join("saved.png");
        std::fs::write(&saved, &output.bytes).unwrap();
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 2,
            remaining: 2,
            indices: vec![1, 3],
            selected: None,
            destination: "accepted".to_owned(),
        };
        for index in [0, 4, usize::MAX, 3, 3] {
            tx.send(ExportDone {
                index,
                result: Ok(saved.clone()),
            })
            .unwrap();
        }
        app.drain_workers();
        assert!(matches!(app.stage, Stage::Exporting { remaining: 1, .. }));
        drop(tx);
        app.drain_workers();
        app.advance_delivery(Waker::new(|| {}));
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 1 张") && message.contains("1 张处理失败") && message.contains("1 张导出失败"))
        );
        assert!(matches!(&app.items[0].exported, Exported::Yes(path) if path == &prior));
        assert!(matches!(app.items[4].status, Status::Working));
        assert!(matches!(app.items[4].exported, Exported::No));
        assert_eq!(std::fs::read(&prior).unwrap(), output.bytes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_unrelated_modal_and_fading_panel_cannot_start_processing() {
        for mode in ["frame", "remove", "fade", "preview-with-frame"] {
            let (dir, mut app) =
                unfinished_delivery_fixture(&format!("delivery-modal-{mode}"), false);
            let id = app.items[0].id;
            match mode {
                "frame" => app.frame_draft = Some(app.current_frame_draft()),
                "remove" => {
                    app.remove_draft = Some(RemoveDraft {
                        entries: vec![(id, app.items[0].name.clone())],
                    })
                }
                "preview-with-frame" => {
                    assert!(app.open_preview(id));
                    app.frame_draft = Some(app.current_frame_draft());
                }
                _ => app.modal_visible = true,
            }
            assert!(!app.start_delivery_copy(id, Waker::new(|| {})));
            assert!(!app.start_delivery_export(ExportScope::Item(id), Waker::new(|| {})));
            assert!(app.delivery.is_none() && !app.worker_busy());
            assert!(matches!(app.items[0].status, Status::Pending));
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn delivery_ui_fixture(tag: &str, failed: bool) -> (PathBuf, AnyPicApp) {
        let (dir, mut app) = unfinished_delivery_fixture(tag, failed);
        let pixels = image::RgbaImage::from_fn(400, 240, |x, y| {
            image::Rgba(if y < 32 {
                [241, 245, 249, 255]
            } else if (20..112).contains(&x) && (56..210).contains(&y) {
                [79, 70, 229, 255]
            } else if (140..360).contains(&x)
                && ((60..72).contains(&y) || (100..112).contains(&y) || (140..152).contains(&y))
            {
                [148, 163, 184, 255]
            } else {
                [255, 255, 255, 255]
            })
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        std::fs::write(&app.items[0].path, &png).unwrap();
        app.items[0].original_bytes = png.len() as u64;
        app.items[0].thumb = Thumb::Ready(thumb::load(&app.items[0].path).unwrap());
        app.frame_enabled = true;
        app.last_settings = app.settings();
        app.last_prefs = app.prefs();
        prefs::save(app.prefs_path.as_ref().unwrap(), &app.last_prefs).unwrap();
        (dir, app)
    }

    fn save_delivery_qa_frame(name: &str, target: &cpui::Offscreen) {
        use std::io::Write as _;
        let Some(dir) = std::env::var_os("ANYPIC_M9_SNAPSHOTS") else {
            return;
        };
        let snapshot = target.snapshot();
        let rgba: Vec<_> = snapshot
            .pixels
            .iter()
            .flat_map(|pixel| {
                [
                    (pixel >> 16) as u8,
                    (pixel >> 8) as u8,
                    *pixel as u8,
                    (pixel >> 24) as u8,
                ]
            })
            .collect();
        let png = cpui_render::png::encode(snapshot.width, snapshot.height, &rgba);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(PathBuf::from(dir).join(format!("{name}.png")))
            .unwrap();
        file.write_all(&png).unwrap();
    }

    #[test]
    fn delivery_native_entry_points_finish_pending_and_failed_items_with_one_click() {
        for failed in [false, true] {
            for entry in [
                "row-copy",
                "all-export",
                "selected-export",
                "preview-copy",
                "preview-export",
            ] {
                let (dir, mut app) =
                    delivery_ui_fixture(&format!("delivery-native-{entry}-{failed}"), failed);
                let source = std::fs::read(&app.items[0].path).unwrap();
                let prefs_path = app.prefs_path.clone().unwrap();
                let prefs_before = std::fs::read(&prefs_path).unwrap();
                let id = app.items[0].id;
                let copy = entry.ends_with("copy");
                let mut theme = cpui::Theme::light();
                theme.motion = 0.0;
                let mut ctx = cpui::Context::new(theme);
                let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
                batch_frame(&mut ctx, &mut target, &mut app);
                if entry.starts_with("preview") {
                    batch_click(&mut ctx, &mut target, &mut app, "缩略图：source.png");
                    for _ in 0..12 {
                        batch_frame(&mut ctx, &mut target, &mut app);
                    }
                } else if entry == "selected-export" {
                    batch_click(&mut ctx, &mut target, &mut app, "选择 source.png");
                }
                if !failed {
                    save_delivery_qa_frame(&format!("delivery-{entry}-before"), &target);
                }
                let label = match entry {
                    "row-copy" => "复制",
                    "all-export" => "导出全部",
                    "selected-export" => "导出所选 1",
                    "preview-copy" => "复制成品",
                    _ => "导出当前",
                };
                assert!(
                    batch_click(&mut ctx, &mut target, &mut app, label)
                        .clipboard_image
                        .is_none()
                );
                assert!(
                    matches!(app.items[0].status, Status::Working),
                    "{entry}: click did not process"
                );
                assert!(app.delivery.is_some());
                // Drain just the worker: the next input-free UI frame must advance automatically.
                finish_processing_only(&mut app);
                assert!(app.busy() && !app.worker_busy());
                assert!(
                    batch_frame(&mut ctx, &mut target, &mut app)
                        .clipboard_image
                        .is_none()
                );
                assert!(if copy {
                    app.copy_task.is_some()
                } else {
                    matches!(app.stage, Stage::Exporting { .. })
                });
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                let mut copied = Vec::new();
                loop {
                    poll_delivery(&mut app);
                    if let Some(image) =
                        batch_frame(&mut ctx, &mut target, &mut app).clipboard_image
                    {
                        copied.push(image.png().to_vec());
                    }
                    if if copy {
                        !copied.is_empty()
                    } else {
                        !app.busy()
                    } {
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "{entry}: no final delivery"
                    );
                    std::thread::yield_now();
                }
                let Status::Done(result) = &app.items[0].status else {
                    panic!("no result for {entry}")
                };
                let result = Arc::clone(result);
                assert!(result.frame_applied);
                assert_ne!(result.bytes, source);
                if copy {
                    assert_eq!(copied, vec![result.bytes.clone()]);
                    assert!(matches!(app.items[0].exported, Exported::No));
                    assert_no_delivery_files(&dir);
                } else {
                    assert!(copied.is_empty());
                    let Exported::Yes(path) = &app.items[0].exported else {
                        panic!("{entry} did not save")
                    };
                    assert_eq!(std::fs::read(path).unwrap(), result.bytes);
                }
                for _ in 0..3 {
                    poll_delivery(&mut app);
                    assert!(
                        batch_frame(&mut ctx, &mut target, &mut app)
                            .clipboard_image
                            .is_none()
                    );
                }
                assert_eq!(std::fs::read(&app.items[0].path).unwrap(), source);
                assert_eq!(std::fs::read(&prefs_path).unwrap(), prefs_before);
                assert!(app.delivery.is_none());
                if entry.starts_with("preview") {
                    assert!(
                        matches!(&app.preview.current().unwrap().source, preview::Source::Output(output) if Arc::ptr_eq(output, &result))
                    );
                }
                assert!(if copy {
                    matches!(&app.notice, Some(Notice::Info(message)) if message.starts_with("已复制成品"))
                } else {
                    matches!(&app.notice, Some(Notice::Info(message)) if message.starts_with("已导出 1 张"))
                });
                if !failed {
                    save_delivery_qa_frame(&format!("delivery-{entry}-after"), &target);
                }
                assert_eq!(app.items[0].id, id);
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn delivery_native_completion_with_escape_or_navigation_never_commits_cancelled_copy() {
        for motion in [0.0, 1.0] {
            for close in [false, true] {
                let (dir, mut app) =
                    delivery_ui_fixture(&format!("delivery-native-cancel-{motion}-{close}"), false);
                let next = dir.join("next.png");
                write_png(&next, [20, 30, 40, 255]);
                app.add_paths(std::slice::from_ref(&next));
                app.items[1].status = Status::Done(Arc::new(
                    compress::compress_file(&next, &app.settings()).unwrap(),
                ));
                app.thumb_queue.clear();
                let next_id = app.items[1].id;
                let mut theme = cpui::Theme::light();
                theme.motion = motion;
                let mut ctx = cpui::Context::new(theme);
                let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
                batch_frame(&mut ctx, &mut target, &mut app);
                batch_click(&mut ctx, &mut target, &mut app, "缩略图：source.png");
                for _ in 0..40 {
                    batch_frame(&mut ctx, &mut target, &mut app);
                }
                batch_click(&mut ctx, &mut target, &mut app, "复制成品");
                finish_processing_only(&mut app);
                ctx.input
                    .push_key(if close { Key::Escape } else { Key::Right });
                assert!(
                    batch_frame(&mut ctx, &mut target, &mut app)
                        .clipboard_image
                        .is_none()
                );
                assert!(app.delivery.is_none());
                if close {
                    assert!(!app.preview.is_open());
                } else {
                    assert_eq!(app.preview.current().unwrap().id, next_id);
                }
                if let Some(task) = &app.copy_task {
                    assert_ne!(task.intent, app.copy_intent);
                }
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                while app.copy_task.is_some() {
                    poll_delivery(&mut app);
                    assert!(
                        batch_frame(&mut ctx, &mut target, &mut app)
                            .clipboard_image
                            .is_none()
                    );
                    assert!(std::time::Instant::now() < deadline);
                }
                for _ in 0..3 {
                    assert!(
                        batch_frame(&mut ctx, &mut target, &mut app)
                            .clipboard_image
                            .is_none()
                    );
                }
                assert!(app.pending_copy.is_none());
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn delivery_native_filter_edits_do_not_cancel_or_retarget_a_waiting_copy() {
        let (dir, mut app) = delivery_ui_fixture("delivery-native-filter-copy", false);
        let id = app.items[0].id;
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "复制");
        batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
        ctx.input.text = "no-matching-file".to_owned();
        assert!(
            batch_frame(&mut ctx, &mut target, &mut app)
                .clipboard_image
                .is_none()
        );
        assert!(app.queue_view.visible_indices(app.queue_facts()).is_empty());
        assert!(
            matches!(&app.delivery, Some(Delivery::Copy { id: waiting, .. }) if *waiting == id)
        );
        finish_workers(&mut app);
        finish_copy_preparation(&mut app);
        let Status::Done(output) = &app.items[0].status else {
            panic!("missing output")
        };
        let output = Arc::clone(output);
        let frame = batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(frame.clipboard_image.unwrap().png(), output.bytes);
        assert!(
            batch_frame(&mut ctx, &mut target, &mut app)
                .clipboard_image
                .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_native_ready_copy_waits_for_a_whole_input_free_frame_then_commits_once() {
        let (dir, mut app) = delivery_ui_fixture("delivery-native-input-frame", false);
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "复制");
        finish_workers(&mut app);
        finish_copy_preparation(&mut app);
        assert!(app.pending_copy.is_some());
        ctx.input.push_key(Key::Tab);
        assert!(
            batch_frame(&mut ctx, &mut target, &mut app)
                .clipboard_image
                .is_none()
        );
        assert!(app.pending_copy.is_some());
        let Status::Done(output) = &app.items[0].status else {
            panic!("missing output")
        };
        let output = Arc::clone(output);
        let mut copied = 0;
        for _ in 0..4 {
            if let Some(image) = batch_frame(&mut ctx, &mut target, &mut app).clipboard_image {
                assert_eq!(image.png(), output.bytes);
                copied += 1;
            }
        }
        assert_eq!(copied, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delivery_pending_and_failed_copy_export_buttons_fit_native_minimum_regular_and_hidpi_layouts()
     {
        for (width, height, dpp, mut theme, name) in [
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::light(),
                "delivery-minimum-light",
            ),
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::dark(),
                "delivery-minimum-dark",
            ),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::light(),
                "delivery-regular-light",
            ),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::dark(),
                "delivery-regular-dark",
            ),
            (
                640.0,
                520.0,
                2.0,
                cpui::Theme::light(),
                "delivery-minimum-hidpi-light",
            ),
            (
                860.0,
                680.0,
                2.0,
                cpui::Theme::dark(),
                "delivery-hidpi-dark",
            ),
        ] {
            let (dir, mut app, _) = batch_ui_fixture(name);
            for item in &mut app.items {
                item.name = format!("{}-{}-截图.png", item.id, "very-long-file-name-".repeat(10));
                app.queue_view.set_selected(item.id, true);
            }
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            for label in ["导出全部", "压缩全部", "导出所选 6"] {
                let rect = labeled_control_rect(&ctx, label);
                assert!(
                    rect.x >= 0.0
                        && rect.y >= 0.0
                        && rect.x + rect.w <= width
                        && rect.y + rect.h <= height,
                    "{name}: {label} outside window: {rect:?}"
                );
            }
            let tree = ctx.accessibility();
            let copies: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.label() == Some("复制"))
                .filter_map(|(_, node)| node.bounds())
                .collect();
            assert!(copies.len() >= 2);
            for rect in copies {
                assert!(
                    rect.x0 >= 0.0 && rect.x1 <= f64::from(width),
                    "{name}: copy outside window"
                );
            }
            save_delivery_qa_frame(name, &target);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    pub(super) fn batch_ui_fixture(tag: &str) -> (PathBuf, AnyPicApp, Arc<Output>) {
        let (dir, mut app, output) = card_ui_fixture(tag);
        for (name, kind) in [
            ("alpha-shot.PNG", queue_view::Kind::Pending),
            ("beta-broken.png", queue_view::Kind::Failed),
            ("gamma-ready.png", queue_view::Kind::Done),
            ("delta-pending.png", queue_view::Kind::Pending),
            ("epsilon-broken.png", queue_view::Kind::Failed),
        ] {
            let path = dir.join(name);
            write_png(&path, [30, 60, 90, 255]);
            app.add_paths(&[path]);
            let item = app.items.last_mut().unwrap();
            item.status = match kind {
                queue_view::Kind::Done => Status::Done(Arc::clone(&output)),
                queue_view::Kind::Failed => {
                    Status::Failed("previous compression failure".to_owned())
                }
                _ => Status::Pending,
            };
            item.thumb = Thumb::Ready(thumb::load(&item.path).unwrap());
        }
        app.items[3].exported = Exported::Failed("previous export failure".to_owned());
        app.thumb_queue.clear();
        (dir, app, output)
    }

    std::thread_local! {
        static BATCH_CLOCK: std::cell::Cell<std::time::Instant> = std::cell::Cell::new(std::time::Instant::now());
    }

    pub(super) fn batch_frame(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
    ) -> cpui::FrameOutput {
        let clock = BATCH_CLOCK.with(|clock| {
            let next = clock.get().max(std::time::Instant::now()) + Duration::from_millis(17);
            clock.set(next);
            next
        });
        ctx.input.time = Some(clock);
        ctx.frame(target, app)
    }

    fn batch_click_point(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        point: (f32, f32),
    ) -> cpui::FrameOutput {
        ctx.input.pointer = Some(point);
        ctx.input.down = true;
        ctx.input.pressed = true;
        assert!(batch_frame(ctx, target, app).clipboard_image.is_none());
        ctx.input.down = false;
        ctx.input.released = true;
        batch_frame(ctx, target, app)
    }

    pub(super) fn batch_click(
        ctx: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut AnyPicApp,
        label: &str,
    ) -> cpui::FrameOutput {
        let point = labeled_control_center(ctx, label);
        batch_click_point(ctx, target, app, point)
    }

    fn finish_batch_workers(app: &mut AnyPicApp) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.busy() {
            poll_delivery(app);
            assert!(
                std::time::Instant::now() < deadline,
                "batch worker did not finish"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn batch_search_and_native_selection_keep_original_row_ids() {
        let (dir, mut app, _) = batch_ui_fixture("batch-search-selection");
        let ids: Vec<_> = app.items.iter().map(|item| item.id).collect();
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
        ctx.input.text = "ALPHA".to_owned();
        batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.queue_view.visible_indices(app.queue_facts()), vec![1]);
        batch_click(&mut ctx, &mut target, &mut app, "选择 alpha-shot.PNG");
        assert_eq!(app.queue_view.selected_ids(), vec![ids[1]]);
        assert!(
            !app.preview.is_open(),
            "checkbox must not open the thumbnail"
        );
        ctx.input.push_key(Key::Space);
        batch_frame(&mut ctx, &mut target, &mut app);
        assert!(app.queue_view.selected_ids().is_empty());
        ctx.input.push_key(Key::Space);
        batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.queue_view.selected_ids(), vec![ids[1]]);
        batch_click(&mut ctx, &mut target, &mut app, "清除搜索和筛选");
        assert!(app.queue_view.selected_ids().is_empty());
        batch_click(&mut ctx, &mut target, &mut app, "全选当前可见结果");
        assert_eq!(app.queue_view.selected_ids(), ids);
        batch_frame(&mut ctx, &mut target, &mut app);
        save_queue_qa_frame("queue-selected-light", &target);
        batch_click(&mut ctx, &mut target, &mut app, "选择 source.png");
        assert_eq!(
            app.queue_view.visible_selection(ids.iter().copied()),
            (false, true)
        );
        batch_click(&mut ctx, &mut target, &mut app, "取消选择");
        assert!(app.queue_view.selected_ids().is_empty());
        assert_eq!(
            app.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            ids
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_native_status_filter_and_zero_matches_preserve_the_queue() {
        let (dir, mut app, _) = batch_ui_fixture("batch-filter-zero");
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "选择 source.png");
        batch_click(&mut ctx, &mut target, &mut app, "队列状态筛选");
        batch_click(&mut ctx, &mut target, &mut app, "已完成");
        assert_eq!(app.queue_view.filter(), queue_view::Filter::Done);
        assert_eq!(
            app.queue_view.visible_indices(app.queue_facts()),
            vec![0, 3]
        );
        assert!(app.queue_view.selected_ids().is_empty());
        batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
        ctx.input.text = "not-in-the-queue".to_owned();
        batch_frame(&mut ctx, &mut target, &mut app);
        assert!(app.queue_view.visible_indices(app.queue_facts()).is_empty());
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, node)| node.value() == Some("没有匹配图片"))
        );
        batch_click(&mut ctx, &mut target, &mut app, "全选当前可见结果");
        assert!(app.queue_view.selected_ids().is_empty());
        assert_eq!(app.items.len(), 6);
        assert!(matches!(app.items[1].status, Status::Pending));
        save_queue_qa_frame("queue-zero-matches-light", &target);
        batch_click(&mut ctx, &mut target, &mut app, "清除搜索和筛选");
        assert_eq!(
            app.queue_view.visible_indices(app.queue_facts()),
            vec![0, 1, 2, 3, 4, 5]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_search_owns_paste_select_all_and_same_frame_focus_input() {
        for mode in ["focused", "tab", "pointer", "outside"] {
            let (dir, mut app, _) = batch_ui_fixture(&format!("batch-paste-{mode}"));
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            PASTE_IMAGE_READS.with(|reads| reads.set(0));
            match mode {
                "focused" => {
                    batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
                }
                "tab" => {
                    batch_click(&mut ctx, &mut target, &mut app, "截图后复制到剪贴板");
                    ctx.input.push_key(Key::Tab);
                }
                "pointer" => {
                    ctx.input.pointer = Some(labeled_control_center(&ctx, "搜索队列文件名"));
                    ctx.input.down = true;
                    ctx.input.pressed = true;
                }
                _ => {
                    batch_click(&mut ctx, &mut target, &mut app, "选择 source.png");
                }
            }
            if mode != "outside" {
                ctx.input.text = "GAMMA".to_owned();
            }
            ctx.input.push_shortcut(Shortcut::command('v'));
            batch_frame(&mut ctx, &mut target, &mut app);
            if mode == "pointer" {
                ctx.input.down = false;
                ctx.input.released = true;
                batch_frame(&mut ctx, &mut target, &mut app);
            }
            assert_eq!(app.items.len(), 6);
            if mode == "outside" {
                assert_eq!(
                    PASTE_IMAGE_READS.with(|reads| reads.get()),
                    1,
                    "positive control must reach the fake image reader"
                );
                assert!(app.queue_view.query().is_empty());
            } else {
                assert_eq!(
                    PASTE_IMAGE_READS.with(|reads| reads.get()),
                    0,
                    "{mode} text paste escaped to the image reader"
                );
                assert_eq!(app.queue_view.query(), "GAMMA", "{mode}");
                assert_eq!(app.queue_view.visible_indices(app.queue_facts()), vec![3]);
                let id = app.items[3].id;
                app.queue_view.set_selected(id, true);
                ctx.input.push_shortcut(Shortcut::command('a'));
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(
                    app.queue_view.selected_ids(),
                    vec![id],
                    "text select-all changed queue selection"
                );
                ctx.input.text = "DELTA".to_owned();
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(app.queue_view.query(), "DELTA");
                assert!(app.queue_view.selected_ids().is_empty());
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn batch_remove_search_focus_transition_cannot_read_image_paste() {
        for motion in [0.0, 1.0] {
            for text_paste in [false, true] {
                let (dir, mut app, _) =
                    batch_ui_fixture(&format!("batch-remove-paste-{motion}-{text_paste}"));
                let id = app.items[0].id;
                app.queue_view.set_selected(id, true);
                let mut theme = cpui::Theme::light();
                theme.motion = motion;
                let mut ctx = cpui::Context::new(theme);
                let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
                batch_frame(&mut ctx, &mut target, &mut app);
                batch_click(&mut ctx, &mut target, &mut app, "移出所选 1");
                for _ in 0..40 {
                    batch_frame(&mut ctx, &mut target, &mut app);
                }
                batch_click(&mut ctx, &mut target, &mut app, "确认移出");
                assert_eq!(app.items.len(), 5);
                assert!(app.remove_draft.is_none());
                for _ in 0..120 {
                    if !app.modal_active() {
                        break;
                    }
                    batch_frame(&mut ctx, &mut target, &mut app);
                }
                assert!(!app.modal_active());
                assert!(
                    app.focus_search_pending,
                    "must exercise the first unblocked search-focus frame"
                );
                PASTE_IMAGE_READS.with(|reads| reads.set(0));
                if text_paste {
                    ctx.input.text = "GAMMA".to_owned();
                }
                ctx.input.push_shortcut(Shortcut::command('v'));
                let frame = batch_frame(&mut ctx, &mut target, &mut app);
                assert!(frame.clipboard_image.is_none());
                assert_eq!(
                    PASTE_IMAGE_READS.with(|reads| reads.get()),
                    0,
                    "programmatic focus leaked paste: motion={motion}, text={text_paste}"
                );
                assert!(!app.focus_search_pending);
                assert_eq!(app.items.len(), 5);
                assert!(dir.join("source.png").exists());

                // Once search owns focus, a fresh text paste must work without reading an image.
                ctx.input.text = "GAMMA".to_owned();
                ctx.input.push_shortcut(Shortcut::command('v'));
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(app.queue_view.query(), "GAMMA");
                assert_eq!(PASTE_IMAGE_READS.with(|reads| reads.get()), 0);
                assert_eq!(app.items.len(), 5);
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn batch_selected_compression_preserves_others_and_freezes_statistics() {
        let (dir, mut app, output) = batch_ui_fixture("batch-compress-subset");
        let ids = [app.items[0].id, app.items[1].id, app.items[2].id, 999];
        app.items[2].path = dir.join("missing.png");
        assert!(app.start_compress_scope(CompressScope::Selected(&ids), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { total: 2, indices, selected: Some(4), .. } if indices == &[1, 2])
        );
        app.queue_view.set_query("delta");
        app.queue_view.clear_selection();
        finish_batch_workers(&mut app);
        assert!(matches!(app.items[1].status, Status::Done(_)));
        assert!(matches!(app.items[2].status, Status::Failed(_)));
        assert!(matches!(app.items[4].status, Status::Pending));
        assert!(
            matches!(&app.items[5].status, Status::Failed(error) if error == "previous compression failure")
        );
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.items[3].exported, Exported::Failed(error) if error == "previous export failure")
        );
        assert!(matches!(app.stage, Stage::Idle));
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已压缩 1 张，1 张失败") && message.contains("已选 4 张，跳过 2 张"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_selected_retry_excludes_pending_and_unselected_failures() {
        let (dir, mut app, output) = batch_ui_fixture("batch-retry-subset");
        let ids = [app.items[0].id, app.items[1].id, app.items[2].id, 999];
        assert!(app.start_compress_scope(CompressScope::FailedSelected(&ids), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Compressing { total: 1, indices, .. } if indices == &[2])
        );
        finish_batch_workers(&mut app);
        assert!(matches!(app.items[1].status, Status::Pending));
        assert!(matches!(app.items[2].status, Status::Done(_)));
        assert!(
            matches!(&app.items[5].status, Status::Failed(error) if error == "previous compression failure")
        );
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.contains("已选 4 张，跳过 3 张"))
        );
        assert!(matches!(app.stage, Stage::Idle));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_selected_export_reuses_complete_output_and_prior_files() {
        let (dir, mut app, output) = batch_ui_fixture("batch-export-subset");
        let untouched = dir.join("untouched.png");
        write_png(&untouched, [4, 5, 6, 255]);
        app.add_paths(std::slice::from_ref(&untouched));
        app.thumb_queue.clear();
        app.items[6].status = Status::Done(Arc::clone(&output));
        let prior_untouched = dir.join("previous-untouched.png");
        std::fs::write(&prior_untouched, &output.bytes).unwrap();
        app.items[6].exported = Exported::Yes(prior_untouched.clone());
        let id = app.items[0].id;
        assert!(app.start_export_scope(ExportScope::Item(id), Waker::new(|| {})));
        finish_batch_workers(&mut app);
        let Exported::Yes(previous) = &app.items[0].exported else {
            panic!("initial export failed")
        };
        let previous = previous.clone();
        let original: Vec<_> = [0, 3]
            .map(|index| std::fs::read(&app.items[index].path).unwrap())
            .into();
        let ids = [app.items[3].id, app.items[1].id, id, 999];
        assert!(app.start_export_scope(ExportScope::Selected(&ids), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Exporting { total: 2, indices, selected: Some(4), .. } if indices == &[0, 3])
        );
        app.queue_view.set_filter(queue_view::Filter::Pending);
        finish_batch_workers(&mut app);
        for (position, index) in [0, 3].into_iter().enumerate() {
            let Exported::Yes(path) = &app.items[index].exported else {
                panic!("selected export failed")
            };
            assert_eq!(std::fs::read(path).unwrap(), output.bytes);
            assert_eq!(
                std::fs::read(&app.items[index].path).unwrap(),
                original[position]
            );
            assert!(
                matches!(&app.items[index].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
        }
        assert!(matches!(&app.items[0].exported, Exported::Yes(path) if path == &previous));
        assert!(matches!(&app.items[6].exported, Exported::Yes(path) if path == &prior_untouched));
        assert!(matches!(app.items[1].status, Status::Pending));
        assert!(matches!(app.stage, Stage::Idle));
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.contains("已导出 2 张") && message.contains("已选 4 张，跳过 2 张"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_selected_export_failure_keeps_results_and_other_export_states() {
        let (dir, mut app, output) = batch_ui_fixture("batch-export-failure");
        let blocked = dir.join("not-a-folder");
        std::fs::write(&blocked, b"keep this file").unwrap();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(blocked.clone());
        let ids = [app.items[0].id, app.items[1].id];
        assert!(app.start_export_scope(ExportScope::Selected(&ids), Waker::new(|| {})));
        finish_batch_workers(&mut app);
        assert!(matches!(app.items[0].exported, Exported::Failed(_)));
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.items[3].exported, Exported::Failed(error) if error == "previous export failure")
        );
        assert_eq!(std::fs::read(&blocked).unwrap(), b"keep this file");
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 0 张，1 张失败") && message.contains("跳过 1 张"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_replies_reject_outside_duplicate_and_invalid_original_indices() {
        let (dir, mut app, output) = batch_ui_fixture("batch-reply-guards");
        app.items[1].status = Status::Working;
        app.items[2].status = Status::Working;
        app.items[4].status = Status::Working; // Not submitted: a disconnect must not touch it.
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Compressing {
            rx,
            total: 2,
            remaining: 2,
            indices: vec![1, 2],
            selected: Some(4),
        };
        for index in [0, usize::MAX, 1, 1] {
            tx.send(JobDone {
                index,
                result: Ok((*output).clone()),
            })
            .unwrap();
        }
        app.drain_workers();
        assert!(matches!(app.stage, Stage::Compressing { remaining: 1, .. }));
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        drop(tx);
        app.drain_workers();
        assert!(matches!(app.items[2].status, Status::Failed(_)));
        assert!(matches!(app.items[4].status, Status::Working));
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已压缩 1 张，1 张失败") && message.contains("跳过 2 张"))
        );

        let (tx, rx) = mpsc::channel();
        app.items[0].exported = Exported::No;
        app.items[3].exported = Exported::No;
        app.stage = Stage::Exporting {
            rx,
            total: 2,
            remaining: 2,
            destination: "test".to_owned(),
            indices: vec![0, 3],
            selected: Some(4),
        };
        for index in [1, usize::MAX, 3, 3] {
            tx.send(ExportDone {
                index,
                result: Ok(dir.join("accepted.png")),
            })
            .unwrap();
        }
        app.drain_workers();
        assert!(matches!(app.stage, Stage::Exporting { remaining: 1, .. }));
        assert!(matches!(app.items[1].exported, Exported::No));
        drop(tx);
        app.drain_workers();
        assert!(matches!(app.items[0].exported, Exported::Failed(_)));
        assert!(matches!(app.items[3].exported, Exported::Yes(_)));
        assert!(matches!(app.items[1].exported, Exported::No));
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.contains("已导出 1 张，1 张失败") && message.contains("跳过 2 张"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_busy_search_and_selection_do_not_change_submitted_work() {
        let (dir, mut app, output) = batch_ui_fixture("batch-busy-view");
        let (tx, rx) = mpsc::channel();
        app.items[2].status = Status::Working;
        app.stage = Stage::Compressing {
            rx,
            total: 1,
            remaining: 1,
            indices: vec![2],
            selected: Some(2),
        };
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "搜索队列文件名");
        ctx.input.text = "delta".to_owned();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "选择 delta-pending.png");
        assert_eq!(app.queue_view.selected_ids(), vec![app.items[4].id]);
        batch_click(&mut ctx, &mut target, &mut app, "压缩所选 1");
        batch_click(&mut ctx, &mut target, &mut app, "移出所选 1");
        assert!(app.remove_draft.is_none());
        let incoming = dir.join("incoming.png");
        write_png(&incoming, [8, 9, 10, 255]);
        ctx.input.dropped.push(incoming);
        batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.items.len(), 6);
        assert!(
            matches!(&app.stage, Stage::Compressing { remaining: 1, indices, .. } if indices == &[2])
        );
        let id = app.items[4].id;
        assert!(!app.start_compress_scope(CompressScope::Selected(&[id]), Waker::new(|| {})));
        assert!(!app.remove_item(id));
        app.clear_queue();
        assert_eq!(app.items.len(), 6);
        tx.send(JobDone {
            index: 2,
            result: Ok((*output).clone()),
        })
        .unwrap();
        app.drain_workers();
        assert!(matches!(app.items[2].status, Status::Done(_)));
        assert!(matches!(app.items[4].status, Status::Pending));
        assert_eq!(app.queue_view.query(), "delta");
        assert_eq!(app.queue_view.selected_ids(), vec![id]);
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.contains("已选 2 张，跳过 1 张"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_remove_uses_the_confirmed_snapshot_without_deleting_files() {
        let (dir, mut app, output) = batch_ui_fixture("batch-remove-snapshot");
        let ids: Vec<_> = app.items.iter().map(|item| item.id).collect();
        let sources: Vec<_> = app
            .items
            .iter()
            .map(|item| (item.path.clone(), std::fs::read(&item.path).unwrap()))
            .collect();
        for index in [0, 2, 4] {
            app.queue_view.set_selected(ids[index], true);
        }
        assert!(app.open_remove_confirmation());
        assert_eq!(
            app.remove_draft
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![ids[0], ids[2], ids[4]]
        );
        app.queue_view.clear_selection();
        app.queue_view.set_selected(ids[3], true); // Not part of the already-open snapshot.
        assert!(app.confirm_remove());
        assert_eq!(
            app.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![ids[1], ids[3], ids[5]]
        );
        assert_eq!(app.queue_view.selected_ids(), vec![ids[3]]);
        assert!(matches!(&app.items[1].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(
            matches!(&app.items[1].exported, Exported::Failed(error) if error == "previous export failure")
        );
        for (path, bytes) in &sources {
            assert_eq!(std::fs::read(path).unwrap(), *bytes);
        }
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.contains("已移出队列 3 张") && message.contains("文件未删除"))
        );
        app.add_paths(std::slice::from_ref(&sources[0].0));
        let readded = app.items.last().unwrap().id;
        assert_ne!(readded, ids[0]);
        assert!(!app.queue_view.is_selected(readded));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_remove_cancel_and_busy_recheck_preserve_selection_and_copy() {
        let (dir, mut app, _) = batch_ui_fixture("batch-remove-cancel");
        let id = app.items[0].id;
        app.queue_view.set_selected(id, true);
        let _copy_tx = fake_copy(&mut app, id);
        let intent = app.copy_intent;
        assert!(app.open_remove_confirmation());
        assert!(!app.open_frame_settings());
        assert!(!app.open_preview(id));
        app.close_remove_confirmation();
        assert_eq!(app.items.len(), 6);
        assert_eq!(app.queue_view.selected_ids(), vec![id]);
        assert_eq!(app.copy_intent, intent);
        assert!(app.copy_task.is_some());
        assert!(app.open_remove_confirmation());
        let (_tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 1,
            remaining: 1,
            destination: "test".to_owned(),
            indices: vec![0],
            selected: None,
        };
        assert!(!app.confirm_remove());
        assert!(app.remove_draft.is_some());
        assert_eq!(app.items.len(), 6);
        app.close_remove_confirmation();
        assert!(app.remove_draft.is_none());
        assert_eq!(app.queue_view.selected_ids(), vec![id]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_remove_native_confirm_cancel_escape_and_scrim_are_safe() {
        for mode in ["confirm", "cancel", "escape", "scrim"] {
            let (dir, mut app, _) = batch_ui_fixture(&format!("batch-remove-native-{mode}"));
            let ids = [app.items[0].id, app.items[2].id];
            for id in ids {
                app.queue_view.set_selected(id, true);
            }
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            batch_click(&mut ctx, &mut target, &mut app, "移出所选 2");
            assert!(app.remove_draft.is_some() && app.modal_visible);
            batch_frame(&mut ctx, &mut target, &mut app);
            match mode {
                "confirm" => {
                    let tx = fake_copy(&mut app, ids[0]);
                    tx.send(copy_done(tiny_png([40, 50, 60, 255]))).unwrap();
                    app.drain_copy();
                    assert!(app.pending_copy.is_some());
                    assert!(
                        batch_click(&mut ctx, &mut target, &mut app, "确认移出")
                            .clipboard_image
                            .is_none()
                    );
                    assert_eq!(app.items.len(), 4);
                    assert!(app.pending_copy.is_none());
                }
                "cancel" => {
                    batch_click(&mut ctx, &mut target, &mut app, "取消");
                }
                "escape" => {
                    ctx.input.push_key(Key::Escape);
                    batch_frame(&mut ctx, &mut target, &mut app);
                }
                _ => {
                    batch_click_point(&mut ctx, &mut target, &mut app, (2.0, 2.0));
                }
            }
            assert!(app.remove_draft.is_none(), "{mode}");
            assert!(
                batch_frame(&mut ctx, &mut target, &mut app)
                    .clipboard_image
                    .is_none()
            );
            batch_frame(&mut ctx, &mut target, &mut app);
            if mode == "confirm" {
                ctx.input.push_key(Key::Enter);
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(
                    app.items.len(),
                    4,
                    "restored focus activated a destructive control"
                );
                ctx.input.text = "remaining".to_owned();
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(
                    app.queue_view.query(),
                    "remaining",
                    "confirm should restore safe search focus"
                );
            } else {
                assert_eq!(app.items.len(), 6);
                assert_eq!(app.queue_view.selected_ids(), ids);
            }
            assert!(dir.join("source.png").exists() && dir.join("beta-broken.png").exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn batch_opening_enter_cannot_confirm_in_an_earlier_input_pass() {
        let (dir, mut app, _) = batch_ui_fixture("batch-open-enter");
        let id = app.items[0].id;
        app.queue_view.set_selected(id, true);
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        let point = labeled_control_center(&ctx, "移出所选 1");
        ctx.input.pointer = Some(point);
        ctx.input.down = true;
        ctx.input.pressed = true;
        batch_frame(&mut ctx, &mut target, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.input.push_key(Key::Enter);
        assert!(
            batch_frame(&mut ctx, &mut target, &mut app)
                .clipboard_image
                .is_none()
        );
        assert_eq!(
            app.items.len(),
            6,
            "opening key replay must never remove an item"
        );
        assert!(dir.join("source.png").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_remove_fadeout_blocks_paste_drop_picker_and_global_capture() {
        for key in [ADD_DIALOG, EXPORT_DIR_DIALOG] {
            let request_id = dialog_request_id(key);
            let (dir, mut app, _) = batch_ui_fixture(&format!("batch-remove-fade-{key}"));
            let incoming = dir.join("incoming.png");
            write_png(&incoming, [1, 2, 3, 255]);
            let chosen_folder = dir.join("chosen-folder");
            std::fs::create_dir(&chosen_folder).unwrap();
            let before_prefs = std::fs::read(dir.join("settings.json")).unwrap();
            let id = app.items[0].id;
            app.queue_view.set_selected(id, true);
            let mut ctx = cpui::Context::new(cpui::Theme::light());
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            batch_click(&mut ctx, &mut target, &mut app, "移出所选 1");
            for _ in 0..40 {
                batch_frame(&mut ctx, &mut target, &mut app);
            }
            ctx.input.push_key(Key::Escape);
            batch_frame(&mut ctx, &mut target, &mut app);
            assert!(
                app.remove_draft.is_none() && app.modal_visible,
                "must exercise a real closing animation"
            );
            PASTE_IMAGE_READS.with(|reads| reads.set(0));
            ctx.input.dropped.push(incoming.clone());
            ctx.input.file_dialog = Some((
                request_id,
                vec![if key == ADD_DIALOG {
                    incoming.clone()
                } else {
                    chosen_folder
                }],
            ));
            ctx.input.push_shortcut(Shortcut::command('v'));
            ctx.input.push_key(Key::Enter);
            app.hotkey_pending = true;
            let closing = batch_frame(&mut ctx, &mut target, &mut app);
            assert!(closing.clipboard_image.is_none());
            assert_eq!(PASTE_IMAGE_READS.with(|reads| reads.get()), 0);
            assert_eq!(app.items.len(), 6);
            assert!(app.dest_folder.is_none());
            assert!(!app.hotkey_pending && matches!(app.shot, ShotPhase::Idle));
            assert!(app.modal_visible);
            assert!(!app.open_frame_settings() && !app.open_preview(id));
            for _ in 0..90 {
                batch_frame(&mut ctx, &mut target, &mut app);
                if !app.modal_visible {
                    break;
                }
            }
            assert!(!app.modal_visible);
            batch_frame(&mut ctx, &mut target, &mut app);
            assert_eq!(
                app.items.len(),
                6,
                "closing inputs replayed after the modal"
            );
            assert_eq!(
                std::fs::read(dir.join("settings.json")).unwrap(),
                before_prefs
            );
            ctx.input.dropped.push(incoming);
            batch_frame(&mut ctx, &mut target, &mut app);
            assert_eq!(app.items.len(), 7, "fresh input must work after closing");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn batch_toolbar_actions_submit_only_the_native_selected_row() {
        for (mode, query, index) in [
            ("压缩", "alpha", 1),
            ("重试", "beta", 2),
            ("导出", "gamma", 3),
        ] {
            let (dir, mut app, output) = batch_ui_fixture(&format!("batch-toolbar-{index}"));
            app.queue_view.set_query(query);
            let id = app.items[index].id;
            let name = app.items[index].name.clone();
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            batch_click(&mut ctx, &mut target, &mut app, &format!("选择 {name}"));
            assert_eq!(app.queue_view.selected_ids(), vec![id]);
            batch_click(&mut ctx, &mut target, &mut app, &format!("{mode}所选 1"));
            match &app.stage {
                Stage::Compressing {
                    indices, selected, ..
                }
                | Stage::Exporting {
                    indices, selected, ..
                } => {
                    assert_eq!(indices, &[index]);
                    assert_eq!(*selected, Some(1));
                }
                _ => panic!("native {mode} did not submit a job"),
            }
            finish_batch_workers(&mut app);
            assert!(
                matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
            assert!(matches!(app.items[4].status, Status::Pending));
            if mode == "导出" {
                let Exported::Yes(path) = &app.items[index].exported else {
                    panic!("native export failed")
                };
                assert_eq!(std::fs::read(path).unwrap(), output.bytes);
            } else {
                assert!(matches!(app.items[index].status, Status::Done(_)));
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn batch_filtered_thumbnail_preview_keeps_full_queue_navigation() {
        let (dir, mut app, output) = batch_ui_fixture("batch-filter-preview");
        app.queue_view.set_query("gamma");
        let ids: Vec<_> = app.items.iter().map(|item| item.id).collect();
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        batch_frame(&mut ctx, &mut target, &mut app);
        batch_click(&mut ctx, &mut target, &mut app, "缩略图：gamma-ready.png");
        assert_eq!(app.preview.current().unwrap().id, ids[3]);
        assert!(
            matches!(&app.preview.current().unwrap().source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
        );
        assert!(!app.open_remove_confirmation());
        PASTE_IMAGE_READS.with(|reads| reads.set(0));
        ctx.input.push_shortcut(Shortcut::command('v'));
        batch_frame(&mut ctx, &mut target, &mut app);
        assert_eq!(PASTE_IMAGE_READS.with(|reads| reads.get()), 0);
        assert!(app.queue_view.selected_ids().is_empty());
        assert!(app.navigate_preview(1));
        assert_eq!(app.preview.current().unwrap().id, ids[4]);
        assert_eq!(app.queue_view.visible_indices(app.queue_facts()), vec![3]);
        app.close_preview();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_settings_keep_selection_but_clear_prunes_it_without_persistence() {
        let (dir, mut app, _) = batch_ui_fixture("batch-settings-selection");
        let id = app.items[2].id;
        app.queue_view.set_query("beta");
        app.queue_view.set_selected(id, true);
        app.format = OutputFormat::Jpg;
        app.on_settings_changed();
        assert_eq!(app.queue_view.selected_ids(), vec![id]);
        let counts = app.queue_view.counts(app.queue_facts());
        assert_eq!(
            (
                counts.selected,
                counts.compressible,
                counts.retryable,
                counts.exportable
            ),
            (1, 1, 0, 0)
        );
        assert!(
            app.items
                .iter()
                .all(|item| matches!(item.status, Status::Pending))
        );
        app.sync_prefs();
        let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(
            !saved.contains("beta")
                && !saved.contains("selected_ids")
                && !saved.contains("queue_search")
        );
        let restored = AnyPicApp::with_prefs(dir.join("settings.json"));
        assert!(
            restored.queue_view.query().is_empty() && restored.queue_view.selected_ids().is_empty()
        );
        assert_eq!(restored.queue_view.filter(), queue_view::Filter::All);
        let path = app.items[2].path.clone();
        let bytes = std::fs::read(&path).unwrap();
        assert!(app.open_remove_confirmation());
        app.clear_queue();
        assert!(
            app.items.is_empty()
                && app.queue_view.selected_ids().is_empty()
                && app.remove_draft.is_none()
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        app.add_paths(&[path]);
        let readded = app.items[0].id;
        assert_ne!(readded, id);
        assert!(!app.queue_view.is_selected(readded));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_remove_invalidates_running_and_pending_copy_then_allows_a_new_copy() {
        for pending in [false, true] {
            let (dir, mut app, output) = batch_ui_fixture(&format!("batch-remove-copy-{pending}"));
            let removed = app.items[0].id;
            let next_copy = app.items[3].id;
            app.queue_view.set_selected(removed, true);
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            batch_click(&mut ctx, &mut target, &mut app, "移出所选 1");
            batch_frame(&mut ctx, &mut target, &mut app);
            let tx = fake_copy(&mut app, removed);
            let png = tiny_png([2, 4, 6, 255]);
            if pending {
                tx.send(copy_done(png.clone())).unwrap();
                app.drain_copy();
                assert!(app.pending_copy.is_some());
            }
            let old_intent = app.copy_intent;
            assert!(
                batch_click(&mut ctx, &mut target, &mut app, "确认移出")
                    .clipboard_image
                    .is_none()
            );
            assert!(!app.items.iter().any(|item| item.id == removed));
            assert!(app.copy_intent > old_intent && app.pending_copy.is_none());
            if !pending {
                assert!(
                    app.copy_task.is_some(),
                    "invalidating must keep the single-flight receiver"
                );
                assert!(!app.start_copy(next_copy, Waker::new(|| {})));
                tx.send(copy_done(png)).unwrap();
                app.drain_copy();
                assert!(app.copy_task.is_none() && app.pending_copy.is_none());
            }
            assert!(
                batch_frame(&mut ctx, &mut target, &mut app)
                    .clipboard_image
                    .is_none()
            );
            batch_frame(&mut ctx, &mut target, &mut app);
            assert!(app.start_copy(next_copy, Waker::new(|| {})));
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while app.copy_task.is_some() {
                app.drain_copy();
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            let frame = batch_frame(&mut ctx, &mut target, &mut app);
            assert_eq!(
                frame.clipboard_image.unwrap().png(),
                output.bytes.as_slice()
            );
            assert!(
                batch_frame(&mut ctx, &mut target, &mut app)
                    .clipboard_image
                    .is_none()
            );
            assert!(dir.join("source.png").exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn batch_queue_layout_supports_long_names_and_500_rows_at_minimum_and_hidpi() {
        for (width, height, dpp, mut theme, name) in [
            (640.0, 520.0, 1.0, cpui::Theme::dark(), "queue-minimum-dark"),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::light(),
                "queue-regular-light",
            ),
            (860.0, 680.0, 2.0, cpui::Theme::dark(), "queue-hidpi-dark"),
            (
                640.0,
                520.0,
                2.0,
                cpui::Theme::light(),
                "queue-minimum-hidpi-light",
            ),
        ] {
            let (dir, mut app, output) = batch_ui_fixture(name);
            while app.items.len() < queue::MAX_BATCH {
                let index = app.items.len();
                let id = app.next_id;
                app.next_id += 1;
                app.items.push(Item {
                    id,
                    path: dir.join(format!("synthetic-{index}.png")),
                    name: format!("synthetic-{index}.png"),
                    original_bytes: output.bytes.len() as u64,
                    status: if index % 3 == 0 {
                        Status::Done(Arc::clone(&output))
                    } else {
                        Status::Pending
                    },
                    exported: Exported::No,
                    thumb: Thumb::Failed,
                });
            }
            for (index, item) in app.items.iter_mut().enumerate() {
                item.name = format!("long-{index:03}-{}-截图.png", "很长的文件名".repeat(16));
            }
            theme.motion = 0.0;
            let mut ctx = cpui::Context::new(theme);
            let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
            batch_frame(&mut ctx, &mut target, &mut app);
            batch_click(&mut ctx, &mut target, &mut app, "全选当前可见结果");
            batch_frame(&mut ctx, &mut target, &mut app);
            let counts = app.queue_view.counts(app.queue_facts());
            assert_eq!(
                (counts.total, counts.visible, counts.selected),
                (500, 500, 500)
            );
            let labels = [
                "搜索队列文件名".to_owned(),
                "全选当前可见结果".to_owned(),
                format!("压缩所选 {}", counts.compressible),
                format!("导出所选 {}", counts.exportable + counts.compressible),
                "移出所选 500".to_owned(),
            ];
            for label in labels {
                let rect = labeled_control_rect(&ctx, &label);
                assert!(
                    rect.w > 0.0
                        && rect.h > 0.0
                        && rect.x >= 0.0
                        && rect.y >= 0.0
                        && rect.x + rect.w <= width + 0.5
                        && rect.y + rect.h <= height + 0.5,
                    "{name}: {label} outside window: {rect:?}"
                );
            }
            let first_label = format!("选择 {}", app.items[0].name);
            let first = labeled_control_rect(&ctx, &first_label);
            assert!(
                first.y >= 0.0 && first.y + first.h <= height,
                "first row must remain visible at minimum size"
            );
            save_queue_qa_frame(name, &target);
            if name == "queue-regular-light" {
                ctx.input.pointer = Some(labeled_control_center(&ctx, &first_label));
                ctx.input.scroll = 640.0;
                batch_frame(&mut ctx, &mut target, &mut app);
                assert_eq!(app.queue_view.selected_ids().len(), 500);
                let tree = ctx.accessibility();
                assert!(
                    (5..500).any(|index| {
                        let label = format!("选择 {}", app.items[index].name);
                        tree.nodes.iter().any(|(_, node)| {
                            node.label() == Some(label.as_str())
                                && node.bounds().is_some_and(|rect| {
                                    rect.y0 > 0.0 && rect.y0 < f64::from(height)
                                })
                        })
                    }),
                    "native virtual list did not scroll"
                );
                save_queue_qa_frame("queue-scrolled-light", &target);
            }
            batch_click(&mut ctx, &mut target, &mut app, "移出所选 500");
            batch_frame(&mut ctx, &mut target, &mut app);
            assert_eq!(app.remove_draft.as_ref().unwrap().entries.len(), 500);
            let rect = labeled_control_rect(&ctx, "确认移出");
            assert!(
                rect.x >= 0.0
                    && rect.y >= 0.0
                    && rect.x + rect.w <= width
                    && rect.y + rect.h <= height,
                "bounded confirmation at {name}"
            );
            save_queue_qa_frame(&format!("{name}-confirm"), &target);
            batch_click(&mut ctx, &mut target, &mut app, "取消");
            assert_eq!(app.items.len(), 500);
            assert!(dir.join("source.png").exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn preview_shows_actual_framed_output_in_minimum_regular_and_hidpi_cpui_frames() {
        for (width, height, dpp, mut theme, name) in [
            (
                640.0,
                520.0,
                1.0,
                cpui::Theme::dark(),
                "preview-minimum-dark",
            ),
            (
                860.0,
                680.0,
                1.0,
                cpui::Theme::light(),
                "preview-regular-light",
            ),
            (860.0, 680.0, 2.0, cpui::Theme::dark(), "preview-hidpi-dark"),
        ] {
            theme.motion = 0.0;
            let (dir, mut app, output) = preview_ui_fixture(name);
            let mut target = cpui::Offscreen::new(width, height, dpp).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            let id = app.items[0].id;
            open_preview_frame(&mut ctx, &mut target, &mut app, id);
            let current = app.preview.current().unwrap();
            assert!(
                matches!(&current.source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
            );
            let preview::LoadState::Ready(image) = &current.state else {
                panic!("preview did not load")
            };
            assert_eq!(
                image.rgba,
                image::load_from_memory(&output.bytes)
                    .unwrap()
                    .to_rgba8()
                    .into_raw()
            );
            assert_eq!(image.size(), (output.width, output.height));
            let info = preview_info(&app.items[0], Some(current));
            assert!(info.contains("成品") && info.contains("PNG") && !info.contains("已美化"));
            let details = preview_result_details(&app.items[0]).unwrap();
            assert!(details.contains("已美化") && details.contains("相对导入"));
            for label in [
                "适应窗口",
                "100%",
                "上一张",
                "下一张",
                "复制成品",
                "导出当前",
                "关闭",
            ] {
                let rect = labeled_control_rect(&ctx, label);
                assert!(
                    rect.x >= 0.0
                        && rect.y >= 0.0
                        && rect.x + rect.w <= width
                        && rect.y + rect.h <= height,
                    "{name}: {label} {rect:?}"
                );
            }
            let viewport = labeled_control_rect(&ctx, "图片预览视口");
            assert!(viewport.w > 200.0 && viewport.h >= 120.0);
            let snapshot = target.snapshot();
            assert_eq!(snapshot.width, (width * dpp) as u32);
            assert_eq!(snapshot.height, (height * dpp) as u32);
            let center = (((viewport.y + viewport.h / 2.0) * dpp) as usize
                * snapshot.width as usize)
                + ((viewport.x + viewport.w / 2.0) * dpp) as usize;
            assert_eq!(
                snapshot.pixels[center] & 0x00ff_ffff,
                0x004f_46e5,
                "blank/incorrect custom image paint: {name}"
            );
            let geometry = preview::Viewport {
                width: f64::from(viewport.w),
                height: f64::from(viewport.h),
                dpp: f64::from(dpp),
            };
            let (x, y, _, _) = app
                .preview
                .view
                .destination(image.size(), geometry)
                .unwrap();
            let (padding, adjacent) = if x >= 4.0 {
                let point = (viewport.x + x / 2.0, viewport.y + viewport.h / 2.0);
                (point, (point.0, point.1 + 12.0))
            } else {
                assert!(y >= 4.0, "fixture must have visible letterbox: {name}");
                let point = (viewport.x + viewport.w / 2.0, viewport.y + y / 2.0);
                (point, (point.0 + 12.0, point.1))
            };
            let muted = app.preview_colors.0;
            let expected = ((muted.r * 255.0).round() as u32) << 16
                | ((muted.g * 255.0).round() as u32) << 8
                | (muted.b * 255.0).round() as u32;
            for point in [padding, adjacent] {
                let pixel =
                    (point.1 * dpp) as usize * snapshot.width as usize + (point.0 * dpp) as usize;
                assert_eq!(
                    snapshot.pixels[pixel] & 0x00ff_ffff,
                    expected,
                    "transparency checker must not cover letterbox: {name}"
                );
            }
            save_preview_qa_frame(name, &target);
            click_labeled_control(&mut ctx, &mut target, &mut app, "100%");
            let viewport = preview::Viewport {
                width: f64::from(viewport.w),
                height: f64::from(viewport.h),
                dpp: f64::from(dpp),
            };
            assert_eq!(
                app.preview
                    .view
                    .zoom((output.width, output.height), viewport),
                Some(1.0)
            );
            click_labeled_control(&mut ctx, &mut target, &mut app, "关闭");
            assert!(!app.preview.is_open());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn thumbnail_click_opens_preview_for_every_thumbnail_state() {
        for state in ["ready", "pending", "failed"] {
            let (dir, mut app, output) = card_ui_fixture(&format!("preview-thumbnail-{state}"));
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            // The same tile geometry applies to all states; derive it from real accessibility
            // bounds before replacing the decoration, never from platform-specific text offsets.
            let point = labeled_control_center(&ctx, "缩略图：source.png");
            app.items[0].thumb = match state {
                "ready" => Thumb::Ready(thumb::load(&app.items[0].path).unwrap()),
                "pending" => Thumb::Pending,
                _ => Thumb::Failed,
            };
            ctx.frame(&mut target, &mut app);
            click_frame(&mut ctx, &mut target, &mut app, point);
            assert!(
                app.preview.is_open(),
                "thumbnail {state} did not open preview"
            );
            assert!(
                matches!(&app.preview.current().unwrap().source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn preview_navigation_uses_stable_ids_and_never_wraps() {
        let (dir, mut app, output) = card_ui_fixture("preview-navigation");
        let extra = dir.join("pending.png");
        write_png(&extra, [20, 80, 150, 255]);
        app.add_paths(std::slice::from_ref(&extra));
        app.thumb_queue.clear();
        app.items.push(Item {
            id: 100,
            path: extra,
            name: "failed.png".to_owned(),
            original_bytes: 30,
            status: Status::Failed("test failure".to_owned()),
            exported: Exported::No,
            thumb: Thumb::Failed,
        });
        let first = app.items[0].id;
        assert!(app.open_preview(first));
        let tx = app.preview.hold_decode();
        let before = app.copy_intent;
        assert!(!app.navigate_preview(-1));
        assert_eq!(app.copy_intent, before);
        assert!(app.navigate_preview(1));
        assert!(matches!(
            app.preview.current().unwrap().source,
            preview::Source::Original(_)
        ));
        assert!(app.navigate_preview(1));
        assert_eq!(app.preview.current().unwrap().id, 100);
        assert!(!app.navigate_preview(1));
        tx.send(preview::decode(&output.bytes)).unwrap();
        app.sync_preview();
        assert!(matches!(
            app.preview.current().unwrap().state,
            preview::LoadState::Loading
        ));
        assert!(app.navigate_preview(-1) && app.navigate_preview(-1));
        assert_eq!(app.preview.current().unwrap().id, first);
        assert!(
            matches!(&app.preview.current().unwrap().source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_keyboard_wheel_and_drag_are_wired_in_real_cpui_frames() {
        let (dir, mut app, output) = preview_ui_fixture("preview-interaction");
        let extra = dir.join("second.png");
        write_png(&extra, [10, 50, 90, 255]);
        app.add_paths(std::slice::from_ref(&extra));
        app.thumb_queue.clear();
        let first = app.items[0].id;
        let second = app.items[1].id;
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(theme);
        ctx.frame(&mut target, &mut app);
        open_preview_frame(&mut ctx, &mut target, &mut app, first);
        let rect = labeled_control_rect(&ctx, "图片预览视口");
        let viewport = preview::Viewport {
            width: f64::from(rect.w),
            height: f64::from(rect.h),
            dpp: 1.0,
        };
        let before = app
            .preview
            .view
            .zoom((output.width, output.height), viewport)
            .unwrap();
        ctx.input.pointer = Some((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
        ctx.frame(&mut target, &mut app);
        ctx.input.scroll = -100.0;
        ctx.frame(&mut target, &mut app);
        assert!(
            app.preview
                .view
                .zoom((output.width, output.height), viewport)
                .unwrap()
                > before
        );
        click_labeled_control(&mut ctx, &mut target, &mut app, "100%");
        let before = app
            .preview
            .view
            .destination((output.width, output.height), viewport)
            .unwrap();
        ctx.input.pointer = Some((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.pointer = Some((rect.x + rect.w / 2.0 + 25.0, rect.y + rect.h / 2.0 + 15.0));
        ctx.frame(&mut target, &mut app);
        let after = app
            .preview
            .view
            .destination((output.width, output.height), viewport)
            .unwrap();
        assert!((after.0 - before.0 - 25.0).abs() < 0.01);
        assert!((after.1 - before.1 - 15.0).abs() < 0.01);
        ctx.input.pointer = Some((0.0, 0.0));
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut app);
        assert!(app.preview.drag.is_none());
        ctx.input.push_key(Key::Right);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.preview.current().unwrap().id, second);
        ctx.input.push_key(Key::Left);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.preview.current().unwrap().id, first);
        click_labeled_control(&mut ctx, &mut target, &mut app, "适应窗口");
        assert_eq!(
            app.preview
                .view
                .zoom((output.width, output.height), viewport),
            preview::View::default().zoom((output.width, output.height), viewport),
            "Fit restores the initial geometry after manual zoom and navigation"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_dismissal_blocks_same_frame_inputs_and_cannot_replay_drops() {
        for dismissal in ["escape", "scrim", "button"] {
            let (dir, mut app, _) = card_ui_fixture(&format!("preview-dismiss-{dismissal}"));
            let extra = dir.join("dropped.png");
            write_png(&extra, [11, 22, 33, 255]);
            let initial_prefs = std::fs::read(dir.join("settings.json")).unwrap();
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            let id = app.items[0].id;
            open_preview_frame(&mut ctx, &mut target, &mut app, id);
            ctx.input.dropped.push(extra.clone());
            ctx.input.push_shortcut(Shortcut::command('v'));
            app.hotkey_pending = true;
            let frame = ctx.frame(&mut target, &mut app);
            assert!(frame.clipboard_image.is_none());
            assert_eq!(app.items.len(), 1);
            assert!(!app.hotkey_pending && matches!(app.shot, ShotPhase::Idle));
            assert!(!app.open_frame_settings());
            ctx.input.dropped.push(extra);
            ctx.input.push_shortcut(Shortcut::command('v'));
            match dismissal {
                "escape" => {
                    ctx.input.push_key(Key::Escape);
                    ctx.frame(&mut target, &mut app);
                }
                "scrim" => click_frame(&mut ctx, &mut target, &mut app, (2.0, 2.0)),
                _ => click_labeled_control(&mut ctx, &mut target, &mut app, "关闭"),
            }
            assert!(!app.preview.is_open());
            ctx.frame(&mut target, &mut app);
            ctx.frame(&mut target, &mut app);
            assert_eq!(app.items.len(), 1);
            assert_eq!(
                std::fs::read(dir.join("settings.json")).unwrap(),
                initial_prefs
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn dialog_request_id(key: &'static str) -> cpui::Id {
        struct Probe(&'static str);
        impl App for Probe {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.show_file_dialog(self.0, FileDialog::open_files());
            }
        }
        // The offscreen host returns the real CPUI request ID; it never opens a system picker.
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
        ctx.frame(&mut target, &mut Probe(key))
            .file_dialog
            .expect("probe must request a file dialog")
            .0
    }

    #[test]
    fn preview_file_dialog_results_are_blocked_without_replaying_after_close() {
        for key in [ADD_DIALOG, EXPORT_DIR_DIALOG] {
            let request_id = dialog_request_id(key);
            for phase in ["normal", "open", "dismiss"] {
                let (dir, mut app, _) = card_ui_fixture(&format!("preview-picker-{key}-{phase}"));
                let extra = dir.join("selected.png");
                write_png(&extra, [11, 22, 33, 255]);
                let export_dir = dir.join("selected-folder");
                std::fs::create_dir(&export_dir).unwrap();
                let chosen = if key == ADD_DIALOG {
                    extra
                } else {
                    export_dir.clone()
                };
                let initial_prefs = std::fs::read(dir.join("settings.json")).unwrap();
                let mut theme = cpui::Theme::light();
                theme.motion = 0.0;
                let mut ctx = cpui::Context::new(theme);
                let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
                ctx.frame(&mut target, &mut app);
                if phase != "normal" {
                    let id = app.items[0].id;
                    open_preview_frame(&mut ctx, &mut target, &mut app, id);
                }
                ctx.input.file_dialog = Some((request_id, vec![chosen]));
                if phase == "dismiss" {
                    ctx.input.push_key(Key::Escape);
                }
                let frame = ctx.frame(&mut target, &mut app);
                assert!(frame.file_dialog.is_none() && frame.clipboard_image.is_none());
                if phase == "normal" {
                    // Positive controls prove these IDs reach the real production result handlers.
                    if key == ADD_DIALOG {
                        assert_eq!(app.items.len(), 2);
                    } else {
                        assert_eq!(app.dest_kind, DestKind::Beside);
                        assert_eq!(app.dest_folder.as_ref(), Some(&export_dir));
                    }
                } else {
                    if phase == "open" {
                        assert!(app.preview.is_open());
                        click_labeled_control(&mut ctx, &mut target, &mut app, "关闭");
                    }
                    assert!(!app.preview.is_open());
                    ctx.frame(&mut target, &mut app);
                    ctx.frame(&mut target, &mut app);
                    assert_eq!(app.items.len(), 1);
                    assert_eq!(app.dest_kind, DestKind::Beside);
                    assert!(app.dest_folder.is_none());
                    assert_eq!(
                        std::fs::read(dir.join("settings.json")).unwrap(),
                        initial_prefs
                    );
                }
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn preview_fadeout_blocks_raw_input_until_the_native_panel_is_gone() {
        let (dir, mut app, output) = card_ui_fixture("preview-fadeout");
        let extra = dir.join("dropped.png");
        write_png(&extra, [11, 22, 33, 255]);
        let initial_prefs = std::fs::read(dir.join("settings.json")).unwrap();
        let theme = cpui::Theme::light();
        assert!(theme.motion > 0.0);
        let mut ctx = cpui::Context::new(theme);
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut clock = std::time::Instant::now();
        let mut frame =
            |ctx: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut AnyPicApp| {
                clock += Duration::from_millis(17);
                ctx.input.time = Some(clock);
                ctx.frame(target, app)
            };
        frame(&mut ctx, &mut target, &mut app);
        let id = app.items[0].id;
        assert!(app.open_preview(id));
        app.preview
            .hold_decode()
            .send(preview::decode(&output.bytes))
            .unwrap();
        for _ in 0..40 {
            frame(&mut ctx, &mut target, &mut app);
        }
        assert!(app.preview.is_open() && app.modal_visible);
        ctx.input.push_key(Key::Escape);
        frame(&mut ctx, &mut target, &mut app);
        assert!(!app.preview.is_open());
        assert!(
            app.modal_visible,
            "must exercise a real nonzero closing transition"
        );
        assert!(!app.open_frame_settings());
        ctx.input.dropped.push(extra.clone());
        ctx.input.push_shortcut(Shortcut::command('v'));
        ctx.input.push_key(Key::Right);
        app.hotkey_pending = true;
        let closing = frame(&mut ctx, &mut target, &mut app);
        assert!(closing.clipboard_image.is_none());
        assert_eq!(app.items.len(), 1);
        assert!(!app.hotkey_pending && matches!(app.shot, ShotPhase::Idle));
        assert!(
            app.modal_visible,
            "input must arrive while the panel is still fading"
        );
        for _ in 0..90 {
            frame(&mut ctx, &mut target, &mut app);
            if !app.modal_visible {
                break;
            }
        }
        assert!(
            !app.modal_visible,
            "controlled time must finish the native transition"
        );
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(app.items.len(), 1, "closing input must not replay later");
        assert_eq!(
            std::fs::read(dir.join("settings.json")).unwrap(),
            initial_prefs
        );
        ctx.input.dropped.push(extra);
        frame(&mut ctx, &mut target, &mut app);
        assert_eq!(
            app.items.len(),
            2,
            "fresh input works after the modal disappears"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_source_invalidation_rejects_late_results_and_closes_deleted_items() {
        for invalidation in ["settings", "clear", "remove", "completed"] {
            let (dir, mut app, output) =
                card_ui_fixture(&format!("preview-invalidation-{invalidation}"));
            app.items[0].status = Status::Pending;
            let id = app.items[0].id;
            assert!(app.open_preview(id));
            let tx = app.preview.hold_decode();
            match invalidation {
                "settings" => {
                    app.format = OutputFormat::Jpg;
                    app.on_settings_changed();
                }
                "clear" => app.clear_queue(),
                "remove" => {
                    assert!(app.remove_item(id));
                    app.add_paths(&[dir.join("source.png")]);
                }
                _ => {
                    app.items[0].status = Status::Done(Arc::clone(&output));
                }
            }
            tx.send(preview::decode(&output.bytes)).unwrap();
            app.sync_preview();
            if invalidation == "completed" {
                assert!(matches!(
                    app.preview.current().unwrap().state,
                    preview::LoadState::Loading
                ));
                assert!(
                    matches!(&app.preview.current().unwrap().source, preview::Source::Output(saved) if Arc::ptr_eq(saved, &output))
                );
            } else {
                assert!(!app.preview.is_open());
            }
            assert!(dir.join("source.png").exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn preview_buttons_copy_and_export_the_full_result_not_the_zoomed_pixels() {
        let (dir, mut app, output) = preview_ui_fixture("preview-delivery-buttons");
        let id = app.items[0].id;
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(theme);
        ctx.frame(&mut target, &mut app);
        open_preview_frame(&mut ctx, &mut target, &mut app, id);
        click_labeled_control(&mut ctx, &mut target, &mut app, "100%");
        click_labeled_control(&mut ctx, &mut target, &mut app, "复制成品");
        assert!(
            app.copy_task.is_some(),
            "preview Copy did not start the shared worker"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.copy_task.is_some() {
            app.drain_copy();
            assert!(
                std::time::Instant::now() < deadline,
                "copy worker did not finish"
            );
            std::thread::yield_now();
        }
        assert!(app.pending_copy.is_some());
        let result = ctx.frame(&mut target, &mut app);
        let copied = result
            .clipboard_image
            .expect("copy did not reach an input-free offscreen frame");
        assert_eq!(copied.png(), output.bytes, "not the full encoded PNG");
        assert_eq!(copied.size(), (output.width, output.height));
        click_labeled_control(&mut ctx, &mut target, &mut app, "导出当前");
        assert!(
            matches!(&app.stage, Stage::Exporting { total: 1, indices, .. } if indices == &[0])
        );
        let extra = dir.join("next.png");
        // Export is an accepted action: closing the preview does not cancel writing the result.
        click_labeled_control(&mut ctx, &mut target, &mut app, "关闭");
        finish_workers(&mut app);
        let Exported::Yes(path) = &app.items[0].exported else {
            panic!("preview export failed")
        };
        assert_eq!(std::fs::read(path).unwrap(), output.bytes);
        assert!(app.items[0].path.exists() && !extra.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_navigation_in_a_tab_and_arrow_frame_does_not_commit_old_copy() {
        let (dir, mut app, output) = card_ui_fixture("preview-copy-multipass");
        let extra = dir.join("next.png");
        write_png(&extra, [30, 60, 90, 255]);
        app.add_paths(&[extra]);
        app.thumb_queue.clear();
        let first = app.items[0].id;
        let second = app.items[1].id;
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(theme);
        ctx.frame(&mut target, &mut app);
        open_preview_frame(&mut ctx, &mut target, &mut app, first);
        let tx = fake_copy(&mut app, first);
        tx.send(copy_done(output.bytes.clone())).unwrap();
        app.drain_copy();
        ctx.input.push_key(Key::Tab);
        ctx.input.push_key(Key::Right);
        let result = ctx.frame(&mut target, &mut app);
        assert!(result.clipboard_image.is_none());
        assert_eq!(app.preview.current().unwrap().id, second);
        assert!(app.pending_copy.is_none());
        assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn thumbnail_open_invalidates_running_and_deferred_copies_then_allows_a_new_copy() {
        for completed in [false, true] {
            let (dir, mut app, output) = card_ui_fixture(&format!("preview-open-copy-{completed}"));
            let id = app.items[0].id;
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            let tx = fake_copy(&mut app, id);
            let old_intent = app.copy_intent;
            if completed {
                tx.send(copy_done(output.bytes.clone())).unwrap();
                app.drain_copy();
                assert!(app.pending_copy.is_some());
            }
            // Use the actual thumbnail click. The completed result must not commit in an
            // earlier pass of the opening frame, and a running receiver must not be dropped.
            let point = labeled_control_center(&ctx, "缩略图：source.png");
            ctx.input.pointer = Some(point);
            ctx.input.down = true;
            ctx.input.pressed = true;
            assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
            ctx.input.down = false;
            ctx.input.released = true;
            assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
            assert!(app.preview.is_open());
            assert_ne!(app.copy_intent, old_intent);
            assert!(app.pending_copy.is_none());
            if !completed {
                assert!(app.copy_task.is_some());
                assert!(!app.start_copy(id, Waker::new(|| {})));
                tx.send(copy_done(output.bytes.clone())).unwrap();
                app.drain_copy();
            }
            assert!(app.copy_task.is_none() && app.pending_copy.is_none());
            assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
            // Once the old worker is drained, a fresh copy uses the existing production worker
            // and commits exactly once to an input-free offscreen frame, not the system clipboard.
            assert!(app.start_copy(id, Waker::new(|| {})));
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while app.copy_task.is_some() {
                app.drain_copy();
                assert!(
                    std::time::Instant::now() < deadline,
                    "copy worker did not finish"
                );
                std::thread::yield_now();
            }
            let copied = ctx
                .frame(&mut target, &mut app)
                .clipboard_image
                .expect("fresh copy did not commit after the old receiver drained");
            assert_eq!(copied.png(), output.bytes);
            assert_eq!(copied.size(), (output.width, output.height));
            assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn preview_copy_navigation_and_close_invalidate_but_keep_single_flight_worker() {
        for action in ["navigate", "close"] {
            let (dir, mut app, output) = card_ui_fixture(&format!("preview-copy-{action}"));
            let extra = dir.join("second.png");
            write_png(&extra, [5, 10, 15, 255]);
            app.add_paths(&[extra]);
            app.thumb_queue.clear();
            let id = app.items[0].id;
            assert!(app.open_preview(id));
            let tx = fake_copy(&mut app, id);
            match action {
                "navigate" => {
                    assert!(app.navigate_preview(1));
                }
                _ => app.close_preview(),
            }
            assert!(app.copy_task.is_some());
            assert!(!app.start_copy(id, Waker::new(|| {})));
            tx.send(copy_done(output.bytes.clone())).unwrap();
            app.drain_copy();
            assert!(app.copy_task.is_none());
            assert!(app.take_pending_copy().is_none());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn preview_and_single_item_delivery_use_output_even_without_source_file() {
        for format in [OutputFormat::Png, OutputFormat::Jpg] {
            let (dir, mut app, _) = preview_ui_fixture(&format!("preview-no-source-{format:?}"));
            app.format = format;
            app.last_settings = app.settings();
            let output =
                Arc::new(compress::compress_file(&app.items[0].path, &app.settings()).unwrap());
            app.items[0].status = Status::Done(Arc::clone(&output));
            let id = app.items[0].id;
            std::fs::remove_file(&app.items[0].path).unwrap();
            assert!(app.open_preview(id));
            let tx = app.preview.hold_decode();
            tx.send(preview::decode(&output.bytes)).unwrap();
            app.sync_preview();
            let preview::LoadState::Ready(image) = &app.preview.current().unwrap().state else {
                panic!("output preview failed")
            };
            let copied = clipboard::clipboard_image(&output).unwrap();
            let clipboard_pixels = image::load_from_memory(copied.png())
                .unwrap()
                .to_rgba8()
                .into_raw();
            assert_eq!(image.rgba, clipboard_pixels);
            assert_eq!(image.size(), copied.size());
            if output.codec == Codec::Png {
                assert_eq!(copied.png(), output.bytes);
            }
            assert!(app.start_export_scope(ExportScope::Item(id), Waker::new(|| {})));
            finish_workers(&mut app);
            let Exported::Yes(path) = &app.items[0].exported else {
                panic!("output export failed")
            };
            assert_eq!(std::fs::read(path).unwrap(), output.bytes);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn single_item_export_preserves_pending_action_and_other_results() {
        let (dir, mut app, output) = card_ui_fixture("single-export");
        for (name, status) in [("pending.png", false), ("done.png", true)] {
            let path = dir.join(name);
            write_png(&path, [10, 20, 30, 255]);
            app.add_paths(&[path]);
            if status {
                app.items.last_mut().unwrap().status = Status::Done(Arc::clone(&output));
            }
        }
        let id = app.items[2].id;
        assert!(!app.start_export_scope(ExportScope::Item(app.items[1].id), Waker::new(|| {})));
        assert!(!app.start_export_scope(ExportScope::Item(999), Waker::new(|| {})));
        assert!(app.start_export_scope(ExportScope::Item(id), Waker::new(|| {})));
        assert!(
            matches!(&app.stage, Stage::Exporting { total: 1, indices, .. } if indices == &[2])
        );
        assert!(!app.remove_item(app.items[0].id));
        finish_workers(&mut app);
        assert!(matches!(app.stage, Stage::Idle));
        assert!(matches!(app.items[0].exported, Exported::No));
        assert!(matches!(app.items[1].status, Status::Pending));
        let Exported::Yes(path) = &app.items[2].exported else {
            panic!("wrong export index")
        };
        assert_eq!(std::fs::read(path).unwrap(), output.bytes);
        assert!(
            matches!(&app.notice, Some(Notice::Info(message)) if message.starts_with("已导出 1 张"))
        );
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        assert!(labeled_control_rect(&ctx, "压缩全部").w > 0.0);
        app.start_export(Waker::new(|| {}));
        finish_workers(&mut app);
        assert!(matches!(app.stage, Stage::Exported));
        assert!(app.items.iter().all(|item| {
            matches!(item.status, Status::Done(_)) && matches!(item.exported, Exported::Yes(_))
        }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn single_item_export_disconnect_only_marks_submitted_index() {
        let (dir, mut app, output) = card_ui_fixture("single-export-disconnect");
        for name in ["second.png", "third.png"] {
            let path = dir.join(name);
            write_png(&path, [10, 20, 30, 255]);
            app.add_paths(&[path]);
            app.items.last_mut().unwrap().status = Status::Done(Arc::clone(&output));
        }
        app.items[0].exported = Exported::Yes(dir.join("previous.png"));
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 1,
            remaining: 1,
            destination: "test".to_owned(),
            indices: vec![2],
            selected: None,
        };
        drop(tx);
        app.drain_workers();
        assert!(matches!(app.items[0].exported, Exported::Yes(_)));
        assert!(matches!(app.items[1].exported, Exported::No));
        assert!(
            matches!(&app.items[2].exported, Exported::Failed(message) if message.contains("线程"))
        );
        assert!(
            matches!(&app.notice, Some(Notice::Warn(message)) if message.starts_with("已导出 0 张，1 张失败"))
        );
        assert!(app.items.iter().all(
            |item| matches!(&item.status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_completion_during_compression_is_safe_and_copy_stays_input_guarded() {
        let (dir, mut app, output) = card_ui_fixture("preview-busy-completion");
        let id = app.items[0].id;
        app.items[0].status = Status::Working;
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Compressing {
            rx,
            total: 1,
            remaining: 1,
            indices: vec![0],
            selected: None,
        };
        assert!(app.open_preview(id));
        let preview_tx = app.preview.hold_decode();
        tx.send(JobDone {
            index: 0,
            result: Ok((*output).clone()),
        })
        .unwrap();
        preview_tx.send(preview::decode(&output.bytes)).unwrap();
        app.drain_workers();
        app.sync_preview();
        assert!(matches!(
            app.preview.current().unwrap().source,
            preview::Source::Output(_)
        ));
        assert!(matches!(
            app.preview.current().unwrap().state,
            preview::LoadState::Loading
        ));
        assert!(!app.busy());
        let copy_tx = fake_copy(&mut app, id);
        copy_tx.send(copy_done(output.bytes.clone())).unwrap();
        app.drain_copy();
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut ctx = cpui::Context::new(theme);
        ctx.input.push_key(Key::Escape);
        let frame = ctx.frame(&mut target, &mut app);
        assert!(frame.clipboard_image.is_none());
        assert!(!app.preview.is_open());
        assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn card_dialog_apply_is_wired_in_minimum_and_regular_cpui_windows() {
        for (width, height, mut theme, name) in [
            (
                640.0,
                520.0,
                cpui::Theme::dark(),
                "card-dialog-minimum-dark",
            ),
            (
                860.0,
                680.0,
                cpui::Theme::light(),
                "card-dialog-regular-light",
            ),
        ] {
            // Test widget geometry and events without waiting for decoration animations.
            // This is CPUI offscreen rendering, not native-window or system-theme acceptance.
            theme.motion = 0.0;
            let (dir, mut app, _) = card_ui_fixture(name);
            let mut target = cpui::Offscreen::new(width, height, 1.0).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            click_labeled_control(&mut ctx, &mut target, &mut app, "美化…");
            assert!(app.frame_draft.is_some() && !app.frame_enabled);
            click_labeled_control(&mut ctx, &mut target, &mut app, "启用卡片美化");
            assert!(app.frame_draft.unwrap().enabled && !app.frame_enabled);
            click_labeled_control(&mut ctx, &mut target, &mut app, "纯色背景");
            click_labeled_control(&mut ctx, &mut target, &mut app, "浅蓝");
            assert_eq!(
                app.frame_draft.unwrap().options.background,
                frame::Background::Blue
            );
            assert_eq!(app.frame_options.background, frame::Background::Lavender);
            ctx.frame(&mut target, &mut app);
            save_card_qa_frame(name, &target);
            click_labeled_control(&mut ctx, &mut target, &mut app, "应用");
            assert!(app.frame_enabled && app.frame_draft.is_none());
            assert_eq!(app.frame_options.background, frame::Background::Blue);
            assert!(matches!(app.items[0].status, Status::Pending));
            let restored = AnyPicApp::with_prefs(dir.join("settings.json"));
            assert_eq!(restored.settings(), app.settings());
            app.start_compress(Waker::new(|| {}));
            finish_workers(&mut app);
            assert!(matches!(&app.items[0].status, Status::Done(output) if output.frame_applied));
            ctx.frame(&mut target, &mut app);
            save_card_qa_frame(&format!("{name}-applied"), &target);
            assert!(labeled_control_center(&ctx, "美化：开").0 < width);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn card_dialog_cancel_escape_and_scrim_discard_drafts_in_cpui_frames() {
        for dismissal in ["cancel", "escape", "scrim"] {
            let (dir, mut app, output) = card_ui_fixture(&format!("card-dialog-{dismissal}"));
            let prefs_path = dir.join("settings.json");
            let before = std::fs::read(&prefs_path).unwrap();
            let settings = app.settings();
            let intent = app.copy_intent;
            let mut theme = cpui::Theme::light();
            theme.motion = 0.0;
            let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
            let mut ctx = cpui::Context::new(theme);
            ctx.frame(&mut target, &mut app);
            click_labeled_control(&mut ctx, &mut target, &mut app, "美化…");
            click_labeled_control(&mut ctx, &mut target, &mut app, "启用卡片美化");
            assert!(app.frame_draft.unwrap().enabled);
            match dismissal {
                "cancel" => click_labeled_control(&mut ctx, &mut target, &mut app, "取消"),
                "escape" => {
                    ctx.input.push_key(Key::Escape);
                    ctx.frame(&mut target, &mut app);
                }
                "scrim" => click_frame(&mut ctx, &mut target, &mut app, (2.0, 2.0)),
                _ => unreachable!(),
            }
            ctx.frame(&mut target, &mut app);
            assert!(app.frame_draft.is_none(), "{dismissal}");
            assert_eq!(app.settings(), settings, "{dismissal}");
            assert_eq!(app.copy_intent, intent, "{dismissal}");
            assert!(
                matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output))
            );
            assert_eq!(std::fs::read(&prefs_path).unwrap(), before, "{dismissal}");
            click_labeled_control(&mut ctx, &mut target, &mut app, "美化…");
            assert!(
                !app.frame_draft.unwrap().enabled,
                "reopening must not revive the draft"
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn card_dialog_blocks_app_inputs_and_hotkey_in_cpui_frames() {
        let (dir, mut app, _) = card_ui_fixture("card-dialog-inputs");
        let dropped = dir.join("dropped.png");
        write_png(&dropped, [20, 40, 60, 255]);
        let mut theme = cpui::Theme::light();
        theme.motion = 0.0;
        let mut target = cpui::Offscreen::new(640.0, 520.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(theme);
        ctx.frame(&mut target, &mut app);
        click_labeled_control(&mut ctx, &mut target, &mut app, "美化…");
        ctx.input.dropped.push(dropped);
        ctx.input.push_shortcut(Shortcut::command('v'));
        app.hotkey_pending = true;
        let frame = ctx.frame(&mut target, &mut app);
        assert_eq!(app.items.len(), 1);
        assert!(matches!(app.shot, ShotPhase::Idle));
        assert!(!app.hotkey_pending && app.frame_draft.is_some());
        assert!(
            matches!(&app.notice, Some(Notice::Warn(text)) if text.contains("先应用或取消美化设置"))
        );
        assert!(frame.clipboard_image.is_none());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert!(app.frame_draft.is_none());
        assert_eq!(
            app.items.len(),
            1,
            "blocked drops must not replay after dismissal"
        );
        assert!(matches!(app.shot, ShotPhase::Idle));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn retry_completion_does_not_move_keyboard_activation_to_clear() {
        let dir = temp_dir("retry-focus-frame");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[path]);
        app.thumb_queue.clear();
        app.items[0].status = Status::Failed("retry me".to_owned());
        app.stage = Stage::Done;
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        click_labeled_control(&mut ctx, &mut target, &mut app, "重试失败（1）");
        assert!(app.busy(), "the retry button was not activated");
        finish_workers(&mut app);
        assert!(matches!(app.items[0].status, Status::Done(_)));
        ctx.frame(&mut target, &mut app);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.items.len(), 1, "retry focus activated Clear");
        assert!(matches!(app.items[0].status, Status::Done(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tab_then_enter_in_one_frame_removes_a_copy_source_without_clipboard_output() {
        let dir = temp_dir("copy-multipass-frame");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        app.thumb_queue.clear();
        app.items[0].status = Status::Done(Arc::new(
            compress::compress_file(&path, &app.settings()).unwrap(),
        ));
        app.stage = Stage::Done;
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        click_labeled_control(&mut ctx, &mut target, &mut app, "复制");
        assert!(app.copy_task.is_some(), "the copy button was not activated");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.copy_task.is_some() {
            app.drain_copy();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(app.pending_copy.is_some());
        ctx.input.push_key(Key::Tab);
        ctx.input.push_key(Key::Enter);
        let output = ctx.frame(&mut target, &mut app);
        assert!(app.items.is_empty(), "Tab/Enter did not activate Remove");
        assert!(
            output.clipboard_image.is_none(),
            "a stale image escaped an earlier pass"
        );
        assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_waits_for_a_new_input_free_frame() {
        let dir = temp_dir("copy-quiet-frame");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[path]);
        app.thumb_queue.clear();
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        let tx = fake_copy(&mut app, 1);
        let png = tiny_png([30, 40, 50, 255]);
        tx.send(copy_done(png.clone())).unwrap();
        app.drain_copy();
        ctx.input.push_key(Key::Tab);
        assert!(ctx.frame(&mut target, &mut app).clipboard_image.is_none());
        assert!(
            app.pending_copy.is_some(),
            "input should defer, not lose, the image"
        );
        let output = ctx.frame(&mut target, &mut app);
        assert_eq!(output.clipboard_image.unwrap().png(), png.as_slice());
        assert!(app.pending_copy.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_a_focused_row_does_not_activate_its_next_neighbor() {
        let dir = temp_dir("remove-focus-frame");
        let first = dir.join("first.png");
        let second = dir.join("second.png");
        write_png(&first, [20, 30, 40, 255]);
        write_png(&second, [50, 60, 70, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[first, second]);
        app.thumb_queue.clear();
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        ctx.frame(&mut target, &mut app);
        click_labeled_control(&mut ctx, &mut target, &mut app, "移出");
        assert_eq!(app.items.len(), 1);
        assert_eq!(app.items[0].id, 2);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        assert_eq!(
            app.items.len(),
            1,
            "the removed row's focus activated its neighbor"
        );
        assert_eq!(app.items[0].id, 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn finish_folder_check(app: &mut AnyPicApp) {
        app.request_folder_check(Waker::new(|| {}));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.folder_check.is_some() {
            app.drain_folder_check();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn folder_checks_are_single_flight_and_redraws_only_read_the_cache() {
        let dir = temp_dir("folder-check-frame");
        let source = dir.join("image.png");
        write_png(&source, [20, 30, 40, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&source));
        app.thumb_queue.clear();
        app.items[0].status = Status::Done(Arc::new(
            compress::compress_file(&source, &app.settings()).unwrap(),
        ));
        app.stage = Stage::Done;
        app.dest_kind = DestKind::Folder;
        let folder = dir.join("slow-mount");
        app.dest_folder = Some(folder.clone());
        let (tx, rx) = mpsc::channel();
        app.folder_check = Some(FolderCheck {
            folder: folder.clone(),
            rx,
            stale: false,
        });
        let mut target = cpui::Offscreen::new(860.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        for _ in 0..5 {
            ctx.frame(&mut target, &mut app);
            app.drain_folder_check();
            assert_eq!(app.folder_check.as_ref().unwrap().folder, folder);
            assert!(app.checked_folder.is_none());
            assert!(
                app.can_export(),
                "an unchecked destination can try the export worker"
            );
        }
        tx.send(false).unwrap();
        app.drain_folder_check();
        assert!(!app.can_export());
        ctx.frame(&mut target, &mut app);
        assert!(
            app.folder_check.is_none(),
            "redraw must not resubmit a checked path"
        );
        assert!(matches!(&app.notice, Some(Notice::Warn(text)) if text.contains("导出目录不可用")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stale_folder_check_does_not_disable_a_new_destination() {
        let dir = temp_dir("folder-check-stale");
        let old = dir.join("old");
        let mut app = AnyPicApp::new();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(dir.clone());
        let (tx, rx) = mpsc::channel();
        app.folder_check = Some(FolderCheck {
            folder: old,
            rx,
            stale: false,
        });
        tx.send(false).unwrap();
        app.drain_folder_check();
        assert!(app.checked_folder.is_none());
        assert!(app.notice.is_none());
        finish_folder_check(&mut app);
        assert_eq!(app.checked_folder, Some((dir.clone(), true)));
        assert!(app.notice.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reselecting_the_same_folder_invalidates_a_late_metadata_result() {
        let dir = temp_dir("folder-check-reselect");
        let mut app = AnyPicApp::new();
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(dir.clone());
        app.checked_folder = Some((dir.clone(), false));
        let (tx, rx) = mpsc::channel();
        app.folder_check = Some(FolderCheck {
            folder: dir.clone(),
            rx,
            stale: false,
        });
        app.set_export_folder(dir.clone());
        assert!(app.checked_folder.is_none());
        tx.send(false).unwrap();
        app.drain_folder_check();
        assert!(
            app.checked_folder.is_none(),
            "a pre-selection result was accepted"
        );
        assert!(app.notice.is_none());
        finish_folder_check(&mut app);
        assert_eq!(app.checked_folder, Some((dir.clone(), true)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restored_parameters_and_folder_are_not_rewritten_by_the_initial_frame_logic() {
        let dir = temp_dir("prefs-parameters");
        let path = dir.join("settings.json");
        let prefs = Prefs {
            format: OutputFormat::Png,
            resize_edge: 1280,
            target_bytes: 731 * 1024,
            dest_kind: DestKind::Folder,
            dest_folder: Some(dir.clone()),
            ..Prefs::default()
        };
        prefs::save(&path, &prefs).unwrap();
        let before = std::fs::read(&path).unwrap();
        let mut app = AnyPicApp::with_prefs(path.clone());
        assert_eq!(app.prefs(), prefs);
        assert_eq!(app.target_choice, TargetChoice::Custom);
        assert_eq!(app.custom_target_input, "731");
        assert_eq!(app.settings(), app.last_settings);
        app.sync_prefs();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        app.format = OutputFormat::Jpg;
        app.sync_prefs();
        assert_eq!(
            AnyPicApp::with_prefs(path.clone()).format,
            OutputFormat::Jpg
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_other_parameters_preserves_the_intent_after_a_startup_hot_key_refusal() {
        let dir = temp_dir("prefs-hotkey-intent");
        let path = dir.join("settings.json");
        prefs::save(&path, &Prefs::default()).unwrap();
        let mut app = AnyPicApp::with_prefs(path.clone());
        app.apply_shot_shortcut(|_| Err(Notice::Warn("temporary refusal".to_owned())));
        assert!(!app.shot_shortcut_enabled);
        assert!(app.shot_shortcut_requested);
        app.format = OutputFormat::Png;
        app.sync_prefs();
        let saved = prefs::load(&path);
        assert!(saved.shot_shortcut);
        assert_eq!(saved.format, OutputFormat::Png);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn changing_export_location_preserves_encoded_bytes_and_warns_about_missing_folders() {
        let dir = temp_dir("prefs-destination");
        let path = dir.join("image.png");
        write_png(&path, [20, 30, 40, 255]);
        let mut app = AnyPicApp::with_prefs(dir.join("settings.json"));
        app.add_paths(std::slice::from_ref(&path));
        let output = Arc::new(compress::compress_file(&path, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.stage = Stage::Done;
        app.dest_kind = DestKind::Folder;
        app.dest_folder = Some(dir.clone());
        app.sync_prefs();
        assert_eq!(app.settings(), app.last_settings);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(app.can_export());
        app.start_export(Waker::new(|| {}));
        finish_workers(&mut app);
        assert!(matches!(app.items[0].exported, Exported::Yes(_)));
        app.dest_folder = Some(dir.join("missing"));
        app.sync_prefs();
        let mut next = AnyPicApp::with_prefs(dir.join("settings.json"));
        assert!(
            next.notice.is_none(),
            "startup must not query folder metadata"
        );
        finish_folder_check(&mut next);
        finish_folder_check(&mut app);
        assert_eq!(next.dest_kind, DestKind::Folder);
        assert_eq!(next.dest_folder, Some(dir.join("missing")));
        assert!(
            matches!(&next.notice, Some(Notice::Warn(text)) if text.contains("导出目录不可用"))
        );
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(!app.can_export());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn late_thumbnails_for_removed_rows_do_not_replace_a_readded_file() {
        let dir = temp_dir("thumb-remove-readd");
        let path = dir.join("image.png");
        write_png(&path, [30, 50, 70, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        app.pump_thumbnails(Waker::new(|| {}));
        let old_id = app.items[0].id;
        assert!(app.remove_item(old_id));
        app.add_paths(&[path]);
        let new_id = app.items[0].id;
        assert_ne!(new_id, old_id);
        app.pump_thumbnails(Waker::new(|| {}));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while matches!(app.items[0].thumb, Thumb::Pending) {
            app.drain_thumbs();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(matches!(app.items[0].thumb, Thumb::Ready(_)));
        assert_eq!(app.items[0].id, new_id);
        assert_eq!(app.items.len(), 1);
        assert_eq!(app.thumb_epoch.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_an_unrelated_row_preserves_the_pending_copy_source() {
        let dir = temp_dir("copy-remove-other");
        let first = dir.join("first.png");
        let other = dir.join("other.png");
        write_png(&first, [30, 50, 70, 255]);
        write_png(&other, [90, 100, 110, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[first, other]);
        let tx = fake_copy(&mut app, 1);
        let png = tiny_png([20, 30, 40, 255]);
        tx.send(copy_done(png.clone())).unwrap();
        app.drain_copy();
        assert!(app.remove_item(2));
        let pending = app.take_pending_copy().unwrap();
        assert_eq!(pending.item_id, Some(1));
        assert_eq!(pending.image.png(), png.as_slice());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_export_failure_keeps_the_compressed_result_and_can_be_exported_again() {
        let dir = temp_dir("export-failure");
        let path = dir.join("image.png");
        write_png(&path, [30, 50, 70, 255]);
        let original = std::fs::read(&path).unwrap();
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        let output = Arc::new(compress::compress_file(&path, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        let (tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 1,
            remaining: 1,
            destination: "test".to_owned(),
            indices: vec![0],
            selected: None,
        };
        tx.send(ExportDone {
            index: 0,
            result: Err("injected write failure".to_owned()),
        })
        .unwrap();
        app.drain_workers();
        assert!(matches!(app.stage, Stage::Exported));
        assert!(
            matches!(&app.items[0].exported, Exported::Failed(text) if text == "injected write failure")
        );
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert_eq!(
            app.failed_count(),
            0,
            "export failure is not a compression retry"
        );
        app.start_export(Waker::new(|| {}));
        finish_workers(&mut app);
        let Exported::Yes(exported) = &app.items[0].exported else {
            panic!("retry failed");
        };
        assert_eq!(std::fs::read(exported).unwrap(), output.bytes);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn format_bytes_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(165_333), "161.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.00 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024 + 512 * 1024), "5.50 MB");
    }

    #[test]
    fn saved_percent_rounds_and_never_goes_negative() {
        assert_eq!(saved_percent(1000, 250), 75);
        assert_eq!(saved_percent(1000, 999), 0); // 0.1% rounds to 0
        assert_eq!(saved_percent(1000, 500), 50);
        assert_eq!(saved_percent(0, 10), 0);
        assert_eq!(saved_percent(300, 500), 0);
    }

    #[test]
    fn truncate_middle_keeps_both_ends_and_char_count() {
        assert_eq!(truncate_middle("short.jpg", 20), "short.jpg");
        let long = "a-very-long-file-name-that-does-not-fit-in-a-row.jpg";
        let cut = truncate_middle(long, 20);
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.starts_with("a-very-lon"), "{cut}");
        assert!(cut.ends_with(".jpg"), "{cut}");
        assert!(cut.contains('…'));

        let chinese = "很长的中文文件名很长的中文文件名.png";
        let cut = truncate_middle(chinese, 10);
        assert_eq!(cut.chars().count(), 10);
        assert!(cut.contains('…'));
        assert!(cut.ends_with(".png"));

        assert_eq!(truncate_middle("abc", 0), "…");
        assert_eq!(truncate_middle("abc", 1), "…");
    }

    #[test]
    fn applying_card_style_invalidates_results_and_stale_copy_once() {
        let dir = temp_dir("frame-apply");
        let path = dir.join("source.png");
        write_png(&path, [30, 60, 90, 255]);
        let mut app = AnyPicApp::new();
        app.add_paths(&[path]);
        let output =
            Arc::new(compress::compress_file(&app.items[0].path, &app.settings()).unwrap());
        app.items[0].status = Status::Done(output);
        app.items[0].exported = Exported::Yes(dir.join("previous.png"));
        app.stage = Stage::Done;
        let id = app.items[0].id;
        let tx = fake_copy(&mut app, id);
        let intent = app.copy_intent;
        assert!(app.open_frame_settings());
        app.frame_draft.as_mut().unwrap().enabled = true;
        assert!(app.apply_frame_draft());
        assert!(app.frame_enabled && app.settings().frame.is_some());
        assert!(matches!(app.items[0].status, Status::Pending));
        assert!(matches!(app.items[0].exported, Exported::No));
        assert!(matches!(app.stage, Stage::Idle));
        assert_eq!(app.copy_intent, intent + 1);
        assert_eq!(app.settings(), app.last_settings);
        assert!(
            app.copy_task.is_some(),
            "single-flight receiver must be retained"
        );
        tx.send(copy_done(tiny_png([20, 40, 60, 255]))).unwrap();
        app.drain_copy();
        assert!(app.copy_task.is_none() && app.pending_copy.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancelled_card_draft_changes_neither_results_nor_saved_preferences() {
        let dir = temp_dir("frame-cancel");
        let path = dir.join("source.png");
        let prefs_path = dir.join("settings.json");
        write_png(&path, [30, 60, 90, 255]);
        prefs::save(&prefs_path, &Prefs::default()).unwrap();
        let before = std::fs::read(&prefs_path).unwrap();
        let mut app = AnyPicApp::with_prefs(prefs_path.clone());
        app.add_paths(&[path]);
        let output =
            Arc::new(compress::compress_file(&app.items[0].path, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.stage = Stage::Done;
        let settings = app.settings();
        let intent = app.copy_intent;
        assert!(app.open_frame_settings());
        let draft = app.frame_draft.as_mut().unwrap();
        draft.enabled = true;
        draft.options.background = frame::Background::Ink;
        draft.options.shadow = true;
        app.cancel_frame_draft();
        app.sync_prefs();
        assert!(app.frame_draft.is_none());
        assert_eq!(app.settings(), settings);
        assert_eq!(app.copy_intent, intent);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert_eq!(std::fs::read(&prefs_path).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hidden_card_presets_are_remembered_without_invalidating_disabled_results() {
        let dir = temp_dir("frame-hidden");
        let path = dir.join("source.png");
        let prefs_path = dir.join("settings.json");
        write_png(&path, [30, 60, 90, 255]);
        let mut app = AnyPicApp::with_prefs(prefs_path.clone());
        app.add_paths(&[path]);
        let output =
            Arc::new(compress::compress_file(&app.items[0].path, &app.settings()).unwrap());
        app.items[0].status = Status::Done(Arc::clone(&output));
        app.items[0].exported = Exported::Yes(dir.join("previous.png"));
        app.stage = Stage::Exported;
        let intent = app.copy_intent;
        assert!(app.open_frame_settings());
        let draft = app.frame_draft.as_mut().unwrap();
        draft.options.background = frame::Background::Ink;
        draft.options.shadow = true;
        assert!(app.apply_frame_draft());
        assert_eq!(app.settings().frame, None);
        assert_eq!(app.copy_intent, intent);
        assert!(matches!(&app.items[0].status, Status::Done(saved) if Arc::ptr_eq(saved, &output)));
        assert!(matches!(app.items[0].exported, Exported::Yes(_)));
        let before = std::fs::read(&prefs_path).unwrap();
        let mut next = AnyPicApp::with_prefs(prefs_path.clone());
        assert!(!next.frame_enabled);
        assert_eq!(next.frame_options.background, frame::Background::Ink);
        assert!(next.frame_options.shadow);
        assert_eq!(next.settings(), next.last_settings);
        next.sync_prefs();
        assert_eq!(std::fs::read(&prefs_path).unwrap(), before);
        assert!(next.open_frame_settings());
        next.frame_draft.as_mut().unwrap().enabled = true;
        assert!(next.apply_frame_draft());
        assert_eq!(next.settings().frame, Some(next.frame_options));
        assert!(AnyPicApp::with_prefs(prefs_path).frame_enabled);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn card_dialog_open_and_apply_recheck_busy_and_capture_guards() {
        let mut app = AnyPicApp::new();
        let (_tx, rx) = mpsc::channel();
        app.stage = Stage::Compressing {
            rx,
            total: 1,
            remaining: 1,
            indices: vec![0],
            selected: None,
        };
        assert!(!app.open_frame_settings());
        app.stage = Stage::Idle;
        app.shot = ShotPhase::Capturing {
            target: TargetMonitor {
                bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            },
        };
        assert!(!app.open_frame_settings());
        app.shot = ShotPhase::Idle;
        assert!(app.open_frame_settings());
        assert!(!app.open_frame_settings());
        app.frame_draft.as_mut().unwrap().enabled = true;
        let (_tx, rx) = mpsc::channel();
        app.stage = Stage::Exporting {
            rx,
            total: 1,
            remaining: 1,
            destination: "test".to_owned(),
            indices: vec![0],
            selected: None,
        };
        assert!(!app.apply_frame_draft());
        assert!(app.frame_draft.is_some() && !app.frame_enabled);
        assert_eq!(app.settings().frame, None);
    }

    #[test]
    fn card_save_failure_warns_but_effective_settings_remain_active() {
        let dir = temp_dir("frame-save-failure");
        let prefs_path = dir.join("settings.json");
        std::fs::create_dir(&prefs_path).unwrap();
        let mut app = AnyPicApp::with_prefs(prefs_path);
        assert!(app.open_frame_settings());
        app.frame_draft.as_mut().unwrap().enabled = true;
        assert!(app.apply_frame_draft());
        assert!(app.frame_enabled && app.settings().frame.is_some());
        assert_eq!(app.prefs(), app.last_prefs);
        assert!(matches!(&app.notice, Some(Notice::Warn(text)) if text.contains("设置保存失败")));
        app.sync_prefs();
        assert!(matches!(&app.notice, Some(Notice::Warn(text)) if text.contains("设置保存失败")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn card_style_does_not_change_raw_screenshot_automatic_copy() {
        let mut app = AnyPicApp::new();
        app.frame_enabled = true;
        app.frame_options.shadow = true;
        let raw = tiny_png([20, 40, 60, 255]);
        assert!(matches!(app.copy_screenshot(raw.clone()), Some(Ok(()))));
        let pending = app.take_pending_copy().unwrap();
        assert_eq!(pending.item_id, None);
        assert_eq!(pending.image.png(), raw.as_slice());
        assert_eq!(pending.image.size(), (6, 4));
    }

    #[test]
    fn card_style_preview_is_bounded_cached_and_uses_no_queue_source() {
        let mut app = AnyPicApp::new();
        let mut draft = FrameDraft {
            enabled: false,
            options: frame::Options::default(),
        };
        app.refresh_frame_preview(draft);
        let original_ptr = app
            .frame_preview
            .as_ref()
            .unwrap()
            .image
            .as_ref()
            .unwrap()
            .rgba()
            .as_ptr();
        draft.options.background = frame::Background::Ink;
        app.refresh_frame_preview(draft);
        assert_eq!(
            app.frame_preview
                .as_ref()
                .unwrap()
                .image
                .as_ref()
                .unwrap()
                .rgba()
                .as_ptr(),
            original_ptr
        );
        draft.enabled = true;
        draft.options.padding = frame::Padding::Wide;
        draft.options.shadow = true;
        app.refresh_frame_preview(draft);
        let preview = app.frame_preview.as_ref().unwrap();
        assert_eq!(preview.style, Some(draft.options));
        let image = preview.image.as_ref().unwrap();
        assert!(image.size().0 > 400 && image.rgba().len() < 4 * 1024 * 1024);
        let ptr = image.rgba().as_ptr();
        app.refresh_frame_preview(draft);
        assert_eq!(
            app.frame_preview
                .as_ref()
                .unwrap()
                .image
                .as_ref()
                .unwrap()
                .rgba()
                .as_ptr(),
            ptr
        );
        assert!(app.items.is_empty());
        for background in [
            frame::Background::Mist,
            frame::Background::Ink,
            frame::Background::Lavender,
            frame::Background::Blue,
        ] {
            let options = frame::Options {
                background,
                shadow: true,
                ..frame::Options::default()
            };
            let sample = style_preview(Some(options)).unwrap();
            let (width, height) = sample.size();
            save_card_qa_png(
                &format!("style-{}", background.as_str()),
                width,
                height,
                sample.rgba(),
            );
        }
    }

    #[test]
    fn framed_row_copy_and_export_share_one_result_and_never_overwrite_source() {
        let dir = temp_dir("frame-copy-export");
        let path = dir.join("source.png");
        write_png(&path, [30, 60, 90, 255]);
        let original = std::fs::read(&path).unwrap();
        let mut app = AnyPicApp::new();
        app.add_paths(std::slice::from_ref(&path));
        assert!(app.open_frame_settings());
        app.frame_draft.as_mut().unwrap().enabled = true;
        assert!(app.apply_frame_draft());
        app.start_compress(Waker::new(|| {}));
        finish_workers(&mut app);
        let Status::Done(output) = &app.items[0].status else {
            panic!("processing failed");
        };
        let output = Arc::clone(output);
        assert!(output.frame_applied && !output.kept_original);
        let id = app.items[0].id;
        app.start_copy(id, Waker::new(|| {}));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.copy_task.is_some() {
            app.drain_copy();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let pending = app.take_pending_copy().expect("PNG copy result");
        assert_eq!(pending.image.png(), output.bytes.as_slice());
        assert_eq!(pending.image.size(), (output.width, output.height));
        app.start_export(Waker::new(|| {}));
        finish_workers(&mut app);
        let Exported::Yes(exported) = &app.items[0].exported else {
            panic!("export failed");
        };
        assert_ne!(exported, &path);
        assert_eq!(std::fs::read(exported).unwrap(), output.bytes);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn size_feedback_labels_growth_small_changes_and_zero_base_honestly() {
        assert_eq!(size_change(1000, 500), "省 50%");
        assert_eq!(size_change(1000, 1500), "增大 50%");
        assert_eq!(size_change(1000, 1000), "无变化");
        assert_eq!(size_change(1000, 999), "省 <1%");
        assert_eq!(size_change(1000, 1001), "增大 <1%");
        assert_eq!(size_change(0, 10), "新增 10 B");
        assert_eq!(size_change(0, 0), "无变化");
        assert!(size_change(1, u64::MAX).starts_with("增大 "));
    }

    #[test]
    fn framed_rows_and_mixed_summary_label_growth_and_missed_targets() {
        let dir = temp_dir("frame-size-summary");
        let paths: Vec<_> = ["grown.png", "reduced.png", "failed.png"]
            .into_iter()
            .map(|name| {
                let path = dir.join(name);
                write_png(&path, [30, 60, 90, 255]);
                path
            })
            .collect();
        let mut app = AnyPicApp::new();
        app.add_paths(&paths);
        let mut grown = compress::compress_file(
            &paths[0],
            &Settings {
                frame: Some(frame::Options::default()),
                ..app.settings()
            },
        )
        .unwrap();
        let mut reduced = compress::compress_file(&paths[1], &app.settings()).unwrap();
        // Metadata-only fixtures: the text renderer does not decode these byte buffers.
        grown.bytes.resize(2000, 0);
        grown.target_missed = true;
        reduced.bytes.resize(500, 0);
        reduced.kept_original = false;
        app.items[0].original_bytes = 1000;
        app.items[1].original_bytes = 1000;
        app.items[2].original_bytes = 10_000;
        app.items[0].status = Status::Done(Arc::new(grown));
        app.items[1].status = Status::Done(Arc::new(reduced));
        app.items[2].status = Status::Failed("unreadable test input".to_owned());
        app.stage = Stage::Done;
        let detail = item_detail(&app.items[0]);
        assert!(
            detail.contains("增大 100%") && detail.contains("已美化"),
            "{detail}"
        );
        assert!(
            detail.contains("88×72") && detail.contains("未达目标"),
            "{detail}"
        );
        assert!(!detail.contains("未压小"), "{detail}");
        let reduced = item_detail(&app.items[1]);
        assert!(
            reduced.contains("省 50%") && !reduced.contains("已美化"),
            "{reduced}"
        );
        let summary = app.footer_summary();
        assert!(
            summary.contains("完成 2/3 张") && summary.contains("增大 25%"),
            "{summary}"
        );
        assert!(
            summary.contains("已美化 1 张") && summary.contains("1 张未达目标"),
            "{summary}"
        );
        assert!(
            summary.contains("1 张失败") && !summary.contains("省 0%"),
            "{summary}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn default_settings_and_diffing() {
        let app = AnyPicApp::new();
        assert_eq!(app.settings().format, OutputFormat::Auto);
        assert_eq!(app.settings().resize_long_edge, None);
        assert_eq!(app.settings().target_bytes, None);
        assert!(app.settings() == app.last_settings);
        assert_eq!(app.footer_summary(), "队列为空 · 单批最多 500 张");
        assert!(!app.can_export());
    }

    #[test]
    fn format_hints_do_not_mention_a_quality_slider() {
        for format in [
            OutputFormat::Auto,
            OutputFormat::Jpg,
            OutputFormat::Png,
            OutputFormat::Webp,
        ] {
            let hint = format_hint(format);
            assert!(!hint.contains("滑杆"), "{hint}");
        }
        assert!(format_hint(OutputFormat::Auto).contains("SSIM"));
    }

    #[test]
    fn settings_map_controls_to_semantics() {
        let mut app = AnyPicApp::new();
        app.resize_edge = 1920;
        app.target_kib = 500;
        let s = app.settings();
        assert_eq!(s.resize_long_edge, Some(1920));
        assert_eq!(s.target_bytes, Some(500 * 1024));
        assert!(s != app.last_settings);
    }

    #[test]
    fn quality_tooltip_is_hover_only_and_names_the_target_override() {
        let base = Output {
            bytes: vec![1],
            codec: Codec::Jpeg,
            width: 10,
            height: 10,
            quality: Some(82),
            auto_quality: Some(82),
            ssim: Some(0.9816),
            kept_original: false,
            target_missed: false,
            alpha_to_png: false,
            resized: false,
            frame_applied: false,
        };
        assert_eq!(
            quality_tooltip(&base).as_deref(),
            Some("自动质量 Q82 · SSIM 0.982")
        );

        let lowered = Output {
            quality: Some(42),
            auto_quality: Some(44),
            ssim: Some(0.9788),
            ..base.clone()
        };
        let tip = quality_tooltip(&lowered).unwrap();
        assert!(
            tip.contains("Q42") && tip.contains("Q44") && tip.contains("目标体积"),
            "{tip}"
        );

        let png = Output {
            quality: None,
            auto_quality: None,
            ssim: None,
            codec: Codec::Png,
            ..base
        };
        assert_eq!(quality_tooltip(&png), None);
    }
}
