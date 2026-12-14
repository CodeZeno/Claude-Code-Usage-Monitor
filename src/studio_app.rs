//! DPI-aware settings dashboard and visual theme studio, hosted in a separate process.
#![allow(unsafe_code, reason = "calls Win32 APIs through the windows crate")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use lucide_icons::Icon as LucideIcon;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_MENU, COLOR_MENUTEXT,
    COLOR_WINDOWFRAME,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    CloseThemeData, GetThemeColor, OpenThemeData, MENU_POPUPBACKGROUND, MENU_POPUPBORDERS,
    MENU_POPUPITEM, MPI_DISABLED, MPI_HOT, MPI_NORMAL, TMT_BORDERCOLOR, TMT_FILLCOLOR,
    TMT_TEXTCOLOR,
};
use windows::Win32::UI::HiDpi::{GetSystemMetricsForDpi, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SendMessageW, ICON_BIG, ICON_SMALL, NONCLIENTMETRICSW, SM_CXEDGE, SM_CXMENUCHECK,
    SM_CYEDGE, SM_CYMENUCHECK, SPI_GETNONCLIENTMETRICS, WM_SETICON,
};

use crate::app_settings::{
    self, SettingsFile, UsageCache, POLL_15_MIN, POLL_15_MIN_SECONDS, POLL_1_HOUR,
    POLL_1_HOUR_SECONDS, POLL_1_MIN, POLL_1_MIN_SECONDS, POLL_5_MIN, POLL_5_MIN_SECONDS,
};
use crate::context_menu::{
    self, ContextMenuAction, ContextMenuDocument, ContextMenuItem, ContextMenuItemKind,
    ContextMenuProvider,
};
use crate::font_catalog::installed_font_families;
use crate::localization::{self, LanguageId};
use crate::models::AppUsageData;
use crate::native_interop::{self, WM_APP_REFRESH_NOW, WM_APP_SETTINGS_UPDATED};
use crate::providers::PROVIDER_DESCRIPTORS;
use crate::theme_engine::{
    self, Canvas, ChildAlignment, ChildLayout, DataContext, Expression, FontRendering, FontWeight,
    HorizontalAnchor, ImageFit, LayerBackground, MouseActionOverrideKey, MouseActionProperty,
    MouseEventKind, MouseEvents, ObjectAnchor, ObjectHorizontalAnchor, ObjectVerticalAnchor, Paint,
    Placement, ProgressDirection, ReferenceRegion, ReferenceTarget, SceneContent, SceneObject,
    SurfaceNest, TextAlign, ThemeDocument, ThemeRuntime, VerticalAnchor,
};
use crate::theme_package;
use crate::ui::components::anchor_point::{AnchorPoint, AnchorPointPicker};
use crate::ui::components::dropdown::{
    dropdown_selectable_label, dropdown_selectable_value, Dropdown,
};
use crate::ui::components::helper_field::helper_preview_field;
use crate::ui::components::icon::{
    icon_only_button as lucide_icon_button, labeled_icon_button as lucide_labeled_button,
    leading_icon_button,
};
use crate::ui::components::layout::{
    available_control_width as inspector_control_width, inspector_row as labeled, setting_row,
    setting_row_with_mark, setting_separator, settings_scroll_area, settings_section as section,
    studio_region,
};
use crate::ui::components::number_field::NumberField;
use crate::ui::components::searchable_dropdown::searchable_dropdown;
use crate::ui::components::slider::percentage_slider;
use crate::ui::components::splitter::vertical_splitter as workspace_splitter;
use crate::ui::components::text_field::{
    name_editor as inspector_name_editor,
    name_editor_with_prefix as inspector_prefixed_name_editor, singleline as singleline_text_edit,
};
use crate::ui::components::toggle::Toggle;
use crate::ui::components::tree_row::{
    paint_background as paint_scene_row_background, selected_style as scene_row_style,
};
use crate::ui::theme::{accent, configure_style, menu_surface, muted, provider_mark_glyph};
use crate::ui::tokens::{
    CANVAS_ZOOM_LEVELS, CONTROL_HEIGHT, DEFAULT_DASHBOARD_HEIGHT, DEFAULT_DASHBOARD_WIDTH,
    DEFAULT_INSPECTOR_WIDTH, DEFAULT_MENU_WIDTH, DEFAULT_SCENE_WIDTH,
};

