//! Shared UI helpers, async plumbing and JSON/format utilities.
use crate::api::{ApiClient, ApiError};
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke};
use serde_json::Value;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Instant;

pub type Rx = Receiver<Result<Value, ApiError>>;

#[derive(Clone)]
pub struct Toast {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

pub struct PageCtx<'a> {
    pub api: &'a ApiClient,
    pub pal: Palette,
    pub toasts: &'a mut Vec<Toast>,
    pub is_admin: bool,
    pub user: &'a Value,
    pub egui_ctx: &'a egui::Context,
    pub logout: bool,
    pub go_page: Option<String>,
    pub set_theme: Option<(String, String)>,
}

impl<'a> PageCtx<'a> {
    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast { text: text.into(), error, at: Instant::now() });
    }

    /// Show a toast for an API result. Returns true if it was an error. Sets logout on 401.
    pub fn report(&mut self, res: Result<Value, ApiError>) -> bool {
        match res {
            Ok(_) => false,
            Err(e) => {
                if e.status == Some(401) {
                    self.logout = true;
                    self.toast("Sesi Anda berakhir. Silakan masuk kembali.", true);
                } else {
                    self.toast(e.message.clone(), true);
                }
                true
            }
        }
    }
}

pub fn spawn<F>(ctx: &egui::Context, f: F) -> Rx
where
    F: FnOnce() -> Result<Value, ApiError> + Send + 'static,
{
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = f();
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    rx
}

pub fn poll(rx: &mut Option<Rx>, ctx: &egui::Context) -> Option<Result<Value, ApiError>> {
    let Some(receiver) = rx.as_ref() else { return None; };
    match receiver.try_recv() {
        Ok(v) => {
            *rx = None;
            ctx.request_repaint();
            Some(v)
        }
        Err(TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
            None
        }
        Err(TryRecvError::Disconnected) => {
            *rx = None;
            None
        }
    }
}

pub fn is_pending(rx: &Option<Rx>) -> bool { rx.is_some() }

/// Opens a save dialog, downloads the file in the background and writes it to disk.
pub fn spawn_download(cx: &mut PageCtx, path_with_query: &str, fallback: &str) -> Option<Rx> {
    let fallback_owned = fallback.to_string();
    let target = rfd::FileDialog::new().set_title("Simpan berkas").set_file_name(&fallback_owned).save_file();
    let Some(mut target_path) = target else { return None; };
    if let Some(ext) = std::path::Path::new(&fallback_owned).extension() {
        if target_path.extension().is_none() {
            target_path = target_path.with_extension(ext);
        }
    }
    let api = cx.api.clone();
    let path = path_with_query.to_string();
    let fallback_name = fallback_owned.clone();
    Some(spawn(cx.egui_ctx, move || {
        let (bytes, _name) = api.download(&path, &fallback_name)?;
        std::fs::write(&target_path, &bytes).map_err(|e| ApiError::new(format!("Gagal menyimpan berkas: {e}"), None))?;
        Ok(serde_json::json!({"saved": target_path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string()}))
    }))
}

// ------------------------- JSON accessors -------------------------

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(|x| x.as_str()).unwrap_or("") }
pub fn i(v: &Value, k: &str) -> i64 { v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64))).unwrap_or(0) }
pub fn f(v: &Value, k: &str) -> f64 { v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) }
pub fn b(v: &Value, k: &str) -> bool { v.get(k).and_then(|x| x.as_bool()).unwrap_or(false) }
pub fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] { v.get(k).and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) }
pub fn own_str(v: &Value, k: &str) -> String { s(v, k).to_string() }
pub fn opt_f(v: &Value, k: &str) -> Option<f64> { v.get(k).and_then(|x| x.as_f64()) }

// ------------------------- Formatting -------------------------

pub fn fmt_int(n: i64) -> String {
    let neg = n < 0;
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (idx, c) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    if neg { format!("-{out}") } else { out }
}

pub fn fmt_num(v: f64, decimals: usize) -> String {
    let raw = format!("{:.*}", decimals, v);
    let (int_part, frac) = match raw.split_once('.') { Some((a, b)) => (a.to_string(), Some(b.to_string())), None => (raw, None) };
    let (sign, digits) = if let Some(r) = int_part.strip_prefix('-') { ("-", r.to_string()) } else { ("", int_part) };
    let mut out = String::new();
    for (idx, c) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    match frac {
        Some(frac) => format!("{sign}{out},{frac}"),
        None => format!("{sign}{out}"),
    }
}

