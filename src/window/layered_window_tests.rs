#![allow(unsafe_code, reason = "test fixtures call Win32 APIs")]

use super::*;
use std::cell::RefCell;

thread_local! {
    static LAYERED_TRANSITIONS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static FRAME_CHANGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn observe_layered_style(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_STYLECHANGED && wparam.0 as i32 == GWL_EXSTYLE.0 {
        let styles = &*(lparam.0 as *const STYLESTRUCT);
        if (styles.styleOld ^ styles.styleNew) & WS_EX_LAYERED.0 != 0 {
            LAYERED_TRANSITIONS.with(|transitions| {
                transitions
                    .borrow_mut()
                    .push(styles.styleNew & WS_EX_LAYERED.0 != 0);
            });
        }
    }
    if message == WM_WINDOWPOSCHANGING {
        let position = &*(lparam.0 as *const WINDOWPOS);
        if position.flags.contains(SWP_FRAMECHANGED) {
            FRAME_CHANGES.with(|changes| changes.set(changes.get() + 1));
        }
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

struct TestWindow(HWND);

impl TestWindow {
    fn new(ex_style: WINDOW_EX_STYLE) -> Self {
        // SAFETY: `class` is a NUL-terminated wide string that outlives both calls, the
        // WNDCLASSW is a live temporary, and observe_layered_style matches WNDPROC.
        unsafe {
            let class = native_interop::wide_str("UsageMonitorLayeredSurfaceRegression");
            let instance = GetModuleHandleW(PCWSTR::null()).unwrap();
            // Tests use private, hidden windows and never touch Explorer.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(observe_layered_style),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            });
            Self(
                CreateWindowExW(
                    ex_style | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(class.as_ptr()),
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap(),
            )
        }
    }

    fn render(&self, width: u32) {
        render_custom_window(
            self.0,
            &theme_engine::RenderedTheme {
                width,
                height: 2,
                pixels: vec![0; width as usize * 2],
                warnings: Vec::new(),
            },
            false,
        );
        // UpdateLayeredWindow applies the bitmap size. Changing it on each
        // call also verifies that presentation succeeded after reparenting.
        let rect = native_interop::get_window_rect_safe(self.0).unwrap();
        assert_eq!(rect.right - rect.left, width as i32);
        assert_eq!(rect.bottom - rect.top, 2);
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: the window was created by this test thread, which also drops it here.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn take_transitions() -> Vec<bool> {
    LAYERED_TRANSITIONS.with(|transitions| std::mem::take(&mut *transitions.borrow_mut()))
}

fn take_frame_changes() -> usize {
    FRAME_CHANGES.with(|changes| changes.replace(0))
}

#[test]
fn watchdog_tray_requests_leave_a_delayed_reposition_pending() {
    let window = TestWindow::new(WINDOW_EX_STYLE::default());
    for already_pending in [false, true] {
        if already_pending {
            schedule_tray_reposition(window.0);
        }
        // SAFETY: the window is this thread's live TestWindow, and the message carries
        // only integer parameters, so wnd_proc and KillTimer receive no pointers.
        unsafe {
            // Exercise the production message handler without touching Explorer
            // or waiting on wall-clock timing. Both paths must leave a timer.
            wnd_proc(
                window.0,
                native_interop::WM_APP_TRAY_REPOSITION,
                WPARAM(0),
                LPARAM(0),
            );
            assert!(KillTimer(Some(window.0), TIMER_TRAY_REPOSITION).is_ok());
        }
    }
}

#[test]
fn stacked_rows_flyouts_leave_the_pointer_on_the_meter() {
    let window = TestWindow::new(WS_EX_LAYERED);
    let mut theme = theme_engine::bundled_theme("stacked-rows")
        .unwrap()
        .unwrap();
    let check = |surface: &theme_engine::SceneObject, transparent: bool| {
        sync_mirror_input(window.0, surface);
        window.render(8);
        // SAFETY: the test owns this live window and reads only its extended style.
        let style = unsafe { GetWindowLongW(window.0, GWL_EXSTYLE) } as u32;
        assert_eq!(
            style & WS_EX_TRANSPARENT.0 != 0,
            transparent,
            "{}",
            surface.id
        );
        assert_ne!(style & WS_EX_LAYERED.0, 0);
        assert_ne!(style & WS_EX_NOACTIVATE.0, 0);
    };

    for id in ["claude-popup", "codex-popup"] {
        let flyout = theme.surfaces.iter_mut().find(|s| s.id == id).unwrap();
        check(flyout, true);
        // A theme switch can reuse the same HWND for an interactive surface.
        flyout.children[0].mouse_events = Some(theme_engine::MouseEvents {
            click: "show_dashboard()".into(),
            ..Default::default()
        });
        check(flyout, false);
        flyout.mouse_events = flyout.children[0].mouse_events.take();
        check(flyout, false);
        flyout.mouse_events = None;
        check(flyout, true);
        flyout.tooltip = Some(theme_engine::SurfaceTooltip::UsageSummary);
        check(flyout, false);
        flyout.tooltip = None;
        check(flyout, true);
        flyout.placement.nest = SurfaceNest::Taskbar;
        check(flyout, false);
    }
}

#[test]
fn routine_rendering_keeps_the_layered_surface_alive() {
    for ex_style in [WS_EX_LAYERED, WINDOW_EX_STYLE::default()] {
        let window = TestWindow::new(ex_style);
        take_transitions();
        window.render(2);
        assert_eq!(
            take_transitions(),
            if ex_style == WS_EX_LAYERED {
                vec![]
            } else {
                vec![true]
            }
        );
        for width in 3..6 {
            window.render(width);
            assert!(take_transitions().is_empty());
        }
    }
}

#[test]
fn docking_rebinds_layered_surface_only_when_parent_changes() {
    let first_parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let second_parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let window = TestWindow::new(WS_EX_LAYERED);
    window.render(2);
    take_transitions();

    for (index, parent) in [first_parent.0, second_parent.0, first_parent.0]
        .into_iter()
        .enumerate()
    {
        native_interop::embed_as_child(window.0, parent);
        // SAFETY: GetParent takes no pointers; the window is a live TestWindow.
        assert_eq!(unsafe { GetParent(window.0) }.unwrap(), parent);
        assert_eq!(take_transitions(), vec![false, true]);
        window.render(3 + index as u32 * 2);
        for _ in 0..3 {
            native_interop::embed_as_child(window.0, parent);
            window.render(4 + index as u32 * 2);
        }
        assert!(take_transitions().is_empty());
    }

    native_interop::make_popup(window.0, true);
    window.render(9);
    assert!(take_transitions().is_empty());
    native_interop::embed_as_child(window.0, first_parent.0);
    assert_eq!(take_transitions(), vec![false, true]);
    window.render(10);
    assert!(take_transitions().is_empty());
}

#[test]
fn reparenting_desktop_composition_windows_does_not_enable_layering() {
    let parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let window = TestWindow::new(WS_EX_NOREDIRECTIONBITMAP);
    take_transitions();
    native_interop::embed_as_child(window.0, parent.0);
    // SAFETY: GetParent takes no pointers; the window is a live TestWindow.
    assert_eq!(unsafe { GetParent(window.0) }.unwrap(), parent.0);
    assert!(take_transitions().is_empty());
    // SAFETY: GetWindowLongW only reads an integer slot of the live TestWindow.
    let ex_style = unsafe { GetWindowLongW(window.0, GWL_EXSTYLE) } as u32;
    assert_eq!(ex_style & WS_EX_LAYERED.0, 0);
    assert_ne!(ex_style & WS_EX_NOREDIRECTIONBITMAP.0, 0);
}

#[test]
fn re_embedding_a_hosted_surface_does_not_change_its_frame() {
    let parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let window = TestWindow::new(WS_EX_LAYERED);
    native_interop::embed_as_child(window.0, parent.0);
    assert!(take_frame_changes() > 0);

    // Routine renders re-embed into the same host. A frame change there is a
    // window placement change, which makes Windows post an unmoved
    // WM_MOUSEMOVE to whichever window is under the pointer.
    for _ in 0..3 {
        native_interop::embed_as_child(window.0, parent.0);
    }
    assert_eq!(take_frame_changes(), 0);

    // A surface that left the hosted form is still converted back.
    native_interop::make_popup(window.0, true);
    take_frame_changes();
    native_interop::embed_as_child(window.0, parent.0);
    assert!(take_frame_changes() > 0);
    // SAFETY: GetParent takes no pointers; the window is a live TestWindow.
    assert_eq!(unsafe { GetParent(window.0) }.unwrap(), parent.0);
}

#[test]
fn hosted_placement_detects_real_moves_resizes_and_z_order_changes() {
    let parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let window = TestWindow::new(WS_EX_LAYERED);
    let sibling = TestWindow::new(WS_EX_LAYERED);
    let origin = POINT { x: 23, y: 17 };
    // SAFETY: all handles are live TestWindows owned by this thread; SetWindowPos takes
    // no pointers, and hosted_child_is_placed only needs valid window handles.
    unsafe {
        // A displaced host verifies conversion from screen to client coordinates.
        SetWindowPos(
            parent.0,
            None,
            -200,
            100,
            200,
            100,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
        native_interop::embed_as_child(window.0, parent.0);
        SetWindowPos(
            window.0,
            Some(HWND_TOP),
            origin.x,
            origin.y,
            30,
            20,
            SWP_NOACTIVATE,
        )
        .unwrap();
        assert!(positioning::hosted_child_is_placed(
            window.0, parent.0, origin, 30, 20
        ));
        assert!(!positioning::hosted_child_is_placed(
            window.0,
            parent.0,
            POINT { x: 24, y: 17 },
            30,
            20
        ));
        assert!(!positioning::hosted_child_is_placed(
            window.0, parent.0, origin, 31, 20
        ));
        assert!(!positioning::hosted_child_is_placed(
            window.0, parent.0, origin, 30, 21
        ));
        native_interop::embed_as_child(sibling.0, parent.0);
        assert!(!positioning::hosted_child_is_placed(
            window.0, parent.0, origin, 30, 20
        ));
        SetWindowPos(
            window.0,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .unwrap();
        assert!(positioning::hosted_child_is_placed(
            window.0, parent.0, origin, 30, 20
        ));
    }
}

#[test]
fn re_embedding_repairs_styles_even_when_the_parent_matches() {
    let parent = TestWindow::new(WINDOW_EX_STYLE::default());
    let window = TestWindow::new(WS_EX_LAYERED);
    native_interop::embed_as_child(window.0, parent.0);
    // SAFETY: Get/SetWindowLongW only touch the integer GWL_STYLE slot of a live
    // TestWindow owned by this thread.
    unsafe {
        let style = GetWindowLongW(window.0, GWL_STYLE);
        SetWindowLongW(window.0, GWL_STYLE, style & !(WS_CLIPSIBLINGS.0 as i32));
    }
    take_frame_changes();
    native_interop::embed_as_child(window.0, parent.0);
    assert!(take_frame_changes() > 0);
    assert_ne!(
        // SAFETY: GetWindowLongW only reads an integer slot of the live TestWindow.
        unsafe { GetWindowLongW(window.0, GWL_STYLE) } as u32 & WS_CLIPSIBLINGS.0,
        0
    );
}
