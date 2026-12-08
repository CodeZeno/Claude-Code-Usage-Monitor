#![allow(unsafe_code, reason = "calls Win32 APIs through the windows crate")]

use std::path::PathBuf;

use eframe::egui;
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetDC, GetFontData, ReleaseDC, SelectObject, GDI_ERROR,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::localization::LanguageId;
use crate::providers::ProviderId;
use crate::ui::tokens::{CONTROL_CORNER_RADIUS, CONTROL_HEIGHT, DROPDOWN_CORNER_RADIUS};

const LUCIDE_FONT_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lucide-subset.ttf"));
const UI_FALLBACK_FONT_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui-fallback.ttf"));
/// Lucide ships no GitHub or AI-provider logos, so the brand marks ride along
/// as a companion font that joins the `lucide` family as a fallback. It is
/// checked in rather than rebuilt, since the artwork only changes when a
/// provider is added.
///
/// Every glyph shares Lucide's geometry, which is what a new mark has to match:
/// a 1000-unit em with the baseline at zero, ascent 1000 and descent 0, a
/// full-em advance, and the source artwork's square viewBox scaled to 958 units
/// and centred on (500, 498). Fitting the viewBox rather than the ink keeps the
/// padding the artwork was drawn with, so marks stay evenly sized next to each
/// other. TrueType has no even-odd fill rule, so an SVG drawn that way needs
/// flattening to clockwise-wound, non-overlapping contours first, or counters
/// such as the Codex terminal and the OpenCode ring fill in solid.
///
/// The font also maps U+0020 to an empty glyph. GDI, which draws theme
/// provider-logo layers, treats a font whose characters all sit in
/// U+F000..U+F0FF as a symbol font and then finds none of its glyphs by
/// codepoint, so keep that space when the font is rebuilt.
///
/// | Codepoint | Mark        | Source artwork                         |
/// | --------- | ----------- | -------------------------------------- |
/// | U+F000    | GitHub      | Simple Icons (CC0-1.0)                 |
/// | U+F001    | Claude      | Lobe Icons (MIT)                       |
/// | U+F002    | Codex       | Lobe Icons (MIT)                       |
/// | U+F003    | Antigravity | Lobe Icons (MIT)                       |
/// | U+F004    | OpenCode    | Lobe Icons (MIT)                       |
/// | U+F005    | Cursor      | Lobe Icons (MIT)                       |
/// | U+F006    | Grok        | Lobe Icons (MIT)                       |
/// | U+F007    | Copilot     | Lobe Icons (MIT)                       |
/// | U+F008    | Mistral     | Mistral AI brand kit, on its 7x5 grid  |
/// | U+F009    | OpenRouter  | OpenRouter mark contributed in #192    |
/// | U+F00A    | Devin       | Lobe Icons (MIT)                       |
///
/// Those licences cover the path data. The logos remain the trademarks of their
/// owners and identify the provider a setting belongs to.
pub(crate) const BRAND_MARK_FONT_BYTES: &[u8] = include_bytes!("../icons/brand-marks.ttf");

/// Private-use codepoint of the GitHub mark. Lucide's own glyphs sit below
/// U+E800, so this cannot collide with the generated subset.
pub(crate) const GITHUB_MARK_GLYPH: char = '\u{f000}';

/// Private-use codepoint of a provider's brand mark, mapped as documented on
/// [`BRAND_MARK_FONT_BYTES`]. Adding a provider means drawing its mark into the
/// font at the next free codepoint and extending this match, which the compiler
/// asks for. `every_brand_mark_rasterizes_from_the_lucide_family` then checks
/// that the glyph actually arrived.
pub(crate) const fn provider_mark_glyph(provider: ProviderId) -> char {
    match provider {
        ProviderId::Claude => '\u{f001}',
        ProviderId::Codex => '\u{f002}',
        ProviderId::Antigravity => '\u{f003}',
        ProviderId::OpenCode => '\u{f004}',
        ProviderId::Cursor => '\u{f005}',
        ProviderId::Grok => '\u{f006}',
        ProviderId::Copilot => '\u{f007}',
        ProviderId::Mistral => '\u{f008}',
        ProviderId::OpenRouter => '\u{f009}',
        ProviderId::Devin => '\u{f00a}',
    }
}