pub fn fmt_num0(v: f64) -> String { fmt_num(v, 0) }

pub fn fmt_rupiah(v: f64) -> String {
    let v = if v.abs() < 0.5 { 0.0 } else { v };
    if v < 0.0 { format!("-Rp {}", fmt_num0(v.abs())) } else { format!("Rp {}", fmt_num0(v)) }
}

/// Python `compact_rupiah`: Rp 1,2 jt / rb / M / T.
pub fn compact_rupiah(v: Option<f64>) -> String {
    let Some(n) = v else { return "-".to_string(); };
    let sign = if n < 0.0 { "-" } else { "" };
    let a = n.abs();
    if a >= 1e12 { format!("{sign}Rp {} T", fmt_num(a / 1e12, 1)) }
    else if a >= 1e9 { format!("{sign}Rp {} M", fmt_num(a / 1e9, 1)) }
    else if a >= 1e6 { format!("{sign}Rp {} jt", fmt_num(a / 1e6, 1)) }
    else if a >= 1e3 { format!("{sign}Rp {} rb", fmt_num(a / 1e3, 0)) }
    else { format!("{sign}Rp {}", fmt_num(a, 0)) }
}

pub fn percent(v: Option<f64>, decimals: usize) -> String {
    match v { Some(n) => format!("{}%", fmt_num(n, decimals)), None => "-".to_string() }
}

pub const MONTHS_ID: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];

/// Format an ISO date/datetime string into "DD/MM/YYYY" (and "HH:MM" when present).
pub fn fmt_date(iso: &str) -> String {
    let date_part = iso.split('T').next().unwrap_or(iso).split(' ').next().unwrap_or(iso);
    let mut it = date_part.split('-');
    match (it.next(), it.next(), it.next()) {
        (Some(y), Some(m), Some(d)) if y.len() == 4 => format!("{d}/{m}/{y}"),
        _ => iso.to_string(),
    }
}

/// Indonesian date "25 Des 2026" (or "25 Des" when with_year is false).
pub fn fmt_date_id(iso: &str, with_year: bool) -> String {
    let date_part = iso.split('T').next().unwrap_or(iso).split(' ').next().unwrap_or(iso);
    let mut it = date_part.split('-');
    if let (Some(y), Some(m), Some(d)) = (it.next(), it.next(), it.next()) {
        if y.len() == 4 {
            if let (Ok(mm), Ok(dd)) = (m.parse::<usize>(), d.parse::<i32>()) {
                if (1..=12).contains(&mm) {
                    let text = format!("{dd:02} {}", MONTHS_ID[mm - 1]);
                    return if with_year { format!("{text} {y}") } else { text };
                }
            }
        }
    }
    "-".to_string()
}

pub fn fmt_datetime(iso: &str) -> String {
    let (date_part, time_part) = match iso.split_once('T') { Some((d, t)) => (d, Some(t)), None => (iso, None) };
    let d = fmt_date(date_part);
    match time_part {
        Some(t) if t.len() >= 5 => format!("{d} {}", &t[..5]),
        _ => d,
    }
}

pub fn parse_dt(iso: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().or_else(|| {
        chrono::NaiveDateTime::parse_from_str(iso.split('.').next().unwrap_or(iso), "%Y-%m-%dT%H:%M:%S")
            .ok()
            .map(|n| n.and_utc().fixed_offset())
    })
}

/// Relative time in Indonesian ("baru saja", "5 menit lalu", ...).
pub fn relative_time(iso: &str) -> String {
    if iso.is_empty() { return "-".to_string(); }
    let Some(parsed) = parse_dt(iso) else { return fmt_date(iso); };
    let seconds = (chrono::Utc::now() - parsed.with_timezone(&chrono::Utc)).num_seconds();
    if seconds < 60 { "baru saja".to_string() }
    else if seconds < 3600 { format!("{} menit lalu", seconds / 60) }
    else if seconds < 86_400 { format!("{} jam lalu", seconds / 3600) }
    else if seconds < 604_800 { format!("{} hari lalu", seconds / 86_400) }
    else { fmt_date(iso) }
}

