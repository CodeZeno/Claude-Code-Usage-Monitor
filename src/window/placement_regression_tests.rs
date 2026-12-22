use super::*;

pub(super) fn state_for(theme: ThemeDocument, placement: PlacementOverride) -> AppState {
    AppState {
        hwnd: SendHwnd::from_hwnd(HWND::default()),
        taskbar_hwnd: None,
        tray_notify_hwnd: None,
        win_event_hook: None,
        is_dark: false,
        embedded: false,
        language_override: None,
        language: LanguageId::English,
        install_channel: InstallChannel::Portable,
        providers: ProviderSet::default(),
        show_antigravity_gemini: true,
        show_antigravity_external: true,
        crossfade_opacity: 1.0,
        accounts: Default::default(),
        data: None,
        poll_interval_ms: POLL_15_MIN,
        retry_count: 0,
        force_notify_auth_error: false,
        auth_error_paused_polling: false,
        auth_watch_mode: poller::CredentialWatchMode::ActiveSource(ProviderId::Claude),
        auth_watch_snapshot: Vec::new(),
        last_poll_ok: false,
        last_poll_failure: None,
        update_status: UpdateStatus::Idle,
        last_update_check_unix: None,
        taskbar_index: 0,
        tray_offset: placement.tray_offset,
        dragging: false,
        pending_drag: false,
        drag_start_cursor: POINT::default(),
        drag_start_origin: POINT::default(),
        drag_start_client_x: 0,
        auto_ejected: false,
        auto_ejected_for_capacity: false,
        auto_ejected_origin: None,
        auto_ejected_host: None,
        lock_taskbar: false,
        is_switching_window_style: false,
        is_snapped: false,
        placement_override: Some(placement),
        floating_card_opacity: None,
        window_state_timer_active: false,
        custom_theme_enabled: true,
        usage_countdown: false,
        use_windows_default_font: true,
        active_theme_path: None,
        active_theme: Some(theme),
        theme_clock_interval: None,
        tray_theme_uses_current_time: false,
        mirror_hwnds: Vec::new(),
        desktop_hwnds: Vec::new(),
        mouse_action_overrides: HashMap::new(),
        hovered_mouse_layer: None,
        pending_mouse_click: None,
        suppress_next_left_up: false,
    }
}

fn placement(nest: &str) -> PlacementOverride {
    PlacementOverride {
        nest: nest.into(),
        monitor_index: 0,
        monitor_device: None,
        screen_x: 0,
        screen_y: 0,
        tray_offset: 0,
        floating_host: None,
    }
}

#[test]
fn font_setting_reaches_widget_runtime() {
    let mut state = state_for(ThemeDocument::starter(), placement("taskbar"));
    assert!(theme_runtime_from_state(&state).use_windows_default_font);
    state.use_windows_default_font = false;
    assert!(!theme_runtime_from_state(&state).use_windows_default_font);
}

#[test]
fn saved_monitor_device_overrides_an_invalid_index_for_both_hosts() {
    let displays = native_interop::find_monitors();
    for (index, display) in displays.iter().enumerate() {
        let device = native_interop::monitor_device_name(display.handle)
            .expect("enumerated monitor must have a device name");
        for nest in ["taskbar", "floating"] {
            let mut saved = placement(nest);
            saved.monitor_index = usize::MAX;
            saved.monitor_device = Some(device.clone());
            saved.screen_x = display.rect.left;
            saved.screen_y = display.rect.top;
            let state = state_for(ThemeDocument::starter(), saved.clone());
            let theme = theme_with_placement(&state, false).unwrap();
            assert_eq!(theme.surfaces[0].placement.reference.display, index);
            assert_eq!(state.placement_override, Some(saved));
        }
    }
}

#[test]
fn absent_saved_monitor_preserves_the_choice_while_using_host_fallbacks() {
    for nest in ["taskbar", "floating"] {
        let mut saved = placement(nest);
        saved.monitor_index = usize::MAX;
        saved.monitor_device = Some("missing-monitor".into());
        saved.screen_x = 400;
        saved.screen_y = 300;
        let state = state_for(ThemeDocument::starter(), saved.clone());
        let fallback = theme_with_placement(&state, false).unwrap();
        let mut legacy = saved.clone();
        legacy.monitor_device = None;
        let legacy_state = state_for(ThemeDocument::starter(), legacy);
        let expected = theme_with_placement(&legacy_state, false).unwrap();
        assert_eq!(
            fallback.surfaces[0].placement,
            expected.surfaces[0].placement
        );
        assert_eq!(state.placement_override, Some(saved));
    }
}

#[test]
fn theme_selection_releases_the_previous_roots_temporary_fallback() {
    for nest in [
        SurfaceNest::Desktop,
        SurfaceNest::TrayIcon,
        SurfaceNest::Floating,
        SurfaceNest::Taskbar,
    ] {
        let mut state = ejected_state();
        let mut next = ThemeDocument::starter();
        next.id = "new-theme".into();
        next.surfaces[0].placement.nest = nest;
        next.surfaces[0].placement.offset_x = 400;
        next.surfaces[0].placement.offset_y = 300;
        next.prepare_runtime();
        let authored = next.surfaces[0].placement.clone();
        replace_active_theme(&mut state, next, Some("new-theme.json".into()));
        assert!(!state.auto_ejected);
        assert!(!state.auto_ejected_for_capacity);
        assert!(state.auto_ejected_origin.is_none());
        assert!(state.auto_ejected_host.is_none());
        assert_eq!(
            effective_theme_from_state(&state).unwrap().surfaces[0].placement,
            authored
        );
    }
}

