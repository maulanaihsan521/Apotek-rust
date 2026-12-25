//! Apotek Pahala desktop application written in Rust (port of the PySide6 desktop app).
//! Mirrors the original frameless shell: 40px title bar, 234px gradient sidebar, 96px top bar,
//! two-column login (hero panel + form card), and talks to the Rust backend at 127.0.0.1:8000.
mod api;
mod backend;
mod pages;
mod theme;
mod ui;

use api::{ApiClient, Prefs};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke};
use pages::Pages;
use serde_json::Value;
use std::process::Child;
use ui::*;

const APP_NAME: &str = "Apotek Pahala";
const APP_SUBTITLE: &str = "Pharmacy Intelligence";
const APP_VERSION: &str = "2.1.3";

const NAV: [(&str, &str, &str, &str); 8] = [
    ("dashboard", "Ringkasan Apotek", "Pantau permintaan, persediaan, dan prediksi kebutuhan apotek.", "layout-dashboard"),
    ("prediction", "Prediksi Permintaan", "Prakiraan kebutuhan obat dari permintaan historis dan cuaca.", "chart-column"),
    ("sales", "Data Penjualan", "Kelola data permintaan, transaksi manual, impor, dan ekspor laporan.", "shopping-bag"),
    ("weather", "Data Cuaca", "Prakiraan BMKG untuk Krandegan, Banjarnegara dan riwayat cuaca apotek.", "cloud-rain"),
    ("stock", "Manajemen Stok", "Pantau persediaan, batas minimum, dan pergerakan stok obat.", "boxes"),
    ("procurement", "Rekomendasi Pengadaan", "Tinjau prakiraan dan stok tercatat sebelum memesan.", "clipboard-list"),
    ("reports", "Laporan", "Susun, tinjau, dan ekspor laporan operasional apotek.", "file-text"),
    ("settings", "Pengaturan", "Profil, tampilan, model, database, dan akun pengguna.", "settings"),
];

enum Health {
    Checking,
    Ok { medicines: i64, database: String },
    Err,
}