pub fn today_iso() -> String { chrono::Local::now().format("%Y-%m-%d").to_string() }

pub fn parse_date_input(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { return None; }
    chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").ok().map(|d| d.format("%Y-%m-%d").to_string())
}

pub fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

pub fn role_label(role: &str) -> &str {
    match role { "admin" => "Admin", "petugas" => "Petugas", other => other }
}

// ------------------------- Typography helpers -------------------------

/// Bold text at a logical size (uses the Segoe UI Bold family + font scale).
pub fn bold_sz(text: &str, size: f32) -> RichText {
    RichText::new(text).font(egui::FontId::new(theme::sz(size), theme::bold_family()))
}
pub fn bold_col(text: &str, size: f32, color: Color32) -> RichText {
    bold_sz(text, size).color(color)
}
/// Semibold text (Segoe UI Semibold, font-weight 600) at a logical size.
pub fn semi_sz(text: &str, size: f32) -> RichText {
    RichText::new(text).font(egui::FontId::new(theme::sz(size), theme::semi_family()))
}
pub fn semi_col(text: &str, size: f32, color: Color32) -> RichText {
    semi_sz(text, size).color(color)
}
/// Regular text at a logical size (scaled).
pub fn txt(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text).size(theme::sz(size)).color(color)
}

// ------------------------- Widgets -------------------------

pub fn card<R>(ui: &mut egui::Ui, pal: Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_pad(ui, pal, 17, add)
}

pub fn card_pad<R>(ui: &mut egui::Ui, pal: Palette, pad: i8, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(14)
        .inner_margin(egui::Margin::same(pad))
        .show(ui, add)
        .inner
}

pub fn soft_card<R>(ui: &mut egui::Ui, pal: Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(pal.surface_alt)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(12))
        .show(ui, add)
        .inner
}

pub fn section_title(ui: &mut egui::Ui, pal: Palette, title: &str) {
    ui.label(bold_col(title, 17.0, pal.text));
}

/// Section header: 17px bold title + optional 13px subtitle (mirrors SectionHeader widget).
pub fn section_header(ui: &mut egui::Ui, pal: Palette, title: &str, subtitle: &str) {
    ui.label(bold_col(title, 17.0, pal.text));
    if !subtitle.is_empty() {
        ui.add(egui::Label::new(txt(subtitle, 13.0, pal.muted)).wrap());
    }
}

/// Section header with a leading icon box (30px, primary_soft).
pub fn section_header_icon(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        icon_box(ui, pal, icon, "primary", 30.0, 15.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(bold_col(title, 17.0, pal.text));
            if !subtitle.is_empty() {
                ui.label(txt(subtitle, 13.0, pal.muted));
            }
        });
    });
}

pub fn tone_colors(pal: Palette, tone: &str) -> (Color32, Color32) {
    match tone {
        "success" => (pal.success, pal.success_bg),
        "warning" => (pal.warning_text, pal.warning_bg),
        "danger" => (pal.danger_text, pal.danger_bg),
        "info" => (pal.info_text, pal.info_bg),
        "primary" | "accent" => (pal.primary, pal.primary_soft),
        "purple" => (pal.purple, pal.purple_bg),
        _ => (pal.muted, pal.segment_bg),
    }
}

/// 30x30 (or custom) rounded icon box: soft tinted background with a small vector glyph.
pub fn icon_box(ui: &mut egui::Ui, pal: Palette, icon: &str, tone: &str, size: f32, glyph: f32) -> egui::Response {
    let (fg, bg) = tone_colors(pal, tone);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let radius = (size / 3.0).max(8.0);
    ui.painter().rect_filled(rect, radius, bg);
    paint_icon(ui.painter(), rect.center(), glyph, icon, fg);
    resp
}

/// Badge pill: 11px bold, radius 9, padding 2/8.
pub fn badge(ui: &mut egui::Ui, pal: Palette, text: &str, tone: &str) {
    let (fg, bg) = tone_colors(pal, tone);
    egui::Frame::new().fill(bg).corner_radius(9).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.label(bold_sz(text, 11.0).color(fg));
    });
}

/// Soft inline banner (message + tone), mirrors InlineBanner.
pub fn banner(ui: &mut egui::Ui, pal: Palette, text: &str, tone: &str) {
    let (fg, bg) = tone_colors(pal, tone);
    egui::Frame::new().fill(bg).stroke(Stroke::new(1.0, fg.linear_multiply(0.35))).corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(txt(text, 12.5, fg));
        });
}