const DEFAULT_LIVE_APPLY: bool = false;
const _: () = assert!(!DEFAULT_LIVE_APPLY, "Live apply must be opt-in");
const CONTEXT_MENU_SUBMENU_OVERLAP: f32 = 2.0;

#[derive(Clone, Copy)]
enum ExpressionControlKind {
    Boolean,
    Percentage,
}

pub fn handle_cli_mode(args: &[String]) -> bool {
    if !args.iter().any(|argument| argument == "--studio") {
        return false;
    }
    let owner = args
        .iter()
        .position(|value| value == "--owner")
        .and_then(|index| args.get(index + 1))
        .and_then(|value| value.parse::<isize>().ok())
        .unwrap_or(0);
    let owner_hwnd = HWND(owner as *mut _);
    let mut dashboard_instance = match crate::dashboard::claim_instance() {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return true,
        Err(error) => {
            crate::dashboard::report_launch_failure(owner_hwnd, &error);
            return true;
        }
    };
    let initial_page = if args.iter().any(|argument| argument == "--theme-studio") {
        Page::Studio
    } else {
        Page::Settings
    };
    let settings = app_settings::load_settings();
    let dashboard_width = settings.dashboard_width.unwrap_or(DEFAULT_DASHBOARD_WIDTH);
    let dashboard_height = settings
        .dashboard_height
        .unwrap_or(DEFAULT_DASHBOARD_HEIGHT);
    let dashboard_icon = eframe::icon_data::from_png_bytes(include_bytes!("icons/16x16.png"))
        .expect("src/icons/16x16.png must be a valid PNG app icon");
    let result = if args.iter().any(|arg| arg == "--dashboard-warp") {
        warp::run(
            dashboard_width,
            dashboard_height,
            dashboard_icon,
            owner,
            initial_page,
        )
        .map_err(|error| match std::env::var("CCUM_DASHBOARD_OPENGL_ERROR") {
            Ok(gl_error) => format!("OpenGL: {gl_error}; WARP: {error}"),
            Err(_) => format!("WARP: {error}"),
        })
    } else {
        run_dashboard_with_fallback(|renderer, gl_error| match renderer {
            DashboardRenderer::OpenGl => run_dashboard(
                dashboard_width,
                dashboard_height,
                dashboard_icon.clone(),
                owner,
                initial_page,
            ),
            DashboardRenderer::Warp => {
                // winit cannot create another event loop after eframe has created one.
                // Release our process slot before starting a fresh WARP dashboard. The
                // child claims the same guard, so concurrent launch requests still coalesce.
                if let Some(handle) = dashboard_instance.take() {
                    // SAFETY: `take()` moves the mutex handle from claim_instance out of the
                    // Option, so it is closed exactly once and never used afterwards.
                    unsafe {
                        let _ = windows::Win32::Foundation::CloseHandle(handle);
                    }
                }
                launch_warp_dashboard(args, gl_error.unwrap_or_default())
                    .map_err(|error| eframe::Error::AppCreation(error.into()))
            }
        })
    };
    if let Some(handle) = dashboard_instance.take() {
        // SAFETY: `take()` moves the mutex handle out of the Option (empty if the WARP path
        // already closed it), so it is closed exactly once and never used afterwards.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
    }
    let failure = match result {
        Ok(()) => return true,
        Err(failure) => failure,
    };
    let settings = app_settings::load_settings();
    let language = localization::resolve_language(
        settings.language.as_deref().and_then(LanguageId::from_code),
    );
    crate::dashboard::report_launch_failure(
        owner_hwnd,
        &format!(
            "{}: {}",
            language.text("The dashboard could not initialize"),
            failure
        ),
    );
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DashboardRenderer {
    OpenGl,
    Warp,
}

fn launch_warp_dashboard(args: &[String], gl_error: &str) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = std::process::Command::new(executable);
    command.args(args.iter().skip(1)).arg("--dashboard-warp");
    command.env("CCUM_DASHBOARD_OPENGL_ERROR", gl_error);
    if crate::diagnose::is_enabled() {
        command.arg("--diagnose-append");
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn run_dashboard_with_fallback(
    mut run: impl FnMut(DashboardRenderer, Option<&str>) -> eframe::Result,
) -> Result<(), String> {
    let glow_error = match run(DashboardRenderer::OpenGl, None) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    crate::diagnose::log(format!(
        "dashboard OpenGL initialization failed: {glow_error}"
    ));

    // Context/configuration failures can occur before the OpenGL painter exists.
    if matches!(
        &glow_error,
        eframe::Error::OpenGL(_) | eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..)
    ) {
        match run(DashboardRenderer::Warp, Some(&glow_error.to_string())) {
            Ok(()) => Ok(()),
            Err(error) => {
                crate::diagnose::log(format!("dashboard WARP initialization failed: {error}"));
                Err(format!("OpenGL: {glow_error}; WARP: {error}"))
            }
        }
    } else {
        Err(format!("OpenGL: {glow_error}"))
    }
}

fn run_dashboard(
    width: f32,
    height: f32,
    icon: egui::IconData,
    owner: isize,
    initial_page: Page,
) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(crate::dashboard::DASHBOARD_TITLE)
            .with_inner_size([width, height])
            .with_icon(icon),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "ClaudeCodeUsageMonitor.Studio",
        options,
        Box::new(move |context| Ok(Box::new(StudioApp::new(context, owner, initial_page)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Settings,
    Studio,
    ContextMenus,
    Assets,
    Diagnostics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Selection {
    Surface(usize),
    Object(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SceneDropTarget {
    RootAt(usize),
    Into(Selection),
    Before(Selection),
    After(Selection),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ContextMenuDropTarget {
    Before(Vec<usize>),
    After(Vec<usize>),
    Into(Vec<usize>),
}

struct SceneRowResponses {
    item: egui::Response,
    expand_button: egui::Response,
    drag_handle: egui::Response,
    name_changed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExpressionField {
    Render,
    Visibility,
    ObjectWidth,
    ObjectHeight,
    PlacementOffsetX,
    PlacementOffsetY,
    ObjectX,
    ObjectY,
    ObjectRotation,
    ObjectCornerRadius,
    ObjectBorderWidth,
    ChildGap,
    BackgroundGradientAngle,
    TextFontSize,
    TextFontContrast,
    ProgressValue,
    ProgressCornerRadius,
    ProgressSegments,
    ProgressSegmentGap,
}

#[derive(Clone, Copy)]
enum LayerInspectorRequest {
    Expression(ExpressionField),
    TextTemplate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseEventField {
    Click,
    DoubleClick,
    RightClick,
    MouseEnter,
    MouseLeave,
}

impl MouseEventField {
    fn kind(self) -> MouseEventKind {
        match self {
            Self::Click => MouseEventKind::Click,
            Self::DoubleClick => MouseEventKind::DoubleClick,
            Self::RightClick => MouseEventKind::RightClick,
            Self::MouseEnter => MouseEventKind::MouseEnter,
            Self::MouseLeave => MouseEventKind::MouseLeave,
        }
    }
}

struct ThemeDeletionConfirmation {
    path: PathBuf,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingUnsavedAction {
    Close,
    Update { install: bool },
    ActivateTheme(PathBuf),
    NewTheme,
}

struct AssetPickerState {
    target: Selection,
    selected_path: Option<String>,
    filter: String,
}

struct AssetDeletionConfirmation {
    asset: theme_engine::ManagedAsset,
}

const PREVIEW_RENDER_MAX_EDGE: f32 = 1600.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewRenderKey {
    surface_index: usize,
    width: u32,
    height: u32,
}

struct PreviewRenderRequest {
    generation: u64,
    key: PreviewRenderKey,
    theme: ThemeDocument,
    usage: Option<AppUsageData>,
    runtime: ThemeRuntime,
    scale: f64,
    /// The requesting thread's pinned render environment, so snapshot tests
    /// get the same preview on any machine. `None` in the app.
    environment: Option<theme_engine::FixedRenderEnvironment>,
}

struct PreviewRenderResult {
    generation: u64,
    key: PreviewRenderKey,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Default)]
struct PreviewRenderMailbox {
    pending: Option<PreviewRenderRequest>,
    shutdown: bool,
}

impl PreviewRenderMailbox {
    fn replace(&mut self, request: PreviewRenderRequest) {
        self.pending = Some(request);
    }
}

struct PreviewRenderer {
    mailbox: Arc<(Mutex<PreviewRenderMailbox>, Condvar)>,
    results: mpsc::Receiver<PreviewRenderResult>,
    worker: Option<JoinHandle<()>>,
}

impl PreviewRenderer {
    fn new(context: egui::Context) -> Self {
        let mailbox = Arc::new((Mutex::new(PreviewRenderMailbox::default()), Condvar::new()));
        let worker_mailbox = mailbox.clone();
        let (result_sender, results) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("theme-preview-render".into())
            .spawn(move || loop {
                let request = {
                    let (lock, ready) = &*worker_mailbox;
                    let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
                    while state.pending.is_none() && !state.shutdown {
                        state = ready.wait(state).unwrap_or_else(|error| error.into_inner());
                    }
                    if state.shutdown {
                        return;
                    }
                    state.pending.take().expect("pending preview request")
                };

                let render = || {
                    let mut rendered = if (request.scale - 1.0).abs() < f64::EPSILON {
                        theme_engine::render_theme_surface_with_runtime(
                            &request.theme,
                            request.key.surface_index,
                            request.usage.as_ref(),
                            request.runtime,
                        )
                    } else {
                        theme_engine::render_theme_surface_with_runtime_at_scale(
                            &request.theme,
                            request.key.surface_index,
                            request.usage.as_ref(),
                            request.runtime,
                            request.scale,
                        )
                    };
                    if !theme_engine::surface_should_render(
                        &request.theme,
                        request.key.surface_index,
                        request.usage.as_ref(),
                        request.runtime,
                    ) {
                        rendered.pixels.fill(0);
                    }
                    rendered
                };
                let rendered = match request.environment.clone() {
                    Some(environment) => {
                        theme_engine::with_fixed_render_environment(environment, render)
                    }
                    None => render(),
                };

                let superseded = {
                    let (lock, _) = &*worker_mailbox;
                    let state = lock.lock().unwrap_or_else(|error| error.into_inner());
                    state.shutdown
                        || state
                            .pending
                            .as_ref()
                            .is_some_and(|pending| pending.generation != request.generation)
                };
                if superseded {
                    continue;
                }

                let mut rgba = Vec::with_capacity(rendered.pixels.len() * 4);
                for pixel in rendered.pixels {
                    rgba.extend_from_slice(&[
                        ((pixel >> 16) & 0xff) as u8,
                        ((pixel >> 8) & 0xff) as u8,
                        (pixel & 0xff) as u8,
                        ((pixel >> 24) & 0xff) as u8,
                    ]);
                }
                if result_sender
                    .send(PreviewRenderResult {
                        generation: request.generation,
                        key: request.key,
                        width: rendered.width,
                        height: rendered.height,
                        rgba,
                    })
                    .is_err()
                {
                    return;
                }
                context.request_repaint();
            })
            .expect("unable to start theme preview renderer");
        Self {
            mailbox,
            results,
            worker: Some(worker),
        }
    }

    fn request(&self, request: PreviewRenderRequest) {
        let (lock, ready) = &*self.mailbox;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        state.replace(request);
        ready.notify_one();
    }

    fn take_latest(&self) -> Option<PreviewRenderResult> {
        self.results.try_iter().last()
    }
}

impl Drop for PreviewRenderer {
    fn drop(&mut self) {
        let (lock, ready) = &*self.mailbox;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        state.shutdown = true;
        state.pending = None;
        ready.notify_one();
        drop(state);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn preview_render_scale(
    logical_width: u32,
    logical_height: u32,
    available: egui::Vec2,
    pixels_per_point: f32,
) -> (f64, u32, u32) {
    let pixels_per_point = if pixels_per_point.is_finite() {
        pixels_per_point.max(1.0)
    } else {
        1.0
    };
    let target_width = (available.x.max(1.0) * pixels_per_point).min(PREVIEW_RENDER_MAX_EDGE);
    let target_height = (available.y.max(1.0) * pixels_per_point).min(PREVIEW_RENDER_MAX_EDGE);
    let scale = (target_width as f64 / logical_width.max(1) as f64)
        .min(target_height as f64 / logical_height.max(1) as f64)
        .clamp(0.25, 1.0);
    let width = (logical_width.max(1) as f64 * scale).round().max(1.0) as u32;
    let height = (logical_height.max(1) as f64 * scale).round().max(1.0) as u32;
    (scale, width, height)
}

fn preview_countdown_refresh_delay(data: Option<&AppUsageData>) -> Option<Duration> {
    let now = std::time::SystemTime::now();
    data?
        .all_usage()
        .flat_map(|usage| [&usage.session, &usage.weekly])
        .filter_map(|section| section.resets_at?.duration_since(now).ok())
        .map(preview_countdown_delay)
        .min()
}

fn preview_countdown_delay(remaining: Duration) -> Duration {
    let seconds = remaining.as_secs();
    if seconds >= 60 {
        Duration::from_secs(seconds % 60 + 1)
    } else {
        Duration::from_secs(1)
    }
}

struct StudioApp {
    owner: isize,
    update_status: crate::dashboard::UpdateStatus,
    diagnostics: studio_diagnostics::DiagnosticsView,
    page: Page,
    settings: SettingsFile,
    synced_poll_interval_ms: u32,
    synced_taskbar_lock: bool,
    poll_interval_editor_generation: u64,
    startup_enabled: bool,
    theme: ThemeDocument,
    theme_path: Option<PathBuf>,
    available_themes: AvailableThemesCache,
    selection: Selection,
    preview: Option<egui::TextureHandle>,
    preview_dirty: bool,
    preview_renderer: PreviewRenderer,
    preview_generation: u64,
    preview_render_key: Option<PreviewRenderKey>,
    usage: Option<AppUsageData>,
    usage_poll_ok: bool,
    usage_has_error: bool,
    last_cache_read: Instant,
    next_preview_countdown_refresh: Option<Instant>,
    next_preview_clock_refresh: Option<Instant>,
    dirty: bool,
    live_apply: bool,
    zoom: f32,
    preview_pan: egui::Vec2,
    undo_stack: Vec<ThemeDocument>,
    redo_stack: Vec<ThemeDocument>,
    history_snapshot: ThemeDocument,
    scene_width: f32,
    inspector_width: f32,
    hovered_scene_item: Option<Selection>,
    helper: Option<HelperSession>,
    preview_mouse_overrides: HashMap<MouseActionOverrideKey, Expression>,
    preview_hover_target: Option<(usize, String)>,
    preview_pending_click: Option<(Instant, usize, String)>,
    asset_picker: Option<AssetPickerState>,
    asset_thumbnails: HashMap<String, egui::TextureHandle>,
    asset_page_filter: String,
    asset_page_selected: Option<String>,
    asset_error: Option<String>,
    settings_error: Option<String>,
    theme_error: Option<String>,
    pending_unsaved_action: Option<PendingUnsavedAction>,
    asset_delete_confirmation: Option<AssetDeletionConfirmation>,
    new_theme_name: Option<String>,
    duplicate_theme_name: Option<String>,
    delete_theme_confirmation: Option<ThemeDeletionConfirmation>,
    context_menu: ContextMenuDocument,
    context_menu_path: Option<PathBuf>,
    context_menu_dirty: bool,
    context_menu_selection: Option<Vec<usize>>,
    delete_context_menu_confirmation: Option<(PathBuf, String)>,
}

mod studio_assets;
mod studio_context_menus;
mod studio_core;
mod studio_diagnostics;
mod studio_settings;
mod studio_theme_workspace;
mod warp;

fn scene_subtree_ids(objects: &[SceneObject], root_id: &str) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::from([root_id.to_string()]);
    loop {
        let before = ids.len();
        for object in objects {
            if object
                .parent
                .as_ref()
                .is_some_and(|parent| ids.contains(parent))
            {
                ids.insert(object.id.clone());
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

fn take_scene_subtree(objects: &mut Vec<SceneObject>, root_id: &str) -> Vec<SceneObject> {
    let ids = scene_subtree_ids(objects, root_id);
    let mut moving = Vec::new();
    let mut remaining = Vec::new();
    for object in std::mem::take(objects) {
        if ids.contains(&object.id) {
            moving.push(object);
        } else {
            remaining.push(object);
        }
    }
    *objects = remaining;
    moving
}

fn scene_subtree_end(objects: &[SceneObject], root_id: &str) -> usize {
    let ids = scene_subtree_ids(objects, root_id);
    objects
        .iter()
        .enumerate()
        .filter(|(_, object)| ids.contains(&object.id))
        .map(|(index, _)| index + 1)
        .max()
        .unwrap_or(objects.len())
}

fn remap_scene_ids(
    objects: &mut [SceneObject],
    reserved: &std::collections::HashSet<String>,
    remap_every_id: bool,
) {
    let mut used = reserved.clone();
    let mut replacements = std::collections::HashMap::new();
    for object in objects.iter() {
        let old_key = object.id.to_ascii_lowercase();
        if remap_every_id || used.contains(&old_key) {
            let mut replacement = unique_id("object");
            while used.contains(&replacement.to_ascii_lowercase()) {
                replacement = unique_id("object");
            }
            used.insert(replacement.to_ascii_lowercase());
            replacements.insert(object.id.clone(), replacement);
        } else {
            used.insert(old_key);
        }
    }
    for object in objects {
        if let Some(replacement) = replacements.get(&object.id) {
            object.id = replacement.clone();
        }
        if let Some(parent) = object.parent.as_mut() {
            if let Some(replacement) = replacements.get(parent) {
                *parent = replacement.clone();
            }
        }
        if let Some(events) = &mut object.mouse_events {
            for event in [
                MouseEventKind::Click,
                MouseEventKind::DoubleClick,
                MouseEventKind::RightClick,
                MouseEventKind::MouseEnter,
                MouseEventKind::MouseLeave,
            ] {
                let handler = events.handler_mut(event);
                for (old, new) in &replacements {
                    let old = format!("\"{}\"", old.replace('\\', "\\\\").replace('"', "\\\""));
                    let new = format!("\"{}\"", new.replace('\\', "\\\\").replace('"', "\\\""));
                    *handler = handler.replace(&old, &new);
                }
            }
        }
    }
}

fn reserved_scene_ids(surface: &SceneObject) -> std::collections::HashSet<String> {
    std::iter::once(surface)
        .chain(surface.children.iter())
        .map(|object| object.id.to_ascii_lowercase())
        .collect()
}

impl eframe::App for StudioApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_window_size();
    }
}

impl StudioApp {
    fn draw(&mut self, ui: &mut egui::Ui) {
        self.handle_dropped_files(ui.ctx());
        if let Some(size) = ui
            .ctx()
            .input(|input| input.viewport().inner_rect.map(|rect| rect.size()))
        {
            self.settings.dashboard_width = Some(size.x);
            self.settings.dashboard_height = Some(size.y);
        }
        let close_requested = ui.ctx().input(|input| input.viewport().close_requested());
        if close_requested && (self.dirty || self.pending_unsaved_action.is_some()) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.pending_unsaved_action.is_none() {
                self.pending_unsaved_action = Some(PendingUnsavedAction::Close);
            }
        }
        self.refresh_usage_cache();
        if self.page == Page::Studio && !ui.ctx().egui_wants_keyboard_input() {
            let undo = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
            let redo = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y);
            if ui.ctx().input_mut(|input| input.consume_shortcut(&undo)) {
                self.undo_theme();
            } else if ui.ctx().input_mut(|input| input.consume_shortcut(&redo)) {
                self.redo_theme();
            }
        }
        egui::Frame::new()
            .fill(menu_surface())
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 0,
                bottom: 10,
            })
            .show(ui, |ui| self.shell(ui));
        self.unsaved_changes_dialog(ui.ctx());
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }

    fn save_window_size(&self) {
        // Reload first so a monitor-process settings update made while the
        // dashboard was open is not overwritten by this final size save.
        let mut settings = app_settings::load_settings();
        settings.dashboard_width = self.settings.dashboard_width;
        settings.dashboard_height = self.settings.dashboard_height;
        if let Err(error) = app_settings::save_settings(&settings) {
            crate::diagnose::log(format!("dashboard size save failed: {error}"));
        }
    }
}

fn style_native_titlebar(context: &impl HasWindowHandle) {
    let Ok(window_handle) = context.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = window_handle.as_raw() else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    let (large_icon, small_icon) = crate::tray_icon::load_app_icons();
    // COLORREF uses 0x00BBGGRR. Keep the caption integrated with the app while
    // retaining the subtle outline that distinguishes ordinary Windows apps.
    let surface_color = 0x0020_2020u32;
    let border_color = 0x0054_5454u32;
    let text_color = 0x00F0_F0F0u32;
    // SAFETY: `hwnd` is the live Win32 window borrowed from `context` on its UI thread. The
    // WM_SETICON messages carry icon handles, not pointers, and DwmSetWindowAttribute reads
    // one `u32` from a live local whose size is passed with it.
    unsafe {
        if !large_icon.is_invalid() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(large_icon.0 as isize)),
            );
        }
        if !small_icon.is_invalid() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small_icon.0 as isize)),
            );
        }
        for (attribute, color) in [
            (DWMWA_CAPTION_COLOR, surface_color),
            (DWMWA_BORDER_COLOR, border_color),
            (DWMWA_TEXT_COLOR, text_color),
        ] {
            let _ = DwmSetWindowAttribute(
                hwnd,
                attribute,
                std::ptr::from_ref(&color).cast(),
                std::mem::size_of_val(&color) as u32,
            );
        }
    }
}

fn context_menu_tree_row_contents(
    ui: &mut egui::Ui,
    item: &mut ContextMenuItem,
    path: &[usize],
    submenu_open: Option<bool>,
    editable_name: bool,
    draggable: bool,
    language: LanguageId,
) -> SceneRowResponses {
    ui.horizontal(|ui| {
        let icon = match &item.kind {
            ContextMenuItemKind::Action { .. } => LucideIcon::MousePointerClick,
            ContextMenuItemKind::Text => LucideIcon::Type,
            ContextMenuItemKind::Separator => LucideIcon::Minus,
            ContextMenuItemKind::Submenu { .. } => {
                if submenu_open.unwrap_or(false) {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                }
            }
        };
        let (rect, expand_button) =
            ui.allocate_exact_size(egui::vec2(27.0, CONTROL_HEIGHT), egui::Sense::click());
        crate::ui::components::icon::paint_centered_icon(
            ui,
            rect,
            icon,
            16.0,
            ui.style().interact(&expand_button).text_color(),
        );
        let expand_button = expand_button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if submenu_open.is_some() {
                language.text("Expand or collapse")
            } else {
                language.text("Select object")
            });
        let row_width = ui.available_width();
        let (name, name_changed, drag_handle) = ui
            .allocate_ui_with_layout(
                egui::vec2(row_width, CONTROL_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let drag_handle =
                        crate::ui::components::tree_row::drag_handle(ui, draggable, language);
                    if draggable {
                        drag_handle.dnd_set_drag_payload(path.to_vec());
                    }
                    let width = ui.available_width().max(1.0);
                    let edit_id = ui.make_persistent_id(("context-menu-layer-name", &item.id));
                    let mut separator_name = language.text("Separator").to_string();
                    let name = if matches!(&item.kind, ContextMenuItemKind::Separator) {
                        &mut separator_name
                    } else {
                        &mut item.label
                    };
                    let (response, changed) = crate::ui::components::text_field::inline_rename(
                        ui,
                        name,
                        edit_id,
                        width,
                        editable_name,
                        language,
                    );
                    (response, changed, drag_handle)
                },
            )
            .inner;
        SceneRowResponses {
            item: expand_button.clone() | name.clone() | drag_handle.clone(),
            expand_button,
            drag_handle,
            name_changed,
        }
    })
    .inner
}

