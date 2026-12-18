use super::*;

#[test]
fn account_bindings_validate_without_live_credentials_or_usage() {
    let mut theme = ThemeDocument::starter();
    theme.id = "account-validation-test".into();
    theme.surfaces[0].render = Expression("accounts.codex.account_1.available".into());
    let text = theme.surfaces[0]
        .children
        .iter_mut()
        .find_map(|object| {
            if let SceneContent::Text { template, .. } = &mut object.content {
                Some(template)
            } else {
                None
            }
        })
        .unwrap();
    *text = "{accounts.codex.account_1.name} {codex.account.name} {accounts.claude.work.weekly.percentage:0}%".into();
    let errors = theme.validate();
    assert!(errors.is_empty(), "{errors:?}");
    let json = serde_json::to_string(&theme).unwrap();
    let reloaded: ThemeDocument = serde_json::from_str(&json).unwrap();
    assert!(reloaded.validate().is_empty());

    let context = DataContext::from_usage(None, &Canvas::default());
    assert_eq!(context.get("accounts.codex.account_1.available"), Some(0.0));
    assert_eq!(
        format_template("{accounts.codex.account_1.weekly:usage_line}", &context),
        "--"
    );
    assert_eq!(
        format_template(
            "{accounts.codex.account_1.name}/{codex.account.name}",
            &context
        ),
        "/"
    );
    for invalid in [
        "accounts.codex.work.weekly.percentge",
        "accounts.cursor.work.weekly.percentage",
        "accounts.codex..available",
    ] {
        assert!(evaluate(invalid, &context).is_err(), "{invalid}");
    }
}

#[test]
fn normalized_account_ids_keep_theme_values_independent() {
    use crate::accounts::{AccountProfile, ProviderAccounts};
    use crate::models::{AccountUsage, UsageData, UsageSection};
    let mut configured = ProviderAccounts {
        profiles: ["Work", "work"]
            .into_iter()
            .map(|id| AccountProfile {
                id: id.into(),
                name: id.into(),
                config_dir: format!("C:/review/{id}"),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    configured.normalize();
    let mut data = AppUsageData::default();
    for (profile, percentage) in configured.profiles.iter().cloned().zip([25.0, 80.0]) {
        data.accounts.push(AccountUsage {
            provider: ProviderId::Codex,
            profile,
            source_signature: "fixture".into(),
            source_path: None,
            selected: false,
            error: None,
            usage: Some(UsageData {
                weekly: UsageSection {
                    available: true,
                    percentage,
                    resets_at: None,
                },
                ..Default::default()
            }),
        });
    }
    let context = DataContext::from_usage(Some(&data), &Canvas::default());
    for (profile, expected) in configured.profiles.iter().zip([25.0, 80.0]) {
        assert_eq!(
            context.get(&format!("accounts.codex.{}.weekly.percentage", profile.id)),
            Some(expected)
        );
    }
    // Removal and startup use the same typed defaults, including countdown.
    let empty = DataContext::from_usage_with_runtime(
        None,
        &Canvas::default(),
        ThemeRuntime::default().with_countdown(true),
    );
    assert_eq!(empty.get("accounts.codex.Work.weekly.display"), Some(100.0));
    assert_eq!(empty.get_string("accounts.codex.Work.name"), Some(""));
}

#[test]
fn named_account_bindings_show_independent_usage_and_errors() {
    use crate::accounts::{AccountProfile, AccountSettings};
    use crate::models::{AccountUsage, UsageData, UsageSection};
    let personal = AccountProfile {
        id: "personal".into(),
        name: "Personal".into(),
        config_dir: "C:\\personal".into(),
        ..Default::default()
    };
    let work = AccountProfile {
        id: "work".into(),
        name: "Work".into(),
        config_dir: "C:\\work".into(),
        ..Default::default()
    };
    let mut settings = AccountSettings::default();
    settings.codex.profiles = vec![personal.clone(), work.clone()];
    settings.codex.selected = "work".into();
    let mut data = AppUsageData::default();
    data.accounts = vec![
        AccountUsage {
            provider: ProviderId::Codex,
            profile: personal,
            source_signature: "fixture".into(),
            source_path: None,
            selected: false,
            usage: Some(UsageData {
                weekly: UsageSection {
                    available: true,
                    percentage: 25.0,
                    resets_at: None,
                },
                ..Default::default()
            }),
            error: None,
        },
        AccountUsage {
            provider: ProviderId::Codex,
            profile: work,
            source_signature: "fixture".into(),
            source_path: None,
            selected: false,
            usage: None,
            error: Some(crate::poller::PollError::AuthRequired),
        },
    ];
    data.select_accounts(&settings);
    let context = DataContext::from_usage_with_runtime(
        Some(&data),
        &Canvas::default(),
        ThemeRuntime::default()
            .with_poll_state(false, true)
            .with_countdown(true),
    );
    assert_eq!(format_template("{codex.account.name}", &context), "Work");
    assert_eq!(
        format_template("{accounts.codex.personal.name}", &context),
        "Personal"
    );
    assert_eq!(
        format_template(
            "{accounts.codex.personal.weekly.display:usage_line}",
            &context
        ),
        "75%"
    );
    assert_eq!(
        format_template("{accounts.codex.work.weekly:usage_badge}", &context),
        "!"
    );
    assert_eq!(format_template("{codex.weekly:usage_badge}", &context), "!");
    assert_eq!(
        evaluate("accounts.codex.personal.weekly.percentage", &context).unwrap(),
        25.0
    );
    assert_eq!(
        evaluate("accounts.codex.work.selected", &context).unwrap(),
        1.0
    );
    assert!(
        !data.is_empty(),
        "a healthy unselected account still has usable data"
    );
    data.accounts[1].error = None;
    let waiting = DataContext::from_usage_with_runtime(
        Some(&data),
        &Canvas::default(),
        ThemeRuntime::default().with_poll_state(true, false),
    );
    assert_eq!(
        format_template("{accounts.codex.work.weekly:usage_badge}", &waiting),
        "--"
    );
}

#[test]
fn managed_asset_paths_stay_inside_the_asset_directory() {
    assert_eq!(managed_asset_file_name("assets/logo.png"), Some("logo.png"));
    assert_eq!(managed_asset_file_name("logo.png"), None);
    assert_eq!(managed_asset_file_name("assets/../logo.png"), None);
    assert_eq!(managed_asset_file_name("assets/folder/logo.png"), None);
    assert_eq!(managed_asset_file_name("assets\\logo.png"), None);
}

#[test]
fn theme_asset_usage_includes_roots_and_child_layers() {
    let mut theme = ThemeDocument::starter();
    let path = "assets/logo.png".to_string();
    theme.surfaces[0].background = LayerBackground::Image {
        path: path.clone(),
        fit: ImageFit::Contain,
    };
    theme.surfaces[0].children[0].background = LayerBackground::Image {
        path: path.clone(),
        fit: ImageFit::Contain,
    };
    assert_eq!(theme_asset_usage(&theme, &path), 2);
    assert_eq!(theme_asset_usage(&theme, "assets/other.png"), 0);
}

#[test]
fn removing_an_asset_clears_root_and_child_layer_references() {
    let mut theme = ThemeDocument::starter();
    let path = "assets/logo.png";
    theme.surfaces[0].background = LayerBackground::Image {
        path: path.into(),
        fit: ImageFit::Contain,
    };
    theme.surfaces[0].children[0].background = LayerBackground::Image {
        path: path.into(),
        fit: ImageFit::Contain,
    };

    assert_eq!(remove_asset_references(&mut theme, path), 2);
    assert!(matches!(
        theme.surfaces[0].background,
        LayerBackground::None
    ));
    assert!(matches!(
        theme.surfaces[0].children[0].background,
        LayerBackground::None
    ));
}

#[test]
fn legacy_image_content_becomes_an_image_background_without_tint() {
    let object: SceneObject = serde_json::from_value(serde_json::json!({
        "id": "legacy-image",
        "name": "Legacy image",
        "content": {
            "type": "image",
            "path": "assets/logo.png",
            "fit": "cover",
            "tint": { "color": "#80FF0000" }
        }
    }))
    .unwrap();
    assert!(matches!(object.content, SceneContent::None));
    assert!(matches!(
        &object.background,
        LayerBackground::Image { path, fit }
            if path == "assets/logo.png" && *fit == ImageFit::Cover
    ));

    let encoded = serde_json::to_value(&object).unwrap();
    assert_eq!(encoded["background"]["type"], "image");
    assert_eq!(encoded["content"]["type"], "none");
    assert!(encoded.get("tint").is_none());
    assert!(encoded["background"].get("tint").is_none());
}

#[test]
fn legacy_shape_content_becomes_layer_appearance() {
    let object: SceneObject = serde_json::from_value(serde_json::json!({
        "id": "legacy-shape",
        "name": "Legacy shape",
        "content": {
            "type": "shape",
            "shape": "rectangle",
            "fill": { "color": "#FF123456" },
            "stroke": { "color": { "color": "#FFFFFFFF" }, "width": "2" },
            "corner_radius": "8"
        }
    }))
    .unwrap();
    assert!(matches!(object.content, SceneContent::None));
    assert!(matches!(
        &object.background,
        LayerBackground::Colour { colour } if colour.color == "#FF123456"
    ));
    assert_eq!(object.border.as_ref().unwrap().width.0, "2");
    assert_eq!(object.corner_radius.0, "8");
}

#[test]
fn rounded_background_clip_masks_image_corners() {
    let mut pixels = vec![0xFFFF_FFFF; 100];
    clip_to_rounded_rectangle(&mut pixels, 10, 10, 5.0);
    assert!((pixels[0] >> 24) < 255);
    assert_eq!(pixels[5 * 10 + 5] >> 24, 255);
}

#[test]
fn rounded_stroke_preserves_partial_coverage_on_its_inner_curve() {
    let mut pixels = vec![0; 20 * 20];
    stroke_rounded_rectangle(
        &mut pixels,
        20,
        20,
        Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
        10.0,
        3.0,
    );

    let inner_curve_alpha = pixels[4 * 20 + 5] >> 24;
    assert!(
        (1..255).contains(&inner_curve_alpha),
        "inner curve should be antialiased, got alpha {inner_curve_alpha}"
    );
}

#[test]
fn gradient_angles_run_clockwise_from_left_to_right() {
    let black = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    let white = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    let mut horizontal = vec![0; 3];
    fill_linear_gradient(&mut horizontal, 3, 1, black, white, 0.0);
    assert_eq!(horizontal[0], 0xFF00_0000);
    assert_eq!(horizontal[2], 0xFFFF_FFFF);

    let mut vertical = vec![0; 3];
    fill_linear_gradient(&mut vertical, 1, 3, black, white, 90.0);
    assert_eq!(vertical[0], 0xFF00_0000);
    assert_eq!(vertical[2], 0xFFFF_FFFF);
}

#[test]
fn gradient_background_round_trips() {
    let mut object = SceneObject::object("gradient", "Gradient");
    object.background = LayerBackground::Gradient {
        start: Paint::new("#FF0000FF"),
        end: Paint::new("#0000FFFF"),
        angle: Expression("45".into()),
    };
    let encoded = serde_json::to_value(&object).unwrap();
    assert_eq!(encoded["background"]["type"], "gradient");
    let decoded: SceneObject = serde_json::from_value(encoded).unwrap();
    assert!(matches!(
        decoded.background,
        LayerBackground::Gradient { start, end, angle }
            if start.color == "#FF0000FF"
                && end.color == "#0000FFFF"
                && angle.0 == "45"
    ));
}

#[test]
fn text_mask_preserves_solid_pixels_and_reduces_antialiased_edges() {
    assert_eq!(
        text_mask_coverage(0x0000_0000, FontRendering::Antialiased, 1.4),
        0.0
    );
    assert_eq!(
        text_mask_coverage(0x00FF_FFFF, FontRendering::Antialiased, 1.4),
        1.0
    );

    let raw_midpoint = 128.0 / 255.0;
    let corrected_midpoint = text_mask_coverage(0x0080_8080, FontRendering::Antialiased, 1.4);
    assert!(corrected_midpoint > 0.0);
    assert!(corrected_midpoint < raw_midpoint);

    assert_eq!(
        text_mask_coverage(0x0080_8080, FontRendering::Aliased, 4.0),
        1.0
    );
    let clear_type_subpixel = text_mask_coverage(0x00FF_0000, FontRendering::ClearType, 1.0);
    assert!((clear_type_subpixel - (1.0 / 3.0)).abs() < 0.001);
    assert!(
        text_mask_coverage(0x0080_8080, FontRendering::Antialiased, 2.0)
            < text_mask_coverage(0x0080_8080, FontRendering::Antialiased, 1.0)
    );
}

#[test]
fn expressions_support_data_math_and_functions() {
    let mut context = DataContext::default();
    context.insert("claude.session.percentage", 73.4);
    context.insert("this.gap", 4.0);
    context.insert("parent.width", 320.0);
    assert_eq!(
        evaluate("clamp(claude.session.percentage * 2, 0, 100)", &context).unwrap(),
        100.0
    );
    assert_eq!(evaluate("round((73.4 + 2.6) / 2)", &context).unwrap(), 38.0);
    assert_eq!(
        evaluate(
            "if(claude.session.percentage >= 70 && claude.session.percentage < 80, 1, 0)",
            &context
        )
        .unwrap(),
        1.0
    );
    assert_eq!(evaluate("lerp(10, 20, 0.25)", &context).unwrap(), 12.5);
    assert_eq!(evaluate("get(this, gap)", &context).unwrap(), 4.0);
    assert_eq!(evaluate("get(this.gap)", &context).unwrap(), 4.0);
    assert_eq!(evaluate("get(self, gap)", &context).unwrap(), 4.0);
    assert_eq!(evaluate("get(parent, width)", &context).unwrap(), 320.0);
    assert!(evaluate("get(this, missing)", &context)
        .unwrap_err()
        .contains("this.missing"));
    let context = DataContext::from_usage(None, &Canvas::default());
    assert_eq!(evaluate("true", &context).unwrap(), 1.0);
    assert_eq!(evaluate("false", &context).unwrap(), 0.0);
}

#[test]
fn layer_width_can_get_its_own_resolved_gap() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    let mut row = SceneObject::object("days", "Days");
    row.gap = 4.0.into();
    row.width = Expression("8 * 24 + 7 * get(this, gap)".into());
    row.height = 24.0.into();
    surface.children = vec![row];

    assert!(theme.validate().is_empty(), "{:?}", theme.validate());
    let (width, height) = resolve_surface_size(&theme, 0, None, ThemeRuntime::default());
    let surface = &theme.surfaces[0];
    let canvas = Canvas {
        width,
        width_expression: Some(surface.width.clone()),
        height,
        height_expression: Some(surface.height.clone()),
        background: surface.background.canvas_paint(),
    };
    let (layers, warnings) = resolve_objects_for(
        surface,
        &canvas,
        &surface.children,
        None,
        ThemeRuntime::default(),
    );

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(layers[0].width, 220.0);
    assert_eq!(layers[0].gap, 4.0);
}

#[test]
fn host_dimensions_are_available_to_root_size_expressions() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].width = Expression("host.width".into());
    theme.surfaces[0].height = Expression("min(46, host.height)".into());
    let runtime = ThemeRuntime::default().with_host_dimensions(220, 30);

    assert_eq!(resolve_surface_size(&theme, 0, None, runtime), (220, 30));
    let rendered = render_theme_surface_with_runtime_at_scale(&theme, 0, None, runtime, 1.25);
    assert_eq!((rendered.width, rendered.height), (275, 38));
    assert!(rendered.warnings.is_empty());
}

#[test]
fn templates_apply_numeric_character_formats() {
    let mut context = DataContext::default();
    context.insert("claude.session.percentage", 73.45);
    context.insert("reset", 4.75 * 86_400.0);
    assert_eq!(
        format_template("Used {claude.session.percentage:0.0}%", &context),
        "Used 73.5%"
    );
    assert_eq!(format_template("{reset:duration_short}", &context), "5d");
}

#[test]
fn duration_short_precision_scale_and_half_steps() {
    let mut context = DataContext::default();
    context.insert_string("i18n.day_suffix", "д");
    context.insert_string("i18n.hour_suffix", "ч");
    context.insert_string("i18n.minute_suffix", "м");
    context.insert_string("i18n.second_suffix", "с");
    context.insert_string("i18n.now", "сейчас");

    let check = |secs: f64, expected: &str, ctx: &DataContext| {
        let mut c = ctx.clone();
        c.insert("val", secs);
        assert_eq!(format_template("{val:duration_short}", &c), expected);
    };

    // Minutes under 1 hour (< 3600s)
    check(3580.0, "59м", &context); // 59m 40s must clamp to 59m, never 60m
    check(3300.0, "55м", &context);
    check(2700.0, "45м", &context);
    check(900.0, "15м", &context);
    check(60.0, "1м", &context);

    // Hours under 10 hours (1h .. 10h): 0.5 step rounding with dot
    check(3600.0, "1ч", &context);
    check(3900.0, "1ч", &context); // 1h 05m -> 1ч
    check(5400.0, "1.5ч", &context); // 1h 30m -> 1.5ч
    check(7800.0, "2ч", &context); // 2h 10m -> 2ч
    check(9300.0, "2.5ч", &context); // 2h 35m -> 2.5ч
    check(10500.0, "3ч", &context); // 2h 55m -> 3ч
    check(34200.0, "9.5ч", &context); // 9h 30m -> 9.5ч

    // Hours >= 10 hours: integer math rounding
    check(36000.0, "10ч", &context);
    check(43200.0, "12ч", &context);
    check(66300.0, "18ч", &context); // 18h 25m -> 18ч
    check(85500.0, "1д", &context); // 23h 45m -> rolls over to 1д

    // Days < 10 days: 0.5 step rounding with dot
    check(86400.0, "1д", &context);
    check(129600.0, "1.5д", &context); // 1d 12h -> 1.5д
    check(216000.0, "2.5д", &context); // 2d 12h -> 2.5д
    check(532800.0, "6д", &context); // 6d 4h -> strictly 6д
    check(565200.0, "6.5д", &context); // 6d 13h -> 6.5д
    check(604800.0, "7д", &context); // 7d -> 7д

    // Days >= 10 days: integer math rounding
    check(892800.0, "10д", &context); // 10d 8h -> 10д
    check(1036800.0, "12д", &context); // 12d -> 12д

    // Seconds and now
    check(45.0, "45с", &context);
    check(0.0, "сейчас", &context);
}