/// Compact inline link button (primary color, 12px bold, "Label  ->").
pub fn link_btn(ui: &mut egui::Ui, pal: Palette, text: &str) -> egui::Response {
    let resp = ui.add(egui::Label::new(semi_col(text, 12.5, pal.primary)).sense(egui::Sense::click()));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "aman" | "received" | "complete" | "approved" => "success",
        "perlu_perhatian" | "partially_received" | "partial" | "draft" | "warning" => "warning",
        "kritis" | "cancelled" | "danger" => "danger",
        "sedang" | "info" => "info",
        _ => "neutral",
    }
}

pub fn urgency_label(u: &str) -> &str {
    match u {
        "kritis" => "Kritis",
        "tinggi" => "Tinggi",
        "sedang" => "Sedang",
        "rendah" => "Rendah",
        other => other,
    }
}

// ------------------------- Buttons & inputs -------------------------

/// Primary filled button (teal #087F6B, white bold text, radius 9, padding 9/16).
pub fn primary_btn(pal: Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(semi_col(text, 14.5, pal.white))
        .fill(pal.primary)
        .stroke(Stroke::NONE)
        .corner_radius(9)
}

/// Danger-soft button (danger text on danger_bg).
pub fn danger_btn(pal: Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(bold_col(text, 13.0, pal.danger_text))
        .fill(pal.danger_bg)
        .stroke(Stroke::new(1.0, pal.danger_text.linear_multiply(0.3)))
        .corner_radius(9)
}

/// Secondary button (primary_soft fill, primary bold text).
pub fn secondary_btn(pal: Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(semi_col(text, 13.5, pal.primary))
        .fill(pal.primary_soft)
        .stroke(Stroke::NONE)
        .corner_radius(9)
}

/// Ghost button (transparent, primary text).
pub fn ghost_btn(pal: Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(semi_col(text, 13.5, pal.primary))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(9)
}

pub fn btn(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(theme::sz(14.0)))
}

pub fn small_btn(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(theme::sz(12.5)))
}

/// Compact page action button (12px, padding 5/9):
pub fn compact_btn(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(theme::sz(12.5))).corner_radius(8)
}

/// Compact primary button (12px bold).
pub fn compact_primary(pal: Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(semi_col(text, 12.5, pal.white)).fill(pal.primary).stroke(Stroke::NONE).corner_radius(8)
}

/// Text input styled like the original QLineEdit (input_bg, radius 9, padding 6/10).
pub fn te(value: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(value)
        .margin(egui::Margin::symmetric(10, 7))
}

/// Same, but hint text + full width.
pub fn te_hint<'a>(value: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    te(value).hint_text(hint).desired_width(f32::INFINITY)
}

pub fn combo(ui: &mut egui::Ui, id: &str, current: &mut String, options: &[(String, String)], width: f32) {
    let current_label = options.iter().find(|(v, _)| v == current).map(|(_, l)| l.clone()).unwrap_or_else(|| current.clone());
    egui::ComboBox::from_id_salt(id.to_string())
        .selected_text(current_label)
        .width(width)
        .show_ui(ui, |ui| {
            for (value, label) in options {
                ui.selectable_value(current, value.clone(), label);
            }
        });
}

/// A simple two-column key/value row inside a Grid.
pub fn kv_row(ui: &mut egui::Ui, pal: Palette, key: &str, value: &str) {
    ui.label(RichText::new(key).color(pal.muted));
    ui.label(bold_sz(value, 14.0).color(pal.text));
    ui.end_row();
}

pub fn summary_pairs(report: &Value) -> Vec<(String, String)> {
    report.get("summary").and_then(|v| v.as_array()).map(|items| {
        items.iter().filter_map(|item| {
            let a = item.as_array()?;
            let k = a.first()?.as_str()?.to_string();
            let val = match a.get(1)? {
                Value::String(s) => s.clone(),
                Value::Null => "-".to_string(),
                other => other.to_string(),
            };
            Some((k, val))
        }).collect()
    }).unwrap_or_default()
}

