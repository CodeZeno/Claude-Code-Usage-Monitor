#![allow(unsafe_code, reason = "calls Win32 APIs through the windows crate")]

use super::*;

pub(super) fn show_context_menu_document(
    hwnd: HWND,
    reference: Option<&str>,
    origin: Option<(usize, String)>,
) {
    let document = match context_menu::resolve_context_menu(reference) {
        Ok(document) => document,
        Err(error) => {
            diagnose::log(format!("context menu load failed: {error}"));
            context_menu::classic_context_menu()
        }
    };
    let language = lock_state()
        .as_ref()
        .map(|state| state.language)
        .unwrap_or_else(localization::detect_system_language);
    let data_context = context_menu_data_context(origin.as_ref());
    let mut actions = Vec::new();
    // The menu is owned by the hidden controller window, never by the surface.
    // A taskbar-hosted surface is a child of Explorer's Shell_TrayWnd, so
    // activating it or tracking a menu on it makes Explorer's taskbar the
    // foreground and owner window. While a submenu opens, the menu loop then
    // sees the foreground move to Shell_TrayWnd and ends the menu by itself
    // (FOREGROUND to Shell_TrayWnd a few ms before MENUEND, with no input).
    // The controller is a top-level window on this thread, outside Explorer's
    // window tree, so the foreground stays with this process for the whole
    // menu. The same owner serves the tray icon menu, which reaches this
    // function through the same surface handle.
    let owner = controller_for(hwnd);
    // SAFETY: `menu` is a popup menu created here, filled, tracked and destroyed in
    // this block before any other use; `point` is a live local for GetCursorPos, and
    // `owner` is a window on this thread (the controller, or the surface before the
    // controller is published), which Windows validates for SetForegroundWindow,
    // TrackPopupMenu and PostMessageW.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        append_context_menu_items(
            menu,
            &document.items,
            language,
            &data_context,
            origin.as_ref(),
            &mut actions,
        );
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        // WS_EX_NOACTIVATE only blocks activation by mouse; an explicit
        // SetForegroundWindow still activates the controller, which is what
        // TrackPopupMenu needs so that the menu closes when focus leaves it.
        let _ = SetForegroundWindow(owner);
        let selected = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            point.x,
            point.y,
            None,
            owner,
            None,
        )
        .0 as usize;
        // Posting a no-op message to the owner after TrackPopupMenu lets the
        // menu loop notice that the owner is no longer foreground once the
        // user clicks elsewhere, so the next menu does not need a second click
        // to dismiss the previous one (Microsoft's guidance for menus tracked
        // on a hidden owner window).
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if selected >= 1_000 {
            if let Some(action) = actions.get(selected - 1_000).cloned() {
                execute_context_menu_action(hwnd, action, origin);
            }
        }
    }
}

pub(super) fn context_menu_data_context(origin: Option<&(usize, String)>) -> DataContext {
    let state = lock_state();
    let Some(state) = state.as_ref() else {
        return DataContext::from_usage(None, &Canvas::default());
    };
    let mut runtime = theme_runtime_from_state(state);
    let mut canvas = Canvas::default();
    if let Some(theme) = effective_theme_from_state(state) {
        let surface_index = origin.map_or(0, |(surface_index, _)| *surface_index);
        if theme.surfaces.get(surface_index).is_some() {
            runtime = theme_runtime_for_surface(&theme, surface_index, runtime);
            let (width, height) = theme_engine::resolve_surface_content_size(
                &theme,
                surface_index,
                state.data.as_ref(),
                runtime,
            );
            canvas.width = width;
            canvas.height = height;
        }
    }
    DataContext::from_usage_with_runtime(state.data.as_ref(), &canvas, runtime)
}

unsafe fn append_context_menu_items(
    menu: HMENU,
    items: &[ContextMenuItem],
    language: LanguageId,
    context: &DataContext,
    origin: Option<&(usize, String)>,
    actions: &mut Vec<ContextMenuAction>,
) {
    for item in items {
        if !item.should_render(context) {
            continue;
        }
        match &item.kind {
            ContextMenuItemKind::Separator => {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            ContextMenuItemKind::Text => {
                let label = native_interop::wide_str(&context_menu::rendered_label(
                    language,
                    &item.label,
                    context,
                ));
                let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR::from_raw(label.as_ptr()));
            }
            ContextMenuItemKind::Submenu { items } => {
                let Ok(submenu) = CreatePopupMenu() else {
                    continue;
                };
                append_context_menu_items(submenu, items, language, context, origin, actions);
                let label = native_interop::wide_str(&context_menu::rendered_label(
                    language,
                    &item.label,
                    context,
                ));
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    submenu.0 as usize,
                    PCWSTR::from_raw(label.as_ptr()),
                );
            }
            ContextMenuItemKind::Action { action } => {
                let id = 1_000 + actions.len();
                let label = native_interop::wide_str(&context_menu::rendered_label(
                    language,
                    &item.label,
                    context,
                ));
                let flags = context_menu_action_flags(action, origin);
                let _ = AppendMenuW(menu, flags, id, PCWSTR::from_raw(label.as_ptr()));
                actions.push(action.clone());
            }
        }
    }
}