#[test]
fn duration_short_rounding_boundaries_and_extreme_values() {
    let mut context = DataContext::default();
    for (seconds, expected) in [
        (-1.0, "now"),
        (59.0, "59s"),
        (60.0, "1m"),
        (89.0, "1m"),
        (90.0, "2m"),
        (3599.0, "59m"),
        (3600.0, "1h"),
        (4499.0, "1h"),
        (4500.0, "1.5h"),
        (35099.0, "9.5h"),
        (35100.0, "10h"),
        (36000.0, "10h"),
        (37799.0, "10h"),
        (37800.0, "11h"),
        (84599.0, "23h"),
        (84600.0, "1d"),
        (86399.0, "1d"),
        (86400.0, "1d"),
        (107999.0, "1d"),
        (108000.0, "1.5d"),
        (842399.0, "9.5d"),
        (842400.0, "10d"),
        (864000.0, "10d"),
        (907199.0, "10d"),
        (907200.0, "11d"),
        (u64::MAX as f64, "213503982334601d"),
        (f64::MAX, "213503982334601d"),
    ] {
        context.insert("reset", seconds);
        assert_eq!(
            format_template("{reset:duration_short}", &context),
            expected,
            "seconds = {seconds}"
        );
    }
}

#[test]
fn text_templates_allow_if_to_return_quoted_strings() {
    let mut context = DataContext::default();
    context.insert("weekday", 1.0);
    assert_eq!(
        format_template(
            r#"{if(weekday == 0, "Mo", if(weekday == 1, "Tu", "We"))}"#,
            &context,
        ),
        "Tu"
    );
    assert_eq!(
        format_template(r#"{if("Mo" == "Mo", 'Monday', 'Other')}"#, &context),
        "Monday"
    );
    assert_eq!(
        format_template(r#"{if(weekday == 1, "Day: 1", "Day: 2")}"#, &context,),
        "Day: 1"
    );
    assert!(validate_template(
        r#"{if(weekday == 0, "Mo", if(weekday == 1, "Tu", "We"))}"#,
        &context,
    )
    .is_empty());
}

#[test]
fn text_templates_can_select_weekdays_from_a_reset_epoch() {
    let mut context = DataContext::default();
    // Seven days before this reset is Monday, 5 January 1970 in UTC+10.
    context.insert("codex.weekly.reset.unix", 950_400.0);
    let day = "(floor((codex.weekly.reset.unix - 604800 + 36000) / 86400) + 3) % 7";
    let template = format!(
        "{{if({day} == 0, \"Mo\", if({day} == 1, \"Tu\", if({day} == 2, \"We\", if({day} == 3, \"Th\", if({day} == 4, \"Fr\", if({day} == 5, \"Sa\", \"Su\"))))))}}"
    );
    assert_eq!(format_template(&template, &context), "Mo");
}

#[test]
fn timestamps_support_localized_and_iso_date_time_formats() {
    let mut context = DataContext::default();
    context.insert_string("i18n.locale", "en-US");
    // Monday, 5 January 1970 at 13:04:09 UTC.
    context.insert("timestamp", 392_649.0);
    assert_eq!(format_template("{timestamp:utc_weekday_2}", &context), "Mo");
    assert_eq!(
        format_template("{timestamp:utc_weekday_short}", &context),
        "Mon"
    );
    assert_eq!(
        format_template("{timestamp:utc_month_long}", &context),
        "January"
    );
    assert_eq!(
        format_template("{timestamp:utc_iso_datetime}", &context),
        "1970-01-05T13:04:09Z"
    );
    assert_eq!(
        format_template("{timestamp:utc_time_24}", &context),
        "13:04"
    );
    for format in [
        "weekday_2",
        "weekday_short",
        "weekday_long",
        "day",
        "day_2",
        "month",
        "month_2",
        "month_short",
        "month_long",
        "year_2",
        "year",
        "date_short",
        "date_long",
        "time_short",
        "time_seconds",
        "time_24",
        "time_24_seconds",
        "time_12",
        "time_12_seconds",
        "am_pm",
        "datetime_short",
        "datetime_long",
        "iso_date",
        "iso_time",
        "iso_datetime",
    ] {
        let template = format!("{{timestamp:utc_{format}}}");
        let rendered = format_template(&template, &context);
        assert!(!rendered.is_empty() && rendered != "--", "{format}");
    }
}

#[test]
fn current_time_components_are_available_to_expressions() {
    let context = DataContext::from_usage(None, &Canvas::default());
    assert!(context.get("time.now.unix").unwrap_or(0.0) > 1_700_000_000.0);
    assert!(matches!(context.get("time.local.weekday"), Some(0.0..=6.0)));
    assert!(matches!(context.get("time.local.hour"), Some(0.0..=23.0)));
    assert!(matches!(context.get("time.utc.month"), Some(1.0..=12.0)));
}

#[test]
fn themes_report_when_they_need_live_clock_refreshes() {
    let mut theme = ThemeDocument::starter();
    assert_eq!(theme.current_time_refresh_interval(), None);
    theme.surfaces[0].content = SceneContent::Text {
        template: "{time.now.unix:time_24}".into(),
        font_family: default_font_family(),
        font_size: default_font_size(),
        weight: FontWeight::default(),
        rendering: FontRendering::default(),
        contrast: default_font_contrast(),
        align: TextAlign::default(),
        color: default_text_paint(),
    };
    assert_eq!(
        theme.current_time_refresh_interval(),
        Some(std::time::Duration::from_secs(60))
    );

    let set_template = |theme: &mut ThemeDocument, value: &str| {
        let SceneContent::Text { template, .. } = &mut theme.surfaces[0].content else {
            unreachable!();
        };
        *template = value.into();
    };
    set_template(&mut theme, "{time.now.unix:time_24_seconds}");
    assert_eq!(
        theme.current_time_refresh_interval(),
        Some(std::time::Duration::from_secs(1))
    );

    set_template(&mut theme, "{time.local.minute:0}");
    assert_eq!(
        theme.current_time_refresh_interval(),
        Some(std::time::Duration::from_secs(60))
    );

    set_template(&mut theme, "{time.utc.second:0}");
    assert_eq!(
        theme.current_time_refresh_interval(),
        Some(std::time::Duration::from_secs(1))
    );
}

#[test]
fn numeric_expressions_reject_string_results() {
    let context = DataContext::from_usage(None, &Canvas::default());
    assert_eq!(
        evaluate(r#"if(true, "Mo", "Tu")"#, &context).unwrap_err(),
        "Expected a number, found text"
    );
}

#[test]
fn application_version_is_available_to_templates_and_numeric_expressions() {
    let context = DataContext::from_usage(None, &Canvas::default());
    assert_eq!(
        format_template("v{app.version}", &context),
        format!("v{}", env!("CARGO_PKG_VERSION"))
    );
    let major = env!("CARGO_PKG_VERSION")
        .split('.')
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    assert_eq!(evaluate("app.version.major", &context).unwrap(), major);
}

#[test]
fn usage_lines_handle_loading_errors_missing_resets_and_language() {
    let canvas = Canvas::default();
    let loading = DataContext::from_usage_with_runtime(
        None,
        &canvas,
        ThemeRuntime::default()
            .with_poll_state(false, false)
            .with_language(LanguageId::from_code("nl").unwrap()),
    );
    assert_eq!(format_template("{i18n.session_window}", &loading), "5u");
    assert_eq!(
        format_template("{claude.session:usage_line}", &loading),
        "--"
    );
    assert_eq!(
        format_template("{claude.session:usage_badge}", &loading),
        "--"
    );

    let failed = DataContext::from_usage_with_runtime(
        None,
        &canvas,
        ThemeRuntime::default().with_poll_state(false, true),
    );
    assert_eq!(format_template("{claude.session:usage_line}", &failed), "!");
    assert_eq!(
        format_template("{claude.session:usage_badge}", &failed),
        "!"
    );

    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        crate::models::UsageData {
            limits: Vec::new(),
            session: crate::models::UsageSection {
                available: true,
                percentage: 25.0,
                resets_at: None,
            },
            weekly: crate::models::UsageSection::default(),
            weekly_label: None,
            monthly: None,
            credits: None,
            stale: false,
            ..Default::default()
        },
    )]);
    let ready = DataContext::from_usage_with_runtime(
        Some(&usage),
        &canvas,
        ThemeRuntime::default().with_language(LanguageId::from_code("ko").unwrap()),
    );
    assert_eq!(
        format_template("{claude.session:usage_line}", &ready),
        "25%"
    );
    assert_eq!(
        format_template("{claude.session:usage_badge}", &ready),
        "25%"
    );
    assert_eq!(
        format_template("{reset:duration_short}", &{
            let mut context = ready.clone();
            context.insert("reset", 3_600.0);
            context
        }),
        "1시간"
    );
    assert_eq!(format_template("{codex.session:usage_line}", &ready), "!");
}

#[test]
fn classic_hover_summary_survives_theme_round_trips_and_is_opt_in() {
    let theme = ThemeDocument::starter();
    assert_eq!(
        theme.surfaces[0].tooltip,
        Some(SurfaceTooltip::UsageSummary)
    );
    let json = serde_json::to_string(&theme).unwrap();
    let reloaded: ThemeDocument = serde_json::from_str(&json).unwrap();
    assert_eq!(
        reloaded.surfaces[0].tooltip,
        Some(SurfaceTooltip::UsageSummary)
    );
    let legacy: SceneObject = serde_json::from_str(r#"{"id":"old","name":"Old theme"}"#).unwrap();
    assert_eq!(legacy.tooltip, None);
    assert!(!serde_json::to_string(&legacy).unwrap().contains("tooltip"));
    assert!(theme
        .surfaces
        .iter()
        .skip(1)
        .all(|surface| surface.tooltip.is_none()));
}

#[test]
fn built_in_themes_hide_absent_claude_sessions_and_keep_weekly_and_fable_limits() {
    use crate::models::{UsageData, UsageLimit, UsageSection};

    for (id, source) in BUILTIN_THEME_SOURCES {
        // Stacked Rows names its rows differently; see its own test.
        if *id == STACKED_ROWS_THEME_ID {
            continue;
        }
        let theme: ThemeDocument = serde_json::from_str(source).unwrap();
        for session_available in [false, true] {
            let usage = AppUsageData::from_iter([(
                ProviderId::Claude,
                UsageData {
                    session: UsageSection {
                        available: session_available,
                        // An idle session is still a real quota when reported.
                        percentage: 0.0,
                        resets_at: None,
                    },
                    weekly: UsageSection {
                        available: true,
                        percentage: 26.0,
                        resets_at: None,
                    },
                    limits: vec![UsageLimit {
                        key: "weekly_scoped_fable".into(),
                        kind: "weekly_scoped".into(),
                        label: "Fable".into(),
                        model: Some("Fable".into()),
                        is_active: true,
                        usage: UsageSection {
                            available: true,
                            percentage: 43.0,
                            resets_at: None,
                        },
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )]);
            for countdown in [false, true] {
                let runtime = ThemeRuntime::new(true, false, false).with_countdown(countdown);
                let (width, height) = resolve_surface_size(&theme, 0, Some(&usage), runtime);
                let canvas = Canvas {
                    width,
                    height,
                    ..Default::default()
                };
                let mut context =
                    DataContext::from_usage_with_runtime(Some(&usage), &canvas, runtime);
                for dark in [false, true] {
                    context.insert("system.dark", dark as u8 as f64);
                    let mut session_layers = 0;
                    let mut weekly_layers = 0;
                    let mut fable_layers = 0;
                    for object in &theme.surfaces[0].children {
                        let visible = evaluate(&object.render.0, &context).unwrap() != 0.0;
                        if object.id.starts_with("claude-session-") {
                            if !session_available {
                                assert!(!visible, "{}: {}", theme.id, object.id);
                            }
                            session_layers += visible as usize;
                        } else if object.id.starts_with("claude-weekly-") {
                            weekly_layers += visible as usize;
                        } else if object.id.starts_with("fable-weekly-") {
                            fable_layers += visible as usize;
                        }
                    }
                    assert_eq!(session_layers, if session_available { 2 } else { 0 });
                    assert_eq!(weekly_layers, 2);
                    if theme.id != CLASSIC_VERTICAL_THEME_ID {
                        assert_eq!(fable_layers, 2);
                    }
                }
            }
        }
    }
}

#[test]
fn built_in_themes_hide_absent_but_not_idle_codex_sessions() {
    use crate::models::{UsageData, UsageSection};

    for (id, source) in BUILTIN_THEME_SOURCES {
        if *id == STACKED_ROWS_THEME_ID {
            continue;
        }
        let theme: ThemeDocument = serde_json::from_str(source).unwrap();
        let surface = &theme.surfaces[0];
        for available in [false, true] {
            let usage = AppUsageData::from_iter([(
                ProviderId::Codex,
                UsageData {
                    session: UsageSection {
                        available,
                        ..Default::default()
                    },
                    weekly: UsageSection {
                        available: true,
                        percentage: 26.0,
                        resets_at: None,
                    },
                    ..Default::default()
                },
            )]);
            for countdown in [false, true] {
                let runtime = ThemeRuntime::new(false, true, false)
                    .with_host_dimensions(62, 1440)
                    .with_countdown(countdown);
                let (width, height) = resolve_surface_size(&theme, 0, Some(&usage), runtime);
                let canvas = Canvas {
                    width,
                    height,
                    ..Default::default()
                };
                let (objects, warnings) =
                    resolve_objects_for(surface, &canvas, &surface.children, Some(&usage), runtime);
                assert!(warnings.is_empty(), "{warnings:?}");
                let layers = |prefix: &str| {
                    objects
                        .iter()
                        .filter(|o| o.source.id.starts_with(prefix))
                        .count()
                };
                assert_eq!(
                    layers("codex-session-"),
                    if available { 2 } else { 0 },
                    "{id}"
                );
                assert_eq!(layers("codex-weekly-"), 2, "{id}");
                if *id == CLASSIC_THEME_ID {
                    assert_eq!(layers("session-label"), usize::from(available));
                    let y = |name| objects.iter().find(|o| o.source.id == name).unwrap().y;
                    assert_eq!(y("weekly-label"), y("codex-weekly-segments"));
                    assert_eq!(y("weekly-label"), y("codex-weekly-value"));
                } else if *id == COMPACT_FLUENT_QUAD_THEME_ID {
                    let center = |name| {
                        let layer = objects.iter().find(|o| o.source.id == name).unwrap();
                        layer.y + layer.height / 2.0
                    };
                    let weekly = center("codex-weekly-segments");
                    assert_eq!(weekly, center("codex-weekly-value"));
                    if available {
                        assert!(center("codex-session-segments") < weekly);
                    } else {
                        assert!((weekly - f64::from(height) / 2.0).abs() <= 0.5);
                    }
                }
            }
        }
    }
}

#[test]
fn classic_stacks_weekly_and_fable_without_a_claude_session() {
    use crate::models::{UsageData, UsageLimit, UsageSection};

    let mut usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        UsageData {
            weekly: UsageSection {
                available: true,
                ..Default::default()
            },
            limits: vec![UsageLimit {
                key: "weekly_scoped_fable".into(),
                kind: "weekly_scoped".into(),
                label: "Fable".into(),
                model: Some("Fable".into()),
                model_id: None,
                scope: None,
                is_active: true,
                usage: UsageSection {
                    available: true,
                    percentage: 43.0,
                    resets_at: None,
                },
            }],
            ..Default::default()
        },
    )]);
    let theme = ThemeDocument::starter();
    let surface = &theme.surfaces[0];

    for session_available in [false, true] {
        let mut claude = usage.get(ProviderId::Claude).unwrap().clone();
        claude.session.available = session_available;
        usage.insert(ProviderId::Claude, claude);
        // Cover every provider count and isolate the two wider slots.
        let layouts = (1..=ProviderId::ALL.len())
            .map(|count| ProviderSet::from_enabled(ProviderId::ALL.into_iter().take(count)))
            .chain(
                [ProviderId::Cursor, ProviderId::OpenCode]
                    .map(|other| ProviderSet::from_enabled([ProviderId::Claude, other])),
            );
        for providers in layouts {
            let provider_count = providers.len();
            let runtime = ThemeRuntime::from_providers(providers);
            let (width, height) = resolve_surface_size(&theme, 0, Some(&usage), runtime);
            let canvas = Canvas {
                width,
                height,
                ..Default::default()
            };
            let (objects, warnings) =
                resolve_objects_for(surface, &canvas, &surface.children, Some(&usage), runtime);
            assert!(warnings.is_empty(), "{warnings:?}");
            let find = |prefix: &str| objects.iter().find(|o| o.source.id.starts_with(prefix));
            let stacked = !session_available;
            let weekly_y = if stacked { 5.0 } else { 28.0 };

            assert_eq!(
                find("session-label").is_some(),
                session_available || provider_count > 1
            );
            assert_eq!(find("claude-session-segments").is_some(), session_available);
            assert_eq!(find("claude-window-label").is_some(), stacked);
            assert_eq!(find("fable-window-label").is_some(), stacked);

            let weekly_bar = find("claude-weekly-segments").unwrap();
            let weekly_value = find("claude-weekly-value").unwrap();
            let fable_bar = find("fable-weekly-segments").unwrap();
            let fable_value = find("fable-weekly-value").unwrap();
            assert_eq!(weekly_bar.y, weekly_y);
            assert_eq!(weekly_value.y, weekly_y);
            assert_eq!(fable_bar.y, if stacked { 28.0 } else { 5.0 });
            assert_eq!(fable_value.y, 28.0);
            if stacked {
                let claude_label = find("claude-window-label").unwrap();
                let fable_label = find("fable-window-label").unwrap();
                assert_eq!(claude_label.x, fable_label.x);
                assert_eq!(claude_label.y, weekly_bar.y);
                assert_eq!(fable_label.y, fable_bar.y);
                assert_eq!(weekly_bar.x, fable_bar.x);
                assert_eq!(weekly_bar.width, fable_bar.width);
                assert_eq!(weekly_value.x, fable_value.x);
                assert!(fable_value.x + fable_value.width <= f64::from(width));

                for provider in objects
                    .iter()
                    .filter(|object| object.source.parent.as_deref() == Some("provider-row"))
                {
                    assert!(provider.x + provider.width <= claude_label.x);
                }
                if provider_count == 1 {
                    assert_eq!(width, 245);
                    assert!(find("weekly-label").is_none());
                } else if provider_count == 2 && providers.contains(ProviderId::Codex) {
                    let codex_session = find("codex-session-segments").unwrap();
                    let codex_weekly = find("codex-weekly-segments").unwrap();
                    assert_eq!(codex_session.x, 41.0);
                    assert_eq!(codex_session.x, codex_weekly.x);
                    assert_eq!(find("session-label").unwrap().y, codex_session.y);
                    assert_eq!(find("weekly-label").unwrap().y, codex_weekly.y);
                }
            } else {
                assert!(fable_bar.x >= weekly_value.x + weekly_value.width);
            }
        }
    }
}

#[test]
fn horizontal_fable_columns_follow_claude_visibility_and_usage_direction() {
    use crate::models::{UsageData, UsageLimit, UsageSection};

    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        UsageData {
            limits: vec![UsageLimit {
                key: "weekly_scoped_fable".into(),
                kind: "weekly_scoped".into(),
                model: Some("Fable".into()),
                usage: UsageSection {
                    available: true,
                    percentage: 43.0,
                    resets_at: None,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
    )]);
    for theme in [
        ThemeDocument::starter(),
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap(),
    ] {
        let surface = &theme.surfaces[0];
        let fable_index = surface
            .children
            .iter()
            .position(|object| object.id == "fable-provider")
            .unwrap();
        let disabled = ThemeRuntime::new(false, true, false);
        assert_eq!(
            resolve_surface_size(&theme, 0, Some(&usage), disabled),
            resolve_surface_size(&theme, 0, None, disabled),
            "{} must not reserve Fable space when Claude is disabled",
            theme.name
        );
        assert!(
            resolve_object_bounds_with_runtime(&theme, 0, fable_index, Some(&usage), disabled)
                .is_none()
        );
        for (countdown, percentage, text) in [(false, 43.0, "Fable 43%"), (true, 57.0, "Fable 57%")]
        {
            let runtime = ThemeRuntime::from_providers(ProviderSet::from_enabled(ProviderId::ALL))
                .with_countdown(countdown);
            let (width, height) = resolve_surface_size(&theme, 0, Some(&usage), runtime);
            let canvas = Canvas {
                width,
                height,
                ..Default::default()
            };
            let mut context = DataContext::from_usage_with_runtime(Some(&usage), &canvas, runtime);
            for dark in [false, true] {
                context.insert("system.dark", dark as u8 as f64);
                for object in surface
                    .children
                    .iter()
                    .filter(|object| object.parent.as_deref() == Some("fable-provider"))
                    .filter(|object| evaluate(&object.render.0, &context).unwrap() != 0.0)
                {
                    match &object.content {
                        SceneContent::Progress { value, .. } => {
                            assert_eq!(evaluate(&value.0, &context).unwrap(), percentage);
                        }
                        SceneContent::Text { template, .. } => {
                            assert_eq!(format_template(template, &context), text);
                        }
                        _ => panic!("unexpected Fable content"),
                    }
                }
            }
            for (index, object) in surface.children.iter().enumerate() {
                if object.parent.as_deref() != Some("provider-row") {
                    continue;
                }
                let (x, y, w, h) =
                    resolve_object_bounds_with_runtime(&theme, 0, index, Some(&usage), runtime)
                        .unwrap();
                assert!(x >= 0.0 && x + w <= width as f64, "{}", object.id);
                assert!(y >= 0.0 && y + h <= height as f64, "{}", object.id);
            }
            let rendered = render_theme_surface_with_runtime(&theme, 0, Some(&usage), runtime);
            assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        }
    }
}

#[test]
fn openrouter_uncapped_usage_keeps_dollars_and_hides_missing_limits() {
    let data = AppUsageData::from_iter([(
        ProviderId::OpenRouter,
        crate::models::UsageData {
            openrouter: Some(Box::new(crate::models::OpenRouterSpend {
                daily: Some(1.25),
                ..Default::default()
            })),
            ..Default::default()
        },
    )]);
    let runtime = ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::OpenRouter]))
        .with_poll_state(true, false);
    let ctx = DataContext::from_usage_with_runtime(Some(&data), &Canvas::default(), runtime);
    assert_eq!(
        format_template("${openrouter.usd.daily:0.00}", &ctx),
        "$1.25"
    );
    assert_eq!(ctx.get("openrouter.usd.weekly.available"), Some(0.0));
    let theme = ThemeDocument::starter();
    for id in [
        "session-label",
        "weekly-label",
        "openrouter-pool-value",
        "openrouter-pool-segments",
    ] {
        let index = theme.surfaces[0]
            .children
            .iter()
            .position(|layer| layer.id == id)
            .unwrap();
        assert!(
            resolve_object_bounds_with_runtime(&theme, 0, index, Some(&data), runtime).is_none(),
            "{id}"
        );
    }
    assert_eq!(
        format_template("{openrouter.weekly.display:usage_line}", &ctx),
        "--"
    );
}