pub fn toast_layer(ctx: &egui::Context, pal: Palette, toasts: &mut Vec<Toast>) {
    toasts.retain(|t| t.at.elapsed().as_secs_f32() < 4.5);
    if toasts.is_empty() { return; }
    let mut dismiss: Vec<usize> = Vec::new();
    egui::Area::new(egui::Id::new("toast_layer"))
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-22.0, -22.0))
        .order(egui::Order::Foreground)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_max_width(340.0);
            for (idx, t) in toasts.iter().enumerate() {
                let (fg, bg) = if t.error { (pal.danger_text, pal.danger_bg) } else { (pal.success, pal.success_bg) };
                egui::Frame::new().fill(bg).stroke(Stroke::new(1.0, fg.linear_multiply(0.4))).corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(txt(&t.text, 12.5, fg));
                            if ui.add(egui::Button::new(RichText::new("x").color(fg).size(11.0)).frame(false)).clicked() { dismiss.push(idx); }
                        });
                    });
                ui.add_space(4.0);
            }
        });
    for idx in dismiss.into_iter().rev() {
        if idx < toasts.len() { toasts.remove(idx); }
    }
}

pub fn error_text(ui: &mut egui::Ui, pal: Palette, text: &str) {
    ui.label(txt(text, 12.5, pal.danger_text));
}

pub fn muted(ui: &mut egui::Ui, pal: Palette, text: &str) {
    ui.label(txt(text, 13.0, pal.muted));
}

pub fn muted_small(ui: &mut egui::Ui, pal: Palette, text: &str) {
    ui.label(txt(text, 12.0, pal.muted));
}

pub fn empty_state(ui: &mut egui::Ui, pal: Palette, text: &str) {
    egui::Frame::new().fill(pal.surface_alt).corner_radius(10).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| { ui.label(txt(text, 13.5, pal.muted)); });
    });
}

/// Segmented control (pill track `segment_bg`, 3px padding, active button raised surface).
/// Returns Some(value) when the selection changes.
pub fn segmented(ui: &mut egui::Ui, pal: Palette, current: &mut i64, options: &[(i64, &str)]) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(pal.segment_bg).corner_radius(10).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (val, label) in options {
                let active = *current == *val;
                let text = if active { semi_col(label, 12.0, pal.primary) } else { txt(label, 12.0, pal.muted) };
                let bt = egui::Button::new(text).corner_radius(8).min_size(egui::vec2(0.0, 26.0))
                    .fill(if active { pal.surface } else { Color32::TRANSPARENT })
                    .stroke(if active { Stroke::new(1.0, pal.border) } else { Stroke::NONE });
                if ui.add(bt).clicked() && !active {
                    *current = *val;
                    changed = true;
                }
            }
        });
    });
    changed
}

// ------------------------- KPI card & charts -------------------------

pub struct Kpi<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub hint: &'a str,
    pub delta: Option<f64>,
    pub tone: &'a str,
    pub icon: &'a str,
}

/// KPI card: min height 130, 4px colored left stripe, 40px icon box, value 30px bold,
/// delta pill (green/red) + 13px hint.
pub fn kpi_card(ui: &mut egui::Ui, pal: Palette, width: f32, k: &Kpi<'_>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 130.0), egui::Sense::hover());
    let (fg, bg) = tone_colors(pal, k.tone);
    let p = ui.painter();
    // soft shadow
    let sh = if pal.dark { Color32::from_black_alpha(70) } else { Color32::from_rgba_unmultiplied(16, 46, 40, 14) };
    p.rect_filled(rect.translate(egui::vec2(0.0, 3.0)).shrink(2.0), 14.0, sh);
    p.rect_filled(rect, 14.0, pal.surface);
    // left stripe clipped to rounded card
    let stripe = Rect::from_min_size(rect.min, egui::vec2(4.0, rect.height()));
    let clip = p.with_clip_rect(rect);
    clip.rect_filled(stripe, egui::CornerRadius { nw: 14, sw: 14, ne: 0, se: 0 }, fg);
    p.rect_stroke(rect.shrink(0.5), 14.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);

    let inner = rect.shrink2(egui::vec2(18.0, 13.0)).translate(egui::vec2(2.0, 0.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 12.0, bg);
            paint_icon(ui.painter(), r.center(), 19.0, k.icon, fg);
            ui.add_space(2.0);
            ui.add(egui::Label::new(semi_col(k.label, 14.0, pal.muted)).wrap());
        });
        ui.label(bold_col(k.value, 29.0, pal.text));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            if let Some(d) = k.delta {
                let pos = d >= 0.0;
                let (dfg, dbg) = if pos { (pal.success, pal.success_bg) } else { (pal.danger_text, pal.danger_bg) };
                let arrow = if pos { "+" } else { "-" };
                egui::Frame::new().fill(dbg).corner_radius(8).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.label(bold_sz(&format!("{arrow} {}%", fmt_num(d.abs(), 1)), 11.0).color(dfg));
                });
            }
            ui.add(egui::Label::new(txt(k.hint, 13.0, pal.muted_light)).wrap());
        });
    });
}