pub(super) fn context_menu_action_flags(
    action: &ContextMenuAction,
    origin: Option<&(usize, String)>,
) -> MENU_ITEM_FLAGS {
    let state = lock_state();
    let Some(state) = state.as_ref() else {
        return MENU_ITEM_FLAGS(0);
    };
    let checked = match action {
        ContextMenuAction::SetUpdateFrequency { seconds } => {
            state.poll_interval_ms == seconds.saturating_mul(1_000)
        }
        ContextMenuAction::ToggleProvider { provider } => state.providers.contains(*provider),
        ContextMenuAction::ToggleAntigravityGemini => state.show_antigravity_gemini,
        ContextMenuAction::ToggleAntigravityExternal => state.show_antigravity_external,
        ContextMenuAction::ToggleStartup => is_startup_enabled(),
        ContextMenuAction::ToggleTaskbarLock => state.lock_taskbar,
        ContextMenuAction::ToggleWidget => state
            .active_theme
            .as_ref()
            .and_then(|theme| {
                let effective = theme_engine::apply_mouse_action_overrides(
                    theme,
                    &state.mouse_action_overrides,
                );
                context_menu_widget_origin(&effective).map(|(surface_index, _)| {
                    let runtime = theme_runtime_for_surface(
                        &effective,
                        surface_index,
                        theme_runtime_from_state(state),
                    );
                    theme_engine::surface_should_render(
                        &effective,
                        surface_index,
                        state.data.as_ref(),
                        runtime,
                    )
                })
            })
            .unwrap_or(false),
        ContextMenuAction::SetLanguage { language } => {
            if language.eq_ignore_ascii_case("system") {
                state.language_override.is_none()
            } else {
                state
                    .language_override
                    .is_some_and(|current| current.code().eq_ignore_ascii_case(language))
            }
        }
        ContextMenuAction::ToggleLayerRender { target } => state
            .active_theme
            .as_ref()
            .and_then(|theme| {
                let effective = theme_engine::apply_mouse_action_overrides(
                    theme,
                    &state.mouse_action_overrides,
                );
                // STATE is already locked here. Match the action's first-surface
                // fallback without calling the helper that locks STATE again.
                let origin_surface = origin.map_or(0, |(surface_index, _)| *surface_index);
                toggle_layer_render_state(
                    &effective,
                    origin_surface,
                    target,
                    state.data.as_ref(),
                    theme_runtime_from_state(state),
                )
            })
            .unwrap_or(false),
        _ => false,
    };
    let disabled = matches!(
        action,
        ContextMenuAction::CheckForUpdates
            if matches!(state.update_status, UpdateStatus::Checking | UpdateStatus::Applying)
    ) || matches!(
        action,
        ContextMenuAction::LayerActions { .. } | ContextMenuAction::ToggleLayerRender { .. }
    ) && origin.is_none()
        && state.active_theme.is_none();
    match (checked, disabled) {
        (true, true) => MF_CHECKED | MF_GRAYED,
        (true, false) => MF_CHECKED,
        (false, true) => MF_GRAYED,
        (false, false) => MENU_ITEM_FLAGS(0),
    }
}

/// Whether a `toggle_layer_render` target currently draws, so its menu row can
/// carry a check mark. The target is a surface id, or a layer inside the
/// surface the menu was opened from, which is what the action itself toggles.
/// An unknown id has no state to report.
pub(super) fn toggle_layer_render_state(
    theme: &ThemeDocument,
    origin_surface: usize,
    target: &str,
    data: Option<&AppUsageData>,
    base_runtime: ThemeRuntime,
) -> Option<bool> {
    if let Some(surface_index) = theme
        .surfaces
        .iter()
        .position(|surface| surface.id.eq_ignore_ascii_case(target))
    {
        let runtime = theme_runtime_for_surface(theme, surface_index, base_runtime);
        return Some(theme_engine::surface_should_render(
            theme,
            surface_index,
            data,
            runtime,
        ));
    }
    let object_index = theme
        .surfaces
        .get(origin_surface)?
        .children
        .iter()
        .position(|object| object.id.eq_ignore_ascii_case(target))?;
    let runtime = theme_runtime_for_surface(theme, origin_surface, base_runtime);
    Some(
        theme_engine::resolve_object_bounds_with_runtime(
            theme,
            origin_surface,
            object_index,
            data,
            runtime,
        )
        .is_some(),
    )
}