fn context_menu_drop_from_response(
    ui: &mut egui::Ui,
    response: &egui::Response,
    target: &[usize],
    can_contain: bool,
) -> Option<(Vec<usize>, ContextMenuDropTarget)> {
    let source = response.dnd_hover_payload::<Vec<usize>>()?;
    if source.as_slice() == target || target.starts_with(source.as_slice()) {
        return None;
    }
    let pointer_y = ui.ctx().pointer_interact_pos()?.y;
    let relative_y = ((pointer_y - response.rect.top()) / response.rect.height()).clamp(0.0, 1.0);
    let drop_target = if can_contain && (0.25..=0.75).contains(&relative_y) {
        ContextMenuDropTarget::Into(target.to_vec())
    } else if relative_y < 0.5 {
        ContextMenuDropTarget::Before(target.to_vec())
    } else {
        ContextMenuDropTarget::After(target.to_vec())
    };
    match &drop_target {
        ContextMenuDropTarget::Into(_) => {
            ui.painter().rect_stroke(
                response.rect.shrink(1.0),
                4.0,
                egui::Stroke::new(2.0, accent()),
                egui::StrokeKind::Inside,
            );
        }
        ContextMenuDropTarget::Before(_) | ContextMenuDropTarget::After(_) => {
            let y = if matches!(&drop_target, ContextMenuDropTarget::Before(_)) {
                response.rect.top()
            } else {
                response.rect.bottom()
            };
            ui.painter().line_segment(
                [
                    egui::pos2(response.rect.left(), y),
                    egui::pos2(response.rect.right(), y),
                ],
                egui::Stroke::new(2.0, accent()),
            );
        }
    }
    response
        .dnd_release_payload::<Vec<usize>>()
        .map(|source| ((*source).clone(), drop_target))
}

mod studio_native_menu;
use studio_native_menu::*;
mod studio_scene_helpers;
use studio_scene_helpers::*;
mod studio_helper_panels;
use studio_helper_panels::*;
mod studio_helper;
use studio_helper::*;
mod studio_context_menu_editor;
use studio_context_menu_editor::*;
mod studio_inspectors;
use studio_inspectors::*;
mod studio_utilities;
use studio_utilities::*;
#[cfg(test)]
mod tests;