fn ejected_state() -> AppState {
    let mut state = state_for(ThemeDocument::starter(), placement("taskbar"));
    state.placement_override = None;
    state.active_theme_path = Some("current.json".into());
    state.auto_ejected = true;
    state.auto_ejected_for_capacity = true;
    state.auto_ejected_origin = Some(POINT { x: 100, y: 100 });
    state.auto_ejected_host = Some(app_settings::FloatingHost {
        theme_id: state.active_theme.as_ref().unwrap().id.clone(),
        surface_id: "main".into(),
        width: 62,
        height: 1080,
    });
    state
}

#[test]
fn same_theme_refresh_preserves_fallback_until_the_configured_root_changes() {
    let mut state = ejected_state();
    let current = state.active_theme.clone().unwrap();
    replace_active_theme(&mut state, current.clone(), Some("current.json".into()));
    update_configured_placement(&mut state, None, 0, 0);
    assert!(state.auto_ejected && state.auto_ejected_for_capacity);
    assert_eq!(state.auto_ejected_origin.unwrap().x, 100);
    assert!(state.auto_ejected_host.is_some());
    // Editing an existing file must take effect even with the same theme id.
    let mut edited = current.clone();
    edited.surfaces[0].placement.nest = SurfaceNest::Desktop;
    replace_active_theme(&mut state, edited, Some("current.json".into()));
    assert!(!state.auto_ejected);
    let mut state = ejected_state();
    let mut edited = current.clone();
    edited.surfaces[0].placement.offset_y += 1;
    replace_active_theme(&mut state, edited, None);
    assert!(!state.auto_ejected);
    let mut state = ejected_state();
    replace_active_theme(&mut state, current, Some("duplicate-id.json".into()));
    assert!(!state.auto_ejected);
}

#[test]
fn explicit_placement_changes_take_precedence_over_temporary_fallback() {
    for nest in ["taskbar", "floating"] {
        let mut state = ejected_state();
        let mut saved = placement(nest);
        saved.screen_x = 400;
        saved.screen_y = 300;
        update_configured_placement(&mut state, Some(saved.clone()), 0, 0);
        assert!(!state.auto_ejected);
        assert_eq!(state.placement_override, Some(saved.clone()));
        // Selecting another theme retains the user's explicit placement.
        let mut next = ThemeDocument::starter();
        next.id = "new-theme".into();
        replace_active_theme(&mut state, next, None);
        assert_eq!(state.placement_override, Some(saved));
    }
    for (index, offset) in [(1, 0), (0, 50)] {
        let mut state = ejected_state();
        update_configured_placement(&mut state, None, index, offset);
        assert!(!state.auto_ejected);
    }
}

#[test]
fn taskbar_lock_restores_auto_ejection_without_discarding_dock_placement() {
    let mut saved = placement("taskbar");
    saved.screen_x = 640;
    saved.tray_offset = 80;
    let mut state = state_for(ThemeDocument::starter(), saved.clone());
    state.auto_ejected = true;
    state.auto_ejected_origin = Some(POINT { x: 640, y: 900 });
    state.auto_ejected_host = Some(app_settings::FloatingHost {
        theme_id: "classic".into(),
        surface_id: "main".into(),
        width: 1920,
        height: 46,
    });
    assert!(!clear_locked_auto_ejection(&mut state));
    assert!(state.auto_ejected);
    assert!(state.auto_ejected_origin.is_some());
    assert!(state.auto_ejected_host.is_some());

    state.lock_taskbar = true;
    assert!(clear_locked_auto_ejection(&mut state));
    assert!(!state.auto_ejected);
    assert!(state.auto_ejected_origin.is_none());
    assert!(state.auto_ejected_host.is_none());
    assert_eq!(state.placement_override, Some(saved));
    assert!(!clear_locked_auto_ejection(&mut state));
}

#[test]
fn taskbar_lock_follows_configured_host_during_drag_and_auto_ejection() {
    for nest in [
        SurfaceNest::Taskbar,
        SurfaceNest::TrayIcon,
        SurfaceNest::Desktop,
        SurfaceNest::Floating,
    ] {
        let mut theme = ThemeDocument::starter();
        theme.surfaces[0].placement.nest = nest;
        let mut state = state_for(theme, placement("taskbar"));
        state.placement_override = None;
        for locked in [false, true] {
            state.lock_taskbar = locked;
            // A drag temporarily detaches the HWND; it must retain its host policy.
            state.dragging = true;
            state.embedded = false;
            assert_eq!(
                taskbar_lock_applies(&state),
                locked && nest == SurfaceNest::Taskbar
            );
            state.dragging = false;
            state.auto_ejected = true;
            assert_eq!(
                taskbar_lock_applies(&state),
                locked && nest == SurfaceNest::Taskbar
            );
        }
    }
}

#[test]
fn taskbar_lock_respects_saved_host_overrides_and_legacy_auto_hosts() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].placement.nest = SurfaceNest::Floating;
    let mut state = state_for(theme, placement("taskbar"));
    state.lock_taskbar = true;
    assert!(taskbar_lock_applies(&state));
    state.active_theme.as_mut().unwrap().surfaces[0]
        .placement
        .nest = SurfaceNest::Taskbar;
    state.placement_override = Some(placement("floating"));
    assert!(!taskbar_lock_applies(&state));
    state.placement_override = None;
    let surface = &mut state.active_theme.as_mut().unwrap().surfaces[0];
    surface.placement.nest = SurfaceNest::Auto;
    surface.placement.reference.region = ReferenceRegion::SystemTray;
    assert!(taskbar_lock_applies(&state));
    state.active_theme.as_mut().unwrap().surfaces[0]
        .placement
        .reference
        .region = ReferenceRegion::Monitor;
    assert!(!taskbar_lock_applies(&state));
}

#[test]
fn taskbar_lock_leaves_intentional_floating_placement_unchanged() {
    let saved = placement("floating");
    let mut state = state_for(ThemeDocument::starter(), saved.clone());
    state.lock_taskbar = true;
    assert!(!taskbar_lock_applies(&state));
    assert!(!clear_locked_auto_ejection(&mut state));
    assert_eq!(state.placement_override, Some(saved));
}