pub(super) fn context_menu_action_origin(
    origin: Option<(usize, String)>,
) -> Option<(usize, String)> {
    if origin.is_some() {
        return origin;
    }
    lock_state().as_ref().and_then(|state| {
        state
            .active_theme
            .as_ref()
            .and_then(|theme| theme.surfaces.first())
            .map(|surface| (0, surface.id.clone()))
    })
}

pub(super) fn context_menu_widget_origin(theme: &ThemeDocument) -> Option<(usize, String)> {
    theme
        .surfaces
        .iter()
        .enumerate()
        .find(|(_, surface)| surface.placement.nest != SurfaceNest::TrayIcon)
        .map(|(index, surface)| (index, surface.id.clone()))
}

pub(super) fn execute_context_menu_action(
    hwnd: HWND,
    action: ContextMenuAction,
    origin: Option<(usize, String)>,
) {
    let static_command = match &action {
        ContextMenuAction::OpenDashboard => Some(IDM_DASHBOARD),
        ContextMenuAction::Refresh => Some(1),
        ContextMenuAction::SetUpdateFrequency { seconds } => match *seconds {
            POLL_1_MIN_SECONDS => Some(IDM_FREQ_1MIN),
            POLL_5_MIN_SECONDS => Some(IDM_FREQ_5MIN),
            POLL_15_MIN_SECONDS => Some(IDM_FREQ_15MIN),
            POLL_1_HOUR_SECONDS => Some(IDM_FREQ_1HOUR),
            _ => None,
        },
        ContextMenuAction::ToggleProvider { provider } => {
            Some(provider.descriptor().native_menu_command_id)
        }
        ContextMenuAction::ToggleAntigravityGemini => Some(IDM_PROVIDER_ANTIGRAVITY_GEMINI),
        ContextMenuAction::ToggleAntigravityExternal => Some(IDM_PROVIDER_ANTIGRAVITY_EXTERNAL),
        ContextMenuAction::ToggleStartup => Some(IDM_START_WITH_WINDOWS),
        ContextMenuAction::ToggleTaskbarLock => Some(IDM_LOCK_TASKBAR),
        ContextMenuAction::SetLanguage { language } => {
            if language.eq_ignore_ascii_case("system") {
                Some(IDM_LANG_SYSTEM)
            } else {
                LanguageId::from_code(language).map(language_menu_command_id)
            }
        }
        ContextMenuAction::CheckForUpdates => Some(IDM_VERSION_ACTION),
        ContextMenuAction::Exit => Some(2),
        ContextMenuAction::ToggleWidget
        | ContextMenuAction::LegacyResetPosition
        | ContextMenuAction::ToggleLayerRender { .. }
        | ContextMenuAction::LayerActions { .. }
        | ContextMenuAction::OpenUrl { .. } => None,
    };
    if let Some(command) = static_command {
        // SAFETY: PostMessageW carries only integer parameters here, and Windows
        // validates the controller handle, failing harmlessly if it is gone.
        unsafe {
            let _ = PostMessageW(
                Some(controller_for(hwnd)),
                WM_COMMAND,
                WPARAM(command as usize),
                LPARAM(0),
            );
        }
        return;
    }
    match action {
        ContextMenuAction::ToggleWidget => {
            let target = lock_state()
                .as_ref()
                .and_then(|state| state.active_theme.as_ref())
                .and_then(context_menu_widget_origin);
            if let Some((surface_index, root_id)) = target {
                let _ =
                    execute_mouse_action_source(surface_index, &root_id, "toggle(self, render)");
            }
        }
        ContextMenuAction::ToggleLayerRender { target } => {
            let Some((surface_index, self_id)) = context_menu_action_origin(origin) else {
                return;
            };
            let target = target.replace('\\', "\\\\").replace('"', "\\\"");
            let source = format!("toggle(\"{target}\", render)");
            let _ = execute_mouse_action_source(surface_index, &self_id, &source);
        }
        ContextMenuAction::LayerActions { actions } => {
            let Some((surface_index, self_id)) = context_menu_action_origin(origin) else {
                return;
            };
            let _ = execute_mouse_action_source(surface_index, &self_id, &actions);
        }
        ContextMenuAction::OpenUrl { url } => {
            open_web_url(hwnd, &url, "context menu URL could not be opened")
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID, GetSubMenu};

    #[test]
    fn conditional_native_rows_and_subtrees_preserve_action_ids_on_each_open() {
        let mut conditional = vec![
            ContextMenuItem::text("usage", "Weekly usage"),
            ContextMenuItem::separator("divider"),
            ContextMenuItem::action("refresh", "Refresh", ContextMenuAction::Refresh),
            ContextMenuItem::submenu(
                "provider",
                "Provider",
                vec![ContextMenuItem::action(
                    "nested",
                    "Exit",
                    ContextMenuAction::Exit,
                )],
            ),
        ];
        for item in &mut conditional {
            item.render = theme_engine::Expression("providers.codex.enabled".into());
        }
        // This row stays hidden even when its parent becomes visible.
        if let ContextMenuItemKind::Submenu { items } = &mut conditional[3].kind {
            let mut hidden = ContextMenuItem::text("hidden", "Hidden child");
            hidden.render = theme_engine::Expression("0".into());
            items.insert(0, hidden);
        }
        conditional.push(ContextMenuItem::action(
            "exit",
            "Exit",
            ContextMenuAction::Exit,
        ));
        let mut context = DataContext::from_usage(None, &Canvas::default());
        for enabled in [false, true, false] {
            context.insert("providers.codex.enabled", enabled as u8 as f64);
            let mut actions = Vec::new();
            // SAFETY: `menu` is a popup menu this test creates, queries and destroys
            // within the block; its submenus are owned by it and read before DestroyMenu.
            unsafe {
                let menu = CreatePopupMenu().unwrap();
                append_context_menu_items(
                    menu,
                    &conditional,
                    localization::detect_system_language(),
                    &context,
                    None,
                    &mut actions,
                );
                let count = GetMenuItemCount(Some(menu));
                let last_id = GetMenuItemID(menu, count - 1);
                let child_count = if enabled {
                    let submenu = GetSubMenu(menu, 3);
                    Some((GetMenuItemCount(Some(submenu)), GetMenuItemID(submenu, 0)))
                } else {
                    None
                };
                DestroyMenu(menu).unwrap();
                assert_eq!(count, if enabled { 5 } else { 1 });
                assert_eq!(last_id, if enabled { 1002 } else { 1000 });
                if enabled {
                    assert_eq!(child_count, Some((1, 1001)));
                    assert_eq!(
                        actions,
                        vec![
                            ContextMenuAction::Refresh,
                            ContextMenuAction::Exit,
                            ContextMenuAction::Exit
                        ]
                    );
                } else {
                    assert_eq!(actions, vec![ContextMenuAction::Exit]);
                }
            }
        }
    }

    #[test]
    fn a_layer_toggle_row_reports_the_layer_state_a_surface_row_already_reported() {
        let mut theme = ThemeDocument::starter();
        let runtime = ThemeRuntime::new(true, true, true);
        let surface_id = theme.surfaces[0].id.clone();
        let layer_id = theme.surfaces[0].children[0].id.clone();
        theme.surfaces[0].children[0].render = 1.0.into();
        theme.prepare_runtime();

        // A surface id keeps reporting the surface, as it always did.
        assert_eq!(
            toggle_layer_render_state(&theme, 0, &surface_id, None, runtime),
            Some(true)
        );
        // A layer id used to report nothing, leaving the row unchecked even
        // while the layer was drawing.
        assert_eq!(
            toggle_layer_render_state(&theme, 0, &layer_id, None, runtime),
            Some(true)
        );
        theme.surfaces[0].children[0].render = 0.0.into();
        theme.prepare_runtime();
        assert_eq!(
            toggle_layer_render_state(&theme, 0, &layer_id, None, runtime),
            Some(false)
        );
        // An id that matches nothing has no state to report.
        assert_eq!(
            toggle_layer_render_state(&theme, 0, "no-such-object", None, runtime),
            None
        );
    }

    #[test]
    fn layer_toggle_state_uses_origin_surface_and_live_overrides() {
        let mut theme = ThemeDocument::starter();
        let runtime = ThemeRuntime::new(true, true, true);
        let layer_id = theme.surfaces[0].children[0].id.clone();
        theme.surfaces[0].children[0].render = 1.0.into();
        let mut second = theme.surfaces[0].clone();
        second.id = "second".into();
        second.children[0].render = 0.0.into();
        theme.surfaces.push(second);
        let second_index = theme.surfaces.len() - 1;
        theme.prepare_runtime();
        assert_eq!(
            toggle_layer_render_state(&theme, second_index, &layer_id, None, runtime),
            Some(false)
        );
        let mut overrides = HashMap::new();
        theme_engine::execute_mouse_actions(
            &theme,
            0,
            &layer_id,
            "toggle(self, render)",
            None,
            runtime,
            &mut overrides,
        )
        .unwrap();
        let effective = theme_engine::apply_mouse_action_overrides(&theme, &overrides);
        assert_eq!(
            toggle_layer_render_state(&effective, 0, &layer_id.to_uppercase(), None, runtime),
            Some(false)
        );
        assert_eq!(
            toggle_layer_render_state(&theme, 0, &layer_id, None, runtime),
            Some(true)
        );
    }
}