/// StatTile: SoftCard (surface_alt, radius 12, border) with a 40px icon box,
/// 12px muted label, 20px bold value and 12px muted sub text (mirrors StatTile widget).
pub fn stat_card(ui: &mut egui::Ui, pal: Palette, label: &str, value: &str, sub: &str, tone: &str, icon: &str) {
    let w = ui.available_width();
    egui::Frame::new()
        .fill(pal.surface_alt)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(12)
        .inner_margin(egui::Margin { left: 16, right: 16, top: 14, bottom: 14 })
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2((w - 34.0).max(60.0), 92.0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                icon_box(ui, pal, icon, tone, 40.0, 17.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(txt(label, 12.0, pal.muted)).wrap());
                    ui.label(bold_col(value, 20.0, pal.text));
                    if !sub.is_empty() {
                        ui.add(egui::Label::new(txt(sub, 12.0, pal.muted)).wrap());
                    }
                });
            });
        });
}

/// Horizontal mini bars: label left, percentage right, rounded track + colored fill.
pub fn mini_bars(ui: &mut egui::Ui, pal: Palette, rows: &[(&str, f64, f64, Color32)]) {
    for (label, count, pct, color) in rows {
        ui.horizontal(|ui| {
            ui.label(txt(*label, 12.5, pal.text_soft));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(bold_sz(&format!("{} ({})", fmt_int(*count as i64), percent(Some(*pct), 1)), 12.0).color(pal.text));
            });
        });
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 4.0, pal.track);
        let frac = (*pct as f32 / 100.0).clamp(0.0, 1.0);
        if frac > 0.0 {
            let fill = Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac, rect.height())).translate(egui::vec2(0.0, 0.0));
            ui.painter().rect_filled(fill, 4.0, *color);
        }
        ui.add_space(6.0);
    }
}

/// Vertical bar sparkline (30px height) drawn in the given color.
pub fn sparkline(ui: &mut egui::Ui, pal: Palette, values: &[f64], width: f32, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    if values.is_empty() { return; }
    let max = values.iter().cloned().fold(0.0_f64, f64::max).max(1.0);
    let n = values.len() as f32;
    let bw = (rect.width() / n * 0.62).max(1.5);
    let gap = rect.width() / n;
    for (idx, v) in values.iter().enumerate() {
        let h = ((*v / max) as f32 * (rect.height() - 2.0)).max(1.5);
        let x = rect.left() + idx as f32 * gap + (gap - bw) / 2.0;
        let bar = Rect::from_min_max(Pos2::new(x, rect.bottom() - h), Pos2::new(x + bw, rect.bottom()));
        ui.painter().rect_filled(bar, 2.0, if idx + 1 == values.len() { color } else { pal.border_strong });
    }
}

// ------------------------- Vector glyphs (lucide-like) -------------------------