pub struct App {
    prefs: Prefs,
    api: ApiClient,
    user: Option<Value>,
    page: String,
    pages: Option<Pages>,
    toasts: Vec<Toast>,
    login_username: String,
    login_password: String,
    login_show_pw: bool,
    login_remember: bool,
    login_error: Option<String>,
    login_rx: Option<Rx>,
    me_rx: Option<Rx>,
    bootstrapping: bool,
    health_rx: Option<Rx>,
    health: Health,
    health_toast_rx: Option<Rx>,
    show_server_dialog: bool,
    server_edit: String,
    notifications: Vec<Value>,
    unread: i64,
    show_notif: bool,
    notif_rx: Option<Rx>,
    notif_action_rx: Option<Rx>,
    show_user_menu: bool,
    confirm_logout: bool,
    skip_outside_close: bool,
    backend_child: Option<Child>,
    backend_notice: Option<String>,
    applied_theme: (String, String),
    logo: Option<egui::TextureHandle>,
    window_sized: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let prefs = Prefs::load();
        let api = ApiClient::new(&prefs.base_url, &prefs.token);
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, &prefs.theme, &prefs.font_scale);
        let logo = load_logo(&cc.egui_ctx);
        let mut app = App {
            login_username: prefs.last_username.clone(),
            login_password: String::new(),
            login_show_pw: false,
            login_remember: prefs.remember,
            login_error: None,
            login_rx: None,
            me_rx: None,
            bootstrapping: false,
            health_rx: None,
            health: Health::Checking,
            health_toast_rx: None,
            show_server_dialog: false,
            server_edit: prefs.base_url.clone(),
            notifications: Vec::new(),
            unread: 0,
            show_notif: false,
            notif_rx: None,
            notif_action_rx: None,
            show_user_menu: false,
            confirm_logout: false,
            skip_outside_close: false,
            backend_child: None,
            backend_notice: None,
            applied_theme: (prefs.theme.clone(), prefs.font_scale.clone()),
            window_sized: false,
            pages: None,
            page: "dashboard".into(),
            toasts: Vec::new(),
            user: None,
            api,
            prefs,
            logo,
        };
        if app.prefs.remember && !app.prefs.token.is_empty() {
            // Try restoring the saved session.
            app.bootstrapping = true;
            let api = app.api.clone();
            app.me_rx = Some(spawn(&cc.egui_ctx, move || api.get("/auth/me")));
        }
        app.check_health(&cc.egui_ctx);
        app
    }

    fn is_admin(&self) -> bool {
        self.user.as_ref().map(|u| s(u, "role").eq_ignore_ascii_case("admin")).unwrap_or(false)
    }

    fn check_health(&mut self, ctx: &egui::Context) {
        self.health = Health::Checking;
        let api = ApiClient::new(&self.prefs.base_url, "");
        self.health_rx = Some(spawn(ctx, move || api.get("/health")));
    }

    fn poll_health(&mut self, ctx: &egui::Context) {
        if let Some(res) = poll(&mut self.health_rx, ctx) {
            self.health = match res {
                Ok(v) => Health::Ok { medicines: i(&v, "medicines"), database: s(&v, "database").to_string() },
                Err(_) => Health::Err,
            };
        }
    }

    fn enter_shell(&mut self, ctx: &egui::Context, user: Value) {
        self.prefs.base_url = self.api.base_url.clone();
        self.prefs.last_username = s(&user, "username").to_string();
        let theme_name = {
            let t = s(&user, "theme");
            if t == "light" || t == "dark" { t.to_string() } else { self.prefs.theme.clone() }
        };
        let scale = {
            let f = s(&user, "font_scale");
            if f == "small" || f == "normal" || f == "large" { f.to_string() } else { self.prefs.font_scale.clone() }
        };
        self.prefs.theme = theme_name;
        self.prefs.font_scale = scale;
        self.prefs.save();
        self.user = Some(user);
        self.pages = Some(Pages::new());
        self.page = "dashboard".into();
        self.bootstrapping = false;
        self.login_error = None;
        self.login_password.clear();
        self.refresh_notifications(ctx);
    }

    fn refresh_notifications(&mut self, ctx: &egui::Context) {
        let api = self.api.clone();
        self.notif_rx = Some(spawn(ctx, move || api.get("/notifications?limit=30")));
    }

    fn clear_session(&mut self, ctx: &egui::Context, logout_call: bool) {
        if logout_call {
            let api = self.api.clone();
            let rx = spawn(ctx, move || api.post_empty("/auth/logout"));
            std::mem::forget(rx);
        }
        self.prefs.token.clear();
        self.prefs.save();
        self.api = ApiClient::new(&self.prefs.base_url, "");
        self.user = None;
        self.pages = None;
        self.show_notif = false;
        self.show_user_menu = false;
        self.confirm_logout = false;
        self.notifications.clear();
        self.unread = 0;
        self.me_rx = None;
        self.login_password.clear();
        self.login_error = None;
        self.check_health(ctx);
    }

    fn do_login(&mut self, ctx: &egui::Context) {
        let username = self.login_username.trim().to_string();
        let password = self.login_password.clone();
        if username.is_empty() || password.is_empty() {
            self.login_error = Some("Nama pengguna dan kata sandi wajib diisi.".into());
            return;
        }
        self.login_error = None;
        if !backend::health_ok(&self.prefs.base_url) {
            match backend::ensure_backend(&self.prefs.base_url) {
                Ok(child) => {
                    self.backend_child = child;
                    self.backend_notice = Some("Server backend dijalankan otomatis.".into());
                }
                Err(msg) => {
                    self.login_error = Some(msg);
                    return;
                }
            }
        }
        let api = ApiClient::new(&self.prefs.base_url, "");
        self.login_rx = Some(spawn(ctx, move || api.login(&username, &password)));
    }

    fn poll_login(&mut self, ctx: &egui::Context) {
        if let Some(res) = poll(&mut self.me_rx, ctx) {
            self.bootstrapping = false;
            match res {
                Ok(user) => self.enter_shell(ctx, user),
                Err(e) => {
                    self.prefs.token.clear();
                    self.prefs.save();
                    self.api = ApiClient::new(&self.prefs.base_url, "");
                    if e.status.is_none() {
                        self.backend_notice = Some("Server belum berjalan. Tekan \"Masuk ke Aplikasi\" untuk menjalankan server backend Rust otomatis.".into());
                    }
                }
            }
        }
        if let Some(res) = poll(&mut self.login_rx, ctx) {
            match res {
                Ok(v) => {
                    let token = s(&v, "access_token").to_string();
                    let user = v["user"].clone();
                    self.api = ApiClient::new(&self.prefs.base_url, &token);
                    if self.login_remember {
                        self.prefs.token = token;
                    } else {
                        self.prefs.token.clear();
                    }
                    self.prefs.remember = self.login_remember;
                    self.prefs.save();
                    self.enter_shell(ctx, user);
                }
                Err(e) => {
                    self.login_error = Some(e.message);
                }
            }
        }
    }

    fn poll_notifications(&mut self, ctx: &egui::Context) {
        if let Some(res) = poll(&mut self.notif_rx, ctx) {
            match res {
                Ok(v) => {
                    self.notifications = arr(&v, "items").to_vec();
                    self.unread = i(&v, "unread");
                }
                Err(e) => {
                    if e.status == Some(401) { self.clear_session(ctx, false); }
                }
            }
        }
        if let Some(res) = poll(&mut self.notif_action_rx, ctx) {
            if res.is_ok() {
                self.refresh_notifications(ctx);
            }
        }
        if let Some(res) = poll(&mut self.health_toast_rx, ctx) {
            match res {
                Ok(v) => {
                    let db = if s(&v, "database") == "connected" { "terhubung".to_string() } else { s(&v, "database").to_string() };
                    self.toasts.push(Toast { text: format!("Server terhubung · {} obat · database {db}", i(&v, "medicines")), error: false, at: std::time::Instant::now() });
                }
                Err(e) => self.toasts.push(Toast { text: e.message, error: true, at: std::time::Instant::now() }),
            }
        }
    }

    // ------------------------- Title bar -------------------------

    fn title_bar(&mut self, ctx: &egui::Context) {
        let pal = theme::palette(&self.prefs.theme);
        let mut act: Option<&'static str> = None;
        let frame = egui::Frame::new().fill(pal.surface).inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 0 });
        let _ = &self.logo;
        egui::TopBottomPanel::top("titlebar").exact_height(40.0).frame(frame).show_separator_line(false).show(ctx, |ui| {
            let full = ui.max_rect();
            ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0, pal.border));
            let drag_rect = Rect::from_min_max(full.min, Pos2::new(full.right() - 3.0 * 43.0, full.bottom()));
            let drag = ui.interact(drag_rect, egui::Id::new("titlebar_drag"), egui::Sense::click_and_drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                act = Some("max");
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (lr, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                if let Some(tex) = &self.logo {
                    ui.painter().image(tex.id(), lr, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE);
                } else {
                    ui.painter().rect_filled(lr, 5.0, pal.primary);
                }
                ui.label(bold_col(&format!("{APP_NAME} — {APP_SUBTITLE}"), 12.5, pal.text_soft));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if win_btn(ui, pal, WinBtn::Close) { act = Some("close"); }
                    if win_btn(ui, pal, WinBtn::Max) { act = Some("max"); }
                    if win_btn(ui, pal, WinBtn::Min) { act = Some("min"); }
                });
            });
        });
        match act {
            Some("min") => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            Some("max") => {
                let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
            }
            Some("close") => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }

    // ------------------------- Sidebar -------------------------

    fn sidebar(&mut self, ctx: &egui::Context) {
        let pal = theme::palette(&self.prefs.theme);
        let mut nav_to: Option<String> = None;
        let mut new_theme: Option<String> = None;
        let frame = egui::Frame::new().fill(pal.sidebar_bottom).inner_margin(egui::Margin { left: 14, right: 14, top: 14, bottom: 12 });
        egui::SidePanel::left("sidebar").resizable(false).exact_width(234.0).frame(frame).show(ctx, |ui| {
            // Vertical gradient background (sidebar_top -> sidebar_bottom)
            let r = ui.clip_rect();
            let mid = r.top() + r.height() * 0.55;
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(r.left_top(), pal.sidebar_top);
            mesh.colored_vertex(r.right_top(), pal.sidebar_top);
            mesh.colored_vertex(Pos2::new(r.left(), mid), pal.sidebar_top.lerp_to_gamma(pal.sidebar_bottom, 0.55));
            mesh.colored_vertex(Pos2::new(r.right(), mid), pal.sidebar_top.lerp_to_gamma(pal.sidebar_bottom, 0.55));
            mesh.colored_vertex(r.left_bottom(), pal.sidebar_bottom);
            mesh.colored_vertex(r.right_bottom(), pal.sidebar_bottom);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 3, 2);
            mesh.add_triangle(2, 3, 4);
            mesh.add_triangle(3, 5, 4);
            ui.painter().add(mesh);
            // Decorative leaf shapes (rgba(255,255,255,9))
            let deco = Color32::from_rgba_unmultiplied(255, 255, 255, 9);
            ui.painter().circle_filled(Pos2::new(r.left() + r.width() * 0.72, r.top() + r.height() * 0.76), r.width() * 0.42, deco);
            ui.painter().circle_filled(Pos2::new(r.left() + r.width() * 0.18, r.bottom() - r.height() * 0.05), r.width() * 0.5, deco);

            ui.spacing_mut().item_spacing = egui::vec2(6.0, 3.0);
            // Brand block (fixed 150 height)
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 150.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add_space(6.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(72.0, 72.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 20.0, Color32::from_rgba_unmultiplied(255, 255, 255, 245));
                let lr = Rect::from_center_size(rect.center(), egui::vec2(54.0, 54.0));
                if let Some(tex) = &self.logo {
                    ui.painter().image(tex.id(), lr, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE);
                } else {
                    paint_icon(ui.painter(), lr.center(), 40.0, "pill", pal.primary);
                }
                ui.add_space(6.0);
                ui.label(bold_col("Apotek", 22.0, Color32::WHITE));
                ui.label(bold_col("Pahala", 22.0, Color32::WHITE));
                ui.label(txt("Pharmacy Intelligence", 10.0, pal.sidebar_muted));
            });
            // Navigation
            egui::ScrollArea::vertical().id_salt("nav_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (key, _title, _sub, icon) in NAV.iter() {
                    let label = nav_label(key);
                    if nav_button(ui, pal, label, icon, self.page == *key).clicked() {
                        nav_to = Some(key.to_string());
                    }
                }
            });
            // Bottom: version card + theme card
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                egui::Frame::new().fill(Color32::from_rgba_unmultiplied(255, 255, 255, 18)).corner_radius(12)
                    .inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(bold_col(&format!("Versi {APP_VERSION}"), 12.0, Color32::WHITE));
                            ui.label(txt("© 2026 Apotek Pahala", 10.0, pal.sidebar_muted));
                        });
                    });
                egui::Frame::new().fill(Color32::from_rgba_unmultiplied(255, 255, 255, 18)).corner_radius(12)
                    .inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let w = (ui.available_width() - 4.0) / 2.0;
                            for (label, val) in [("Terang", "light"), ("Gelap", "dark")] {
                                let active = self.prefs.theme == val;
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), egui::Sense::click());
                                if active {
                                    ui.painter().rect_filled(rect, 9.0, Color32::from_rgba_unmultiplied(255, 255, 255, 41));
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, 9.0, Color32::from_rgba_unmultiplied(255, 255, 255, 23));
                                }
                                let color = if active { Color32::WHITE } else { pal.sidebar_muted };
                                let fam = if active { theme::bold_family() } else { theme::semi_family() };
                                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::new(theme::sz(12.0), fam), color);
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !active {
                                    new_theme = Some(val.to_string());
                                }
                            }
                        });
                    });
            });
        });
        if let Some(key) = nav_to { self.page = key; self.show_user_menu = false; }
        if let Some(t) = new_theme {
            self.prefs.theme = t;
            self.prefs.save();
        }
    }

    // ------------------------- Top bar -------------------------

    fn topbar(&mut self, ctx: &egui::Context) {
        let pal = theme::palette(&self.prefs.theme);
        let (_, title, subtitle, _) = NAV.iter().find(|(k, _, _, _)| *k == self.page).cloned().unwrap_or(("", "Ringkasan Apotek", "", ""));
        let mut toggle_notif = false;
        let mut chip_clicked = false;
        let mut user_clicked = false;
        let frame = egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin { left: 30, right: 30, top: 17, bottom: 13 });
        egui::TopBottomPanel::top("topbar").exact_height(96.0).frame(frame).show_separator_line(false).show(ctx, |ui| {
            let row_h = ui.available_height();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                // Accent bar 4x46 rounded 2
                let (ar, _) = ui.allocate_exact_size(egui::vec2(4.0, row_h), egui::Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(ar.center(), egui::vec2(4.0, 46.0)), 2.0, pal.primary);
                // Title + subtitle block
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let text_h = theme::sz(28.0) * 1.25 + theme::sz(13.0) * 1.3 + 2.0;
                    ui.add_space(((row_h - text_h) * 0.5).max(0.0));
                    ui.label(bold_col(title, 28.0, pal.text));
                    ui.label(txt(subtitle, 13.0, pal.muted));
                });
                // Right cluster
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    // User chip
                    let user = self.user.clone().unwrap_or(Value::Null);
                    let full = { let f = s(&user, "full_name"); if f.is_empty() { s(&user, "username").to_string() } else { f.to_string() } };
                    let name = full.clone();
                    if user_button(ui, pal, &name, &initials(&name)).clicked() {
                        user_clicked = true;
                    }
                    // Bell
                    if bell_button(ui, pal, self.unread) { toggle_notif = true; }
                    // Period chip (dashboard only)
                    if self.page == "dashboard" {
                        let weeks = self.pages.as_ref().map(|p| p.dashboard.weeks).unwrap_or(4);
                        let label = format!("{weeks} minggu terakhir");
                        if period_chip(ui, pal, &label).clicked() {
                            chip_clicked = true;
                        }
                    }
                });
            });
        });
        if toggle_notif {
            self.show_notif = !self.show_notif;
            self.skip_outside_close = true;
            if self.show_notif { self.refresh_notifications(ctx); }
        }
        if user_clicked {
            self.show_user_menu = !self.show_user_menu;
            self.skip_outside_close = true;
        }
        if chip_clicked {
            self.skip_outside_close = true;
            if let Some(pages) = self.pages.as_mut() { pages.dashboard.open_period(); }
        }
    }

    fn user_menu(&mut self, ctx: &egui::Context) {
        if !self.show_user_menu { return; }
        let pal = theme::palette(&self.prefs.theme);
        let user = self.user.clone().unwrap_or(Value::Null);
        let full = { let f = s(&user, "full_name"); if f.is_empty() { s(&user, "username").to_string() } else { f.to_string() } };
        let role = role_label(s(&user, "role")).to_string();
        let mut go_settings = false;
        let mut reload = false;
        let mut health = false;
        let mut logout = false;
        let area = egui::Area::new(egui::Id::new("user_menu")).order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, [-30.0, 76.0])
            .show(ctx, |ui| {
                egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0, pal.border)).corner_radius(10)
                    .shadow(ctx.style().visuals.window_shadow).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                        ui.set_width(228.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 5, bottom: 5 }).show(ui, |ui| {
                            ui.label(bold_col(&full, 13.0, pal.text));
                            let role_line = format!("{role} · {}", s(&user, "username"));
                            ui.label(txt(&role_line, 11.0, pal.muted));
                        });
                        ui.separator();
                        if menu_row(ui, pal, "user-round", "Profil & Pengaturan", false) { go_settings = true; }
                        if menu_row(ui, pal, "settings", "Muat Ulang Halaman", false) { reload = true; }
                        if menu_row(ui, pal, "activity", "Periksa Koneksi Server", false) { health = true; }
                        ui.separator();
                        if menu_row(ui, pal, "log-out", "Keluar dari Aplikasi", true) { logout = true; }
                    });
            });
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && !ctx.input(|i| i.pointer.interact_pos().map(|p| area.response.rect.contains(p)).unwrap_or(false));
        if self.skip_outside_close {
            self.skip_outside_close = false;
        } else if clicked_outside {
            self.show_user_menu = false;
        }
        self.show_user_menu &= !(go_settings || reload || health || logout);
        if go_settings { self.page = "settings".into(); }
        if reload { self.pages = Some(Pages::new()); }
        if health {
            let api = ApiClient::new(&self.prefs.base_url, "");
            self.health_toast_rx = Some(spawn(ctx, move || api.get("/health")));
        }
        if logout { self.confirm_logout = true; }
    }

    fn confirm_logout_ui(&mut self, ctx: &egui::Context) {
        if !self.confirm_logout { return; }
        let pal = theme::palette(&self.prefs.theme);
        let mut close = false;
        let mut do_exit = false;
        egui::Window::new("Keluar").collapsible(false).resizable(false).title_bar(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.set_width(340.0);
                    ui.label(bold_col("Keluar dari Aplikasi?", 16.0, pal.text));
                    ui.add_space(4.0);
                    ui.label(txt("Anda yakin ingin keluar dari aplikasi? Sesi Anda akan diakhiri.", 13.0, pal.text_soft));
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(primary_btn(pal, "Keluar")).clicked() { do_exit = true; }
                        if ui.add(btn("Batal")).clicked() { close = true; }
                    });
                });
            });
        if do_exit { self.confirm_logout = false; self.clear_session(ctx, true); }
        if close { self.confirm_logout = false; }
    }

    fn notif_panel(&mut self, ctx: &egui::Context) {
        if !self.show_notif { return; }
        let pal = theme::palette(&self.prefs.theme);
        let mut mark_all = false;
        let mut mark_id: Option<i64> = None;
        let mut close = false;
        let area = egui::Area::new(egui::Id::new("notif_panel")).order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, [-30.0, 76.0]).show(ctx, |ui| {
                egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0, pal.border)).corner_radius(12)
                    .shadow(ctx.style().visuals.window_shadow).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.set_width(430.0);
                        ui.horizontal(|ui| {
                            ui.label(bold_col("Notifikasi", 17.0, pal.text));
                            ui.label(txt(&format!("· {} belum dibaca", self.unread), 12.0, pal.muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(ghost_btn(pal, "Tutup")).clicked() { close = true; }
                            });
                        });
                        if self.unread > 0 {
                            if link_btn(ui, pal, "Tandai semua dibaca").clicked() { mark_all = true; }
                        }
                        ui.add_space(2.0);
                        ui.separator();
                        if self.notifications.is_empty() {
                            ui.add_space(10.0);
                            muted(ui, pal, "Belum ada notifikasi.");
                            ui.add_space(10.0);
                        } else {
                            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                for n in &self.notifications {
                                    let is_read = b(n, "is_read");
                                    let level = s(n, "level");
                                    let tone = match level { "success" => "success", "warning" => "warning", "danger" | "error" => "danger", _ => "info" };
                                    let icon = match tone { "success" => "activity", "warning" => "triangle-alert", "danger" => "triangle-alert", _ => "bell" };
                                    ui.horizontal(|ui| {
                                        icon_box(ui, pal, icon, tone, 32.0, 15.0);
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            let title_text = if is_read { semi_col(s(n, "title"), 12.5, pal.text_soft) } else { semi_col(s(n, "title"), 12.5, pal.text) };
                                            ui.label(title_text);
                                            ui.add(egui::Label::new(txt(s(n, "message"), 12.0, pal.muted)).wrap());
                                            ui.horizontal(|ui| {
                                                ui.label(txt(&relative_time(s(n, "created_at")), 11.0, pal.muted));
                                                if !is_read && link_btn(ui, pal, "Tandai dibaca").clicked() {
                                                    mark_id = Some(i(n, "id"));
                                                }
                                            });
                                        });
                                    });
                                    ui.add_space(4.0);
                                    ui.separator();
                                }
                            });
                        }
                    });
            });
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && !ctx.input(|i| i.pointer.interact_pos().map(|p| area.response.rect.contains(p)).unwrap_or(false));
        if self.skip_outside_close {
            self.skip_outside_close = false;
        } else if clicked_outside {
            self.show_notif = false;
        }
        if close { self.show_notif = false; }
        if mark_all {
            let api = self.api.clone();
            self.notif_action_rx = Some(spawn(ctx, move || api.post_empty("/notifications/read-all")));
        }
        if let Some(id) = mark_id {
            let api = self.api.clone();
            self.notif_action_rx = Some(spawn(ctx, move || api.post_empty(&format!("/notifications/{id}/read"))));
        }
    }

    // ------------------------- Login page -------------------------

    fn server_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_server_dialog { return; }
        let pal = theme::palette(&self.prefs.theme);
        let mut close = false;
        let mut save = false;
        egui::Window::new("Pengaturan server").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(bold_col("Pengaturan server", 16.0, pal.text));
            ui.add_space(4.0);
            ui.label(txt("Alamat server API Apotek Pahala.", 13.0, pal.muted));
            ui.add_space(8.0);
            ui.label(semi_col("Alamat server", 13.0, pal.text));
            ui.add(te_hint(&mut self.server_edit, "http://127.0.0.1:8000/api"));
            ui.label(txt("Contoh: http://127.0.0.1:8000/api", 11.5, pal.muted));
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_btn(pal, "Simpan")).clicked() { save = true; }
                if ui.add(btn("Batal")).clicked() { close = true; }
            });
        });
        if save {
            let mut url = self.server_edit.trim().trim_end_matches('/').to_string();
            if !url.is_empty() && !url.ends_with("/api") { url.push_str("/api"); }
            if !url.is_empty() {
                self.prefs.base_url = url;
                self.prefs.save();
                self.api = ApiClient::new(&self.prefs.base_url, &self.prefs.token);
                self.check_health(ctx);
            }
            self.show_server_dialog = false;
        }
        if close { self.show_server_dialog = false; }
    }

    fn login_ui(&mut self, ctx: &egui::Context) {
        let pal = theme::palette(&self.prefs.theme);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg)).show(ctx, |ui| {
            let full = ui.max_rect();
            let left_w = (full.width() * 0.58).round();
            let left = Rect::from_min_max(full.min, Pos2::new(full.left() + left_w, full.bottom()));
            let right = Rect::from_min_max(Pos2::new(left.right(), full.top()), full.max);
            paint_hero(ui.painter(), left, pal);
            ui.painter().rect_filled(right, 0.0, pal.bg);

            // ----- Left hero panel -----
            let lr = left.shrink2(egui::vec2(56.0, 42.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(lr).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let (box_rect, _) = ui.allocate_exact_size(egui::vec2(86.0, 86.0), egui::Sense::hover());
                ui.painter().rect_filled(box_rect, 22.0, Color32::from_rgba_unmultiplied(255, 255, 255, 245));
                let logo_rect = Rect::from_center_size(box_rect.center(), egui::vec2(64.0, 64.0));
                if let Some(tex) = &self.logo {
                    ui.painter().image(tex.id(), logo_rect, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE);
                } else {
                    paint_icon(ui.painter(), logo_rect.center(), 46.0, "pill", pal.primary);
                }
                ui.add_space(18.0);
                ui.label(bold_col("Apotek Pahala", 38.0, Color32::WHITE));
                ui.label(semi_col("Pharmacy Intelligence", 15.0, Color32::from_rgba_unmultiplied(255, 255, 255, 170)));
                ui.add_space(18.0);
                let (dr, _) = ui.allocate_exact_size(egui::vec2(lr.width().min(360.0), 1.0), egui::Sense::hover());
                ui.painter().rect_filled(dr, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 40));
                ui.add_space(18.0);
                ui.label(semi_col("Dari transaksi kasir harian", 18.0, Color32::from_rgba_unmultiplied(255, 255, 255, 232)));
                ui.label(semi_col("ke proyeksi penjualan bulanan.", 18.0, Color32::from_rgba_unmultiplied(255, 255, 255, 232)));
                ui.add_space(20.0);
                for bullet in [
                    "Proyeksi bulanan dan simulasi empat pekan",
                    "Arsip tiap unggahan tersimpan terpisah di komputer ini",
                    "Perbandingan penjualan aktual dan proyeksi per kode",
                ] {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (cr, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                        ui.painter().circle_filled(cr.center(), 13.0, Color32::from_rgba_unmultiplied(255, 255, 255, 34));
                        paint_icon(ui.painter(), cr.center(), 13.0, "activity", Color32::WHITE);
                        ui.add(egui::Label::new(txt(bullet, 13.5, Color32::from_rgba_unmultiplied(255, 255, 255, 208))).wrap());
                    });
                    ui.add_space(4.0);
                }
                // Bottom: demo card + copyright
                let cur = ui.cursor().top();
                let banner_h = 74.0;
                ui.add_space((lr.bottom() - cur - banner_h - 30.0).max(10.0));
                egui::Frame::new().fill(Color32::from_rgba_unmultiplied(255, 255, 255, 24))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 34)))
                    .corner_radius(13).inner_margin(egui::Margin { left: 14, right: 14, top: 11, bottom: 13 }).show(ui, |ui| {
                        ui.set_width(lr.width());
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(bold_sz("DATA APOTEK PAHALA", 11.0).color(theme::hex("#8FE3C8")));
                        ui.label(txt("Apotek Pahala · Krandegan, Banjarnegara · data tersimpan lokal di komputer ini.", 12.0, Color32::from_rgba_unmultiplied(255, 255, 255, 178)));
                    });
                ui.add_space(14.0);
                ui.label(txt("© 2026 Apotek Pahala · Capstone Project", 10.5, Color32::from_rgba_unmultiplied(255, 255, 255, 112)));
            });

            // ----- Right login panel -----
            let rr = right.shrink2(egui::vec2(44.0, 28.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rr).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let card_w = 430.0_f32.min(rr.width());
                let x_off = ((rr.width() - card_w) * 0.5).max(0.0);
                let top_gap = ((rr.height() - 545.0) * 0.42).clamp(4.0, 90.0);
                let card_rect = Rect::from_min_size(Pos2::new(rr.left() + x_off, rr.top() + top_gap), egui::vec2(card_w, (rr.height() - top_gap).max(100.0)));
                ui.scope_builder(egui::UiBuilder::new().max_rect(card_rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                    egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0, pal.border)).corner_radius(16)
                        .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 30, spread: 0, color: Color32::from_black_alpha(if pal.dark { 80 } else { 18 }) })
                        .inner_margin(egui::Margin { left: 30, right: 30, top: 28, bottom: 26 }).show(ui, |ui| {
                            let inner_w = card_w - 60.0;
                            ui.set_width(inner_w);
                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                            ui.label(bold_col("Selamat datang kembali", 26.0, pal.text));
                            ui.add_space(2.0);
                            ui.add(egui::Label::new(txt("Masuk untuk memantau permintaan, stok, dan prakiraan kebutuhan apotek.", 14.0, pal.muted)).wrap());
                            ui.add_space(14.0);

                            ui.label(semi_col("Nama pengguna", 14.0, pal.text));
                            let user_resp = ui.add_sized([inner_w, 42.0], te(&mut self.login_username).hint_text("Masukkan nama pengguna").desired_width(inner_w));
                            let user_enter = user_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                ui.label(semi_col("Kata sandi", 14.0, pal.text));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let toggle = if self.login_show_pw { "Sembunyikan" } else { "Tampilkan" };
                                    if link_btn(ui, pal, toggle).clicked() { self.login_show_pw = !self.login_show_pw; }
                                });
                            });
                            let pw_resp = ui.add_sized([inner_w, 42.0], te(&mut self.login_password).password(!self.login_show_pw).hint_text("Masukkan kata sandi").desired_width(inner_w));
                            let pw_id = pw_resp.id;
                            if user_enter { ui.memory_mut(|m| m.request_focus(pw_id)); }
                            let enter = pw_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.login_remember, "Ingat sesi saya");
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if link_btn(ui, pal, "Pengaturan server").clicked() {
                                        self.server_edit = self.prefs.base_url.clone();
                                        self.show_server_dialog = true;
                                    }
                                });
                            });
                            ui.add_space(6.0);
                            if let Some(msg) = &self.login_error {
                                banner(ui, pal, msg, "danger");
                            }
                            if let Some(msg) = &self.backend_notice {
                                banner(ui, pal, msg, "info");
                            }
                            let busy = self.login_rx.is_some();
                            let label = if busy { "Memproses..." } else { "Masuk ke Aplikasi" };
                            let clicked = ui.add_enabled_ui(!busy, |ui| {
                                ui.add_sized([inner_w, 44.0], primary_btn(pal, label))
                            }).inner.clicked();
                            if (clicked || enter) && !busy { self.do_login(ctx); }

                        });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                                let (dot_col, status) = match &self.health {
                                    Health::Checking => (pal.warning, "Memeriksa koneksi server...".to_string()),
                                    Health::Ok { medicines, database } => {
                                        let db = if database == "connected" { "terhubung".to_string() } else { database.clone() };
                                        (pal.success, format!("Server terhubung · {medicines} obat · database {db}"))
                                    }
                                    Health::Err => (pal.danger, "Server tidak terhubung".to_string()),
                                };
                                let (dr, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
                                ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                                ui.add(egui::Label::new(txt(&status, 11.0, pal.muted_light)).wrap());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(txt(&format!("v{APP_VERSION}"), 10.5, pal.muted_light));
                                    if link_btn(ui, pal, "Periksa ulang").clicked() {
                                        self.check_health(ctx);
                                    }
                                });
                            });
                });
            });
        });
        self.server_dialog(ctx);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let wanted = (self.prefs.theme.clone(), self.prefs.font_scale.clone());
        if wanted != self.applied_theme {
            theme::apply(ctx, &wanted.0, &wanted.1);
            self.applied_theme = wanted;
        }
        if !self.window_sized {
            if let Some(ms) = ctx.input(|i| i.viewport().monitor_size) {
                let w = 1460.0_f32.min(ms.x - 8.0);
                let h = 900.0_f32.min(ms.y - 56.0);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::new(((ms.x - w) * 0.5).max(0.0), ((ms.y - h) * 0.5 - 14.0).max(0.0))));
                self.window_sized = true;
            }
        }
        self.poll_health(ctx);
        self.title_bar(ctx);
        if self.user.is_none() {
            self.poll_login(ctx);
            self.login_ui(ctx);
            toast_layer(ctx, theme::palette(&self.prefs.theme), &mut self.toasts);
            return;
        }
        self.poll_notifications(ctx);
        let pal = theme::palette(&self.prefs.theme);

        // Keyboard shortcuts: Ctrl+1..8 navigate, F5 reload page.
        if !ctx.wants_keyboard_input() {
            let mut go: Option<usize> = None;
            ctx.input(|i| {
                if i.modifiers.command || i.modifiers.ctrl {
                    let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8];
                    for (idx, k) in keys.iter().enumerate() {
                        if i.key_pressed(*k) { go = Some(idx); }
                    }
                }
                if i.key_pressed(egui::Key::F5) { go = Some(usize::MAX); }
            });
            if let Some(idx) = go {
                if idx == usize::MAX { self.pages = Some(Pages::new()); }
                else if let Some((key, _, _, _)) = NAV.get(idx) { self.page = key.to_string(); }
            }
        }

        self.sidebar(ctx);
        if self.user.is_none() {
            toast_layer(ctx, pal, &mut self.toasts);
            return;
        }
        self.topbar(ctx);
        self.user_menu(ctx);
        self.notif_panel(ctx);
        self.confirm_logout_ui(ctx);

        let user_val = self.user.clone().unwrap_or(Value::Null);
        let api = self.api.clone();
        let is_admin = self.is_admin();
        let page_key = self.page.clone();
        let mut logout_after = false;
        let mut new_theme: Option<(String, String)> = None;
        let mut go_page: Option<String> = None;
        let toasts_ref = &mut self.toasts;
        let frame = egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin { left: 28, right: 28, top: 4, bottom: 26 });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if let Some(pages) = self.pages.as_mut() {
                let mut pcx = PageCtx { api: &api, pal, toasts: toasts_ref, is_admin, user: &user_val, egui_ctx: ctx, logout: false, go_page: None, set_theme: None };
                pages.ui(&page_key, ui, &mut pcx);
                if pcx.logout { logout_after = true; }
                if let Some(t) = pcx.set_theme.clone() { new_theme = Some(t); }
                if let Some(p) = pcx.go_page.clone() { go_page = Some(p); }
            }
        });
        if let Some((t, f)) = new_theme {
            self.prefs.theme = t;
            self.prefs.font_scale = f;
            self.prefs.save();
        }
        if let Some(p) = go_page { self.page = p; }
        if logout_after {
            self.clear_session(ctx, true);
        }
        toast_layer(ctx, pal, &mut self.toasts);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(mut child) = self.backend_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ------------------------- Local chrome helpers -------------------------