const _: () = {
    let mut i = 0;
    while i < ProviderId::ALL.len() {
        let mark = provider_mark_glyph(ProviderId::ALL[i]);
        assert!(mark != GITHUB_MARK_GLYPH, "provider shares the GitHub mark");
        let mut j = 0;
        while j < i {
            assert!(
                mark != provider_mark_glyph(ProviderId::ALL[j]),
                "providers share a mark"
            );
            j += 1;
        }
        i += 1;
    }
};

/// Installs the shared fonts, palette, widget visuals, and spacing used by the UI.
pub(crate) fn configure_style(context: &egui::Context, language: LanguageId) {
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "ui-fallback".into(),
        egui::FontData::from_static(UI_FALLBACK_FONT_BYTES).into(),
    );
    fonts.font_data.insert(
        "lucide".into(),
        egui::FontData::from_static(LUCIDE_FONT_BYTES).into(),
    );
    fonts.font_data.insert(
        "brand-marks".into(),
        egui::FontData::from_static(BRAND_MARK_FONT_BYTES).into(),
    );
    let native_menu_font = load_native_menu_font(&mut fonts);

    let mut proportional = Vec::new();
    if load_windows_font(&mut fonts, "segoe-ui", "segoeui.ttf") {
        proportional.push("segoe-ui".into());
    }
    load_language_fonts(&mut fonts, &mut proportional, language);
    proportional.push("ui-fallback".into());
    fonts
        .families
        .insert(egui::FontFamily::Proportional, proportional.clone());
    let mut native_menu_family = native_menu_font.into_iter().collect::<Vec<_>>();
    native_menu_family.extend(proportional.iter().cloned());
    native_menu_family.dedup();
    fonts.families.insert(
        egui::FontFamily::Name("native-menu".into()),
        native_menu_family,
    );

    let mut monospace = Vec::new();
    if load_windows_font(&mut fonts, "consolas", "consola.ttf") {
        monospace.push("consolas".into());
    }
    monospace.extend(proportional);
    fonts
        .families
        .insert(egui::FontFamily::Monospace, monospace);
    fonts.families.insert(
        egui::FontFamily::Name("ui-fallback".into()),
        vec!["ui-fallback".into()],
    );
    fonts.families.insert(
        egui::FontFamily::Name("lucide".into()),
        vec!["lucide".into(), "brand-marks".into()],
    );
    context.set_fonts(fonts);

    // The dashboard uses dark surfaces regardless of the Windows app theme.
    // Keep egui's text colors and widget style on the same dark palette.
    context.set_theme(egui::Theme::Dark);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = menu_surface();
    visuals.window_fill = egui::Color32::from_rgb(38, 38, 38);
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(48, 48, 48);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(58, 58, 58);
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(65, 54, 51);
    visuals.selection.bg_fill = egui::Color32::from_rgb(76, 78, 84);
    visuals.faint_bg_color = egui::Color32::from_rgb(37, 37, 37);
    // Text edits use `extreme_bg_color`, while dropdowns and numeric fields use
    // the inactive widget surface. Keep them on the same surface so changing a
    // field type does not also change its apparent depth.
    visuals.extreme_bg_color = visuals.widgets.inactive.weak_bg_fill;
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(CONTROL_CORNER_RADIUS);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(CONTROL_CORNER_RADIUS);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(CONTROL_CORNER_RADIUS);
    visuals.widgets.open.corner_radius = egui::CornerRadius::same(CONTROL_CORNER_RADIUS);
    visuals.menu_corner_radius = egui::CornerRadius::same(DROPDOWN_CORNER_RADIUS);
    context.set_visuals(visuals);

    let mut style = (*context.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = egui::vec2(9.0, 8.0);
    // Keep intrinsic button content below CONTROL_HEIGHT so interact_size can
    // define one exact visual height for text, icon, and mixed-content buttons.
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = CONTROL_HEIGHT;
    style.spacing.indent = 16.0;
    context.set_style_of(egui::Theme::Dark, style);
}