#[test]
fn starter_theme_round_trips_and_validates() {
    let theme = ThemeDocument::starter();
    assert!(theme.validate().is_empty());
    let segments = theme.surfaces[0]
        .children
        .iter()
        .filter_map(|object| match object.content {
            SceneContent::Progress { segments, .. } => Some(segments),
            _ => None,
        })
        .collect::<Vec<_>>();
    // Each Classic progress layer carries its light-mode colours, so the
    // 1.4.9 palette follows the taskbar mode from one layer: six providers
    // over two windows, plus Grok, Copilot, Mistral and OpenRouter, which fill only the
    // long-window row, plus a credit overlay on that row for the three
    // providers that report credits, plus the eight-segment Fable layer.
    assert_eq!(segments, [vec![10; 6 * 2 + 4 + 3], vec![8; 1]].concat());
    assert!(theme.surfaces[0]
        .children
        .iter()
        .any(|object| object.id == "provider-row"
            && object.layout == ChildLayout::Row
            && matches!(object.content, SceneContent::None)));
    let json = serde_json::to_string(&theme).unwrap();
    assert!(json.contains("\"render\""));
    assert!(json.contains("\"visibility\""));
    assert!(!json.contains("visible_when"));
    assert!(!json.contains("clip_contents"));
    let decoded: ThemeDocument = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.surfaces.len(), theme.surfaces.len());
    assert_eq!(
        decoded.surfaces[0].children.len(),
        theme.surfaces[0].children.len()
    );
}

#[test]
fn schema_only_serializes_placement_fields_for_the_relevant_level() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].placement.reference = ReferenceTarget {
        region: ReferenceRegion::Monitor,
        display: 1,
    };
    let json = serde_json::to_value(&theme).unwrap();
    let root = &json["surfaces"][0];
    assert!(root.get("parent").is_none());
    assert!(root.get("anchor").is_none());
    assert!(root.get("x").is_none());
    assert!(root.get("y").is_none());
    assert!(root.get("locked").is_none());
    assert!(root.get("locked_expression").is_none());
    assert_eq!(root["placement"]["reference"]["region"], "monitor");
    assert_eq!(root["placement"]["reference"]["display"], 1);
    assert!(root["placement"].get("anchor").is_none());
    assert!(root["placement"].get("monitor").is_none());
    assert!(root["placement"].get("duplicate_on_all_monitors").is_none());
    assert!(root["placement"]
        .get("click_through_transparent_pixels")
        .is_none());
    assert!(root.get("clip_children").is_none());
    let child = &root["children"][0];
    assert!(child.get("placement").is_none());
    assert!(child.get("locked").is_none());
    assert!(child.get("width").is_some());
    assert!(child.get("content").is_some());
}

#[test]
fn generated_studio_defaults_are_replaceable_but_named_user_themes_are_not() {
    let mut theme = ThemeDocument::starter();
    theme.id = "midnight-glass".into();
    theme.name = "Midnight Glass".into();
    assert!(theme.is_obsolete_studio_starter());
    theme.name = "My Midnight Glass".into();
    assert!(!theme.is_obsolete_studio_starter());
}

#[test]
fn colors_support_rgb_and_rgba() {
    assert_eq!(
        parse_color("#112233"),
        Some(Rgba {
            r: 0x11,
            g: 0x22,
            b: 0x33,
            a: 255
        })
    );
    assert_eq!(
        parse_color("#11223380"),
        Some(Rgba {
            r: 0x11,
            g: 0x22,
            b: 0x33,
            a: 0x80
        })
    );
}

#[test]
fn paints_use_their_light_colour_only_in_light_mode() {
    let mut context = DataContext::from_usage_with_runtime(
        None,
        &Canvas::default(),
        ThemeRuntime::new(true, true, false),
    );
    let opaque = |r, g, b| Rgba { r, g, b, a: 255 };

    let single = Paint::new("#112233");
    let split = Paint {
        light_color: Some("#445566".into()),
        ..Paint::new("#112233")
    };
    for (dark, expected) in [
        (1.0, opaque(0x11, 0x22, 0x33)),
        (0.0, opaque(0x44, 0x55, 0x66)),
    ] {
        context.insert("system.dark", dark);
        assert_eq!(single.resolve(&context), opaque(0x11, 0x22, 0x33));
        assert_eq!(split.resolve(&context), expected);
    }

    // One colour serializes as before, so existing themes are unchanged.
    let encoded = serde_json::to_value(&single).unwrap();
    assert!(encoded.get("light_color").is_none());
    let decoded: Paint = serde_json::from_value(serde_json::to_value(&split).unwrap()).unwrap();
    assert_eq!(decoded.light_color.as_deref(), Some("#445566"));

    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].background = LayerBackground::Colour {
        colour: Paint {
            light_color: Some("not a colour".into()),
            ..Paint::new("#112233")
        },
    };
    assert!(theme
        .validate()
        .iter()
        .any(|error| error.contains("light_color") && error.contains("not a colour")));
}

#[test]
fn custom_themes_with_separate_dark_and_light_layers_still_render() {
    // Themes written before light-mode colours existed draw one layer per
    // appearance gated on `system.dark`; they must keep rendering exactly as
    // a single layer that carries both colours.
    let layer = |id: &str, render: &str, fill: serde_json::Value| -> SceneObject {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "width": "20",
            "height": "10",
            "render": render,
            "content": { "type": "shape", "shape": "rectangle", "fill": fill }
        }))
        .unwrap()
    };
    let mut separate = ThemeDocument::starter();
    separate.surfaces[0].children = vec![
        layer(
            "bar-dark",
            "system.dark",
            serde_json::json!({ "color": "#D97757FF" }),
        ),
        layer(
            "bar-light",
            "1 - system.dark",
            serde_json::json!({ "color": "#1A5FB4FF" }),
        ),
    ];
    let mut combined = ThemeDocument::starter();
    combined.surfaces[0].children = vec![layer(
        "bar",
        "1",
        serde_json::json!({ "color": "#D97757FF", "light_color": "#1A5FB4FF" }),
    )];
    assert!(separate.validate().is_empty(), "{:?}", separate.validate());
    assert!(combined.validate().is_empty(), "{:?}", combined.validate());

    let runtime = ThemeRuntime::new(true, true, false);
    let render = |theme: &ThemeDocument, dark: bool| {
        crate::theme::with_dark_mode(dark, || {
            render_theme_surface_with_runtime(theme, 0, None, runtime).pixels
        })
    };
    for dark in [true, false] {
        assert_eq!(
            render(&separate, dark),
            render(&combined, dark),
            "dark = {dark}"
        );
    }
    assert_ne!(render(&separate, true), render(&separate, false));

    // The built-in themes use light-mode colours rather than duplicate layers.
    for (id, source) in BUILTIN_THEME_SOURCES {
        assert!(
            !source.contains("system.dark"),
            "{id} gates layers on system.dark"
        );
        assert!(
            source.contains("light_color"),
            "{id} has no light-mode colours"
        );
    }
}

#[test]
fn provider_marks_draw_the_brand_glyph_and_reject_unknown_providers() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].children = vec![serde_json::from_value(serde_json::json!({
        "id": "logo",
        "name": "Logo",
        "width": "24",
        "height": "24",
        "content": {
            "type": "provider_mark",
            "provider": "codex",
            "color": { "color": "#FFFFFFFF", "light_color": "#1A1A1AFF" }
        }
    }))
    .unwrap()];
    assert!(theme.validate().is_empty(), "{:?}", theme.validate());
    let set_provider = |theme: &mut ThemeDocument, key: &str| {
        let SceneContent::ProviderMark { provider, .. } =
            &mut theme.surfaces[0].children[0].content
        else {
            unreachable!();
        };
        *provider = key.into();
    };
    // GDI draws these, and it finds no glyph in a font it takes for a symbol
    // font, so every mark is checked through the theme renderer.
    for provider in ProviderId::ALL {
        set_provider(&mut theme, provider.descriptor().key);
        let rendered = render_theme_surface_with_runtime(
            &theme,
            0,
            None,
            ThemeRuntime::new(true, true, false),
        );
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        let logo = |x: usize, y: usize| rendered.pixels[y * rendered.width as usize + x];
        let drawn = (0..24)
            .flat_map(|y| (0..24).map(move |x| (x, y)))
            .filter(|(x, y)| logo(*x, *y) >> 24 > 0)
            .count();
        assert!(drawn > 100, "the {provider:?} mark drew {drawn} pixels");
        assert!(
            (24..rendered.width as usize).all(|x| logo(x, 12) >> 24 == 0),
            "the {provider:?} mark stays inside its layer"
        );
    }

    set_provider(&mut theme, "nobody");
    assert!(theme
        .validate()
        .iter()
        .any(|error| error.contains("'nobody' is not a provider key")));
}

#[test]
fn theme_schema_does_not_serialize_descriptions() {
    let source = serde_json::json!({
        "schema_version": THEME_SCHEMA_VERSION,
        "id": "without-description",
        "name": "Without description",
        "description": "This legacy field should be ignored",
        "surfaces": serde_json::to_value(ThemeDocument::starter().surfaces).unwrap(),
    });
    let theme: ThemeDocument = serde_json::from_value(source).unwrap();
    assert!(serde_json::to_value(theme)
        .unwrap()
        .get("description")
        .is_none());
}

