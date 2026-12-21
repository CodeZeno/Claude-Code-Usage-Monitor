#![allow(unsafe_code, reason = "calls Win32 APIs through the windows crate")]

use std::sync::Mutex;

use windows::core::BOOL;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

// Window style constants
pub const WS_POPUP_STYLE: u32 = 0x80000000;
pub const WS_CHILD_STYLE: u32 = 0x40000000;
pub const WS_CLIPSIBLINGS_STYLE: u32 = 0x04000000;

// Win event constants
pub const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
pub const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;

// Timer IDs
pub const TIMER_POLL: usize = 1;
pub const TIMER_COUNTDOWN: usize = 2;
pub const TIMER_RESET_POLL: usize = 3;
pub const TIMER_UPDATE_CHECK: usize = 4;
pub const TIMER_WINDOW_STATE: usize = 5;
pub const TIMER_MOUSE_CLICK: usize = 6;
pub const TIMER_TRAY_HOVER: usize = 7;
pub const TIMER_CLOCK: usize = 8;
pub const TIMER_TRAY_REPOSITION: usize = 9;
pub const TIMER_CROSSFADE_SCHEDULE: usize = 14;

// Custom messages
pub const WM_APP: u32 = 0x8000;
pub const WM_APP_USAGE_UPDATED: u32 = WM_APP + 1;
pub const WM_APP_TRAY: u32 = WM_APP + 3;
pub const WM_APP_SETTINGS_UPDATED: u32 = WM_APP + 5;
pub const WM_APP_REFRESH_NOW: u32 = WM_APP + 6;
pub const WM_APP_QUIT: u32 = WM_APP + 7;
pub const WM_APP_OPEN_DASHBOARD: u32 = WM_APP + 8;
pub const WM_APP_TRAY_DISPATCH: u32 = WM_APP + 9;
pub const WM_APP_TASKBAR_COLLISION: u32 = WM_APP + 10;
pub const WM_APP_ENABLE_DIAGNOSTICS: u32 = WM_APP + 11;
pub const WM_APP_DISABLE_DIAGNOSTICS: u32 = WM_APP + 12;
pub const WM_APP_UPDATE_ACTION: u32 = WM_APP + 13;
pub const WM_APP_CHECK_FOR_UPDATES: u32 = WM_APP + 14;
pub const WM_APP_TRAY_REPOSITION: u32 = WM_APP + 15;

pub fn is_taskbar_horizontal(rect: RECT) -> bool {
    (rect.right - rect.left) >= (rect.bottom - rect.top)
}