#[derive(Clone, Copy)]
enum WinBtn { Min, Max, Close }

fn win_btn(ui: &mut egui::Ui, pal: theme::Palette, kind: WinBtn) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(43.0, 30.0), egui::Sense::click());
    let hovered = resp.hovered();
    let is_close = matches!(kind, WinBtn::Close);
    if hovered {
        let bg = if is_close { theme::hex("#E55353") } else { pal.hover };
        ui.painter().rect_filled(rect, 6.0, bg);
    }
    let color = if hovered && is_close { Color32::WHITE } else { pal.text_soft };
    let st = Stroke::new(1.2, color);
    let c = rect.center();
    match kind {
        WinBtn::Min => { ui.painter().line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], st); }
        WinBtn::Max => { ui.painter().rect_stroke(Rect::from_center_size(c, egui::vec2(10.0, 10.0)), 1.0, st, egui::StrokeKind::Middle); }
        WinBtn::Close => {
            ui.painter().line_segment([Pos2::new(c.x - 5.0, c.y - 5.0), Pos2::new(c.x + 5.0, c.y + 5.0)], st);
            ui.painter().line_segment([Pos2::new(c.x + 5.0, c.y - 5.0), Pos2::new(c.x - 5.0, c.y + 5.0)], st);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn nav_label(key: &str) -> &'static str {
    match key {
        "dashboard" => "Ringkasan",
        "prediction" => "Prediksi Permintaan",
        "sales" => "Data Penjualan",
        "weather" => "Data Cuaca",
        "stock" => "Manajemen Stok",
        "procurement" => "Rekomendasi Pengadaan",
        "reports" => "Laporan",
        _ => "Pengaturan",
    }
}