#[test]
fn reset_stats_and_duration_formats_are_available_to_every_provider() {
    let reset = std::time::SystemTime::now() + std::time::Duration::from_secs(5_430);
    let usage = crate::models::AppUsageData::from_iter([(
        ProviderId::Claude,
        crate::models::UsageData {
            limits: Vec::new(),
            session: crate::models::UsageSection {
                available: true,
                percentage: 25.0,
                resets_at: Some(reset),
            },
            weekly: crate::models::UsageSection::default(),
            weekly_label: None,
            monthly: None,
            credits: None,
            stale: false,
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage(Some(&usage), &Canvas::default());
    assert!(evaluate("claude.session.reset.seconds", &context).unwrap() > 5_400.0);
    assert_eq!(
        format_template("{claude.session.reset.seconds:duration}", &context),
        "1h 30m"
    );
    assert_eq!(evaluate("codex.available", &context).unwrap(), 0.0);
}

#[test]
fn provider_specific_long_window_labels_are_available_to_templates() {
    let usage = crate::models::AppUsageData::from_iter([(
        ProviderId::OpenCode,
        crate::models::UsageData {
            weekly_label: Some("30d".into()),
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage(Some(&usage), &Canvas::default());
    assert_eq!(format_template("{opencode.weekly.label}", &context), "30d");
    assert_eq!(format_template("{claude.weekly.label}", &context), "7d");
}

#[test]
fn provider_specific_session_window_labels_are_available_to_templates() {
    // Cursor reports a seven-day included-usage window rather than the default
    // five-hour session, so themes can show the real period length.
    let usage = crate::models::AppUsageData::from_iter([(
        ProviderId::Cursor,
        crate::models::UsageData {
            session_label: Some("7d".into()),
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage(Some(&usage), &Canvas::default());
    assert_eq!(format_template("{cursor.session.label}", &context), "7d");
    assert_eq!(format_template("{claude.session.label}", &context), "5h");
    let localized = DataContext::from_usage_with_runtime(
        Some(&usage),
        &Canvas::default(),
        ThemeRuntime::default().with_language(LanguageId::from_code("nl").unwrap()),
    );
    assert_eq!(format_template("{cursor.session.label}", &localized), "7d");
    assert_eq!(format_template("{claude.session.label}", &localized), "5u");
}

#[test]
fn opencode_monthly_window_is_available_to_templates_when_present() {
    let reset = std::time::SystemTime::now() + std::time::Duration::from_secs(1_713_621);
    let usage = crate::models::AppUsageData::from_iter([(
        ProviderId::OpenCode,
        crate::models::UsageData {
            weekly_label: Some("30d".into()),
            monthly: Some(crate::models::UsageSection {
                available: true,
                percentage: 43.0,
                resets_at: Some(reset),
            }),
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage(Some(&usage), &Canvas::default());
    assert_eq!(
        evaluate("opencode.monthly.percentage", &context).unwrap(),
        43.0
    );
    assert_eq!(
        evaluate("opencode.monthly.remaining", &context).unwrap(),
        57.0
    );
    assert_eq!(
        evaluate("opencode.monthly.available", &context).unwrap(),
        1.0
    );
    assert_eq!(format_template("{opencode.monthly.label}", &context), "30d");
    assert_eq!(
        format_template("{opencode.monthly.percentage:0.0}%", &context),
        "43.0%"
    );
    assert!(evaluate("opencode.monthly.reset.seconds", &context).unwrap() > 1_713_600.0);
    // Providers without a monthly window expose safe zeros and an availability flag.
    assert_eq!(evaluate("claude.monthly.available", &context).unwrap(), 0.0);
    assert_eq!(
        evaluate("claude.monthly.percentage", &context).unwrap(),
        0.0
    );
}

#[test]
fn starter_theme_renders_transparent_pixels_at_declared_size() {
    let theme = ThemeDocument::starter();
    let absent = render_theme(&theme, None);
    assert!((30..139).all(|x| absent.pixels[10 * absent.width as usize + x] >> 24 == 0));
    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        crate::models::UsageData {
            session: crate::models::UsageSection {
                available: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )]);
    let rendered = render_theme(&theme, Some(&usage));
    assert_eq!((rendered.width, rendered.height), (217, 46));
    assert_eq!(rendered.pixels.len(), 217 * 46);
    assert!(rendered.pixels.iter().any(|pixel| pixel >> 24 > 0));
    assert_eq!(rendered.pixels[0] >> 24, 0);
    let track_alpha = (30..139)
        .map(|x| rendered.pixels[10 * rendered.width as usize + x] >> 24)
        .collect::<Vec<_>>();
    assert!(track_alpha.iter().filter(|alpha| **alpha == 0).count() >= 9);
    assert!(track_alpha.iter().filter(|alpha| **alpha > 0).count() >= 70);
    assert!(rendered.warnings.is_empty());
}

#[test]
fn empty_text_output_is_a_safe_noop() {
    let mut pixels = vec![0x7F12_3456; 16];
    let original = pixels.clone();
    render_text_mask(
        &mut pixels,
        4,
        4,
        "",
        "Segoe UI",
        12.0,
        400,
        FontRendering::Antialiased,
        1.0,
        TextAlign::Left,
        Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
    );
    assert_eq!(pixels, original);
}

#[test]
fn font_override_bypasses_wider_theme_fonts_without_changing_default_rendering() {
    for scale in [1.0_f64, 1.25, 1.5, 1.75, 2.0] {
        let render = |family: &str, windows_default: bool, width: f64| {
            let mut theme = ThemeDocument::starter();
            let mut root = SceneObject::object("font-check", "Font check");
            root.width = width.into();
            root.height = 13.0.into();
            root.content = SceneContent::Text {
                template: "13% · 4.5h".into(),
                font_family: family.into(),
                font_size: 12.0.into(),
                weight: FontWeight::Medium,
                rendering: FontRendering::ClearType,
                contrast: 1.0.into(),
                align: TextAlign::Left,
                color: Paint::new("#FFFFFFFF"),
            };
            theme.surfaces = vec![root];
            let rendered = render_theme_surface_with_runtime_at_scale(
                &theme,
                0,
                None,
                ThemeRuntime::default().with_windows_default_font(windows_default),
                scale,
            );
            assert!(rendered.warnings.is_empty());
            rendered
        };
        let default = render("Verdana", true, 62.0);
        // The enabled/default path still uses the font stored in the theme.
        let mut expected = vec![0; default.pixels.len()];
        render_text_mask(
            &mut expected,
            default.width,
            default.height,
            "13% · 4.5h",
            "Verdana",
            12.0 * scale,
            500,
            FontRendering::ClearType,
            1.0,
            TextAlign::Left,
            Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
        );
        assert_eq!(default.pixels, expected);
        let forced = render("Verdana", false, 62.0);
        assert_eq!(forced.pixels, render("Tahoma", false, 62.0).pixels);
        assert!(forced.pixels.iter().any(|p| *p != 0));
        let full = render("Verdana", false, 200.0);
        for y in 0..forced.height as usize {
            assert_eq!(
                forced.pixels[y * forced.width as usize..(y + 1) * forced.width as usize],
                full.pixels
                    [y * full.width as usize..y * full.width as usize + forced.width as usize],
                "forced Segoe UI must fit the existing box at scale {scale}",
            );
        }
        if scale == 1.5 {
            assert_ne!(default.pixels, forced.pixels);
        }
    }
}

#[test]
fn theme_surfaces_rasterize_at_requested_dpi_scales() {
    let theme = ThemeDocument::starter();
    let runtime = ThemeRuntime::new(true, false, false);
    for (scale, width, height) in [
        (1.0, 217, 46),
        (1.25, 271, 58),
        (1.5, 326, 69),
        (2.0, 434, 92),
    ] {
        let rendered = render_theme_surface_with_runtime_at_scale(&theme, 0, None, runtime, scale);
        assert_eq!((rendered.width, rendered.height), (width, height));
        assert_eq!(rendered.pixels.len(), (width * height) as usize);
        assert!(rendered.warnings.is_empty());
    }
}

#[test]
fn floating_card_inset_preserves_content_layout_clipping_and_mouse_targets() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    surface.width = 40.0.into();
    surface.height = 20.0.into();
    surface.background = LayerBackground::None;
    surface.content = SceneContent::None;
    surface.border = None;
    surface.mouse_events = Some(MouseEvents {
        right_click: "refresh()".into(),
        ..Default::default()
    });
    let root_id = surface.id.clone();
    let mut parent = SceneObject::object("container", "Container");
    parent.width = Expression("canvas.width".into());
    parent.height = 20.0.into();
    let mut child = SceneObject::object("edge", "Edge-to-edge content");
    child.parent = Some(parent.id.clone());
    child.y = 4.0.into();
    child.width = Expression("canvas.width".into());
    child.height = 12.0.into();
    child.background = LayerBackground::Colour {
        colour: Paint::new("#FF0000FF"),
    };
    // Moving the frame must not change authored expressions such as this.x.
    if let LayerBackground::Colour { colour } = &mut child.background {
        colour.opacity = Expression("this.x == 0".into());
    }
    child.mouse_events = Some(MouseEvents {
        click: "refresh()".into(),
        ..Default::default()
    });
    surface.children = vec![parent, child];
    let docked = ThemeRuntime::default();
    let floating = docked.with_nest(SurfaceNest::Floating);
    assert_eq!(resolve_surface_size(&theme, 0, None, docked), (40, 20));
    assert_eq!(resolve_surface_size(&theme, 0, None, floating), (60, 20));
    assert_eq!(
        resolve_surface_content_size(&theme, 0, None, floating),
        (40, 20)
    );
    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, 1, None, floating),
        Some((10.0, 4.0, 40.0, 12.0))
    );
    assert_eq!(
        hit_test_mouse_event(&theme, 0, 10.0, 10.0, None, floating).as_deref(),
        Some("edge")
    );
    assert_eq!(
        hit_test_mouse_event(&theme, 0, 49.9, 10.0, None, floating).as_deref(),
        Some("edge")
    );
    for x in [0.0, 9.9, 50.0, 59.9] {
        assert_eq!(
            hit_test_mouse_event(&theme, 0, x, 10.0, None, floating).as_deref(),
            Some(root_id.as_str())
        );
    }
    assert_eq!(
        hit_test_mouse_event(&theme, 0, 60.0, 10.0, None, floating),
        None
    );
    let context = mouse_action_object_context(&theme, 0, "edge", None, floating).unwrap();
    assert_eq!(context.get("canvas.width"), Some(40.0));
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let rendered = render_theme_surface_with_runtime_at_scale(&theme, 0, None, floating, scale);
        assert!(rendered.warnings.is_empty());
        assert_eq!(rendered.width, (60.0 * scale).round() as u32);
        let y = (10.0 * scale) as u32;
        let start = (10.0 * scale).round() as u32;
        let end = start + (40.0 * scale).round() as u32;
        for x in 0..rendered.width {
            assert_eq!(
                rendered.pixels[(y * rendered.width + x) as usize] == 0xFFFF0000,
                (start..end).contains(&x),
                "scale={scale}, x={x}"
            );
        }
    }
    // Authored backgrounds do not receive the automatic card or its padding.
    theme.surfaces[0].background = LayerBackground::Colour {
        colour: Paint::new("#123456FF"),
    };
    assert_eq!(resolve_surface_size(&theme, 0, None, floating), (40, 20));
}

#[test]
fn compact_quad_only_grows_when_the_automatic_floating_card_is_present() {
    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap();
    for runtime in [
        ThemeRuntime::default(),
        ThemeRuntime::from_providers(ProviderSet::from_enabled(ProviderId::ALL)),
    ] {
        let (width, height) = resolve_surface_size(&theme, 0, None, runtime);
        assert_eq!(
            resolve_surface_size(&theme, 0, None, runtime.with_nest(SurfaceNest::Floating)),
            (width + 20, height)
        );
        for nest in [
            SurfaceNest::Taskbar,
            SurfaceNest::Desktop,
            SurfaceNest::TrayIcon,
        ] {
            assert_eq!(
                resolve_surface_size(&theme, 0, None, runtime.with_nest(nest)),
                (width, height)
            );
        }
    }
}

#[test]
fn compact_fluent_quad_adds_a_fable_column_when_the_limit_is_available() {
    use crate::models::{UsageData, UsageLimit, UsageSection};

    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap();
    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        UsageData {
            limits: vec![UsageLimit {
                key: "weekly_scoped_fable".into(),
                kind: "weekly_scoped".into(),
                label: "Fable".into(),
                model: Some("Fable".into()),
                model_id: None,
                scope: None,
                is_active: true,
                usage: UsageSection {
                    available: true,
                    percentage: 43.0,
                    resets_at: None,
                },
            }],
            ..Default::default()
        },
    )]);
    let runtime = ThemeRuntime::new(true, false, false);
    let (base_width, height) = resolve_surface_size(&theme, 0, None, runtime);

    assert_eq!(
        resolve_surface_size(&theme, 0, Some(&usage), runtime),
        (base_width + 96, height)
    );
    assert!(theme.surfaces[0]
        .children
        .iter()
        .any(|object| object.id == "fable-provider"));
}

#[test]
fn segmented_progress_reserves_gaps_only_between_segments() {
    let mask = (0..34)
        .map(|position| segmented_position_visible(position, 34, 5, 1.0))
        .collect::<Vec<_>>();

    assert_eq!(mask.iter().filter(|visible| **visible).count(), 30);
    assert_eq!(
        mask.iter()
            .enumerate()
            .filter_map(|(position, visible)| (!visible).then_some(position))
            .collect::<Vec<_>>(),
        vec![6, 13, 20, 27]
    );
    assert!(mask[0]);
    assert!(mask[33]);
}

#[test]
fn segmented_progress_snaps_segments_and_gaps_to_whole_pixels() {
    // The classic widget bar is 10 segments of 10 logical px with 1 px gaps.
    for (scale, segment, gap) in [
        (1.0, 10, 1),
        (1.25, 12, 1),
        (1.5, 14, 2),
        (1.75, 17, 2),
        (2.0, 20, 2),
    ] {
        let extent = (109.0_f64 * scale).round() as u32;
        let layout = SegmentLayout::new(extent, 10, scale).unwrap();
        assert_eq!(
            (layout.segment, layout.gap),
            (segment, gap),
            "scale={scale}"
        );
        assert!(layout.extent() <= extent, "scale={scale}");

        let mut runs = Vec::new();
        for position in 0..extent {
            let visible = segmented_position_visible(position, extent, 10, scale);
            match runs.last_mut() {
                Some((kind, length)) if *kind == visible => *length += 1,
                _ => runs.push((visible, 1)),
            }
        }
        if runs.last().is_some_and(|(visible, _)| !visible) {
            runs.pop();
        }
        assert_eq!(runs.len(), 19, "scale={scale}");
        for (index, (visible, length)) in runs.into_iter().enumerate() {
            assert_eq!(visible, index % 2 == 0, "scale={scale}");
            assert_eq!(length, if visible { segment } else { gap }, "scale={scale}");
        }
    }
}

#[test]
fn right_to_left_segments_anchor_at_the_right_edge() {
    let white = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    // 164 px at 150%: 10 x 14 px segments with 2 px gaps use 158 px.
    let mut pixels = vec![0; 164];
    draw_progress(
        &mut pixels,
        164,
        1,
        white,
        0.0,
        1.0,
        ProgressDirection::RightToLeft,
        10,
        1.5,
    );
    assert!(pixels[..6].iter().all(|pixel| *pixel == 0));
    assert_ne!(pixels[6], 0);
    assert_ne!(pixels[163], 0);
    assert_eq!(pixels[163 - 14], 0);

    // Partial fills are measured against the drawn bar, not the box.
    let mut pixels = vec![0; 164];
    draw_progress(
        &mut pixels,
        164,
        1,
        white,
        0.0,
        0.5,
        ProgressDirection::LeftToRight,
        10,
        1.5,
    );
    // Half of 158 px ends at pixel 78, inside the gap after segment five.
    assert_ne!(pixels[77], 0);
    assert!(pixels[78..].iter().all(|pixel| *pixel == 0));
}

#[test]
fn segmented_progress_preserves_both_rounded_outer_edges() {
    let mut pixels = vec![0; 34 * 12];
    draw_progress(
        &mut pixels,
        34,
        12,
        Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
        2.0,
        1.0,
        ProgressDirection::LeftToRight,
        5,
        1.0,
    );

    assert_ne!(pixels[6 * 34], 0);
    assert_ne!(pixels[6 * 34 + 33], 0);
    for gap in [6, 13, 20, 27] {
        assert_eq!(pixels[6 * 34 + gap], 0);
    }
}

#[test]
fn segmented_progress_without_visible_gaps_keeps_the_full_extent() {
    let white = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    for gap in [0.0, 0.4, -1.0, f64::NAN, f64::INFINITY, 10.0] {
        // Ten segments cannot fit nine one-pixel gaps into an 18-pixel box.
        for direction in [
            ProgressDirection::LeftToRight,
            ProgressDirection::RightToLeft,
            ProgressDirection::TopToBottom,
            ProgressDirection::BottomToTop,
        ] {
            let horizontal = matches!(
                direction,
                ProgressDirection::LeftToRight | ProgressDirection::RightToLeft
            );
            let (width, height) = if horizontal { (18, 3) } else { (3, 18) };
            for amount in [0.0, 0.25, 0.5, 1.0] {
                let mut segmented = vec![0; (width * height) as usize];
                let mut continuous = segmented.clone();
                draw_progress(
                    &mut segmented,
                    width,
                    height,
                    white,
                    1.0,
                    amount,
                    direction,
                    10,
                    gap,
                );
                draw_progress(
                    &mut continuous,
                    width,
                    height,
                    white,
                    1.0,
                    amount,
                    direction,
                    1,
                    0.0,
                );
                assert_eq!(
                    segmented, continuous,
                    "gap={gap}, direction={direction:?}, amount={amount}"
                );
            }
        }
    }
}

#[test]
fn segmented_progress_matches_across_directions_at_fractional_scales() {
    let white = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
        let extent = (109.0_f64 * scale).round() as u32;
        let thickness = (8.0_f64 * scale).round() as u32;
        for amount in [0.0, 0.01, 0.25, 0.5, 0.99, 1.0] {
            let mut forward = vec![0; (extent * thickness) as usize];
            draw_progress(
                &mut forward,
                extent,
                thickness,
                white,
                2.0 * scale,
                amount,
                ProgressDirection::LeftToRight,
                10,
                scale,
            );
            for direction in [
                ProgressDirection::RightToLeft,
                ProgressDirection::TopToBottom,
                ProgressDirection::BottomToTop,
            ] {
                let (width, height) = if direction == ProgressDirection::RightToLeft {
                    (extent, thickness)
                } else {
                    (thickness, extent)
                };
                let mut actual = vec![0; forward.len()];
                draw_progress(
                    &mut actual,
                    width,
                    height,
                    white,
                    2.0 * scale,
                    amount,
                    direction,
                    10,
                    scale,
                );
                for y in 0..thickness {
                    for x in 0..extent {
                        let index = match direction {
                            ProgressDirection::RightToLeft => y * extent + extent - 1 - x,
                            ProgressDirection::TopToBottom => x * thickness + y,
                            ProgressDirection::BottomToTop => (extent - 1 - x) * thickness + y,
                            _ => unreachable!(),
                        };
                        assert_eq!(
                            actual[index as usize],
                            forward[(y * extent + x) as usize],
                            "scale={scale}, amount={amount}, direction={direction:?}, x={x}, y={y}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn segmented_layout_stays_in_bounds_for_extreme_inputs() {
    for extent in [0, 1, 2, 19, 109, 164, u32::MAX] {
        for count in [0, 1, 2, 10, u16::MAX as u32, u32::MAX] {
            for gap in [-1.0, 0.0, 0.4, 1.0, 1.5, f64::MAX, f64::NAN, f64::INFINITY] {
                if let Some(layout) = SegmentLayout::new(extent, count, gap) {
                    assert!(layout.extent() <= extent);
                    assert!(layout.segment > 0);
                    assert!(layout.contains(0));
                    assert!(layout.contains(layout.extent() - 1));
                    assert!(!layout.contains(layout.extent()));
                }
            }
        }
    }
}

#[test]
fn invalid_render_scales_fall_back_to_one() {
    let theme = ThemeDocument::starter();
    for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let rendered = render_theme_surface_with_runtime_at_scale(
            &theme,
            0,
            None,
            ThemeRuntime::default(),
            scale,
        );
        assert_eq!((rendered.width, rendered.height), (217, 46));
    }
}

#[test]
fn child_objects_resolve_against_parent_anchors_and_clip() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    let mut parent = SceneObject::object("parent", "Parent with text content");
    parent.visibility = 50.0.into();
    parent.x = 20.0.into();
    parent.y = 10.0.into();
    parent.width = 100.0.into();
    parent.height = 50.0.into();
    parent.content = SceneContent::Text {
        template: "Container content".into(),
        font_family: "Segoe UI".into(),
        font_size: 12.0.into(),
        weight: FontWeight::Regular,
        rendering: FontRendering::Antialiased,
        contrast: default_font_contrast(),
        align: TextAlign::Left,
        color: Paint::new("#FFFFFFFF"),
    };
    let mut child = SceneObject::object("child", "Child");
    child.visibility = 50.0.into();
    child.parent = Some("parent".into());
    child.anchor = ObjectAnchor {
        horizontal: ObjectHorizontalAnchor::Right,
        vertical: ObjectVerticalAnchor::Bottom,
    };
    child.x = 5.0.into();
    child.y = 5.0.into();
    child.width = 10.0.into();
    child.height = 10.0.into();
    child.background = LayerBackground::Colour {
        colour: Paint::new("#FFFFFFFF"),
    };
    surface.children = vec![parent, child];
    let (width, height) =
        resolve_object_size(surface, None, ThemeRuntime::default(), &mut Vec::new());
    let canvas = Canvas {
        width,
        width_expression: Some(surface.width.clone()),
        height,
        height_expression: Some(surface.height.clone()),
        background: surface.background.canvas_paint(),
    };
    let (layers, warnings) = resolve_objects_for(
        surface,
        &canvas,
        &surface.children,
        None,
        ThemeRuntime::default(),
    );
    assert!(warnings.is_empty());
    assert_eq!(layers.len(), 2);
    assert_eq!((layers[1].x, layers[1].y), (105.0, 45.0));
    assert_eq!(layers[1].opacity, 0.25);
    assert_eq!(layers[1].clip.len(), 1);
    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, 1, None, ThemeRuntime::default()),
        Some((105.0, 45.0, 10.0, 10.0))
    );
}

#[test]
fn legacy_padding_is_ignored_and_offsets_control_child_position() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    let mut parent = SceneObject::object("parent", "Parent");
    parent.x = 20.0.into();
    parent.y = 10.0.into();
    parent.width = 100.0.into();
    parent.height = 50.0.into();
    let mut child = SceneObject::object("child", "Child");
    child.parent = Some("parent".into());
    child.anchor = ObjectAnchor {
        horizontal: ObjectHorizontalAnchor::Right,
        vertical: ObjectVerticalAnchor::Bottom,
    };
    child.x = 3.0.into();
    child.y = 4.0.into();
    child.width = 10.0.into();
    child.height = 10.0.into();
    surface.children = vec![parent, child];

    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, 1, None, ThemeRuntime::default()),
        Some((107.0, 46.0, 10.0, 10.0))
    );

    let legacy: SceneObject = serde_json::from_value(serde_json::json!({
        "id": "legacy",
        "name": "Legacy",
        "padding": { "top": "9", "right": "8", "bottom": "7", "left": "6" }
    }))
    .unwrap();
    assert!(serde_json::to_value(legacy)
        .unwrap()
        .get("padding")
        .is_none());
}

#[test]
fn parent_rotation_rotates_child_position_and_clip() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    surface.width = 200.0.into();
    surface.height = 200.0.into();
    let mut parent = SceneObject::object("parent", "Rotated parent");
    parent.x = 50.0.into();
    parent.y = 50.0.into();
    parent.width = 100.0.into();
    parent.height = 100.0.into();
    parent.rotation = 90.0.into();
    let mut child = SceneObject::object("child", "Child");
    child.parent = Some("parent".into());
    child.width = 20.0.into();
    child.height = 10.0.into();
    surface.children = vec![parent, child];

    let bounds =
        resolve_object_bounds_with_runtime(&theme, 0, 1, None, ThemeRuntime::default()).unwrap();
    assert!((bounds.0 - 135.0).abs() < 0.001);
    assert!((bounds.1 - 55.0).abs() < 0.001);
    let rendered = render_theme(&theme, None);
    assert!(rendered.warnings.is_empty());
}

#[test]
fn provider_variables_follow_settings_instead_of_poll_availability() {
    let runtime = ThemeRuntime::new(false, true, true);
    let context = DataContext::from_usage_with_runtime(None, &Canvas::default(), runtime);
    assert_eq!(evaluate("providers.count", &context).unwrap(), 2.0);
    assert_eq!(evaluate("providers.claude.enabled", &context).unwrap(), 0.0);
    assert_eq!(evaluate("providers.codex.enabled", &context).unwrap(), 1.0);
    assert_eq!(evaluate("codex.available", &context).unwrap(), 0.0);
    assert!(matches!(
        evaluate("system.dark", &context).unwrap(),
        0.0 | 1.0
    ));
    assert_eq!(
        evaluate("ceil(10 / max(1, providers.count))", &context).unwrap(),
        5.0
    );
}

#[test]
fn render_collapses_layout_while_zero_visibility_keeps_space() {
    let mut theme = ThemeDocument::starter();
    let runtime = ThemeRuntime::new(true, true, false);
    let surface = &theme.surfaces[0];
    let claude = surface
        .children
        .iter()
        .position(|object| object.id == "claude-provider")
        .unwrap();
    let codex = surface
        .children
        .iter()
        .position(|object| object.id == "codex-provider")
        .unwrap();

    theme.surfaces[0].children[claude].visibility = 0.0.into();
    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, codex, None, runtime).map(|bounds| bounds.0),
        Some(164.0)
    );

    theme.surfaces[0].children[claude].render = 0.0.into();
    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, codex, None, runtime).map(|bounds| bounds.0),
        Some(41.0)
    );
}

#[test]
fn surface_render_and_visibility_are_expression_driven() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].render = Expression("providers.codex.enabled".into());
    assert!(!surface_should_render(
        &theme,
        0,
        None,
        ThemeRuntime::new(true, false, false)
    ));
    assert!(surface_should_render(
        &theme,
        0,
        None,
        ThemeRuntime::new(false, true, false)
    ));

    theme.surfaces[0].render = Expression("true".into());
    theme.surfaces[0].visibility = 50.0.into();
    let rendered = render_theme_surface_with_runtime(&theme, 0, None, ThemeRuntime::default());
    let max_alpha = rendered
        .pixels
        .iter()
        .map(|pixel| pixel >> 24)
        .max()
        .unwrap_or(0);
    assert!((1..=128).contains(&max_alpha));
}