#[test]
fn floating_layout_survives_restart_repeated_drags_and_auto_ejection() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].height = theme_engine::Expression("host.height".into());
    let host = app_settings::FloatingHost {
        theme_id: theme.id.clone(),
        surface_id: theme.surfaces[0].id.clone(),
        width: 1920,
        height: 46,
    };
    let mut saved = placement("floating");
    saved.floating_host = Some(host.clone());
    let saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    let mut state = state_for(theme, saved);
    for _ in 0..3 {
        let effective = effective_theme_from_state(&state).unwrap();
        let runtime = theme_runtime_for_surface(&effective, 0, theme_runtime_from_state(&state));
        assert_eq!(runtime.host_dimensions(), (1920, 46));
        assert_eq!(
            widget_frame_for_state(&state, None).height,
            scaled_theme_dimension(46, theme_surface_scale(&effective, 0))
        );
        let recaptured = floating_host_for_state(&state);
        assert_eq!(recaptured, Some(host.clone()));
        state.placement_override.as_mut().unwrap().floating_host = recaptured;
    }
    state.placement_override = Some(placement("taskbar"));
    state.auto_ejected_host = Some(host);
    state.auto_ejected = true;
    state.auto_ejected_origin = Some(POINT { x: 100, y: 100 });
    let effective = effective_theme_from_state(&state).unwrap();
    assert_eq!(
        effective.surfaces[0].placement.host_dimensions,
        Some((1920, 46))
    );
    assert!(theme_with_placement(&state, false).unwrap().surfaces[0]
        .placement
        .host_dimensions
        .is_none());
}

#[test]
fn taskbar_drop_maps_the_monitor_handle_instead_of_the_taskbar_index() {
    let displays = [
        native_interop::DisplayMonitor {
            handle: HMONITOR(std::ptr::dangling_mut()),
            primary: true,
            rect: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
        },
        native_interop::DisplayMonitor {
            handle: HMONITOR(2usize as *mut _),
            primary: false,
            rect: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080,
            },
        },
    ];
    let mut taskbars = [displays[0], displays[1]];
    taskbars.sort_by_key(|d| (d.rect.top, d.rect.left));
    assert_eq!(taskbars[0].handle, displays[1].handle);
    let index = positioning::monitor_index_for_handle(&displays, taskbars[0].handle).unwrap();
    assert_eq!(index, 1);
    assert_eq!(
        positioning::dock_placement(index, 0, 1.0, true)
            .reference
            .display,
        1
    );
    assert_eq!(
        positioning::monitor_index_for_handle(&displays, HMONITOR::default()),
        None
    );
}

#[test]
fn dock_override_replaces_authored_anchors_and_expressions_without_editing_the_theme() {
    let mut theme = ThemeDocument::starter();
    let p = &mut theme.surfaces[0].placement;
    p.nest = SurfaceNest::Floating;
    p.reference.region = ReferenceRegion::Monitor;
    p.horizontal = HorizontalAnchor::Right;
    p.vertical = VerticalAnchor::Top;
    p.offset_y = 100;
    p.offset_x_expression = Some(theme_engine::Expression("123".into()));
    p.offset_y_expression = Some(theme_engine::Expression("456".into()));
    theme.prepare_runtime();
    let authored = theme.clone();
    let state = state_for(
        theme,
        PlacementOverride {
            tray_offset: 100,
            ..placement("taskbar")
        },
    );
    let effective = effective_theme_from_state(&state).unwrap();
    let p = &effective.surfaces[0].placement;
    assert_eq!(p.reference.region, ReferenceRegion::SystemTray);
    assert_eq!(p.nest, SurfaceNest::Taskbar);
    assert_eq!(p.horizontal, HorizontalAnchor::Left);
    assert_eq!(p.surface_horizontal, Some(HorizontalAnchor::Right));
    assert_eq!(p.vertical, VerticalAnchor::Bottom);
    assert_eq!(p.offset_y, 0);
    assert!(p.offset_x_expression.is_none() && p.offset_y_expression.is_none());
    let resolved =
        theme_engine::resolve_surface_placement(&effective, 0, None, ThemeRuntime::default());
    assert_eq!((resolved.offset_x, resolved.offset_y), (p.offset_x, 0));
    assert_eq!(effective.placement, *p);
    assert_eq!(
        state.active_theme.as_ref().unwrap().surfaces[0].placement,
        authored.surfaces[0].placement
    );
    assert_eq!(
        effective.surfaces[1].placement,
        authored.surfaces[1].placement
    );
}

#[test]
fn floating_and_ejected_positions_clear_offset_expressions() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].placement.offset_x_expression =
        Some(theme_engine::Expression("99999".into()));
    theme.surfaces[0].placement.offset_y_expression =
        Some(theme_engine::Expression("99999".into()));
    let mut state = state_for(theme, placement("floating"));
    for ejected in [false, true] {
        state.auto_ejected = ejected;
        state.auto_ejected_origin = Some(POINT { x: 100, y: 100 });
        let effective = effective_theme_from_state(&state).unwrap();
        let p = &effective.surfaces[0].placement;
        assert_eq!(p.nest, SurfaceNest::Floating);
        assert!(p.offset_x_expression.is_none() && p.offset_y_expression.is_none());
        let resolved =
            theme_engine::resolve_surface_placement(&effective, 0, None, ThemeRuntime::default());
        assert_eq!(
            (resolved.offset_x, resolved.offset_y),
            (p.offset_x, p.offset_y)
        );
    }
}