fn nav_button(ui: &mut egui::Ui, pal: theme::Palette, label: &str, icon: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 39.0), egui::Sense::click());
    let fill = if active { pal.sidebar_active } else if resp.hovered() { pal.sidebar_hover } else { Color32::TRANSPARENT };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 10.0, fill);
    }
    let color = if active || resp.hovered() { Color32::WHITE } else { pal.sidebar_text };
    paint_icon(ui.painter(), Pos2::new(rect.left() + 8.0 + 8.0, rect.center().y), 15.0, icon, color);
    let fam = if active { theme::bold_family() } else { theme::semi_family() };
    ui.painter().text(Pos2::new(rect.left() + 8.0 + 16.0 + 9.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::new(theme::sz(12.0), fam), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn period_chip(ui: &mut egui::Ui, pal: theme::Palette, label: &str) -> egui::Response {
    let font = egui::FontId::new(theme::sz(13.0), theme::semi_family());
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.text_soft);
    let w = 13.0 + 15.0 + 8.0 + galley.size().x + 13.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(rect, 10.0, if hovered { pal.hover } else { pal.surface }, Stroke::new(1.0, if hovered { pal.primary } else { pal.border }), egui::StrokeKind::Inside);
    let fg = if hovered { pal.primary } else { pal.text_soft };
    paint_icon(ui.painter(), Pos2::new(rect.left() + 13.0 + 7.5, rect.center().y), 15.0, "calendar-days", if hovered { pal.primary } else { pal.muted });
    ui.painter().text(Pos2::new(rect.left() + 13.0 + 15.0 + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn user_button(ui: &mut egui::Ui, pal: theme::Palette, name: &str, initials_text: &str) -> egui::Response {
    let font = egui::FontId::new(theme::sz(13.0), theme::semi_family());
    let galley = ui.painter().layout_no_wrap(name.to_string(), font.clone(), pal.text);
    let w = 5.0 + 30.0 + 9.0 + galley.size().x + 10.0 + 6.0 + 11.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 46.0), egui::Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(rect, 11.0, if hovered { pal.hover } else { pal.surface }, Stroke::new(1.0, if hovered { pal.primary } else { pal.border }), egui::StrokeKind::Inside);
    let ac = Pos2::new(rect.left() + 5.0 + 15.0, rect.center().y);
    ui.painter().circle_filled(ac, 15.0, pal.secondary);
    ui.painter().text(ac, egui::Align2::CENTER_CENTER, initials_text, egui::FontId::new(theme::sz(12.0), theme::bold_family()), palette_white());
    let tx = rect.left() + 5.0 + 30.0 + 9.0;
    ui.painter().text(Pos2::new(tx, rect.center().y), egui::Align2::LEFT_CENTER, name, font, pal.text);
    // small down triangle
    let cx = tx + galley.size().x + 10.0;
    let cy = rect.center().y;
    ui.painter().add(egui::Shape::convex_polygon(
        vec![Pos2::new(cx - 4.0, cy - 2.0), Pos2::new(cx + 4.0, cy - 2.0), Pos2::new(cx, cy + 3.0)],
        pal.text_soft, Stroke::NONE,
    ));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn palette_white() -> Color32 { Color32::WHITE }

fn menu_row(ui: &mut egui::Ui, pal: theme::Palette, icon: &str, label: &str, danger: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    if resp.hovered() { ui.painter().rect_filled(rect, 8.0, if danger { pal.danger_bg } else { pal.hover }); }
    let color = if danger { pal.danger_text } else { pal.text_soft };
    paint_icon(ui.painter(), Pos2::new(rect.left() + 16.0, rect.center().y), 16.0, icon, color);
    ui.painter().text(Pos2::new(rect.left() + 34.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::new(theme::sz(13.0), egui::FontFamily::Proportional), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn paint_hero(p: &egui::Painter, rect: Rect, _pal: theme::Palette) {
    let top = theme::hex("#0E7563");
    let midc = theme::hex("#0B5F52");
    let bot = theme::hex("#06362F");
    let midy = rect.top() + rect.height() * 0.52;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(Pos2::new(rect.left(), midy), midc);
    mesh.colored_vertex(Pos2::new(rect.right(), midy), midc);
    mesh.colored_vertex(rect.left_bottom(), bot);
    mesh.colored_vertex(rect.right_bottom(), bot);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(3, 5, 4);
    p.add(mesh);
    // Decorative translucent circles
    p.circle_filled(Pos2::new(rect.right() - rect.width() * 0.05, rect.top() + rect.height() * 0.12), rect.width() * 0.34, Color32::from_rgba_unmultiplied(255, 255, 255, 10));
    p.circle_stroke(Pos2::new(rect.right() - rect.width() * 0.05, rect.top() + rect.height() * 0.12), rect.width() * 0.25, Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 16)));
    p.circle_filled(Pos2::new(rect.left() - rect.width() * 0.04, rect.bottom() - rect.height() * 0.1), rect.width() * 0.3, Color32::from_rgba_unmultiplied(255, 255, 255, 8));
    p.circle_filled(Pos2::new(rect.right() + rect.width() * 0.06, rect.bottom() - rect.height() * 0.22), rect.width() * 0.22, Color32::from_rgba_unmultiplied(0, 0, 0, 16));
}

fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes: &[u8] = include_bytes!("../../desktop/app/assets/logo.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, &img.into_raw());
    Some(ctx.load_texture("app_logo", color, egui::TextureOptions::LINEAR))
}

#[allow(dead_code)]
fn _unused(_: &Value, _: RichText) {}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 830.0])
            .with_min_inner_size([1024.0, 610.0])
            .with_decorations(false)
            .with_resizable(true)
            .with_title(format!("{APP_NAME} — {APP_SUBTITLE}")),
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