/// Loads the exact font selected by Windows for native menus. Reading the
/// selected GDI font avoids assuming that every machine still uses Segoe UI.
fn load_native_menu_font(fonts: &mut egui::FontDefinitions) -> Option<String> {
    // SAFETY: `metrics` is a live local whose `cbSize` is passed as uiParam, as
    // SPI_GETNONCLIENTMETRICS requires. The DC and font are checked for validity, the second
    // GetFontData buffer is exactly the `size` bytes reported by the first, the previous object
    // is reselected, and the font and DC are released once each.
    unsafe {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some(std::ptr::from_mut(&mut metrics).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;

        let face_length = metrics
            .lfMenuFont
            .lfFaceName
            .iter()
            .position(|character| *character == 0)
            .unwrap_or(metrics.lfMenuFont.lfFaceName.len());
        let face = String::from_utf16_lossy(&metrics.lfMenuFont.lfFaceName[..face_length]);
        if face.eq_ignore_ascii_case("Segoe UI")
            && load_windows_font(fonts, "native-menu-face", "segoeui.ttf")
        {
            return Some("native-menu-face".into());
        }
        if face.eq_ignore_ascii_case("Segoe UI Variable")
            && load_windows_font(fonts, "native-menu-face", "SegUIVar.ttf")
        {
            return Some("native-menu-face".into());
        }

        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let font = CreateFontIndirectW(std::ptr::from_ref(&metrics.lfMenuFont));
        if font.is_invalid() {
            ReleaseDC(None, hdc);
            return None;
        }
        let previous = SelectObject(hdc, font.into());
        let size = GetFontData(hdc, 0, 0, None, 0);
        let mut bytes = if size == GDI_ERROR as u32 || size == 0 {
            None
        } else {
            let mut bytes = vec![0; size as usize];
            (GetFontData(hdc, 0, 0, Some(bytes.as_mut_ptr().cast()), size) == size).then_some(bytes)
        };
        if !previous.is_invalid() {
            SelectObject(hdc, previous);
        }
        let _ = DeleteObject(font.into());
        ReleaseDC(None, hdc);

        let bytes = bytes.take()?;
        let name = "native-menu-face".to_string();
        fonts
            .font_data
            .insert(name.clone(), egui::FontData::from_owned(bytes).into());
        Some(name)
    }
}

fn load_windows_font(fonts: &mut egui::FontDefinitions, name: &str, file_name: &str) -> bool {
    let windows_directory = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let Ok(bytes) = std::fs::read(windows_directory.join("Fonts").join(file_name)) else {
        return false;
    };
    fonts
        .font_data
        .insert(name.into(), egui::FontData::from_owned(bytes).into());
    true
}

fn load_language_fonts(
    fonts: &mut egui::FontDefinitions,
    family: &mut Vec<String>,
    preferred_language: LanguageId,
) {
    // Every language selector uses native names. Prefer the active language's
    // glyph forms, then add the other Windows UI script fonts as fallbacks so
    // every native name remains readable in a single selector.
    for language in std::iter::once(preferred_language).chain(
        LanguageId::ALL
            .into_iter()
            .filter(|language| *language != preferred_language),
    ) {
        let candidate = language.windows_font();
        if let Some((name, file_name)) = candidate {
            if !family.iter().any(|existing| existing == name)
                && load_windows_font(fonts, name, file_name)
            {
                family.push(name.to_owned());
            }
        }
    }
}

pub(crate) fn accent() -> egui::Color32 {
    egui::Color32::from_rgb(217, 119, 87)
}

pub(crate) fn accent_hover_border() -> egui::Color32 {
    egui::Color32::from_rgb(157, 73, 45)
}

pub(crate) fn menu_surface() -> egui::Color32 {
    egui::Color32::from_rgb(32, 32, 32)
}

pub(crate) fn muted() -> egui::Color32 {
    egui::Color32::from_rgb(143, 146, 156)
}

pub(crate) fn selected_menu_fill() -> egui::Color32 {
    egui::Color32::from_rgb(49, 49, 49)
}

pub(crate) fn helper_surface() -> egui::Color32 {
    egui::Color32::from_rgb(21, 22, 26)
}

pub(crate) fn helper_card_surface() -> egui::Color32 {
    egui::Color32::from_rgb(24, 25, 29)
}

pub(crate) fn helper_border() -> egui::Color32 {
    egui::Color32::from_rgb(48, 50, 57)
}

pub(crate) fn success() -> egui::Color32 {
    egui::Color32::from_rgb(78, 201, 143)
}

pub(crate) fn danger() -> egui::Color32 {
    egui::Color32::from_rgb(232, 119, 95)
}

pub(crate) fn toggle_inactive() -> egui::Color32 {
    egui::Color32::from_rgb(72, 72, 72)
}

pub(crate) fn toggle_inactive_hover() -> egui::Color32 {
    egui::Color32::from_rgb(92, 92, 92)
}

pub(crate) fn toggle_knob() -> egui::Color32 {
    egui::Color32::from_rgb(245, 245, 245)
}

pub(crate) fn toggle_label() -> egui::Color32 {
    egui::Color32::from_rgb(218, 218, 218)
}

pub(crate) fn anchor_outline() -> egui::Color32 {
    egui::Color32::from_rgb(128, 131, 140)
}

pub(crate) fn anchor_idle_fill() -> egui::Color32 {
    egui::Color32::from_rgb(35, 37, 42)
}

pub(crate) fn checkerboard_dark() -> egui::Color32 {
    egui::Color32::from_gray(72)
}

pub(crate) fn checkerboard_light() -> egui::Color32 {
    egui::Color32::from_gray(176)
}

pub(crate) fn section_surface() -> egui::Color32 {
    egui::Color32::from_rgb(35, 35, 35)
}

pub(crate) fn section_border() -> egui::Color32 {
    egui::Color32::from_rgb(54, 54, 54)
}

pub(crate) fn setting_separator_color() -> egui::Color32 {
    egui::Color32::from_rgb(53, 53, 53)
}

pub(crate) fn menu_hover() -> egui::Color32 {
    egui::Color32::from_rgb(42, 42, 42)
}

pub(crate) fn menu_text() -> egui::Color32 {
    egui::Color32::from_rgb(245, 245, 245)
}

pub(crate) fn asset_card_selected() -> egui::Color32 {
    egui::Color32::from_rgb(57, 48, 46)
}

pub(crate) fn asset_card_surface() -> egui::Color32 {
    egui::Color32::from_rgb(31, 32, 36)
}

pub(crate) fn asset_card_border() -> egui::Color32 {
    egui::Color32::from_rgb(55, 57, 64)
}

pub(crate) fn asset_preview_surface() -> egui::Color32 {
    egui::Color32::from_rgb(24, 25, 28)
}

pub(crate) fn splitter_hover_surface() -> egui::Color32 {
    egui::Color32::from_rgb(38, 40, 46)
}

pub(crate) fn splitter_idle() -> egui::Color32 {
    egui::Color32::from_rgb(65, 68, 76)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `brand-marks.ttf` is a checked-in build artifact, so guard it against
    /// silently losing a mark: a codepoint with no glyph still lays out, it just
    /// rasterizes to nothing, which would ship an invisible provider row.
    #[test]
    fn every_brand_mark_rasterizes_from_the_lucide_family() {
        let context = egui::Context::default();
        configure_style(&context, LanguageId::English);
        let font = egui::FontId::new(24.0, egui::FontFamily::Name("lucide".into()));

        let marks = std::iter::once(("github", GITHUB_MARK_GLYPH)).chain(
            ProviderId::ALL
                .into_iter()
                .map(|provider| (provider.descriptor().key, provider_mark_glyph(provider))),
        );
        for (name, mark) in marks {
            let mut glyph = None;
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                let galley = ui.ctx().fonts_mut(|fonts| {
                    fonts.layout_no_wrap(mark.to_string(), font.clone(), menu_text())
                });
                glyph = galley.rows[0].glyphs.first().copied();
            });
            output.textures_delta.clear();

            let glyph = glyph.unwrap_or_else(|| panic!("the {name} mark produced no glyph"));
            assert!(
                glyph.advance_width > 0.0,
                "the {name} mark has no advance width"
            );
            assert!(
                !glyph.uv_rect.is_nothing(),
                "the {name} mark rasterized blank"
            );
        }
    }
}
