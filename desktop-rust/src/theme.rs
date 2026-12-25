//! Color palette, fonts and egui style (port of core/theme.py tokens + QSS typography).
use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

static SCALE: AtomicU32 = AtomicU32::new(1000);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub surface_soft: Color32,
    pub text: Color32,
    pub text_soft: Color32,
    pub muted: Color32,
    pub muted_light: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub primary: Color32,
    pub primary_hover: Color32,
    pub primary_dark: Color32,
    pub primary_soft: Color32,
    pub secondary: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub success: Color32,
    pub success_bg: Color32,
    pub warning: Color32,
    pub warning_text: Color32,
    pub warning_bg: Color32,
    pub danger: Color32,
    pub danger_text: Color32,
    pub danger_bg: Color32,
    pub info: Color32,
    pub info_text: Color32,
    pub info_bg: Color32,
    pub purple: Color32,
    pub purple_bg: Color32,
    pub sidebar_top: Color32,
    pub sidebar_bottom: Color32,
    pub sidebar_text: Color32,
    pub sidebar_muted: Color32,
    pub sidebar_active: Color32,
    pub sidebar_hover: Color32,
    pub input_bg: Color32,
    pub table_header: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub segment_bg: Color32,
    pub track: Color32,
    pub shadow: Color32,
    pub white: Color32,
}

pub fn hex(s: &str) -> Color32 {
    let s = s.trim_start_matches('#');
    if s.len() >= 6 {
        let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(0);
        let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(0);
        let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(0);
        Color32::from_rgb(r, g, b)
    } else {
        Color32::GRAY
    }
}

pub fn light() -> Palette {
    Palette {
        dark: false,
        bg: hex("#F5F8FA"), surface: hex("#FFFFFF"), surface_alt: hex("#F8FBFC"), surface_soft: hex("#F1F7F5"),
        text: hex("#18343D"), text_soft: hex("#3E5B64"), muted: hex("#516776"), muted_light: hex("#566D79"),
        border: hex("#E3EBEF"), border_strong: hex("#D3E0E5"),
        primary: hex("#087F6B"), primary_hover: hex("#076B5A"), primary_dark: hex("#0B5F52"), primary_soft: hex("#E7F6F0"),
        secondary: hex("#0B5F52"), accent: hex("#20B58A"), accent_soft: hex("#DDF4EB"),
        success: hex("#16A36A"), success_bg: hex("#E8F7F0"), warning: hex("#F2A93B"), warning_text: hex("#82520C"), warning_bg: hex("#FEF4E2"),
        danger: hex("#E55353"), danger_text: hex("#C14343"), danger_bg: hex("#FDECEC"),
        info: hex("#3985D6"), info_text: hex("#2F73B9"), info_bg: hex("#EAF3FC"), purple: hex("#8B5CF6"), purple_bg: hex("#F1ECFE"),
        sidebar_top: hex("#0B5F52"), sidebar_bottom: hex("#073B33"), sidebar_text: hex("#DCEDE8"), sidebar_muted: hex("#8FBBB0"),
        sidebar_active: hex("#108C76"), sidebar_hover: hex("#145E52"),
        input_bg: hex("#F8FBFC"), table_header: hex("#F5F8FA"), hover: hex("#F0F7F5"), selected: hex("#E6F5F0"),
        segment_bg: hex("#EDF2F4"), track: hex("#EDF2F5"), shadow: hex("#102E28"), white: hex("#FFFFFF"),
    }
}

pub fn dark() -> Palette {
    Palette {
        dark: true,
        bg: hex("#0E1A18"), surface: hex("#152622"), surface_alt: hex("#1A2D28"), surface_soft: hex("#17302B"),
        text: hex("#E9F3F0"), text_soft: hex("#C4D8D3"), muted: hex("#9AAFA9"), muted_light: hex("#A3B9B4"),
        border: hex("#263D37"), border_strong: hex("#314C45"),
        primary: hex("#1FA98D"), primary_hover: hex("#25BA9C"), primary_dark: hex("#0B5F52"), primary_soft: hex("#153B33"),
        secondary: hex("#7FD3BC"), accent: hex("#2FC79C"), accent_soft: hex("#153B33"),
        success: hex("#38C78A"), success_bg: hex("#14382C"), warning: hex("#F4B454"), warning_text: hex("#F4C579"), warning_bg: hex("#382F1C"),
        danger: hex("#F17878"), danger_text: hex("#F49A9A"), danger_bg: hex("#3A2222"),
        info: hex("#64A8E8"), info_text: hex("#8CC2F2"), info_bg: hex("#1C2F42"), purple: hex("#A98BF9"), purple_bg: hex("#2A2340"),
        sidebar_top: hex("#0A2B25"), sidebar_bottom: hex("#071F1B"), sidebar_text: hex("#D7E9E4"), sidebar_muted: hex("#88A9A1"),
        sidebar_active: hex("#117F6B"), sidebar_hover: hex("#12453C"),
        input_bg: hex("#1A2D28"), table_header: hex("#1A2D28"), hover: hex("#1D3530"), selected: hex("#1B3C34"),
        segment_bg: hex("#1A2D28"), track: hex("#223A34"), shadow: hex("#000000"), white: hex("#FFFFFF"),
    }
}