#[test]
fn disconnected_monitor_positions_are_clamped_with_the_current_dpi_and_frame() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let monitor = RECT {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        };
        let theme = ThemeDocument::starter();
        let frame = positioning::widget_frame(
            &theme,
            None,
            ThemeRuntime::default().with_nest(SurfaceNest::Floating),
            scale,
        );
        for point in [POINT { x: 3000, y: 2000 }, POINT { x: -4000, y: -3000 }] {
            let offset = positioning::clamped_floating_offset(point, monitor, &frame, scale);
            let x = monitor.left + (offset.x as f64 * scale).round() as i32;
            let y = monitor.top + (offset.y as f64 * scale).round() as i32;
            assert!(x >= monitor.left && x + frame.width <= monitor.right);
            assert!(y >= monitor.top && y + frame.height <= monitor.bottom);
        }
        let tiny = RECT {
            left: 0,
            top: 0,
            right: 20,
            bottom: 20,
        };
        let point =
            positioning::clamped_floating_offset(POINT { x: 100, y: 100 }, tiny, &frame, scale);
        assert_eq!((point.x, point.y), (0, 0));
    }
    let state = state_for(
        ThemeDocument::starter(),
        PlacementOverride {
            monitor_index: usize::MAX,
            screen_x: 99999,
            screen_y: 99999,
            ..placement("floating")
        },
    );
    let effective = effective_theme_from_state(&state).unwrap();
    let displays = native_interop::find_monitors();
    let display = displays[effective.placement.reference.display];
    let runtime = theme_runtime_for_surface(&effective, 0, theme_runtime_from_state(&state));
    let scale = monitor_scale(display);
    let frame = positioning::widget_frame(&effective, None, runtime, scale);
    let rect = positioning::surface_screen_rect(
        &effective.placement,
        frame.width,
        frame.height,
        scale,
        display.rect,
        None,
        None,
    );
    assert!(rect.left >= display.rect.left && rect.right <= display.rect.right);
    assert!(rect.top >= display.rect.top && rect.bottom <= display.rect.bottom);
}

#[test]
fn redocking_waits_until_the_saved_position_has_room_and_hysteresis() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let tray = RECT {
        left: 1600,
        ..taskbar
    };
    let occupancy = collision_fixture(taskbar, Some(tray), Some(1100));
    let docked = positioning::dock_placement(0, 300, 1.0, true);
    let target =
        positioning::surface_screen_rect(&docked, 217, 46, 1.0, monitor, Some(taskbar), Some(tray));
    assert_eq!(target.left, 1083);
    assert!(occupancy.overlaps(target));
    assert!(!occupancy.can_restore(target, 0));
    assert!(!occupancy.can_restore(target, 20));
    for (app_end, can_return) in [(1083, false), (1064, false), (1063, true)] {
        let occupancy = collision_fixture(taskbar, Some(tray), Some(app_end));
        assert_eq!(occupancy.can_restore(target, 20), can_return);
    }
}

#[test]
fn visibility_timer_follows_drag_and_auto_ejection_instead_of_the_authored_theme() {
    let mut state = state_for(ThemeDocument::starter(), placement("taskbar"));
    assert!(!window_state_timer_required(&state));
    state.placement_override = Some(placement("floating"));
    assert!(window_state_timer_required(&state));
    state.placement_override = Some(placement("taskbar"));
    state.auto_ejected = true;
    state.auto_ejected_origin = Some(POINT { x: 100, y: 100 });
    assert!(window_state_timer_required(&state));
    state.auto_ejected = false;
    assert!(!window_state_timer_required(&state));
    state.active_theme.as_mut().unwrap().surfaces[1]
        .placement
        .nest = SurfaceNest::Floating;
    assert!(
        window_state_timer_required(&state),
        "a floating mirror still needs the timer"
    );
}

#[test]
fn mirror_registration_preserves_the_primary_host_and_embedding_state() {
    let mut state = state_for(ThemeDocument::starter(), placement("taskbar"));
    let primary = HWND(std::ptr::dangling_mut());
    let mirror = HWND(2usize as *mut _);
    let old_taskbar = HWND(3usize as *mut _);
    let new_taskbar = HWND(4usize as *mut _);
    state.hwnd = SendHwnd::from_hwnd(primary);
    state.taskbar_hwnd = Some(SendHwnd::from_hwnd(old_taskbar));
    state.tray_notify_hwnd = Some(SendHwnd::from_hwnd(old_taskbar));
    state.embedded = false;
    assert!(!positioning::record_primary_taskbar(
        &mut state,
        mirror,
        new_taskbar,
        None
    ));
    assert_eq!(state.taskbar_hwnd.unwrap().to_hwnd(), old_taskbar);
    assert_eq!(state.tray_notify_hwnd.unwrap().to_hwnd(), old_taskbar);
    assert!(!state.embedded);
    assert!(positioning::record_primary_taskbar(
        &mut state,
        primary,
        new_taskbar,
        None
    ));
    assert_eq!(state.taskbar_hwnd.unwrap().to_hwnd(), new_taskbar);
    assert!(state.embedded);
    assert!(state.tray_notify_hwnd.is_none());
}

#[test]
fn vertical_docking_uses_tray_top_and_a_vertical_saved_offset() {
    for left in [0, 1872, -1920] {
        let monitor = RECT {
            left: left.min(0),
            top: 0,
            right: left.max(0) + 1920,
            bottom: 1080,
        };
        let taskbar = RECT {
            left,
            top: 0,
            right: left + 48,
            bottom: 1080,
        };
        let tray = RECT {
            top: 900,
            ..taskbar
        };
        assert_eq!(
            collision_fixture(taskbar, None, None).free_slots(taskbar)[0].bottom,
            1080
        );
        let occupancy = collision_fixture(taskbar, Some(tray), Some(500));
        let slot = occupancy.free_slots(taskbar)[0];
        assert_eq!((slot.top, slot.bottom), (500, 900));
        assert!(positioning::is_taskbar_capacity_sufficient(
            taskbar, slot, 24, 100
        ));
        let placement = positioning::dock_placement(0, 200, 1.0, false);
        let target = positioning::surface_screen_rect(
            &placement,
            24,
            100,
            1.0,
            monitor,
            Some(taskbar),
            Some(tray),
        );
        assert_eq!((target.left, target.top, target.bottom), (left, 600, 700));
        assert!(!occupancy.overlaps(target));
        assert!(occupancy.can_restore(target, 20));
        let crowded = collision_fixture(taskbar, Some(tray), Some(590));
        assert!(!crowded.can_restore(target, 20));
    }
}