#[test]
fn surface_placement_offsets_are_expression_driven() {
    let mut theme = ThemeDocument::starter();
    let surface = &mut theme.surfaces[0];
    surface.width = 200.0.into();
    surface.placement.offset_x_expression = Some(Expression("canvas.width / 2".into()));
    surface.placement.offset_y_expression = Some(Expression("-5".into()));
    let resolved = resolve_surface_placement(&theme, 0, None, ThemeRuntime::new(true, true, false));
    assert_eq!(resolved.offset_x, 100);
    assert_eq!(resolved.offset_y, -5);
}

#[test]
fn starter_adapts_width_segments_and_collapsed_provider_rows() {
    let theme = ThemeDocument::starter();
    let surface = &theme.surfaces[0];
    let index = |id: &str| {
        surface
            .children
            .iter()
            .position(|object| object.id == id)
            .unwrap()
    };
    for (runtime, width, segments) in [
        (ThemeRuntime::new(true, false, false), 217, 10),
        (ThemeRuntime::new(false, true, false), 217, 10),
        (ThemeRuntime::new(false, false, true), 217, 10),
        (ThemeRuntime::new(true, true, false), 285, 5),
        (ThemeRuntime::new(true, false, true), 285, 5),
        (ThemeRuntime::new(false, true, true), 285, 5),
        (ThemeRuntime::new(true, true, true), 375, 4),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::OpenCode])),
            245,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Cursor])),
            245,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Grok])),
            217,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Copilot])),
            217,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Mistral])),
            217,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Devin])),
            217,
            10,
        ),
        (
            ThemeRuntime::from_providers(ProviderSet::from_enabled(ProviderId::ALL)),
            885,
            1,
        ),
    ] {
        let (canvas_width, canvas_height) = resolve_surface_size(&theme, 0, None, runtime);
        assert_eq!((canvas_width, canvas_height), (width, 46));
        let canvas = Canvas {
            width: canvas_width,
            width_expression: Some(surface.width.clone()),
            height: canvas_height,
            height_expression: Some(surface.height.clone()),
            background: surface.background.canvas_paint(),
        };
        let context = DataContext::from_usage_with_runtime(None, &canvas, runtime);
        assert_eq!(
            evaluate("ceil(10 / max(1, providers.count))", &context).unwrap() as u16,
            segments
        );
        let rendered = render_theme_surface_with_runtime(&theme, 0, None, runtime);
        assert_eq!((rendered.width, rendered.height), (width, 46));
        assert!(rendered.warnings.is_empty());
    }

    let codex_only = ThemeRuntime::new(false, true, false);
    assert_eq!(
        resolve_object_bounds_with_runtime(&theme, 0, index("codex-provider"), None, codex_only,)
            .map(|bounds| bounds.0),
        Some(41.0)
    );
    assert!(resolve_object_bounds_with_runtime(
        &theme,
        0,
        index("claude-provider"),
        None,
        codex_only,
    )
    .is_none());

    let claude_and_antigravity = ThemeRuntime::new(true, false, true);
    assert_eq!(
        resolve_object_bounds_with_runtime(
            &theme,
            0,
            index("antigravity-provider"),
            None,
            claude_and_antigravity,
        )
        .map(|bounds| bounds.0),
        Some(164.0)
    );
}

#[test]
fn each_surface_renders_at_its_own_size() {
    let mut theme = ThemeDocument::starter();
    let mut second = theme.surfaces[0].clone();
    second.id = "secondary".into();
    second.width = 80.0.into();
    second.height = 40.0.into();
    theme.surfaces.push(second);
    let surface_index = theme.surfaces.len() - 1;
    let rendered =
        render_theme_surface_with_runtime(&theme, surface_index, None, ThemeRuntime::default());
    assert_eq!((rendered.width, rendered.height), (80, 40));
    assert!(theme.validate().is_empty());
}

#[test]
fn starter_has_a_taskbar_widget_and_provider_tray_icons() {
    let theme = ThemeDocument::starter();
    assert!(theme.is_builtin_classic());
    assert_eq!(theme.surfaces[0].placement.nest, SurfaceNest::Taskbar);
    assert_eq!(
        theme.surfaces[0].placement.reference.region,
        ReferenceRegion::SystemTray
    );
    assert_eq!(theme.surfaces.len(), 1 + ProviderId::ALL.len());
    assert!(theme.surfaces[1..]
        .iter()
        .all(|surface| surface.placement.nest == SurfaceNest::TrayIcon));
    assert_eq!(
        theme.surfaces[0].mouse_events.as_ref().unwrap().right_click,
        "show_context_menu(\"classic-v1\")"
    );
    assert!(theme.surfaces[1..].iter().all(|surface| {
        let events = surface.mouse_events.as_ref().unwrap();
        events.click == "toggle(\"main\", render)"
            && events.double_click == events.click
            && events.right_click == "show_context_menu(\"classic-v1\")"
    }));
}

#[test]
fn migrated_theme_is_writable_and_only_moves_the_taskbar_surface() {
    let theme = ThemeDocument::migrated_from_legacy(Some((2, -96)), false);
    assert_eq!(theme.id, "migrated-theme");
    assert_eq!(theme.name, "Migrated Theme");
    assert!(!theme.is_builtin_classic());
    assert_eq!(theme.surfaces[0].placement.reference.display, 2);
    assert_eq!(theme.surfaces[0].placement.offset_x, -96);
    assert_eq!(theme.surfaces[0].render.0, "0");
    assert!(theme.surfaces[1..]
        .iter()
        .all(|surface| surface.placement.nest == SurfaceNest::TrayIcon));
    assert!(theme.validate().is_empty());
}

#[test]
fn hidden_legacy_widget_creates_an_unplaced_hidden_copy() {
    let theme = ThemeDocument::migrated_from_legacy(None, false);
    let classic = ThemeDocument::starter();
    assert_eq!(theme.surfaces[0].render.0, "0");
    assert_eq!(theme.surfaces[0].placement, classic.surfaces[0].placement);
    assert!(theme.validate().is_empty());
}

#[test]
fn starter_tray_icons_follow_enabled_providers() {
    let theme = ThemeDocument::starter();
    let runtime = ThemeRuntime::new(false, true, false);
    assert!(!surface_should_render(&theme, 1, None, runtime));
    assert!(surface_should_render(&theme, 2, None, runtime));
    assert!(!surface_should_render(&theme, 3, None, runtime));
    let rendered = render_theme_surface_with_runtime(&theme, 2, None, runtime);
    assert_eq!((rendered.width, rendered.height), (64, 64));
    assert!(rendered.pixels.iter().any(|pixel| pixel >> 24 > 0));
}

#[test]
fn built_in_themes_are_valid_and_cannot_be_saved_as_editable_themes() {
    assert_eq!(BUILTIN_THEME_SOURCES.len(), 4);
    assert_eq!(BUILTIN_THEME_SOURCES[0].0, CLASSIC_THEME_ID);
    assert_eq!(BUILTIN_THEME_SOURCES[1].0, COMPACT_FLUENT_QUAD_THEME_ID);
    assert_eq!(BUILTIN_THEME_SOURCES[2].0, CLASSIC_VERTICAL_THEME_ID);
    assert_eq!(BUILTIN_THEME_SOURCES[3].0, STACKED_ROWS_THEME_ID);
    assert!(REMOVED_BUILTIN_THEME_IDS
        .iter()
        .all(|id| !is_builtin_theme_id(id)));
    let mut ids = std::collections::HashSet::new();
    for (expected_id, source) in BUILTIN_THEME_SOURCES {
        let mut theme: ThemeDocument = serde_json::from_str(source).unwrap();
        assert_eq!(&theme.id, expected_id);
        assert!(ids.insert(theme.id.clone()));
        theme.prepare_runtime();
        assert!(theme.is_builtin());
        assert!(theme.validate().is_empty(), "{}", theme.name);
        for surface_index in 0..theme.surfaces.len() {
            let rendered = render_theme_surface_with_runtime(
                &theme,
                surface_index,
                None,
                ThemeRuntime::new(true, true, true),
            );
            assert!(
                rendered.warnings.is_empty(),
                "{} / {}: {:?}",
                theme.name,
                theme.surfaces[surface_index].name,
                rendered.warnings
            );
            assert!(rendered.width > 0 && rendered.height > 0);
        }
        assert!(save_theme(&theme).unwrap_err().contains("read-only"));
    }

    let error = save_theme(&ThemeDocument::starter()).unwrap_err();
    assert!(error.contains("read-only"));

    let mut duplicate = ThemeDocument::starter();
    duplicate.id = "classic-copy".into();
    assert!(!duplicate.is_builtin());
    assert!(!duplicate.is_builtin_classic());
}

#[test]
fn classic_vertical_stacks_enabled_providers_and_preserves_tray_roots() {
    let mut theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/classic-vertical.json")).unwrap();
    theme.prepare_runtime();
    let classic = ThemeDocument::starter();
    assert_eq!(theme.surfaces.len(), classic.surfaces.len());
    for (vertical, original) in theme.surfaces.iter().zip(&classic.surfaces).skip(1) {
        assert_eq!(
            serde_json::to_value(vertical).unwrap(),
            serde_json::to_value(original).unwrap()
        );
    }
    for providers in [
        ProviderSet::from_enabled([ProviderId::Codex]),
        ProviderSet::from_enabled([ProviderId::Claude, ProviderId::Copilot]),
        ProviderSet::from_enabled(ProviderId::ALL),
    ] {
        for host_width in [46, 62, 100] {
            let runtime =
                ThemeRuntime::from_providers(providers).with_host_dimensions(host_width, 1440);
            let width = (host_width - 2).min(62);
            let provider_height = |provider| match provider {
                ProviderId::Grok
                | ProviderId::Copilot
                | ProviderId::Mistral
                | ProviderId::OpenRouter => 42,
                _ => 64,
            };
            let height = providers.iter().map(provider_height).sum();
            assert_eq!(
                resolve_surface_size(&theme, 0, None, runtime),
                (width, height)
            );
            let rendered = render_theme_surface_with_runtime(&theme, 0, None, runtime);
            assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
            assert!(rendered.pixels.iter().any(|pixel| pixel >> 24 > 0));
            let mut y = 0;
            for provider in providers.iter() {
                let id = format!("{}-provider", provider.descriptor().key);
                let index = theme.surfaces[0]
                    .children
                    .iter()
                    .position(|layer| layer.id == id)
                    .unwrap();
                assert_eq!(
                    resolve_object_bounds_with_runtime(&theme, 0, index, None, runtime),
                    Some((
                        0.0,
                        y as f64,
                        width as f64,
                        provider_height(provider) as f64
                    ))
                );
                y += provider_height(provider);
            }
        }
    }
}

#[test]
fn classic_vertical_formats_monthly_limits_and_countdown_badges() {
    use crate::models::{UsageData, UsageSection};
    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/classic-vertical.json")).unwrap();
    let usage = AppUsageData::from_iter([(
        ProviderId::Codex,
        UsageData {
            weekly: UsageSection {
                available: true,
                percentage: 42.0,
                resets_at: None,
            },
            weekly_label: Some("30d".into()),
            ..Default::default()
        },
    )]);
    for (countdown, expected) in [(false, "30d 42%"), (true, "30d 58%")] {
        let runtime = ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Codex]))
            .with_poll_state(true, false)
            .with_countdown(countdown)
            .with_host_dimensions(62, 1440);
        let context =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime);
        let text = theme.surfaces[0]
            .children
            .iter()
            .find(|object| object.id == "codex-weekly-value")
            .unwrap();
        let SceneContent::Text { template, .. } = &text.content else {
            panic!("missing usage badge")
        };
        assert_eq!(format_template(template, &context), expected);
        let rendered =
            render_theme_surface_with_runtime_at_scale(&theme, 0, Some(&usage), runtime, 1.25);
        assert_eq!((rendered.width, rendered.height), (75, 80));
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
    }
}