/// Open web links without depending on eframe's optional `links` feature.
/// Use the same scheme restriction for dashboard and user-authored links.
pub fn open_web_url(owner: Option<HWND>, url: &str) -> bool {
    if !crate::context_menu::supported_url(url) || url.contains('\0') {
        return false;
    }
    let operation = wide_str("open");
    let target = wide_str(url.trim());
    // SAFETY: `operation` and `target` are NUL-terminated wide strings (wide_str, interior NUL
    // rejected above) held by locals that outlive the call; the other strings are null,
    // which ShellExecuteW accepts, and `owner` may be None or any HWND.
    let result = unsafe {
        ShellExecuteW(
            owner,
            PCWSTR::from_raw(operation.as_ptr()),
            PCWSTR::from_raw(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

static DESKTOP_HOST: Mutex<Option<(isize, isize)>> = Mutex::new(None);

#[derive(Clone, Copy, Debug)]
pub struct TaskbarWindow {
    pub hwnd: HWND,
    pub rect: RECT,
    pub primary: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct DisplayMonitor {
    pub handle: HMONITOR,
    pub rect: RECT,
    pub primary: bool,
}

/// Parenting and sibling placement for a desktop-nested theme surface.
/// `insert_after` places the surface in Explorer's desktop z-order band.
#[derive(Clone, Copy, Debug)]
pub struct DesktopHost {
    pub parent: HWND,
    pub insert_after: HWND,
}

pub fn find_monitors() -> Vec<DisplayMonitor> {
    unsafe extern "system" fn enum_proc(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let result = &mut *(data.0 as *mut Vec<DisplayMonitor>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a live local MONITORINFO with `cbSize` set; `monitor` is the handle
        // EnumDisplayMonitors just passed to this callback.
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            result.push(DisplayMonitor {
                handle: monitor,
                rect: info.rcMonitor,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        BOOL(1)
    }
    let mut result: Vec<DisplayMonitor> = Vec::new();
    // SAFETY: `enum_proc` has the MONITORENUMPROC signature, and the LPARAM is a pointer to the
    // local `result` Vec, which outlives the synchronous enumeration and is not otherwise
    // accessed until it returns.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut result as *mut _ as isize),
        );
    }
    result.sort_by_key(|display| (!display.primary, display.rect.left, display.rect.top));
    result
}

/// GDI device name of a monitor (e.g. `\\.\DISPLAY2`), stable across boots
/// unlike its position in `find_monitors`.
pub fn monitor_device_name(monitor: HMONITOR) -> Option<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info.monitorInfo` is the first field of a live local MONITORINFOEXW whose `cbSize`
    // is the size of the whole struct, so Windows may write the device name; an invalid
    // `monitor` makes the call fail.
    if !unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() } {
        return None;
    }
    let len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    (len > 0).then(|| String::from_utf16_lossy(&info.szDevice[..len]))
}

pub fn find_taskbars() -> Vec<TaskbarWindow> {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let taskbars = &mut *(lparam.0 as *mut Vec<TaskbarWindow>);
        let mut class_name = [0u16; 64];
        // SAFETY: `class_name` is a live local buffer; the slice passes its true length. `hwnd` is
        // the window EnumWindows passed to this callback.
        let len = unsafe { GetClassNameW(hwnd, &mut class_name) };
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_name[..len as usize]);
            if class_name == "Shell_TrayWnd" || class_name == "Shell_SecondaryTrayWnd" {
                if let Some(rect) = get_taskbar_rect(hwnd) {
                    taskbars.push(TaskbarWindow {
                        hwnd,
                        rect,
                        primary: class_name == "Shell_TrayWnd",
                    });
                }
            }
        }
        BOOL(1)
    }

    let mut taskbars: Vec<TaskbarWindow> = Vec::new();
    // SAFETY: `enum_proc` has the WNDENUMPROC signature, and the LPARAM is a pointer to the
    // local `taskbars` Vec, which outlives the synchronous enumeration and is not
    // otherwise accessed until it returns.
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut taskbars as *mut _ as isize));
    }
    taskbars.sort_by_key(|taskbar| {
        (
            taskbar.rect.top,
            taskbar.rect.left,
            taskbar.rect.bottom,
            taskbar.rect.right,
        )
    });
    taskbars
}

/// Assign each taskbar to at most one display. Explorer can leave a secondary
/// taskbar outside all monitors while removing a display. Never alias that
/// window to the primary monitor. Off-screen auto-hide bars remain eligible on
/// their nearest display, but only after visible candidates have been considered.
pub fn taskbar_for_monitor<'a>(
    taskbars: &'a [TaskbarWindow],
    displays: &[DisplayMonitor],
    monitor: HMONITOR,
) -> Option<&'a TaskbarWindow> {
    let display_index = displays
        .iter()
        .position(|display| display.handle == monitor)?;
    taskbars
        .iter()
        .filter_map(|taskbar| {
            let (owner, overlap) = taskbar_display(taskbar, displays)?;
            (owner == display_index).then_some((taskbar, overlap))
        })
        .max_by_key(|(taskbar, overlap)| (taskbar.primary, *overlap))
        .map(|(taskbar, _)| taskbar)
}

pub fn monitor_for_taskbar(
    taskbars: &[TaskbarWindow],
    displays: &[DisplayMonitor],
    hwnd: HWND,
) -> Option<HMONITOR> {
    displays.iter().find_map(|display| {
        taskbar_for_monitor(taskbars, displays, display.handle)
            .filter(|taskbar| taskbar.hwnd == hwnd)
            .map(|_| display.handle)
    })
}

fn taskbar_display(taskbar: &TaskbarWindow, displays: &[DisplayMonitor]) -> Option<(usize, i64)> {
    if taskbar.primary {
        return displays
            .iter()
            .position(|display| display.primary)
            .map(|index| (index, rect_overlap_area(taskbar.rect, displays[index].rect)));
    }
    let (index, overlap) = displays
        .iter()
        .enumerate()
        .map(|(index, display)| (index, rect_overlap_area(taskbar.rect, display.rect)))
        .max_by_key(|(_, area)| *area)?;
    if overlap > 0 {
        return Some((index, overlap));
    }
    // Use rectangle distance, not DEFAULTTOPRIMARY, for auto-hide fallbacks.
    displays
        .iter()
        .enumerate()
        .min_by_key(|(_, display)| {
            // At a shared corner both displays can be zero pixels away. Prefer
            // the display aligned with the bar's edge, rather than enum order.
            let horizontal = (i64::from(taskbar.rect.right.min(display.rect.right))
                - i64::from(taskbar.rect.left.max(display.rect.left)))
            .max(0);
            let vertical = (i64::from(taskbar.rect.bottom.min(display.rect.bottom))
                - i64::from(taskbar.rect.top.max(display.rect.top)))
            .max(0);
            (
                rect_distance_squared(taskbar.rect, display.rect),
                -(horizontal + vertical),
            )
        })
        .map(|(index, _)| (index, 0))
}

fn rect_overlap_area(a: RECT, b: RECT) -> i64 {
    let width = (i64::from(a.right.min(b.right)) - i64::from(a.left.max(b.left))).max(0);
    let height = (i64::from(a.bottom.min(b.bottom)) - i64::from(a.top.max(b.top))).max(0);
    width * height
}

fn rect_distance_squared(a: RECT, b: RECT) -> i128 {
    let dx = (i128::from(a.left.max(b.left)) - i128::from(a.right.min(b.right))).max(0);
    let dy = (i128::from(a.top.max(b.top)) - i128::from(a.bottom.min(b.bottom))).max(0);
    dx * dx + dy * dy
}

/// Find a child window by class name
pub fn find_child_window(parent: HWND, class_name: &str) -> Option<HWND> {
    // SAFETY: `class` is a NUL-terminated wide string kept alive by a local for the call; the
    // window name is null (match any). Windows validates `parent` and fails on a stale one.
    unsafe {
        let class = wide_str(class_name);
        match FindWindowExW(
            Some(parent),
            None,
            PCWSTR::from_raw(class.as_ptr()),
            PCWSTR::null(),
        ) {
            Ok(h) if h != HWND::default() => Some(h),
            _ => None,
        }
    }
}

/// Get taskbar position safely.
/// We use get_window_rect_safe directly because GetWindowRect is a non-blocking
/// kernel-mode query that returns immediately even if explorer.exe is hung or unresponsive.
/// SHAppBarMessage sends a synchronous LPC message to explorer.exe's UI message loop,
/// which deadlocks the monitor thread if Explorer hangs (Event 1002).
pub fn get_taskbar_rect(taskbar_hwnd: HWND) -> Option<RECT> {
    get_window_rect_safe(taskbar_hwnd)
}

/// Get the bounding rectangle of a window
pub fn get_window_rect_safe(hwnd: HWND) -> Option<RECT> {
    // SAFETY: `rect` is a live local the call writes into; Windows validates `hwnd` and returns
    // an error for a stale or invalid handle.
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            Some(rect)
        } else {
            None
        }
    }
}

pub fn window_class_name(hwnd: HWND) -> Option<String> {
    // SAFETY: `class_name` is a live local buffer and the slice passes its true length;
    // Windows validates `hwnd` and returns 0 for a stale handle.
    unsafe {
        let mut class_name = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut class_name);
        (len > 0).then(|| String::from_utf16_lossy(&class_name[..len as usize]))
    }
}

/// Host a layered surface inside a shell-owned window. Parenting makes the
/// surface share the host's visibility and z-order instead of competing with
/// it as an independent topmost popup.
pub fn embed_as_child(hwnd: HWND, parent: HWND) {
    // SAFETY: These calls take only window handles and integer styles, no pointers; Windows
    // validates `hwnd` and `parent` and fails on stale handles.
    unsafe {
        let current_parent = GetParent(hwnd).ok();
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let new_ex_style = (ex_style | WS_EX_TOOLWINDOW.0 as i32 | WS_EX_NOACTIVATE.0 as i32)
            & !(WS_EX_TOPMOST.0 as i32);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let new_style = (style & !WS_POPUP_STYLE) | WS_CHILD_STYLE | WS_CLIPSIBLINGS_STYLE;
        // Already hosted by this parent with the hosted styles: nothing to do.
        // Rewriting the styles and forcing SWP_FRAMECHANGED on every render is
        // a window placement change each time, and Windows answers every
        // placement change by posting an unmoved WM_MOUSEMOVE to the window
        // under the pointer (apps that hide the pointer while typing then
        // show it again on every widget refresh).
        if current_parent == Some(parent) && new_ex_style == ex_style && new_style == style {
            return;
        }
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex_style);
        let _ = SetWindowLongW(hwnd, GWL_STYLE, new_style as i32);

        if current_parent != Some(parent) {
            let _ = SetParent(hwnd, Some(parent));
            // Windows 11 can leave a reparented layered surface beneath the
            // taskbar's DirectComposition visual. Rebind it once after a
            // successful parent change, never during routine positioning.
            // Desktop DirectComposition windows are not layered and must stay
            // that way. Callers present fresh pixels after positioning.
            if GetParent(hwnd).ok() == Some(parent) {
                let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
                if ex_style & WS_EX_LAYERED.0 as i32 != 0 {
                    let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style & !(WS_EX_LAYERED.0 as i32));
                    let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style);
                }
            }
        }
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Restore a shell-hosted surface to a regular top-level popup.
pub fn make_popup(hwnd: HWND, topmost: bool) {
    // SAFETY: These calls take only window handles, integer styles and coordinates, no
    // pointers; Windows validates `hwnd` and fails on a stale handle.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let detaching = style & WS_CHILD_STYLE != 0;
        let screen_rect = if detaching {
            let Some(rect) = get_window_rect_safe(hwnd) else {
                return;
            };
            Some(rect)
        } else {
            None
        };
        let restore_visibility = detaching && style & WS_VISIBLE.0 != 0;
        if restore_visibility {
            // SetParent temporarily leaves the old client coordinates in place.
            // Do not expose that intermediate position to the compositor.
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        // SetParent's documented child-to-desktop order: detach first, then
        // clear WS_CHILD. Read the style again so hiding stays in effect.
        if detaching {
            let _ = SetParent(hwnd, None);
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let new_style = (style & !WS_CHILD_STYLE & !WS_CLIPSIBLINGS_STYLE) | WS_POPUP_STYLE;
        let _ = SetWindowLongW(hwnd, GWL_STYLE, new_style as i32);

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let ex_style = if topmost {
            ex_style | WS_EX_TOPMOST.0 as i32
        } else {
            ex_style & !(WS_EX_TOPMOST.0 as i32)
        };
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style);
        let mut flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        let (x, y) = if let Some(rect) = screen_rect {
            (rect.left, rect.top)
        } else {
            flags |= SWP_NOMOVE;
            (0, 0)
        };
        if restore_visibility {
            flags |= SWP_SHOWWINDOW;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            }),
            x,
            y,
            0,
            0,
            flags,
        );
    }
}

/// Resolve Explorer's desktop rendering band. Current Windows 11 builds need
/// our layered child to be parented to Progman, below SHELLDLL_DefView but
/// above the wallpaper WorkerW. Older shells accept a child of the separate
/// top-level wallpaper WorkerW.
pub fn find_desktop_host() -> Option<DesktopHost> {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if find_child_window(hwnd, "SHELLDLL_DefView").is_some() {
            let class = wide_str("WorkerW");
            // SAFETY: `class` is a NUL-terminated wide string kept alive by a local for the call; the
            // window name is null. `hwnd` is the window EnumWindows passed to this callback.
            if let Ok(worker) = unsafe {
                FindWindowExW(
                    None,
                    Some(hwnd),
                    PCWSTR::from_raw(class.as_ptr()),
                    PCWSTR::null(),
                )
            } {
                if !worker.is_invalid() {
                    // SAFETY: This callback is only passed to EnumWindows below, whose LPARAM points to the
                    // local `top_level_worker` HWND; that local outlives the enumeration and nothing else
                    // accesses it until EnumWindows returns.
                    let result = unsafe { &mut *(lparam.0 as *mut HWND) };
                    *result = worker;
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }

    // SAFETY: IsWindow/IsWindowVisible/SendMessageTimeoutW take handles (validated by Windows,
    // so cached stale ones are harmless) and no output pointer; `progman_class` is a
    // NUL-terminated wide string held by a local. EnumWindows gets a WNDENUMPROC-shaped
    // callback and a pointer to the local `top_level_worker`, which outlives the call.
    unsafe {
        let cached = *DESKTOP_HOST
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some((parent_value, insert_after_value)) = cached {
            let parent = HWND(parent_value as *mut _);
            let insert_after = HWND(insert_after_value as *mut _);
            let sibling_is_valid =
                insert_after == HWND_BOTTOM || IsWindow(Some(insert_after)).as_bool();
            if IsWindow(Some(parent)).as_bool()
                && IsWindowVisible(parent).as_bool()
                && sibling_is_valid
            {
                return Some(DesktopHost {
                    parent,
                    insert_after,
                });
            }
        }

        let progman_class = wide_str("Progman");
        let progman = FindWindowW(PCWSTR::from_raw(progman_class.as_ptr()), PCWSTR::null())
            .ok()
            .filter(|hwnd| !hwnd.is_invalid())?;

        // Ask Explorer to create the wallpaper WorkerW on shell versions that
        // do not keep it alive until a desktop-hosted surface is requested.
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0xD),
            LPARAM(0),
            SMTO_NORMAL,
            1_000,
            None,
        );
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0xD),
            LPARAM(1),
            SMTO_NORMAL,
            1_000,
            None,
        );

        // In the raised-desktop architecture Progman has both DefView and the
        // wallpaper WorkerW as direct children. A layered child of WorkerW is
        // suppressed by its DirectComposition wallpaper surface. Instead, our
        // child must be a Progman sibling immediately below DefView; DefView is
        // mostly transparent and paints the icons above us.
        let direct_def_view = find_child_window(progman, "SHELLDLL_DefView");
        let host = if let Some(def_view) = direct_def_view {
            DesktopHost {
                parent: progman,
                insert_after: def_view,
            }
        } else {
            // Older shells move DefView under another top-level window and
            // expose a separate wallpaper WorkerW behind it.
            let mut top_level_worker = HWND::default();
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM(&mut top_level_worker as *mut _ as isize),
            );
            DesktopHost {
                parent: if top_level_worker.is_invalid() {
                    progman
                } else {
                    top_level_worker
                },
                insert_after: if top_level_worker.is_invalid() {
                    HWND_TOP
                } else {
                    HWND_BOTTOM
                },
            }
        };
        *DESKTOP_HOST
            .lock()
            .unwrap_or_else(|error| error.into_inner()) =
            Some((host.parent.0 as isize, host.insert_after.0 as isize));
        Some(host)
    }
}

/// Move the window
pub fn move_window(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    // SAFETY: MoveWindow takes no pointers; Windows validates `hwnd` and fails on a stale handle.
    unsafe {
        let _ = MoveWindow(hwnd, x, y, w, h, true);
    }
}

/// Set up a WinEvent hook for tray location changes
pub fn set_tray_event_hook(
    thread_id: u32,
    callback: unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32),
) -> Option<HWINEVENTHOOK> {
    // SAFETY: `callback` has the WINEVENTPROC signature required by the type; with
    // WINEVENT_OUTOFCONTEXT and no module handle, Windows calls it on this thread's message loop.
    unsafe {
        let hook = SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(callback),
            0,
            thread_id,
            WINEVENT_OUTOFCONTEXT,
        );
        if hook.is_invalid() {
            None
        } else {
            Some(hook)
        }
    }
}

/// Get the thread ID that owns a window
pub fn get_window_thread_id(hwnd: HWND) -> u32 {
    // SAFETY: No out pointer is passed (None); Windows validates `hwnd` and returns 0 for a
    // stale handle.
    unsafe { GetWindowThreadProcessId(hwnd, None) }
}

/// Unhook a WinEvent hook
pub fn unhook_win_event(hook: HWINEVENTHOOK) {
    // SAFETY: Takes only the hook handle; Windows validates it and fails on an already-removed
    // hook.
    unsafe {
        let _ = UnhookWinEvent(hook);
    }
}

/// Add foreground and topmost flags so dialogs opened by the background monitor
/// or updater process appear above the active dashboard and other windows.
pub fn foreground_message_box_style(style: MESSAGEBOX_STYLE) -> MESSAGEBOX_STYLE {
    style | MB_SETFOREGROUND | MB_TOPMOST
}

/// Show a Win32 message box that appears in front of the active window.
pub fn show_message_box(
    owner: Option<HWND>,
    title: &str,
    message: &str,
    style: MESSAGEBOX_STYLE,
) -> MESSAGEBOX_RESULT {
    let title_wide = wide_str(title);
    let message_wide = wide_str(message);
    // SAFETY: both strings are NUL-terminated UTF-16 buffers kept alive by locals until
    // MessageBoxW returns; `owner` is passed by value and Windows validates it.
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR::from_raw(message_wide.as_ptr()),
            PCWSTR::from_raw(title_wide.as_ptr()),
            foreground_message_box_style(style),
        )
    }
}

/// Convert a Rust string to a null-terminated wide string
pub fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests;