#[test]
fn a_taskbar_without_a_tray_anchors_at_its_trailing_edge() {
    let monitor = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let placement = positioning::dock_placement(0, 10, 1.0, true);
    let rect =
        positioning::surface_screen_rect(&placement, 217, 46, 1.0, monitor, Some(taskbar), None);
    assert_eq!((rect.left, rect.right), (-227, -10));
    assert_eq!((rect.top, rect.bottom), (1034, 1080));
}

#[test]
fn tray_movement_does_not_cause_app_collision_when_docked() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let tray = RECT {
        left: 1600,
        ..taskbar
    };
    // 500px of free space between apps and tray (apps end at 1100, tray starts at 1600)
    let occupancy = collision_fixture(taskbar, Some(tray), Some(1100));
    let docked = positioning::dock_placement(0, 0, 1.0, true);
    let target =
        positioning::surface_screen_rect(&docked, 200, 46, 1.0, monitor, Some(taskbar), Some(tray));
    assert_eq!((target.left, target.right), (1400, 1600));

    // When docked next to tray, overlaps_app_controls is false
    assert!(!occupancy.overlaps_app_controls(target));

    // When tray expands left by 50px (tray starts at 1550)
    let expanded_tray = RECT {
        left: 1550,
        ..taskbar
    };
    let occupancy_expanded = collision_fixture(taskbar, Some(expanded_tray), Some(1100));
    // Even before the widget repositions (target is still 1400..1600, overlapping expanded tray 1550..1600),
    // it does NOT collide with app controls!
    assert!(!occupancy_expanded.overlaps_app_controls(target));

    // Only when app buttons expand into the widget area (e.g. apps reach 1450)
    let crowded_occupancy = collision_fixture(taskbar, Some(expanded_tray), Some(1450));
    assert!(crowded_occupancy.overlaps_app_controls(target));
}

#[test]
fn smart_anchoring_remains_stationary_on_tray_change_and_clamps_when_pushed() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let initial_tray = RECT {
        left: 1600,
        ..taskbar
    };

    // User placed widget at fixed position x = 1200 on taskbar (width = 200)
    let taskbar_placement = positioning::taskbar_dock_placement(0, 1200, 1.0, true);

    // 1. Initial positioning: widget is at 1200..1400, tray is at 1600..1920
    let rect1 = positioning::surface_screen_rect(
        &taskbar_placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(initial_tray),
    );
    assert_eq!((rect1.left, rect1.right), (1200, 1400));

    // 2. Tray shifts left or right without reaching the widget (e.g. tray is at 1450 or 1700)
    let shifted_tray = RECT {
        left: 1450,
        ..taskbar
    };
    let rect2 = positioning::surface_screen_rect(
        &taskbar_placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(shifted_tray),
    );
    // Widget stays completely stationary at 1200!
    assert_eq!((rect2.left, rect2.right), (1200, 1400));

    // 3. Tray expands so much that it pushes the widget (tray at 1350, max_x = 1150)
    let encroaching_tray = RECT {
        left: 1350,
        ..taskbar
    };
    let rect3 = positioning::surface_screen_rect(
        &taskbar_placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(encroaching_tray),
    );
    // Protective clamp shifts widget left to 1150
    assert_eq!((rect3.left, rect3.right), (1150, 1350));

    // 4. Tray shrinks back to 1600: widget automatically returns to its original 1200 position!
    let restored_rect = positioning::surface_screen_rect(
        &taskbar_placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(initial_tray),
    );
    assert_eq!((restored_rect.left, restored_rect.right), (1200, 1400));
}

#[test]
fn smart_anchoring_tray_snapped_follows_tray_movement() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let initial_tray = RECT {
        left: 1600,
        ..taskbar
    };

    // When tray_offset == 0 (snapped to tray), dock_placement anchors to ReferenceRegion::SystemTray
    let tray_snapped = positioning::dock_placement(0, 0, 1.0, true);

    let rect1 = positioning::surface_screen_rect(
        &tray_snapped,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(initial_tray),
    );
    assert_eq!((rect1.left, rect1.right), (1400, 1600));

    // When tray moves to 1550, snapped widget moves with it to 1350..1550
    let moved_tray = RECT {
        left: 1550,
        ..taskbar
    };
    let rect2 = positioning::surface_screen_rect(
        &tray_snapped,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(moved_tray),
    );
    assert_eq!((rect2.left, rect2.right), (1350, 1550));
}

#[test]
fn smart_anchoring_vertical_taskbar_anchors_to_top_edge_and_clamps() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let vertical_taskbar = RECT {
        left: 0,
        top: 0,
        right: 60,
        bottom: 1080,
    };
    let tray = RECT {
        left: 0,
        top: 900,
        right: 60,
        bottom: 1080,
    };

    // User docked widget at top offset y = 300 on a vertical taskbar
    let placement = positioning::taskbar_dock_placement(0, 300, 1.0, false);
    let rect = positioning::surface_screen_rect(
        &placement,
        50,
        100,
        1.0,
        monitor,
        Some(vertical_taskbar),
        Some(tray),
    );
    // Top edge must be precisely at 300, not 200 (shifted by height)
    assert_eq!(rect.top, 300);
    assert_eq!(rect.bottom, 400);

    // If tray expands upward to top = 350, clamp keeps widget from overlapping tray (max_y = 350 - 100 = 250)
    let expanded_tray = RECT {
        left: 0,
        top: 350,
        right: 60,
        bottom: 1080,
    };
    let clamped = positioning::surface_screen_rect(
        &placement,
        50,
        100,
        1.0,
        monitor,
        Some(vertical_taskbar),
        Some(expanded_tray),
    );
    assert_eq!(clamped.top, 250);
    assert_eq!(clamped.bottom, 350);
}