pub fn palette(theme: &str) -> Palette {
    match theme {
        "dark" => dark(),
        _ => light(),
    }
}

pub fn font_scale_factor(scale: &str) -> f32 {
    match scale {
        "small" => 0.92,
        "large" => 1.10,
        _ => 1.0,
    }
}

/// Current font scale multiplier (set by `apply`).
pub fn scale() -> f32 {
    SCALE.load(Ordering::Relaxed) as f32 / 1000.0
}

/// Scale a logical design size (px) by the active font scale.
pub fn sz(v: f32) -> f32 {
    v * scale()
}

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn semi_family() -> FontFamily {
    FontFamily::Name("semi".into())
}

/// Register Segoe UI (regular + bold) from the Windows font directory.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let regular = ["C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/segoeui.ttf"];
    let bold = ["C:/Windows/Fonts/segoeuib.ttf", "C:/Windows/Fonts/segoeuib.ttf"];
    if let Ok(bytes) = std::fs::read(regular[0]) {
        fonts.font_data.insert("segoe".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".to_owned());
    }
    let has_bold = if let Ok(bytes) = std::fs::read(bold[0]) {
        fonts.font_data.insert("segoe_bold".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.insert(FontFamily::Name("bold".into()), vec!["segoe_bold".to_owned()]);
        true
    } else {
        fonts.families.insert(FontFamily::Name("bold".into()), vec!["segoe".to_owned()]);
        false
    };
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/seguisb.ttf") {
        fonts.font_data.insert("segoe_semi".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.insert(FontFamily::Name("semi".into()), vec!["segoe_semi".to_owned()]);
    } else {
        let fallback = if has_bold { "segoe_bold" } else { "segoe" };
        fonts.families.insert(FontFamily::Name("semi".into()), vec![fallback.to_owned()]);
    }
    ctx.set_fonts(fonts);
}

/// Apply colors and typography to the egui context.
pub fn apply(ctx: &egui::Context, theme: &str, font_scale: &str) {
    let p = palette(theme);
    let f = font_scale_factor(font_scale);
    SCALE.store((f * 1000.0) as u32, Ordering::Relaxed);

    let mut visuals = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.extreme_bg_color = p.input_bg;
    visuals.faint_bg_color = p.surface_alt;
    visuals.code_bg_color = p.surface_alt;
    visuals.override_text_color = Some(p.text);
    visuals.hyperlink_color = p.primary;
    visuals.warn_fg_color = p.warning_text;
    visuals.error_fg_color = p.danger_text;
    visuals.selection.bg_fill = p.selected;
    visuals.selection.stroke = Stroke::new(1.0, p.primary);
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = egui::CornerRadius::same(14);
    visuals.menu_corner_radius = egui::CornerRadius::same(10);
    visuals.window_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 26, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 24 }) };
    visuals.popup_shadow = visuals.window_shadow;

    let r = egui::CornerRadius::same(9);
    visuals.widgets.noninteractive.bg_fill = p.surface;
    visuals.widgets.noninteractive.weak_bg_fill = p.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.noninteractive.corner_radius = r;

    visuals.widgets.inactive.bg_fill = p.surface;
    visuals.widgets.inactive.weak_bg_fill = p.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.inactive.corner_radius = r;
    visuals.widgets.inactive.expansion = 0.0;

    visuals.widgets.hovered.bg_fill = p.hover;
    visuals.widgets.hovered.weak_bg_fill = p.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.primary);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p.primary);
    visuals.widgets.hovered.corner_radius = r;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = p.selected;
    visuals.widgets.active.weak_bg_fill = p.selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.primary);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, p.primary);
    visuals.widgets.active.corner_radius = r;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = p.surface;
    visuals.widgets.open.weak_bg_fill = p.surface;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, p.primary);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.open.corner_radius = r;
    ctx.set_visuals(visuals);

    let prop = FontFamily::Proportional;
    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::new(12.0 * f, prop.clone())),
        (TextStyle::Body, FontId::new(15.0 * f, prop.clone())),
        (TextStyle::Button, FontId::new(14.0 * f, prop.clone())),
        (TextStyle::Heading, FontId::new(20.0 * f, bold_family())),
        (TextStyle::Monospace, FontId::new(13.0 * f, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0 * f, 8.0 * f);
    style.spacing.button_padding = egui::vec2(14.0 * f, 8.0 * f);
    style.spacing.interact_size = egui::vec2(40.0 * f, 36.0 * f);
    style.spacing.menu_margin = egui::Margin::same(6);
    ctx.set_style(style);
}