#[test]
fn classic_vertical_headings_remain_legible_on_taskbars_and_floating_cards() {
    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/classic-vertical.json")).unwrap();
    let luminance = |color: Rgba| {
        let linear = |channel: u8| {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    for (dark, backgrounds) in [
        (false, ["#CBD4E6", "#D3D3D3", "#FFFFFF", "#F3F3F3"]),
        (true, ["#010A1C", "#181820", "#141E34", "#182137"]),
    ] {
        for provider in ProviderId::ALL {
            let id = format!("{}-title", provider.descriptor().key);
            let title = theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .unwrap();
            let SceneContent::Text { color, .. } = &title.content else {
                panic!("missing heading");
            };
            let foreground = luminance(parse_color(color.color_for(dark)).unwrap());
            // Include the tinted Windows 10 VM taskbar and floating card.
            for background in backgrounds {
                let background = luminance(parse_color(background).unwrap());
                let contrast =
                    (background.max(foreground) + 0.05) / (background.min(foreground) + 0.05);
                assert!(contrast >= 4.5, "{id}: contrast={contrast}");
            }
        }
    }
}

#[test]
fn compact_fluent_quad_widget_respects_usage_direction() {
    use crate::models::{CreditsSection, UsageData, UsageLimit, UsageSection};

    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap();
    let section = UsageSection {
        available: true,
        percentage: 25.0,
        resets_at: None,
    };
    let usage = AppUsageData::from_iter(ProviderId::ALL.into_iter().map(|provider| {
        (
            provider,
            UsageData {
                session: section.clone(),
                weekly: section.clone(),
                limits: (provider == ProviderId::Claude)
                    .then(|| UsageLimit {
                        key: "weekly_scoped_fable".into(),
                        kind: "weekly_scoped".into(),
                        label: "Fable".into(),
                        model: Some("Fable".into()),
                        model_id: None,
                        scope: None,
                        is_active: true,
                        usage: section.clone(),
                    })
                    .into_iter()
                    .collect(),
                credits: Some(CreditsSection {
                    percentage: 25.0,
                    remaining: 24.1,
                    total: 40.83,
                }),
                external_pool: (provider == ProviderId::Antigravity).then(|| {
                    Box::new(UsageData {
                        session: section.clone(),
                        weekly: section.clone(),
                        ..Default::default()
                    })
                }),
                ..Default::default()
            },
        )
    }));
    for (countdown, expected, text) in [(false, 25.0, "25%"), (true, 75.0, "75%")] {
        let context = DataContext::from_usage_with_runtime(
            Some(&usage),
            &Canvas::default(),
            ThemeRuntime::from_providers(ProviderSet::from_enabled(ProviderId::ALL))
                .with_countdown(countdown),
        );
        for object in &theme.surfaces[0].children {
            match &object.content {
                SceneContent::Progress { value, .. } => {
                    assert_eq!(
                        evaluate(&value.0, &context).unwrap(),
                        expected,
                        "{}",
                        object.id
                    );
                }
                SceneContent::Text { template, .. } if template.contains(":usage_line}") => {
                    assert!(
                        format_template(template, &context).contains(text),
                        "{}",
                        object.id
                    );
                }
                SceneContent::Text { template, .. } if template.contains(".credits.balance") => {
                    assert_eq!(
                        format_template(template, &context),
                        "$24.10",
                        "{}",
                        object.id
                    );
                }
                _ => {}
            }
        }
    }
}

#[test]
fn bundled_minecraft_theme_is_valid_editable_and_uses_dashboard_v2() {
    assert_eq!(BUNDLED_EDITABLE_THEME_SOURCES.len(), 1);
    let (expected_id, source) = BUNDLED_EDITABLE_THEME_SOURCES[0];
    let mut theme: ThemeDocument = serde_json::from_str(source).unwrap();
    assert_eq!(expected_id, MINECRAFT_THEME_ID);
    assert_eq!(theme.id, MINECRAFT_THEME_ID);
    assert!(!theme.is_builtin());
    theme.prepare_runtime();
    assert!(theme.validate().is_empty());
    assert_eq!(
        theme.surfaces[0]
            .mouse_events
            .as_ref()
            .map(|events| events.right_click.as_str()),
        Some("show_context_menu(\"dashboard-v2\")")
    );

    for (file_name, bytes) in BUNDLED_THEME_ASSETS {
        assert!(file_name.starts_with("minecraft-"));
        assert!(image::load_from_memory(bytes).is_ok());
        assert_eq!(theme_asset_usage(&theme, &format!("assets/{file_name}")), 1);
    }
}

#[test]
fn minecraft_context_menu_migration_is_targeted_and_one_time() {
    let mut minecraft: ThemeDocument =
        serde_json::from_str(BUNDLED_EDITABLE_THEME_SOURCES[0].1).unwrap();
    minecraft.surfaces[0]
        .mouse_events
        .as_mut()
        .unwrap()
        .right_click = "show_context_menu(\"classic-test\")".into();
    assert!(migrate_minecraft_context_menu(&mut minecraft));
    assert_eq!(
        minecraft.surfaces[0]
            .mouse_events
            .as_ref()
            .unwrap()
            .right_click,
        "show_context_menu(\"dashboard-v2\")"
    );
    assert!(!migrate_minecraft_context_menu(&mut minecraft));

    minecraft.id = "user-theme".into();
    minecraft.surfaces[0]
        .mouse_events
        .as_mut()
        .unwrap()
        .right_click = "show_context_menu(\"classic-test\")".into();
    assert!(!migrate_minecraft_context_menu(&mut minecraft));
}

#[test]
fn bundled_minecraft_install_preserves_user_edits() {
    let root = std::env::temp_dir().join(format!(
        "claude-code-usage-monitor-minecraft-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let themes = root.join("themes");
    let assets = themes.join("assets");
    ensure_bundled_editable_themes(&themes, &assets).unwrap();

    let theme_path = themes.join(format!("{MINECRAFT_THEME_ID}.json"));
    let mut installed = load_theme(&theme_path).unwrap();
    assert!(!installed.is_builtin());
    installed.name = "My Minecraft".into();
    crate::app_settings::write_json_atomic(&theme_path, &installed).unwrap();

    ensure_bundled_editable_themes(&themes, &assets).unwrap();
    assert_eq!(load_theme(&theme_path).unwrap().name, "My Minecraft");
    for (file_name, _) in BUNDLED_THEME_ASSETS {
        assert!(assets.join(file_name).is_file());
    }

    std::fs::remove_file(&theme_path).unwrap();
    ensure_bundled_editable_themes(&themes, &assets).unwrap();
    assert!(!theme_path.exists());

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn theme_deletion_is_limited_to_managed_writable_themes() {
    let managed = themes_directory().join("deletable-theme.json");
    assert!(is_managed_theme_path(&managed));
    assert!(!is_managed_theme_path(Path::new("external-theme.json")));
    assert!(delete_theme(Path::new("external-theme.json"))
        .unwrap_err()
        .contains("Theme Studio"));

    let classic = ensure_starter_theme().unwrap();
    assert!(delete_theme(&classic)
        .unwrap_err()
        .contains("cannot be deleted"));
    assert!(classic.exists());
}

#[test]
fn themes_without_a_nest_migrate_from_their_reference_region() {
    let mut json = serde_json::to_value(ThemeDocument::starter()).unwrap();
    json["surfaces"][0]["placement"] = serde_json::json!({
        "reference": { "region": "system_tray", "display": 0 }
    });
    let mut taskbar_theme: ThemeDocument = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(taskbar_theme.surfaces[0].placement.nest, SurfaceNest::Auto);
    taskbar_theme.prepare_runtime();
    assert_eq!(
        taskbar_theme.surfaces[0].placement.nest,
        SurfaceNest::Taskbar
    );

    json["surfaces"][0]["placement"]["reference"]["region"] =
        serde_json::Value::String("monitor".into());
    let mut monitor_theme: ThemeDocument = serde_json::from_value(json).unwrap();
    monitor_theme.prepare_runtime();
    assert_eq!(
        monitor_theme.surfaces[0].placement.nest,
        SurfaceNest::Floating
    );
}

#[test]
fn nest_and_reference_are_independent() {
    let mut theme = ThemeDocument::starter();
    theme.surfaces[0].placement.nest = SurfaceNest::Desktop;
    theme.surfaces[0].placement.reference.region = ReferenceRegion::SystemTray;
    theme.prepare_runtime();
    assert_eq!(theme.surfaces[0].placement.nest, SurfaceNest::Desktop);
    assert_eq!(
        theme.surfaces[0].placement.reference.region,
        ReferenceRegion::SystemTray
    );

    let placement: Placement = serde_json::from_value(serde_json::json!({
        "layer": "floating",
        "reference": { "region": "taskbar", "display": 0 }
    }))
    .unwrap();
    assert_eq!(placement.nest, SurfaceNest::Floating);
    assert_eq!(placement.reference.region, ReferenceRegion::Taskbar);
}

#[test]
fn unsupported_theme_schemas_are_rejected_instead_of_migrated() {
    let mut theme = ThemeDocument::starter();
    theme.schema_version = THEME_SCHEMA_VERSION + 1;
    theme.prepare_runtime();
    assert_eq!(theme.schema_version, THEME_SCHEMA_VERSION + 1);
    assert!(theme
        .validate()
        .iter()
        .any(|error| error.contains("not supported")));
}

#[test]
fn mouse_action_parser_preserves_nested_value_expressions() {
    let actions = parse_mouse_actions(
        "show_dashboard(); toggle_dashboard(); open_url(\"https://example.com/usage\"); show_context_menu()\n\
             set(\"details\", height, max(40, parent.height / 2))\n\
             increase(self.width, 10)\ndecrease(\"details\", rotation, 5)\n\
             toggle(self.render)\nreset(\"details\", width)",
    )
    .unwrap();
    assert_eq!(actions.len(), 9);
    assert!(matches!(
        &actions[4],
        MouseAction::Set { value, .. } if value.0 == "max(40, parent.height / 2)"
    ));
    assert!(matches!(actions[5], MouseAction::Increase { .. }));
    assert!(matches!(actions[6], MouseAction::Decrease { .. }));
    assert!(parse_mouse_actions("increase(self.render, 1)")
        .unwrap_err()
        .contains("numeric property"));
    assert!(matches!(
        parse_mouse_actions("show_context_menu(\"My Menu\")")
            .unwrap()
            .as_slice(),
        [MouseAction::ShowContextMenu { menu: Some(menu) }] if menu == "My Menu"
    ));
    assert!(matches!(
        parse_mouse_actions("open_url(\"https://example.com/usage\")")
            .unwrap()
            .as_slice(),
        [MouseAction::OpenUrl { url }] if url == "https://example.com/usage"
    ));
    assert!(parse_mouse_actions("open_url(\"file:///temp\")")
        .unwrap_err()
        .contains("http:// or https://"));
}

#[test]
fn mouse_actions_validate_targets_and_runtime_values() {
    let mut surface = SceneObject::root(
        "surface",
        "Surface",
        200.0.into(),
        100.0.into(),
        Placement::default(),
    );
    let mut button = SceneObject::object("button", "Button");
    button.parent = Some(surface.id.clone());
    button.mouse_events = Some(MouseEvents {
        click: "set(\"missing\", height, 50)".into(),
        ..Default::default()
    });
    surface.children.push(button);
    let mut theme = ThemeDocument::starter();
    theme.surfaces = vec![surface];
    let context = DataContext::from_usage(None, &Canvas::default());
    let errors = validate_mouse_action_script(
        &theme.surfaces[0].children[0]
            .mouse_events
            .as_ref()
            .unwrap()
            .click,
        &theme,
        0,
        "button",
        &context,
    );
    assert!(errors.iter().any(|error| error.contains("does not exist")));
}

#[test]
fn action_overrides_are_runtime_only_and_reset_restores_saved_expression() {
    let mut theme = ThemeDocument::starter();
    theme.id = "mouse-actions".into();
    let surface = &mut theme.surfaces[0];
    let target_id = surface.children[0].id.clone();
    let original = surface.children[0].height.clone();
    let mut overrides = HashMap::new();
    execute_mouse_actions(
        &theme,
        0,
        &target_id,
        "set(self.height, 123)",
        None,
        ThemeRuntime::default(),
        &mut overrides,
    )
    .unwrap();
    let effective = apply_mouse_action_overrides(&theme, &overrides);
    assert_eq!(effective.surfaces[0].children[0].height.0, "123");
    assert_eq!(theme.surfaces[0].children[0].height, original);
    execute_mouse_actions(
        &theme,
        0,
        &target_id,
        "reset(self.height)",
        None,
        ThemeRuntime::default(),
        &mut overrides,
    )
    .unwrap();
    assert!(overrides.is_empty());
}

#[test]
fn tray_root_can_toggle_the_main_root_on_another_surface() {
    let theme = ThemeDocument::starter();
    let tray_id = theme.surfaces[1].id.clone();
    let click = theme.surfaces[1]
        .mouse_events
        .as_ref()
        .unwrap()
        .click
        .clone();
    let mut overrides = HashMap::new();
    execute_mouse_actions(
        &theme,
        1,
        &tray_id,
        &click,
        None,
        ThemeRuntime::default(),
        &mut overrides,
    )
    .unwrap();

    let key = MouseActionOverrideKey {
        surface_index: 0,
        object_id: "main".into(),
        property: MouseActionProperty::Render,
    };
    assert_eq!(overrides.get(&key).map(|value| value.0.as_str()), Some("0"));
    assert!(!surface_should_render(
        &apply_mouse_action_overrides(&theme, &overrides),
        0,
        None,
        ThemeRuntime::default()
    ));
}

#[test]
fn increase_and_decrease_accumulate_from_the_effective_value() {
    let mut theme = ThemeDocument::starter();
    theme.id = "mouse-adjustments".into();
    let target_id = theme.surfaces[0].children[0].id.clone();
    theme.surfaces[0].children[0].width = 100.0.into();
    let mut overrides = HashMap::new();
    for script in [
        "increase(self.width, 10)",
        "increase(self.width, 10)",
        "decrease(self.width, 5)",
    ] {
        execute_mouse_actions(
            &theme,
            0,
            &target_id,
            script,
            None,
            ThemeRuntime::default(),
            &mut overrides,
        )
        .unwrap();
    }
    let effective = apply_mouse_action_overrides(&theme, &overrides);
    assert_eq!(effective.surfaces[0].children[0].width.0, "115");
    assert_eq!(theme.surfaces[0].children[0].width.0, "100");
}

#[test]
fn dashboard_and_context_menu_actions_emit_ordered_effects() {
    let theme = ThemeDocument::starter();
    let self_id = theme.surfaces[0].id.clone();
    let effects = execute_mouse_actions(
        &theme,
        0,
        &self_id,
        "show_dashboard(); toggle_dashboard(); open_url(\"https://example.com/usage\"); show_context_menu()",
        None,
        ThemeRuntime::default(),
        &mut HashMap::new(),
    )
    .unwrap();
    assert_eq!(
        effects,
        vec![
            MouseActionEffect::ShowDashboard,
            MouseActionEffect::ToggleDashboard,
            MouseActionEffect::OpenUrl("https://example.com/usage".into()),
            MouseActionEffect::ShowContextMenu(None),
        ]
    );
}

#[test]
fn hit_testing_selects_the_topmost_interactive_layer() {
    let mut theme = ThemeDocument::starter();
    theme.id = "mouse-hit-test".into();
    let surface = &mut theme.surfaces[0];
    surface.width = 100.0.into();
    surface.height = 100.0.into();
    surface.children.clear();
    for id in ["bottom", "top"] {
        let mut object = SceneObject::object(id, id);
        object.parent = Some(surface.id.clone());
        object.width = 50.0.into();
        object.height = 50.0.into();
        object.mouse_events = Some(MouseEvents {
            click: "show_dashboard()".into(),
            ..Default::default()
        });
        surface.children.push(object);
    }
    assert_eq!(
        hit_test_mouse_event(&theme, 0, 25.0, 25.0, None, ThemeRuntime::default()),
        Some("top".into())
    );
}

#[test]
fn headline_follows_the_window_closest_to_its_limit() {
    use crate::models::{CreditsSection, UsageData, UsageSection};

    let percent = |value: f64| UsageSection {
        available: true,
        percentage: value,
        resets_at: None,
    };
    let context = |usage: UsageData| {
        DataContext::from_usage(
            Some(&AppUsageData::from_iter([(ProviderId::Codex, usage)])),
            &Canvas::default(),
        )
    };

    // A disabled session window must not hold the badge at zero while the
    // weekly allowance is spent.
    let spent_weekly = context(UsageData {
        session: percent(0.0),
        weekly: percent(100.0),
        ..Default::default()
    });
    assert_eq!(spent_weekly.get("codex.headline.percentage"), Some(100.0));

    let busy_session = context(UsageData {
        session: percent(72.0),
        weekly: percent(12.0),
        ..Default::default()
    });
    assert_eq!(busy_session.get("codex.headline.percentage"), Some(72.0));

    // Once credits are covering the overflow they are the live figure.
    let on_credits = context(UsageData {
        session: percent(0.0),
        weekly: percent(100.0),
        credits: Some(CreditsSection {
            percentage: 41.0,
            remaining: 24.1,
            total: 40.83,
        }),
        ..Default::default()
    });
    assert_eq!(on_credits.get("codex.headline.percentage"), Some(41.0));
}

#[test]
fn codex_session_bindings_fall_back_without_hiding_the_exact_five_hour_window() {
    use crate::models::{UsageData, UsageSection};
    use std::time::{Duration, UNIX_EPOCH};

    let reset = UNIX_EPOCH + Duration::from_secs(1_787_198_224);
    let usage = UsageData {
        session: UsageSection::default(),
        weekly: UsageSection {
            available: true,
            percentage: 83.0,
            resets_at: Some(reset),
        },
        ..Default::default()
    };
    let context = DataContext::from_usage(
        Some(&AppUsageData::from_iter([(ProviderId::Codex, usage)])),
        &Canvas::default(),
    );

    // Existing custom themes keep the primary-window behavior they saw
    // before Codex windows were classified by duration.
    assert_eq!(context.get("codex.session.percentage"), Some(83.0));
    assert_eq!(context.get("codex.session.remaining"), Some(17.0));
    assert_eq!(
        context.get("codex.session.reset.unix"),
        context.get("codex.weekly.reset.unix")
    );
    assert_eq!(context.get("active.session.percentage"), Some(83.0));
    assert_eq!(context.get("codex.session.available"), Some(1.0));
    assert_eq!(context.get("active.session.available"), Some(1.0));
    assert_eq!(context.get("codex.five_hour.available"), Some(0.0));
    assert_eq!(context.get("active.five_hour.available"), Some(0.0));
    assert_eq!(context.get("codex.weekly.available"), Some(1.0));

    // New and bundled themes can still address the actual five-hour window.
    assert_eq!(context.get("codex.five_hour.percentage"), Some(0.0));
    assert_eq!(context.get("codex.five_hour.remaining"), Some(100.0));
    assert_eq!(context.get("codex.five_hour.reset.unix"), Some(0.0));
    assert_eq!(context.get("codex.weekly.percentage"), Some(83.0));
}

#[test]
fn codex_session_bindings_use_the_real_five_hour_window_when_present() {
    use crate::models::{UsageData, UsageSection};
    use std::time::{Duration, UNIX_EPOCH};

    let usage = UsageData {
        session: UsageSection {
            available: true,
            percentage: 12.0,
            resets_at: Some(UNIX_EPOCH + Duration::from_secs(1_787_100_000)),
        },
        weekly: UsageSection {
            available: true,
            percentage: 83.0,
            resets_at: Some(UNIX_EPOCH + Duration::from_secs(1_787_198_224)),
        },
        ..Default::default()
    };
    let context = DataContext::from_usage(
        Some(&AppUsageData::from_iter([(ProviderId::Codex, usage)])),
        &Canvas::default(),
    );

    assert_eq!(context.get("codex.session.percentage"), Some(12.0));
    assert_eq!(context.get("codex.five_hour.percentage"), Some(12.0));
    assert_eq!(context.get("codex.session.available"), Some(1.0));
    assert_eq!(context.get("codex.five_hour.available"), Some(1.0));
    assert_ne!(
        context.get("codex.session.reset.unix"),
        context.get("codex.weekly.reset.unix")
    );
}

#[test]
fn reported_windows_are_available_even_when_idle_without_reset_times() {
    use crate::models::{UsageData, UsageSection};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let empty = DataContext::from_usage(None, &Canvas::default());
    for name in PROVIDER_DESCRIPTORS
        .iter()
        .map(|provider| provider.key)
        .chain(["active"])
    {
        for window in ["session", "five_hour", "weekly", "monthly"] {
            assert_eq!(empty.get(&format!("{name}.{window}.available")), Some(0.0));
        }
    }
    for reset in [
        None,
        Some(UNIX_EPOCH),
        Some(SystemTime::now() + Duration::from_secs(3600)),
    ] {
        let usage = UsageData {
            session: UsageSection {
                available: true,
                percentage: 0.0,
                resets_at: reset,
            },
            weekly: UsageSection {
                available: true,
                percentage: 0.0,
                resets_at: reset,
            },
            monthly: Some(UsageSection::default()),
            ..Default::default()
        };
        let data = AppUsageData::from_iter(
            PROVIDER_DESCRIPTORS
                .iter()
                .map(|provider| (provider.id, usage.clone())),
        );
        let context = DataContext::from_usage(Some(&data), &Canvas::default());
        for name in PROVIDER_DESCRIPTORS
            .iter()
            .map(|provider| provider.key)
            .chain(["active"])
        {
            for window in ["session", "five_hour", "weekly"] {
                assert_eq!(
                    context.get(&format!("{name}.{window}.available")),
                    Some(1.0)
                );
            }
            // Monthly is explicitly optional, so no reset timestamp is needed.
            assert_eq!(context.get(&format!("{name}.monthly.available")), Some(1.0));
        }
    }
}

#[test]
fn absent_windows_and_monthly_labels_are_defined_for_every_provider() {
    let data = AppUsageData::from_iter(
        PROVIDER_DESCRIPTORS
            .iter()
            .map(|provider| (provider.id, crate::models::UsageData::default())),
    );
    for data in [None, Some(&data)] {
        let context = DataContext::from_usage(data, &Canvas::default());
        for name in PROVIDER_DESCRIPTORS
            .iter()
            .map(|provider| provider.key)
            .chain(["active"])
        {
            for window in ["session", "five_hour", "weekly", "monthly"] {
                assert_eq!(
                    context.get(&format!("{name}.{window}.available")),
                    Some(0.0)
                );
            }
            let label = format!("{{{name}.monthly.label}}");
            assert!(validate_template(&label, &context).is_empty());
            assert_eq!(format_template(&label, &context), "30d");
            assert_eq!(
                context.get(&format!("{name}.monthly.percentage")),
                Some(0.0)
            );
            assert_eq!(
                context.get(&format!("{name}.monthly.remaining")),
                Some(100.0)
            );
            assert_eq!(
                context.get(&format!("{name}.monthly.reset.seconds")),
                Some(0.0)
            );
        }
    }
}

#[test]
fn idle_codex_session_does_not_fall_back_to_a_used_weekly_window() {
    use crate::models::{UsageData, UsageSection};
    let data = AppUsageData::from_iter([(
        ProviderId::Codex,
        UsageData {
            session: UsageSection {
                available: true,
                ..Default::default()
            },
            weekly: UsageSection {
                available: true,
                percentage: 83.0,
                resets_at: None,
            },
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage(Some(&data), &Canvas::default());
    for name in ["codex", "active"] {
        assert_eq!(context.get(&format!("{name}.session.available")), Some(1.0));
        assert_eq!(
            context.get(&format!("{name}.session.percentage")),
            Some(0.0)
        );
        assert_eq!(context.get(&format!("{name}.weekly.available")), Some(1.0));
        assert_eq!(
            context.get(&format!("{name}.weekly.percentage")),
            Some(83.0)
        );
    }
}

#[test]
fn credit_badges_abbreviate_a_balance_too_wide_for_the_tray() {
    use crate::models::{CreditsSection, UsageData};

    let context = |balance: f64| {
        DataContext::from_usage(
            Some(&AppUsageData::from_iter([(
                ProviderId::Codex,
                UsageData {
                    credits: Some(CreditsSection {
                        percentage: 10.0,
                        remaining: balance,
                        total: 2000.0,
                    }),
                    ..Default::default()
                },
            )])),
            &Canvas::default(),
        )
    };

    // Up to three figures the badge shows whole dollars.
    assert_eq!(
        format_template("{codex.credits.balance:0}", &context(39.25)),
        "39"
    );
    assert_eq!(
        format_template("{codex.credits.balance:0}", &context(450.0)),
        "450"
    );
    // Four will not fit, so the tray falls back to thousands.
    assert_eq!(
        format_template("{codex.credits.balance / 1000:0.0}k", &context(1234.0)),
        "1.2k"
    );
}

#[test]
fn countdown_display_values_invert_usage_without_moving_the_thresholds() {
    use crate::models::{CreditsSection, UsageData, UsageSection};

    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        UsageData {
            session: UsageSection {
                available: true,
                percentage: 25.0,
                resets_at: None,
            },
            weekly: UsageSection {
                available: true,
                percentage: 60.0,
                resets_at: None,
            },
            credits: Some(CreditsSection {
                percentage: 40.0,
                remaining: 24.1,
                total: 40.83,
            }),
            ..Default::default()
        },
    )]);
    let canvas = Canvas::default();
    let context = |countdown: bool| {
        DataContext::from_usage_with_runtime(
            Some(&usage),
            &canvas,
            ThemeRuntime::default().with_countdown(countdown),
        )
    };

    let counting_up = context(false);
    assert_eq!(counting_up.get("display.countdown"), Some(0.0));
    assert_eq!(counting_up.get("claude.session.display"), Some(25.0));
    assert_eq!(counting_up.get("claude.weekly.display"), Some(60.0));
    assert_eq!(counting_up.get("claude.credits.display"), Some(40.0));
    assert_eq!(counting_up.get("claude.headline.display"), Some(40.0));
    assert_eq!(
        format_template("{claude.session:usage_line}", &counting_up),
        "25%"
    );

    let counting_down = context(true);
    assert_eq!(counting_down.get("display.countdown"), Some(1.0));
    assert_eq!(counting_down.get("claude.session.display"), Some(75.0));
    assert_eq!(counting_down.get("claude.weekly.display"), Some(40.0));
    assert_eq!(counting_down.get("claude.credits.display"), Some(60.0));
    assert_eq!(counting_down.get("claude.headline.display"), Some(60.0));
    assert_eq!(
        format_template("{claude.session.display:usage_line}", &counting_down),
        "75%"
    );

    // Severity is what a theme colours by, so the spent share never flips.
    for context in [counting_up, counting_down] {
        assert_eq!(
            format_template("{claude.session:usage_line}", &context),
            "25%"
        );
        assert_eq!(
            format_template("{claude.session:usage_badge}", &context),
            "25%"
        );
        assert_eq!(context.get("claude.session.percentage"), Some(25.0));
        assert_eq!(context.get("claude.session.remaining"), Some(75.0));
        assert_eq!(context.get("claude.weekly.percentage"), Some(60.0));
        assert_eq!(context.get("claude.headline.percentage"), Some(40.0));
        assert_eq!(context.get("claude.headline.remaining"), Some(60.0));
    }
}

#[test]
fn classic_usage_direction_defaults_to_used_until_enabled() {
    use crate::app_settings::SettingsFile;
    use crate::models::{UsageData, UsageSection};

    let theme = ThemeDocument::starter();
    let gauge = theme.surfaces[0]
        .children
        .iter()
        .find(|object| object.id == "claude-session-segments")
        .unwrap();
    let label = theme.surfaces[0]
        .children
        .iter()
        .find(|object| object.id == "claude-session-value")
        .unwrap();
    let SceneContent::Progress { value, .. } = &gauge.content else {
        panic!("expected gauge")
    };
    let SceneContent::Text { template, .. } = &label.content else {
        panic!("expected label")
    };
    let settings = SettingsFile::default();
    assert!(!settings.usage_countdown);
    let usage = AppUsageData::from_iter([(
        ProviderId::Claude,
        UsageData {
            session: UsageSection {
                available: true,
                percentage: 25.0,
                resets_at: None,
            },
            ..Default::default()
        },
    )]);
    for (countdown, expected, text) in
        [(settings.usage_countdown, 25.0, "25%"), (true, 75.0, "75%")]
    {
        let context = DataContext::from_usage_with_runtime(
            Some(&usage),
            &Canvas::default(),
            ThemeRuntime::default().with_countdown(countdown),
        );
        assert_eq!(evaluate(&value.0, &context).unwrap(), expected);
        assert_eq!(format_template(template, &context), text);
    }
}

#[test]
fn display_summaries_preserve_status_reset_formatting_and_legacy_tokens() {
    let mut context = DataContext::from_usage(None, &Canvas::default());
    context.insert("data.loading", 0.0);
    context.insert("data.poll_ok", 1.0);
    context.insert("claude.available", 1.0);
    context.insert("claude.session.percentage", 25.0);
    context.insert("claude.session.display", 75.0);
    context.insert("claude.session.reset.unix", 1.0);
    context.insert("claude.session.reset.seconds", 3_600.0);

    // Explicit and legacy summaries can coexist in the same theme.
    let template = "{claude.session:usage_line} / {claude.session.display:usage_line}";
    assert!(validate_template(template, &context).is_empty());
    assert_eq!(format_template(template, &context), "25% · 1h / 75% · 1h");
    assert_eq!(
        format_template("{claude.session.display:usage_badge}", &context),
        "75%"
    );

    for format in ["usage_line", "usage_badge"] {
        let token = format!("{{claude.session.display:{format}}}");
        context.insert("data.loading", 1.0);
        assert_eq!(format_template(&token, &context), "--");
        context.insert("data.loading", 0.0);
        context.insert("data.has_error", 1.0);
        assert_eq!(format_template(&token, &context), "!");
        context.insert("data.has_error", 0.0);
        context.insert("claude.available", 0.0);
        assert_eq!(format_template(&token, &context), "!");
        context.insert("claude.available", 1.0);
        assert_eq!(
            format_template(&token, &context),
            if format == "usage_line" {
                "75% · 1h"
            } else {
                "75%"
            }
        );
    }
    for invalid in [
        "claude.session.display.extra",
        "claude.session.unknown",
        "claude.headline.display",
    ] {
        assert!(format_usage_line(invalid, &context).is_none());
    }
}

#[test]
fn copilot_tray_badges_follow_usage_direction_and_keep_warning_thresholds() {
    use crate::models::{UsageData, UsageSection};

    for theme in [
        ThemeDocument::starter(),
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap(),
    ] {
        assert!(theme.validate().is_empty());
        let surface = theme
            .surfaces
            .iter()
            .find(|surface| surface.id == "copilot-tray-icon")
            .unwrap();
        let runtime =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Copilot]));
        let loading = DataContext::from_usage_with_runtime(None, &Canvas::default(), runtime);
        let placeholder = surface
            .children
            .iter()
            .find(|object| object.id == "copilot-tray-placeholder")
            .unwrap();
        assert_ne!(evaluate(&placeholder.render.0, &loading).unwrap(), 0.0);
        let SceneContent::Text { template, .. } = &placeholder.content else {
            panic!("Copilot placeholder must contain text");
        };
        assert_eq!(format_template(template, &loading), "Cp");

        for spent in [
            0.0, 5.0, 9.49, 9.5, 42.0, 90.0, 90.5, 95.0, 99.49, 99.5, 100.0,
        ] {
            for countdown in [false, true] {
                let usage = AppUsageData::from_iter([(
                    ProviderId::Copilot,
                    UsageData {
                        weekly: UsageSection {
                            available: true,
                            percentage: spent,
                            resets_at: None,
                        },
                        ..Default::default()
                    },
                )]);
                let context = DataContext::from_usage_with_runtime(
                    Some(&usage),
                    &Canvas::default(),
                    runtime.with_countdown(countdown),
                );
                let badges: Vec<_> = surface
                    .children
                    .iter()
                    .filter(|object| {
                        object.id.contains("digit")
                            && evaluate(&object.render.0, &context).unwrap() != 0.0
                    })
                    .collect();
                assert_eq!(
                    badges.len(),
                    1,
                    "{}: {spent}, countdown={countdown}",
                    theme.id
                );
                let badge = badges[0];
                assert_eq!(badge.id.contains("high"), spent >= 90.0);
                let displayed = if countdown { 100.0 - spent } else { spent };
                let SceneContent::Text {
                    template,
                    font_size,
                    ..
                } = &badge.content
                else {
                    panic!("Copilot badge must contain text");
                };
                assert_eq!(
                    format_template(template, &context),
                    format!("{displayed:.0}")
                );
                let expected_size = if displayed < 9.5 {
                    50.0
                } else if displayed < 99.5 {
                    42.0
                } else {
                    30.0
                };
                assert_eq!(evaluate(&font_size.0, &context).unwrap(), expected_size);
            }
        }
    }
}

#[test]
fn the_classic_theme_shows_one_badge_digit_group_in_both_usage_directions() {
    use crate::models::{UsageData, UsageSection};

    let theme = ThemeDocument::starter();
    let percent = |value: f64| UsageSection {
        available: true,
        percentage: value,
        resets_at: None,
    };

    for provider in ProviderId::ALL {
        let surface_id = format!("{}-tray-icon", provider.descriptor().key);
        let Some(surface) = theme
            .surfaces
            .iter()
            .find(|surface| surface.id == surface_id)
        else {
            continue;
        };
        for spent in [0.0, 5.0, 42.0, 90.0, 95.0, 100.0] {
            for countdown in [false, true] {
                let usage = AppUsageData::from_iter([(
                    provider,
                    UsageData {
                        session: percent(spent),
                        weekly: percent(spent),
                        ..Default::default()
                    },
                )]);
                let context = DataContext::from_usage_with_runtime(
                    Some(&usage),
                    &Canvas::default(),
                    ThemeRuntime::from_providers(ProviderSet::from_enabled([provider]))
                        .with_countdown(countdown),
                );
                let badges: Vec<&str> = surface
                    .children
                    .iter()
                    .filter(|object| {
                        object.id.contains("digit")
                            && !object.id.contains("credit")
                            && evaluate(&object.render.0, &context).unwrap_or(0.0) != 0.0
                    })
                    .map(|object| object.id.as_str())
                    .collect();
                assert_eq!(
                    badges.len(),
                    1,
                    "{surface_id} at {spent}% spent with countdown {countdown}: {badges:?}"
                );
            }
        }
    }
}

#[test]
fn action_values_are_found_around_the_caret() {
    // `source` marks the caret with `|`.
    let at = |source: &str| {
        let caret = source.find('|').unwrap();
        action_value_at(&source.replace('|', ""), caret)
    };
    assert_eq!(at("set(self, width, |)"), Some(ActionValue::Bare));
    assert_eq!(at("set(self.width, 1|)"), Some(ActionValue::Bare));
    assert_eq!(
        at("increase(\"bar\", x, round(canvas.width|) / 2)"),
        Some(ActionValue::Bare)
    );
    assert_eq!(
        at("show_dashboard(); decrease(self, y, |"),
        Some(ActionValue::Bare),
        "an unfinished action still has a value"
    );
    assert_eq!(
        at("toggle(self, render)\nset(\"a,b\", x, |10)"),
        Some(ActionValue::Bare),
        "commas in a quoted layer id are not separators"
    );
    assert_eq!(
        at(r#"layer_actions("set(\"bar\", width, |10)")"#),
        Some(ActionValue::Quoted)
    );
    assert_eq!(at("set(self, |width, 1)"), None, "property, not value");
    assert_eq!(at("se|t(self, width, 1)"), None);
    assert_eq!(at("set(self, width, 1)|"), None);
    assert_eq!(at("set(|self, 1)"), None, "the target is not a value");
    assert_eq!(at("toggle(self, |render)"), None);
    assert_eq!(at("open_url(\"https://|\")"), None);
    assert_eq!(at(r#"layer_actions("toggle(self, |render)")"#), None);
    assert_eq!(at(r#"layer_actions(|"set(self, x, 1)")"#), None);
}

#[test]
fn compact_fluent_quad_antigravity_dual_and_solo_modes() {
    use crate::models::{UsageData, UsageSection};

    let theme: ThemeDocument =
        serde_json::from_str(include_str!("../themes/compact-fluent-quad.json")).unwrap();

    let gemini_section = UsageSection {
        available: true,
        percentage: 30.0,
        resets_at: None,
    };
    let external_section = UsageSection {
        available: true,
        percentage: 70.0,
        resets_at: None,
    };

    let mut usage = AppUsageData::default();
    usage.insert(
        ProviderId::Antigravity,
        UsageData {
            session: gemini_section.clone(),
            weekly: gemini_section.clone(),
            external_pool: Some(Box::new(UsageData {
                session: external_section.clone(),
                weekly: external_section.clone(),
                ..Default::default()
            })),
            ..Default::default()
        },
    );

    // 1. Solo Gemini
    {
        let runtime =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
                .with_antigravity_pools(true, false, 1.0);
        let mut context =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime);
        context.insert("system.dark", 1.0);
        assert_eq!(evaluate("antigravity.dual_mode", &context).unwrap(), 0.0);
        assert_eq!(
            evaluate("antigravity.gemini.enabled", &context).unwrap(),
            1.0
        );
        assert_eq!(
            evaluate("antigravity.external.enabled", &context).unwrap(),
            0.0
        );

        let find_render = |id: &str| {
            theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .map(|o| evaluate(&o.render.0, &context).unwrap() != 0.0)
                .unwrap_or(false)
        };

        assert!(find_render("antigravity-session-gemini-solo"));
        assert!(!find_render("antigravity-session-external-solo"));
        assert!(!find_render("antigravity-session-gemini-dual"));
        assert!(!find_render("antigravity-session-external-dual"));
        assert!(find_render("antigravity-session-gemini-value"));
        assert!(!find_render("antigravity-session-external-value"));
    }

    // 2. Solo External
    {
        let runtime =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
                .with_antigravity_pools(false, true, 1.0);
        let mut context =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime);
        context.insert("system.dark", 1.0);
        assert_eq!(evaluate("antigravity.dual_mode", &context).unwrap(), 0.0);
        assert_eq!(
            evaluate("antigravity.gemini.enabled", &context).unwrap(),
            0.0
        );
        assert_eq!(
            evaluate("antigravity.external.enabled", &context).unwrap(),
            1.0
        );

        let find_render = |id: &str| {
            theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .map(|o| evaluate(&o.render.0, &context).unwrap() != 0.0)
                .unwrap_or(false)
        };

        assert!(!find_render("antigravity-session-gemini-solo"));
        assert!(find_render("antigravity-session-external-solo"));
        assert!(!find_render("antigravity-session-gemini-dual"));
        assert!(!find_render("antigravity-session-external-dual"));
        assert!(!find_render("antigravity-session-gemini-value"));
        assert!(find_render("antigravity-session-external-value"));
    }

    // 3. Dual Mode Crossfade
    {
        // At opacity 1.0 (Gemini holding)
        let runtime =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
                .with_antigravity_pools(true, true, 1.0);
        let mut context =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime);
        context.insert("system.dark", 1.0);
        assert_eq!(evaluate("antigravity.dual_mode", &context).unwrap(), 1.0);

        let find_render = |id: &str| {
            theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .map(|o| evaluate(&o.render.0, &context).unwrap() != 0.0)
                .unwrap_or(false)
        };

        assert!(!find_render("antigravity-session-gemini-solo"));
        assert!(!find_render("antigravity-session-external-solo"));
        assert!(find_render("antigravity-session-gemini-dual"));
        assert!(find_render("antigravity-session-external-dual"));
        assert!(find_render("antigravity-session-gemini-value"));
        assert!(!find_render("antigravity-session-external-value"));

        // At opacity 0.5 (Mid-transition)
        let runtime_mid =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
                .with_antigravity_pools(true, true, 0.5);
        let mut context_mid =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime_mid);
        context_mid.insert("system.dark", 1.0);
        let find_render_mid = |id: &str| {
            theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .map(|o| evaluate(&o.render.0, &context_mid).unwrap() != 0.0)
                .unwrap_or(false)
        };
        assert!(find_render_mid("antigravity-session-gemini-value"));
        assert!(find_render_mid("antigravity-session-external-value"));

        // At opacity 0.0 (External holding)
        let runtime_ext =
            ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
                .with_antigravity_pools(true, true, 0.0);
        let mut context_ext =
            DataContext::from_usage_with_runtime(Some(&usage), &Canvas::default(), runtime_ext);
        context_ext.insert("system.dark", 1.0);
        let find_render_ext = |id: &str| {
            theme.surfaces[0]
                .children
                .iter()
                .find(|o| o.id == id)
                .map(|o| evaluate(&o.render.0, &context_ext).unwrap() != 0.0)
                .unwrap_or(false)
        };
        assert!(!find_render_ext("antigravity-session-gemini-value"));
        assert!(find_render_ext("antigravity-session-external-value"));
    }
}

#[test]
fn missing_antigravity_external_pool_draws_an_empty_gauge() {
    use crate::models::{UsageData, UsageSection};

    let usage = AppUsageData::from_iter([(
        ProviderId::Antigravity,
        UsageData {
            session: UsageSection {
                available: true,
                percentage: 25.0,
                resets_at: None,
            },
            ..Default::default()
        },
    )]);
    let context = DataContext::from_usage_with_runtime(
        Some(&usage),
        &Canvas::default(),
        ThemeRuntime::from_providers(ProviderSet::from_enabled([ProviderId::Antigravity]))
            .with_countdown(true),
    );
    let value = |expression: &str| evaluate(expression, &context).unwrap();
    assert_eq!(value("antigravity.gemini.session.display"), 75.0);
    assert_eq!(value("antigravity.gemini.weekly.display"), 0.0);
    assert_eq!(value("antigravity.external.session.display"), 0.0);
}

fn stacked_rows_theme() -> ThemeDocument {
    let (_, source) = BUILTIN_THEME_SOURCES
        .iter()
        .find(|(id, _)| *id == STACKED_ROWS_THEME_ID)
        .unwrap();
    let mut theme: ThemeDocument = serde_json::from_str(source).unwrap();
    theme.prepare_runtime();
    assert!(theme.validate().is_empty(), "{:?}", theme.validate());
    theme
}

fn stacked_rows_model_limit(model: &str, kind: &str, percentage: f64) -> crate::models::UsageLimit {
    crate::models::UsageLimit {
        key: format!("weekly_scoped_{}", model.to_ascii_lowercase()),
        kind: kind.into(),
        label: model.into(),
        model: Some(model.into()),
        is_active: true,
        usage: crate::models::UsageSection {
            available: true,
            percentage,
            resets_at: None,
        },
        ..Default::default()
    }
}

fn stacked_rows_credits() -> crate::models::CreditsSection {
    crate::models::CreditsSection {
        percentage: 40.0,
        remaining: 30.0,
        total: 50.0,
    }
}

#[test]
fn stacked_rows_draws_one_joined_row_per_reported_limit_and_hover_opens_its_flyout() {
    use crate::models::{UsageData, UsageSection};

    let theme = stacked_rows_theme();
    let section = |available| UsageSection {
        available,
        percentage: 0.0,
        resets_at: None,
    };
    let claude = |rows: [bool; 6]| UsageData {
        session: section(rows[0]),
        weekly: section(rows[1]),
        limits: [
            ("Fable", "weekly_scoped"),
            ("Opus", "seven_day_opus"),
            ("Sonnet", "seven_day_sonnet"),
        ]
        .into_iter()
        .zip(&rows[2..5])
        .filter(|(_, shown)| **shown)
        .map(|((model, kind), _)| stacked_rows_model_limit(model, kind, 0.0))
        .collect(),
        credits: rows[5].then(|| crate::models::CreditsSection {
            percentage: 0.0,
            ..stacked_rows_credits()
        }),
        ..Default::default()
    };
    let codex = |rows: [bool; 3]| UsageData {
        session: section(rows[0]),
        weekly: section(rows[1]),
        credits: rows[2].then(|| crate::models::CreditsSection {
            percentage: 0.0,
            ..stacked_rows_credits()
        }),
        ..Default::default()
    };
    // Whole-pixel rows that always fill the 36 px block, e.g. 7+7+7+7+8.
    let heights = |rows: usize| {
        let rows = rows.max(1);
        (0..rows)
            .map(|index| 36 * (index + 1) / rows - 36 * index / rows)
            .collect::<Vec<_>>()
    };
    let popups: Vec<usize> = theme
        .surfaces
        .iter()
        .enumerate()
        .filter(|(_, surface)| surface.id.ends_with("-popup"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(popups, [1, 2]);
    // Runs of identical pixels down one column of a provider's block. With
    // nothing used and no reset known, each row is a single flat track colour.
    let runs = |pixels: &[u32], width: u32, x: u32| {
        let column: Vec<u32> = (0..48).map(|y| pixels[(y * width + x) as usize]).collect();
        assert!(column[..6]
            .iter()
            .chain(&column[42..])
            .all(|p| p >> 24 == 0));
        assert!(column[6..42].iter().all(|p| p >> 24 > 0), "rows must join");
        let mut lengths = vec![1];
        for pair in column[6..42].windows(2) {
            if pair[0] == pair[1] {
                *lengths.last_mut().unwrap() += 1;
            } else {
                lengths.push(1);
            }
        }
        lengths
    };
    let runtime = ThemeRuntime::new(true, true, false);
    // Each block lays out its own rows. Exercise every subset independently,
    // then check both blocks together with uneven and full stacks.
    let claude_only = 0..64u16;
    let codex_only = (1..8).map(|mask| mask << 6);
    for bits in claude_only
        .chain(codex_only)
        .chain([0b010_100_101, 0b111_111_111])
    {
        let flag = |bit: u16| bits & (1 << bit) != 0;
        let claude_rows = (0..6).filter(|bit| flag(*bit)).count();
        let codex_rows = (6..9).filter(|bit| flag(*bit)).count();
        let data = AppUsageData::from_iter([
            (
                ProviderId::Claude,
                claude([flag(0), flag(1), flag(2), flag(3), flag(4), flag(5)]),
            ),
            (ProviderId::Codex, codex([flag(6), flag(7), flag(8)])),
        ]);
        let rendered = render_theme_surface_with_runtime(&theme, 0, Some(&data), runtime);
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        assert_eq!((rendered.width, rendered.height), (214, 48));
        for (x, rows) in [(42, claude_rows), (151, codex_rows)] {
            assert_eq!(
                runs(&rendered.pixels, rendered.width, x),
                heights(rows),
                "{bits:09b}"
            );
        }
        for &surface_index in &popups {
            assert!(!surface_should_render(
                &theme,
                surface_index,
                Some(&data),
                runtime
            ));
        }
    }

    let data = AppUsageData::from_iter([
        (
            ProviderId::Claude,
            claude([true, true, true, false, false, true]),
        ),
        (ProviderId::Codex, codex([false, true, false])),
    ]);
    for (group, popup, rows) in [("claude-group", 1, 4), ("codex-group", 2, 1)] {
        let mut overrides = HashMap::new();
        let enter = theme.surfaces[0]
            .children
            .iter()
            .find(|object| object.id == group)
            .and_then(|object| object.mouse_events.clone())
            .unwrap();
        execute_mouse_actions(
            &theme,
            0,
            group,
            &enter.mouse_enter,
            Some(&data),
            runtime,
            &mut overrides,
        )
        .unwrap();
        let effective = apply_mouse_action_overrides(&theme, &overrides);
        assert!(surface_should_render(
            &effective,
            popup,
            Some(&data),
            runtime
        ));
        let rendered = render_theme_surface_with_runtime(&effective, popup, Some(&data), runtime);
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        assert_eq!(
            resolve_surface_content_size(&effective, popup, Some(&data), runtime),
            (340, 16 + 40 + 12 + rows * 80 + (rows - 1) * 12 + 16)
        );
        // The flyout draws its own card, so the engine must not add its padded
        // floating card behind it as a second frame.
        let floating = runtime.with_nest(SurfaceNest::Floating);
        assert_eq!(surface_horizontal_padding(&theme, popup, floating), 0);
        let card = render_theme_surface_with_runtime(&effective, popup, Some(&data), floating);
        assert_eq!(card.width, 340);
        assert_eq!(card.pixels[0] >> 24, 0, "flyout corners stay transparent");
        execute_mouse_actions(
            &theme,
            0,
            group,
            &enter.mouse_leave,
            Some(&data),
            runtime,
            &mut overrides,
        )
        .unwrap();
        let effective = apply_mouse_action_overrides(&theme, &overrides);
        assert!(!surface_should_render(
            &effective,
            popup,
            Some(&data),
            runtime
        ));
    }
}

#[test]
fn stacked_rows_follows_the_usage_direction_and_reports_every_state() {
    use crate::models::{UsageData, UsageSection};
    use std::time::{Duration, SystemTime};

    let theme = stacked_rows_theme();
    // A quarter of the five-hour window has elapsed.
    let resets_at = Some(SystemTime::now() + Duration::from_secs(13_500));
    let usage = |percentage| UsageData {
        session: UsageSection {
            available: true,
            percentage,
            resets_at,
        },
        ..Default::default()
    };
    let object = |id: &str| {
        theme
            .surfaces
            .iter()
            .flat_map(|surface| &surface.children)
            .find(|object| object.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let context = |data: Option<&AppUsageData>, runtime: ThemeRuntime| {
        let mut context = DataContext::from_usage_with_runtime(data, &Canvas::default(), runtime);
        context.insert("system.dark", 1.0);
        context
    };
    let shown =
        |id: &str, context: &DataContext| evaluate(&object(id).render.0, context).unwrap() != 0.0;
    let text = |id: &str, context: &DataContext| match &object(id).content {
        SceneContent::Text { template, .. } => format_template(template, context),
        _ => panic!("{id} is not text"),
    };
    let runtime = ThemeRuntime::new(true, false, false);

    // Used: the bar fills a fifth and the pace line sits at 25%. Remaining:
    // the bar fills four fifths and the line moves to the 75% mark.
    let data = AppUsageData::from_iter([(ProviderId::Claude, usage(20.0))]);
    for (countdown, value, projection, pace, pace_x) in [
        (
            false,
            "20% used",
            "5% under pace · ~80% used at reset",
            "Pace 25%",
            34 + 17,
        ),
        (
            true,
            "80% left",
            "5% under pace · ~20% left at reset",
            "Pace 75%",
            34 + 49,
        ),
    ] {
        let runtime = runtime.with_countdown(countdown);
        let values = context(Some(&data), runtime);
        assert_eq!(text("claude-popup-5h-used", &values), value);
        assert!(shown("claude-popup-5h-status-ok", &values));
        assert!(!shown("claude-popup-5h-status-bad", &values));
        assert_eq!(text("claude-popup-5h-status-ok", &values), projection);
        assert_eq!(text("claude-popup-5h-pace-label", &values), pace);

        let rendered = render_theme_surface_with_runtime(&theme, 0, Some(&data), runtime);
        let pixel = |x: u32| rendered.pixels[(24 * rendered.width + x) as usize];
        assert_eq!(
            pixel(pace_x),
            0xFFFF00FF,
            "pace line, countdown={countdown}"
        );
        // Section 3 of the bar is track when a fifth is used, fill when four
        // fifths are left.
        assert_eq!(pixel(34 + 5) == pixel(34 + 40), countdown);
    }

    let over = AppUsageData::from_iter([(ProviderId::Claude, usage(50.0))]);
    let values = context(Some(&over), runtime);
    assert!(shown("claude-popup-5h-status-bad", &values));
    assert_eq!(
        text("claude-popup-5h-status-bad", &values),
        format!(
            "25% over pace · runs out in ~{}",
            format_template("{4500:duration}", &values)
        )
    );
    let spent = AppUsageData::from_iter([(ProviderId::Claude, usage(100.0))]);
    let values = context(Some(&spent), runtime);
    assert!(shown("claude-popup-5h-status-spent", &values));
    assert!(!shown("claude-popup-5h-status-bad", &values));

    // Extra usage, model quotas and a monthly Codex allowance get their own rows.
    let data = AppUsageData::from_iter([
        (
            ProviderId::Claude,
            UsageData {
                credits: Some(stacked_rows_credits()),
                limits: vec![stacked_rows_model_limit("Opus", "seven_day_opus", 30.0)],
                stale: true,
                ..usage(100.0)
            },
        ),
        (
            ProviderId::Codex,
            UsageData {
                weekly: UsageSection {
                    available: true,
                    percentage: 10.0,
                    resets_at,
                },
                weekly_label: Some("30d".into()),
                ..Default::default()
            },
        ),
    ]);
    let runtime = ThemeRuntime::new(true, true, false);
    for (countdown, credits, opus) in [
        (false, "40% used", "30% used"),
        (true, "60% left", "70% left"),
    ] {
        let values = context(Some(&data), runtime.with_countdown(countdown));
        assert!(shown("claude-popup-credits", &values));
        assert_eq!(text("claude-popup-credits-used", &values), credits);
        assert_eq!(text("claude-popup-opus-used", &values), opus);
    }
    let values = context(Some(&data), runtime);
    assert_eq!(
        text("claude-popup-credits-balance", &values),
        "$30.00 left of $50.00"
    );
    assert_eq!(text("codex-popup-7d-name", &values), "30 day");
    // 13,500 s left of a 30-day window is nearly all of it elapsed.
    assert_eq!(text("codex-popup-7d-pace-label", &values), "Pace 99%");
    assert_eq!(
        evaluate(&object("claude-block").visibility.0, &values).unwrap(),
        55.0
    );
    assert_eq!(
        evaluate(&object("codex-block").visibility.0, &values).unwrap(),
        100.0
    );
    assert!(shown("claude-popup-stale", &values));
    assert!(!shown("codex-popup-stale", &values));
    assert_eq!(text("claude-popup-vendor", &values), "Anthropic");
    let rendered = render_theme_surface_with_runtime(&theme, 1, Some(&data), runtime);
    assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);

    // With nothing to show, the flyout says why.
    for (poll_ok, has_error, state) in [
        (false, false, "waiting"),
        (false, true, "error"),
        (true, false, "none"),
    ] {
        let values = context(None, runtime.with_poll_state(poll_ok, has_error));
        for candidate in ["waiting", "error", "none"] {
            assert_eq!(
                shown(&format!("claude-popup-{candidate}"), &values),
                candidate == state,
                "{state}: {candidate}"
            );
        }
    }
}