#[test]
fn smart_anchoring_clamp_does_not_panic_when_taskbar_is_crowded_or_tiny() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        left: 0,
        top: 1032,
        right: 1920,
        bottom: 1080,
    };
    // Severe crowding: tray is at 100, widget width is 200 -> max_x = -100, which is < taskbar.left (0)
    let crowded_tray = RECT {
        left: 100,
        top: 1032,
        right: 1920,
        bottom: 1080,
    };
    let placement = positioning::taskbar_dock_placement(0, 500, 1.0, true);
    let rect = positioning::surface_screen_rect(
        &placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(crowded_tray),
    );
    // Must not panic with min > max, clamps safely to taskbar.left (0)
    assert_eq!(rect.left, 0);
}

#[test]
fn floating_taskbar_reference_is_not_clamped_to_tray() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let taskbar = RECT {
        top: 1032,
        ..monitor
    };
    let tray = RECT {
        left: 1600,
        ..taskbar
    };
    let mut placement = positioning::taskbar_dock_placement(0, 1700, 1.0, true);
    placement.nest = SurfaceNest::Floating;
    let rect = positioning::surface_screen_rect(
        &placement,
        200,
        46,
        1.0,
        monitor,
        Some(taskbar),
        Some(tray),
    );
    assert_eq!(rect.left, 1700);
}

#[test]
fn authored_taskbar_placements_keep_their_position_near_the_tray() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    for horizontal in [true, false] {
        let taskbar = if horizontal {
            RECT {
                top: 1032,
                ..monitor
            }
        } else {
            RECT {
                right: 60,
                ..monitor
            }
        };
        let tray = if horizontal {
            RECT {
                left: 1600,
                ..taskbar
            }
        } else {
            RECT {
                top: 900,
                ..taskbar
            }
        };
        // Exercise both edge alignment and the same anchors used by drag docking.
        for edge_aligned in [true, false] {
            let placement: theme_engine::Placement = serde_json::from_value(serde_json::json!({
                "reference": { "region": "taskbar", "display": 0 },
                "nest": "taskbar",
                "horizontal": if horizontal && edge_aligned { "right" } else { "left" },
                "vertical": if horizontal || edge_aligned { "bottom" } else { "top" },
                "surface_horizontal": if horizontal && edge_aligned { "right" } else { "left" },
                "surface_vertical": if horizontal || edge_aligned { "bottom" } else { "top" },
                "offset_x": if horizontal && !edge_aligned { 1720 } else { 0 },
                "offset_y": if !horizontal && !edge_aligned { 980 } else { 0 }
            }))
            .unwrap();
            for tray in [Some(tray), None] {
                let rect = positioning::surface_screen_rect(
                    &placement,
                    if horizontal { 200 } else { 50 },
                    if horizontal { 46 } else { 100 },
                    1.0,
                    monitor,
                    Some(taskbar),
                    tray,
                );
                if horizontal {
                    assert_eq!((rect.left, rect.right), (1720, 1920));
                } else {
                    assert_eq!((rect.top, rect.bottom), (980, 1080));
                }
            }
        }
    }
}

#[test]
fn drag_taskbar_clamp_is_not_saved_in_themes() {
    let dragged = positioning::taskbar_dock_placement(0, 1700, 1.0, true);
    assert!(dragged.clamp_taskbar_drag);
    let json = serde_json::to_value(&dragged).unwrap();
    assert!(json.get("clamp_taskbar_drag").is_none());
    let loaded: theme_engine::Placement = serde_json::from_value(json).unwrap();
    assert!(!loaded.clamp_taskbar_drag);
}

#[test]
fn smart_anchoring_fractional_dpi_scaling() {
    let monitor = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let taskbar = RECT {
        left: 0,
        top: 1392,
        right: 2560,
        bottom: 1440,
    };
    let tray = RECT {
        left: 2100,
        ..taskbar
    };

    // 1.25x scaling, screen offset = 1000 physical px
    let placement = positioning::taskbar_dock_placement(0, 1000, 1.25, true);
    let rect = positioning::surface_screen_rect(
        &placement,
        250,
        46,
        1.25,
        monitor,
        Some(taskbar),
        Some(tray),
    );
    assert_eq!(rect.left, 1000);
}

#[test]
fn drag_docked_widget_stays_clear_of_a_secondary_taskbar_clock() {
    // A secondary taskbar has no TrayNotifyWnd; its clock is only measured.
    let monitor = RECT {
        left: 3840,
        top: 561,
        right: 5760,
        bottom: 1641,
    };
    let taskbar = RECT {
        top: 1593,
        ..monitor
    };
    let clock = RECT {
        left: 5682,
        right: 5752,
        ..taskbar
    };
    let occupancy = collision_fixture(taskbar, Some(clock), Some(4203));
    let rect_for = |placement: &theme_engine::Placement, width, measured: Option<RECT>| {
        let tray = positioning::placement_tray_rect(placement, None, || measured);
        positioning::surface_screen_rect(placement, width, 46, 1.0, monitor, Some(taskbar), tray)
    };
    let edges = |rect: RECT| (rect.left, rect.right);

    // Dropped 1436px along the bar, where it fits beside the clock.
    let dragged = positioning::taskbar_dock_placement(1, 1436, 1.0, true);
    let measured = occupancy.reserved_extent();
    assert_eq!(measured, Some(clock));
    assert_eq!(edges(rect_for(&dragged, 310, measured)), (5276, 5586));
    // Enabling another provider widens it: it grows away from the clock.
    assert_eq!(edges(rect_for(&dragged, 502, measured)), (5180, 5682));
    // Before the first sample only the end of the bar is known.
    assert_eq!(edges(rect_for(&dragged, 502, None)), (5258, 5760));

    // A TrayNotifyWnd is used as is, without consulting the measurement.
    let tray_window = RECT {
        left: 5600,
        ..taskbar
    };
    assert_eq!(
        positioning::placement_tray_rect(&dragged, Some(tray_window), || unreachable!()),
        Some(tray_window)
    );
    // Tray-referenced placements keep anchoring to the end of the bar.
    let snapped = positioning::dock_placement(1, 0, 1.0, true);
    assert_eq!(
        positioning::placement_tray_rect(&snapped, None, || unreachable!()),
        None
    );
    assert_eq!(edges(rect_for(&snapped, 310, measured)), (5450, 5760));
}