/// Minimal line icons painted with the painter (Segoe UI has no icon glyphs).
pub fn paint_icon(p: &egui::Painter, c: Pos2, size: f32, name: &str, color: Color32) {
    let st = Stroke::new((size * 0.095).clamp(1.3, 2.0), color);
    let r = size * 0.5;
    let rect = Rect::from_center_size(c, egui::vec2(size, size));
    let l = |x: f32, y: f32| Pos2::new(c.x + x * size, c.y + y * size);
    match name {
        "layout-dashboard" | "grid" => {
            let s = r * 0.78;
            for (dx, dy) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let cr = Rect::from_center_size(Pos2::new(c.x + dx * s * 0.58, c.y + dy * s * 0.58), egui::vec2(s * 0.86, s * 0.86));
                p.rect_stroke(cr, 2.0, st, egui::StrokeKind::Middle);
            }
        }
        "chart-column" | "trending-up" => {
            let w = r * 1.5;
            p.line_segment([l(-0.36, 0.36), l(-0.36, 0.08)], st);
            p.line_segment([l(0.0, 0.36), l(0.0, -0.32)], st);
            p.line_segment([l(0.36, 0.36), l(0.36, -0.06)], st);
            if name == "trending-up" { p.line_segment([l(-0.36, -0.2), l(0.3, -0.2)], st); let _ = w; }
        }
        "shopping-bag" => {
            let cr = Rect::from_center_size(c, egui::vec2(size * 0.62, size * 0.62));
            p.rect_stroke(cr, 2.5, st, egui::StrokeKind::Middle);
            p.circle_stroke(Pos2::new(c.x, cr.top()), size * 0.16, st);
        }
        "cloud-rain" | "cloud" => {
            p.circle_stroke(Pos2::new(c.x - 0.18 * size, c.y - 0.08 * size), 0.2 * size, st);
            p.circle_stroke(Pos2::new(c.x + 0.05 * size, c.y - 0.16 * size), 0.25 * size, st);
            p.circle_stroke(Pos2::new(c.x + 0.24 * size, c.y - 0.03 * size), 0.18 * size, st);
            p.line_segment([l(-0.32, 0.18), l(0.32, 0.18)], st);
            for dx in [-0.2_f32, 0.05, 0.28] { p.line_segment([l(dx, 0.3), l(dx - 0.04, 0.42)], st); }
        }
        "boxes" => {
            let s = r * 0.62;
            p.rect_stroke(Rect::from_center_size(Pos2::new(c.x - s * 0.55, c.y - s * 0.55), egui::vec2(s, s)), 1.5, st, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_center_size(Pos2::new(c.x + s * 0.55, c.y - s * 0.4), egui::vec2(s, s)), 1.5, st, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_center_size(Pos2::new(c.x - s * 0.35, c.y + s * 0.55), egui::vec2(s, s)), 1.5, st, egui::StrokeKind::Middle);
        }
        "clipboard-list" | "clipboard" => {
            let cr = Rect::from_center_size(c, egui::vec2(size * 0.56, size * 0.68)).translate(egui::vec2(0.0, size * 0.05));
            p.rect_stroke(cr, 2.5, st, egui::StrokeKind::Middle);
            let clip = Rect::from_center_size(Pos2::new(c.x, cr.top()), egui::vec2(size * 0.26, size * 0.12));
            p.rect_filled(clip, 1.5, color);
            for k in 0..2 { let y = cr.top() + size * (0.2 + 0.18 * k as f32); p.line_segment([Pos2::new(cr.left() + 0.12 * size, y), Pos2::new(cr.right() - 0.12 * size, y)], st); }
        }
        "file-text" | "file-spreadsheet" => {
            let cr = Rect::from_center_size(c, egui::vec2(size * 0.56, size * 0.7));
            p.rect_stroke(cr, 2.5, st, egui::StrokeKind::Middle);
            for k in 0..3 { let y = cr.top() + size * (0.2 + 0.15 * k as f32); p.line_segment([Pos2::new(cr.left() + 0.12 * size, y), Pos2::new(cr.right() - 0.12 * size, y)], st); }
        }
        "settings" | "gear" => {
            p.circle_stroke(c, r * 0.36, st);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                p.line_segment([Pos2::new(c.x + a.cos() * r * 0.58, c.y + a.sin() * r * 0.58), Pos2::new(c.x + a.cos() * r * 0.86, c.y + a.sin() * r * 0.86)], st);
            }
        }
        "bell" => {
            p.rect_filled(Rect::from_center_size(Pos2::new(c.x, c.y - 0.02 * size), egui::vec2(size * 0.56, size * 0.56)), size * 0.24, color);
            let base = Rect::from_center_size(Pos2::new(c.x, c.y + 0.27 * size), egui::vec2(size * 0.76, size * 0.1));
            p.rect_filled(base, 2.0, color);
            p.circle_filled(Pos2::new(c.x, c.y + 0.44 * size), size * 0.09, color);
            p.circle_filled(Pos2::new(c.x, c.y - 0.36 * size), size * 0.07, color);
        }
        "calendar-days" | "calendar" => {
            let cr = Rect::from_center_size(Pos2::new(c.x, c.y + 0.06 * size), egui::vec2(size * 0.7, size * 0.62));
            p.rect_stroke(cr, 2.5, st, egui::StrokeKind::Middle);
            p.line_segment([Pos2::new(cr.left(), cr.top() + 0.2 * size), Pos2::new(cr.right(), cr.top() + 0.2 * size)], st);
            p.line_segment([l(-0.2, -0.42), l(-0.2, -0.3)], st);
            p.line_segment([l(0.2, -0.42), l(0.2, -0.3)], st);
        }
        "wallet" => {
            let cr = Rect::from_center_size(c, egui::vec2(size * 0.74, size * 0.58));
            p.rect_stroke(cr, 3.0, st, egui::StrokeKind::Middle);
            p.circle_filled(Pos2::new(cr.right() - 0.16 * size, c.y + 0.02 * size), size * 0.07, color);
        }
        "pill" => {
            let cr = Rect::from_center_size(c, egui::vec2(size * 0.42, size * 0.9));
            p.rect_stroke(Rect::from_center_size(c, egui::vec2(size * 0.86, size * 0.42)), size * 0.21, st, egui::StrokeKind::Middle);
            p.line_segment([Pos2::new(c.x, c.y - 0.2 * size), Pos2::new(c.x, c.y + 0.2 * size)], st);
            let _ = cr;
        }
        "triangle-alert" | "alert" => {
            let pts = vec![l(0.0, -0.4), l(0.42, 0.36), l(-0.42, 0.36), l(0.0, -0.4)];
            p.add(egui::Shape::line(pts, st));
            p.line_segment([l(0.0, -0.14), l(0.0, 0.1)], st);
            p.circle_filled(l(0.0, 0.24), size * 0.05, color);
        }
        "target" => {
            p.circle_stroke(c, r * 0.82, st);
            p.circle_stroke(c, r * 0.44, st);
            p.circle_filled(c, r * 0.1, color);
        }
        "activity" | "sparkles" => {
            let pts = vec![l(-0.42, 0.06), l(-0.18, 0.06), l(-0.06, -0.32), l(0.08, 0.36), l(0.2, 0.02), l(0.42, 0.02)];
            p.add(egui::Shape::line(pts, st));
        }
        "user-round" | "user" => {
            p.circle_stroke(Pos2::new(c.x, c.y - 0.18 * size), size * 0.2, st);
            p.add(egui::Shape::line(vec![l(-0.36, 0.4), l(-0.3, 0.12), l(0.0, 0.02), l(0.3, 0.12), l(0.36, 0.4)], st));
        }
        "log-out" => {
            let cr = Rect::from_center_size(Pos2::new(c.x - 0.12 * size, c.y), egui::vec2(size * 0.56, size * 0.72));
            p.rect_stroke(cr, 2.5, st, egui::StrokeKind::Middle);
            p.line_segment([l(0.02, 0.0), l(0.4, 0.0)], st);
            p.line_segment([l(0.24, -0.14), l(0.4, 0.0)], st);
            p.line_segment([l(0.24, 0.14), l(0.4, 0.0)], st);
        }
        _ => {
            let cr = rect.shrink(size * 0.2);
            p.rect_stroke(cr, 3.0, st, egui::StrokeKind::Middle);
            p.circle_filled(c, size * 0.07, color);
        }
    }
}

/// Bell icon button (42x42 surface rounded 11 with red unread badge). Returns true on click.
pub fn bell_button(ui: &mut egui::Ui, pal: Palette, unread: i64) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::click());
    let fill = if resp.hovered() { pal.hover } else { pal.surface };
    let stroke = if resp.hovered() { pal.primary } else { pal.border };
    ui.painter().rect(rect, 11.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    paint_icon(ui.painter(), rect.center(), 19.0, "bell", if resp.hovered() { pal.primary } else { pal.text_soft });
    if unread > 0 {
        let label = if unread > 99 { "99+".to_string() } else { unread.to_string() };
        let br = Rect::from_min_size(Pos2::new(rect.right() - 20.0, rect.top() + 4.0), egui::vec2(18.0, 16.0));
        ui.painter().rect_filled(br, 8.0, pal.danger);
        ui.painter().text(br.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::new(9.5, theme::bold_family()), pal.white);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