#[test]
fn floating_flyouts_follow_primary_display_override() {
    let mut theme = theme_engine::bundled_theme("stacked-rows")
        .expect("stacked-rows is bundled")
        .expect("stacked-rows parses");

    // Add a floating surface explicitly authored on display 1 and a desktop
    // surface on display 0 to ensure only companion floating surfaces follow.
    let mut other_display_floating = theme.surfaces[1].clone();
    other_display_floating.id = "secondary-display-floating".into();
    other_display_floating.placement.reference.display = 1;
    theme.surfaces.push(other_display_floating);

    let mut desktop_companion = theme.surfaces[1].clone();
    desktop_companion.id = "desktop-companion".into();
    desktop_companion.placement.nest = SurfaceNest::Desktop;
    desktop_companion.placement.reference.region = ReferenceRegion::Monitor;
    desktop_companion.placement.reference.display = 0;
    theme.surfaces.push(desktop_companion);

    let authored_claude_popup = theme.surfaces[1].placement.clone();
    let authored_codex_popup = theme.surfaces[2].placement.clone();
    let authored_claude_tray = theme.surfaces[3].placement.clone();
    let authored_codex_tray = theme.surfaces[4].placement.clone();
    let authored_other_floating = theme.surfaces[5].placement.clone();
    let authored_desktop = theme.surfaces[6].placement.clone();

    // Move the primary widget from display 0 to display 2 (docked on taskbar).
    positioning::override_primary_placement(
        &mut theme,
        positioning::dock_placement(2, 0, 1.0, true),
    );

    assert_eq!(theme.placement.reference.display, 2);
    assert_eq!(theme.surfaces[0].placement.reference.display, 2);

    // Flyouts authored on display 0 follow to display 2 with anchors/offsets intact.
    let mut expected_claude = authored_claude_popup.clone();
    expected_claude.reference.display = 2;
    let mut expected_codex = authored_codex_popup.clone();
    expected_codex.reference.display = 2;
    assert_eq!(theme.surfaces[1].placement, expected_claude);
    assert_eq!(theme.surfaces[2].placement, expected_codex);

    // Tray icons, explicit other-display floating surfaces, and desktop surfaces stay put.
    assert_eq!(theme.surfaces[3].placement, authored_claude_tray);
    assert_eq!(theme.surfaces[4].placement, authored_codex_tray);
    assert_eq!(theme.surfaces[5].placement, authored_other_floating);
    assert_eq!(theme.surfaces[6].placement, authored_desktop);

    // A second override on the same display (as in apply_floating_position) is idempotent.
    positioning::override_primary_placement(&mut theme, positioning::floating_placement(2));
    assert_eq!(theme.surfaces[1].placement, expected_claude);
    assert_eq!(theme.surfaces[2].placement, expected_codex);
    assert_eq!(theme.surfaces[5].placement, authored_other_floating);

    // Moving back to display 0 brings the flyouts back as well.
    positioning::override_primary_placement(
        &mut theme,
        positioning::dock_placement(0, 0, 1.0, true),
    );
    assert_eq!(theme.surfaces[1].placement, authored_claude_popup);
    assert_eq!(theme.surfaces[2].placement, authored_codex_popup);
    assert_eq!(theme.surfaces[5].placement, authored_other_floating);
}

fn claude_codex_surface_rect(
    theme: &ThemeDocument,
    index: usize,
    scale: f64,
    monitor: RECT,
    taskbar: RECT,
    tray: Option<RECT>,
) -> RECT {
    let runtime = ThemeRuntime::new(true, true, false);
    let (width, height) = theme_engine::resolve_surface_content_size(theme, index, None, runtime);
    let offsets = theme_engine::resolve_surface_placement(theme, index, None, runtime);
    let mut placement = theme.surfaces[index].placement.clone();
    placement.offset_x = offsets.offset_x;
    placement.offset_y = offsets.offset_y;
    positioning::surface_screen_rect(
        &placement,
        scaled_theme_dimension(width, scale),
        scaled_theme_dimension(height, scale),
        scale,
        monitor,
        Some(taskbar),
        tray,
    )
}

#[test]
fn flyouts_stay_next_to_a_widget_moved_along_the_taskbar_or_off_it() {
    let theme = theme_engine::bundled_theme("stacked-rows")
        .expect("stacked-rows is bundled")
        .expect("stacked-rows parses");
    let codex_popup = 2;
    assert_eq!(theme.surfaces[codex_popup].id, "codex-popup");
    let monitor = RECT {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };

    for scale in [1.0, 1.5, 2.0] {
        let px = |logical: i32| (logical as f64 * scale).round() as i32;
        let taskbar = RECT {
            top: monitor.bottom - px(48),
            ..monitor
        };
        let tray_window = RECT {
            left: monitor.right - px(200),
            ..taskbar
        };
        // A secondary taskbar has no notification area.
        for tray in [Some(tray_window), None] {
            let rect_of = |theme: &ThemeDocument, index: usize| {
                claude_codex_surface_rect(theme, index, scale, monitor, taskbar, tray)
            };
            let mut authored = theme.clone();
            authored.surfaces[0].placement =
                positioning::authored_widget_placement(&theme.surfaces[0].placement, 1, false);
            let authored_widget = rect_of(&authored, 0);
            let moved_to = |placement: theme_engine::Placement| {
                let mut moved = theme.clone();
                positioning::override_primary_placement(&mut moved, placement);
                let widget = rect_of(&moved, 0);
                let flyout = positioning::WidgetMove {
                    authored: authored_widget,
                    widget,
                    stand_in_bar: None,
                }
                .apply(rect_of(&moved, codex_popup), monitor);
                (widget, flyout)
            };
            let floating_at = |x: i32, y: i32| {
                let mut placement = positioning::floating_placement(1);
                (placement.offset_x, placement.offset_y) = (x, y);
                moved_to(placement)
            };

            // Stacked Rows opens this flyout 4px inside the widget's right edge
            // and 8px above it, wherever the widget is.
            for (widget, flyout) in [
                moved_to(positioning::dock_placement(1, 0, scale, true)),
                moved_to(positioning::taskbar_dock_placement(1, px(500), scale, true)),
                floating_at(500, 480),
            ] {
                assert_eq!(flyout.right, widget.right - px(4), "{scale} {tray:?}");
                assert_eq!(flyout.bottom, widget.top - px(8), "{scale} {tray:?}");
            }

            // At the top of the monitor there is only room below the widget, and
            // at its left edge the flyout stops instead of crossing to the next one.
            let (widget, flyout) = floating_at(0, 0);
            assert_eq!(flyout.top, widget.bottom + px(8), "{scale} {tray:?}");
            assert_eq!(flyout.left, monitor.left, "{scale} {tray:?}");
        }
    }
}

#[test]
fn flyouts_open_next_to_a_floating_widget_without_a_horizontal_taskbar() {
    let theme = theme_engine::bundled_theme("stacked-rows")
        .expect("stacked-rows is bundled")
        .expect("stacked-rows parses");
    let monitor = RECT {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };
    let side_bar = RECT {
        right: monitor.left + 60,
        ..monitor
    };
    let bottom_bar = RECT {
        top: 1032,
        ..monitor
    };
    assert_eq!(
        positioning::stand_in_bar(Some(bottom_bar), monitor, 1.0),
        None
    );

    for (taskbar, scale) in [(None, 1.0), (None, 1.5), (Some(side_bar), 1.0)] {
        let px = |logical: i32| (logical as f64 * scale).round() as i32;
        let bar = positioning::stand_in_bar(taskbar, monitor, scale).unwrap();
        let mut placement = positioning::floating_placement(1);
        (placement.offset_x, placement.offset_y) = (500, 480);
        let mut moved = theme.clone();
        positioning::override_primary_placement(&mut moved, placement);
        let mut authored = theme.clone();
        authored.surfaces[0].placement =
            positioning::authored_widget_placement(&theme.surfaces[0].placement, 1, false);

        let rect_of = |theme: &ThemeDocument, index: usize| {
            claude_codex_surface_rect(theme, index, scale, monitor, bar, None)
        };
        let widget = rect_of(&moved, 0);
        let flyout = positioning::WidgetMove {
            authored: rect_of(&authored, 0),
            widget,
            stand_in_bar: Some(bar),
        }
        .apply(rect_of(&moved, 2), monitor);
        assert_eq!(flyout.right, widget.right - px(4), "{scale} {taskbar:?}");
        assert_eq!(flyout.bottom, widget.top - px(8), "{scale} {taskbar:?}");
    }
}

#[test]
fn only_flyouts_beside_the_widget_follow_it() {
    let mut theme = theme_engine::bundled_theme("stacked-rows")
        .expect("stacked-rows is bundled")
        .expect("stacked-rows parses");
    let follows = |theme: &ThemeDocument| {
        (0..theme.surfaces.len())
            .filter(|index| positioning::follows_widget(theme, *index))
            .map(|index| theme.surfaces[index].id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(follows(&theme), ["claude-popup", "codex-popup"]);

    // A panel placed against the monitor, or on another display, stands alone.
    theme.surfaces[1].placement.reference.region = ReferenceRegion::Monitor;
    theme.surfaces[2].placement.reference.display = 1;
    assert!(follows(&theme).is_empty());
}

#[test]
fn flyouts_do_not_move_while_the_widget_sits_beside_a_side_taskbar_tray() {
    let authored = theme_engine::bundled_theme("stacked-rows")
        .expect("stacked-rows is bundled")
        .expect("stacked-rows parses")
        .surfaces[0]
        .placement
        .clone();
    // Its anchors are for a horizontal bar, and would overlap a side bar's tray.
    assert_eq!(
        positioning::authored_widget_placement(&authored, 2, true),
        positioning::dock_placement(2, 0, 1.0, false)
    );
    // Anywhere else, only the display changes.
    let mut expected = authored.clone();
    expected.reference.display = 2;
    assert_eq!(
        positioning::authored_widget_placement(&authored, 2, false),
        expected
    );
}

// Fixture for the traditional leading-apps/trailing-tray arrangement. The
// production detector also supports independent groups and leading-side gaps.
fn collision_fixture(
    bounds: RECT,
    tray: Option<RECT>,
    app_end: Option<i32>,
) -> taskbar_collision::Occupancy {
    let mut occupied = Vec::new();
    if let Some(end) = app_end {
        let mut apps = bounds;
        if native_interop::is_taskbar_horizontal(bounds) {
            apps.right = end;
        } else {
            apps.bottom = end;
        }
        occupied.push(apps);
    }
    occupied.extend(tray);
    taskbar_collision::Occupancy {
        bounds,
        occupied,
        reserved: tray.into_iter().collect(),
    }
}
