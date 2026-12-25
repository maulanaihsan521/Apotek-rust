//! Settings page: profile, display, model, procurement, database and users.
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Load, SaveProfile, SaveModel, SaveProc, Backup, Reset, Restore, SaveUser, DeleteUser, ChangePassword }

pub struct SettingsPage {
    settings: Option<Value>,
    users: Vec<Value>,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    tab: usize,
    full_name: String,
    email: String,
    theme: String,
    font_scale: String,
    old_pw: String,
    new_pw: String,
    m_primary: String, m_est: String, m_depth: String, m_leaf: String, m_seed: String, m_ratio: String, m_horizon: String, m_weather: String,
    p_lead: String, p_safety: String, p_review: String, p_round: String, p_horizon: String,
    confirm_reset: bool,
    show_user: bool,
    u_edit: Option<i64>,
    u_username: String, u_full_name: String, u_email: String, u_password: String, u_role: String, u_active: bool,
}

impl SettingsPage {
    pub fn new() -> Self {
        SettingsPage {
            settings: None, users: vec![], rx: None, pending: Pending::None, started: false, tab: 0,
            full_name: String::new(), email: String::new(), theme: "light".into(), font_scale: "normal".into(), old_pw: String::new(), new_pw: String::new(),
            m_primary: "auto".into(), m_est: "400".into(), m_depth: "4".into(), m_leaf: "3".into(), m_seed: "42".into(), m_ratio: "0.2".into(), m_horizon: "4".into(), m_weather: "normal_iklim".into(),
            p_lead: "7".into(), p_safety: "14".into(), p_review: "7".into(), p_round: "1".into(), p_horizon: "4".into(),
            confirm_reset: false, show_user: false, u_edit: None, u_username: String::new(), u_full_name: String::new(), u_email: String::new(), u_password: String::new(), u_role: "petugas".into(), u_active: true,
        }
    }

    fn load(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        let is_admin = cx.is_admin;
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || {
            let settings = api.get("/settings")?;
            let users = if is_admin { api.get("/users").unwrap_or(json!([])) } else { json!([]) };
            Ok(json!({"settings": settings, "users": users}))
        }));
    }

    fn fill(&mut self, st: &Value) {
        let profile = &st["profile"];
        self.full_name = s(profile, "full_name").to_string();
        self.email = profile.get("email").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let display = &st["display"];
        let ut = s(display, "user_theme");
        let uf = s(display, "user_font_scale");
        self.theme = if ut.is_empty() { "light".into() } else { ut.to_string() };
        self.font_scale = if uf.is_empty() { "normal".into() } else { uf.to_string() };
        let m = &st["model"];
        self.m_primary = s(m, "primary_model").to_string();
        self.m_est = format!("{}", i(m, "n_estimators"));
        self.m_depth = format!("{}", i(m, "max_depth"));
        self.m_leaf = format!("{}", i(m, "min_samples_leaf"));
        self.m_seed = format!("{}", i(m, "random_state"));
        self.m_ratio = format!("{}", f(m, "test_ratio"));
        self.m_horizon = format!("{}", i(m, "horizon_weeks"));
        self.m_weather = s(m, "weather_scenario").to_string();
        let p = &st["procurement"];
        self.p_lead = format!("{}", i(p, "lead_time_days"));
        self.p_safety = format!("{}", i(p, "safety_stock_days"));
        self.p_review = format!("{}", i(p, "review_period_days"));
        self.p_round = format!("{}", i(p, "rounding_unit"));
        self.p_horizon = format!("{}", i(p, "default_horizon_weeks"));
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Load, Ok(v)) => {
                let st = v["settings"].clone();
                self.fill(&st);
                self.settings = Some(st);
                self.users = v["users"].as_array().cloned().unwrap_or_default();
            }
            (Pending::SaveProfile, Ok(_)) => {
                let theme = self.theme.clone();
                let scale = self.font_scale.clone();
                cx.set_theme = Some((theme, scale));
                cx.toast("Profil dan preferensi tampilan disimpan.", false);
                self.load(cx);
            }
            (Pending::SaveModel, Ok(_)) => { cx.toast("Parameter model disimpan.", false); self.load(cx); }
            (Pending::SaveProc, Ok(_)) => { cx.toast("Asumsi pengadaan disimpan.", false); self.load(cx); }
            (Pending::Backup, Ok(v)) => { cx.toast(format!("Backup berhasil dibuat: {} ({})", s(&v, "file"), s(&v, "size_label")), false); self.load(cx); }
            (Pending::Reset, Ok(v)) => {
                self.confirm_reset = false;
                cx.toast(s(&v, "message").to_string(), false);
                self.load(cx);
            }
            (Pending::Restore, Ok(v)) => {
                cx.toast(s(&v, "message").to_string(), false);
                cx.logout = true;
            }
            (Pending::SaveUser, Ok(_)) => { cx.toast("Data pengguna disimpan.", false); self.show_user = false; self.load(cx); }
            (Pending::DeleteUser, Ok(_)) => { cx.toast("Pengguna dinonaktifkan.", false); self.load(cx); }
            (Pending::ChangePassword, Ok(_)) => { cx.toast("Password berhasil diubah.", false); }
            (_, Ok(_)) => {}
            (_, Err(e)) => { cx.report(Err(e)); }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started { self.started = true; self.load(cx); }
        self.handle(cx);
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        let mut tabs: Vec<(&str, bool)> = vec![("Profil & Tampilan", true), ("Model", true), ("Pengadaan", true), ("Database", cx.is_admin), ("Pengguna", cx.is_admin), ("Tentang", true)];
        let opts: Vec<(i64, &str)> = tabs.iter().enumerate().filter(|(_, (_, visible))| *visible).map(|(idx, (label, _))| (idx as i64, *label)).collect();
        ui.horizontal(|ui| {
            let mut cur = self.tab as i64;
            if segmented(ui, pal, &mut cur, &opts) {
                self.tab = cur as usize;
            }
            if busy { ui.spinner(); }
        });
        ui.add_space(8.0);

        let Some(st) = self.settings.clone() else {
            empty_state(ui, pal, "Memuat pengaturan…");
            return;
        };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            match self.tab {
                0 => self.profile_ui(ui, cx, &st),
                1 => self.model_ui(ui, cx),
                2 => self.proc_ui(ui, cx),
                3 => self.db_ui(ui, cx, &st),
                4 => self.users_ui(ui, cx),
                _ => self.about_ui(ui, cx, &st),
            }
        });
    }

    fn profile_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx, st: &Value) {
        let pal = cx.pal;
        ui.columns(2, |cols| {
            card(&mut cols[0], pal, |ui| {
                section_title(ui, pal, "Profil pengguna");
                muted(ui, pal, &format!("{} · {}", s(&st["profile"], "username"), s(&st["profile"], "role")));
                egui::Grid::new("profile_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Nama lengkap"); ui.add(te(&mut self.full_name).desired_width(230.0)); ui.end_row();
                    ui.label("Email"); ui.add(te(&mut self.email).hint_text("opsional").desired_width(230.0)); ui.end_row();
                });
                ui.add_space(8.0);
                section_title(ui, pal, "Tampilan");
                ui.horizontal(|ui| {
                    ui.label("Tema");
                    let themes = vec![("light".to_string(), "Terang".to_string()), ("dark".into(), "Gelap".into()), ("auto".into(), "Otomatis".into())];
                    combo(ui, "set_theme", &mut self.theme, &themes, 110.0);
                    ui.label("Ukuran huruf");
                    let scales = vec![("small".to_string(), "Kecil".to_string()), ("normal".into(), "Normal".into()), ("large".into(), "Besar".into())];
                    combo(ui, "set_font", &mut self.font_scale, &scales, 100.0);
                });
                ui.add_space(6.0);
                if ui.add(primary_btn(pal, "Simpan profil & tampilan")).clicked() {
                    let api = cx.api.clone();
                    let mut body = json!({});
                    if !self.full_name.trim().is_empty() { body["full_name"] = json!(self.full_name.trim()); }
                    body["email"] = if self.email.trim().is_empty() { Value::Null } else { json!(self.email.trim()) };
                    body["theme"] = json!(self.theme);
                    body["font_scale"] = json!(self.font_scale);
                    let disp = json!({"theme": self.theme, "font_scale": self.font_scale});
                    self.pending = Pending::SaveProfile;
                    self.rx = Some(spawn(cx.egui_ctx, move || {
                        api.put("/settings/profile", &body)?;
                        api.put("/settings/display", &disp)
                    }));
                }
            });
            card(&mut cols[1], pal, |ui| {
                section_title(ui, pal, "Ubah password");
                muted(ui, pal, "Password baru minimal 6 karakter.");
                egui::Grid::new("pw_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Password lama"); ui.add(te(&mut self.old_pw).password(true).desired_width(220.0)); ui.end_row();
                    ui.label("Password baru"); ui.add(te(&mut self.new_pw).password(true).desired_width(220.0)); ui.end_row();
                });
                ui.add_space(6.0);
                if ui.add(primary_btn(pal, "Ubah password")).clicked() {
                    if self.old_pw.is_empty() || self.new_pw.len() < 6 {
                        cx.toast("Password lama wajib diisi dan password baru minimal 6 karakter.", true);
                    } else {
                        let api = cx.api.clone();
                        let body = json!({"old_password": self.old_pw, "new_password": self.new_pw});
                        self.old_pw.clear(); self.new_pw.clear();
                        self.pending = Pending::ChangePassword;
                        self.rx = Some(spawn(cx.egui_ctx, move || api.post("/auth/change-password", &body)));
                    }
                }
                ui.add_space(10.0);
                section_title(ui, pal, "Sesi");
                muted(ui, pal, "Keluar dari aplikasi menggunakan tombol \"Keluar\" di bagian bawah sidebar.");
            });
        });
    }

    fn model_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        card(ui, pal, |ui| {
            section_title(ui, pal, "Parameter model prediksi");
            muted(ui, pal, "Perubahan berlaku untuk pelatihan prediksi berikutnya. Hanya Admin yang dapat menyimpan.");
            ui.add_space(6.0);
            ui.add_enabled_ui(cx.is_admin, |ui| {
                egui::Grid::new("model_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Model utama");
                    let opts = vec![("auto".to_string(), "Otomatis (WAPE validasi terkecil)".to_string()), ("random_forest".into(), "Random Forest".into()), ("decision_tree".into(), "Decision Tree".into()), ("linear_regression".into(), "Linear Regression".into())];
                    combo(ui, "set_m_primary", &mut self.m_primary, &opts, 240.0); ui.end_row();
                    ui.label("Jumlah pohon (n_estimators, 10-1500)"); ui.add(te(&mut self.m_est).desired_width(100.0)); ui.end_row();
                    ui.label("Kedalaman maksimum (0 = tanpa batas)"); ui.add(te(&mut self.m_depth).desired_width(100.0)); ui.end_row();
                    ui.label("Minimal sampel daun"); ui.add(te(&mut self.m_leaf).desired_width(100.0)); ui.end_row();
                    ui.label("Random state"); ui.add(te(&mut self.m_seed).desired_width(100.0)); ui.end_row();
                    ui.label("Proporsi data uji (0.1-0.4)"); ui.add(te(&mut self.m_ratio).desired_width(100.0)); ui.end_row();
                    ui.label("Horizon default (1-12 pekan)"); ui.add(te(&mut self.m_horizon).desired_width(100.0)); ui.end_row();
                    ui.label("Skenario cuaca");
                    let w_opts = vec![("normal_iklim".to_string(), "Normal iklim".to_string()), ("bmkg_forecast".into(), "Prakiraan BMKG".into())];
                    combo(ui, "set_m_weather", &mut self.m_weather, &w_opts, 180.0); ui.end_row();
                });
                ui.add_space(6.0);
                if ui.add(primary_btn(pal, "Simpan parameter model")).clicked() {
                    let num = |s: &str, name: &str| -> Result<f64, String> { s.trim().parse::<f64>().map_err(|_| format!("{name} harus berupa angka.")) };
                    let result = (|| -> Result<Value, String> {
                        let body = json!({
                            "primary_model": self.m_primary,
                            "n_estimators": num(&self.m_est, "n_estimators")? as i64,
                            "max_depth": num(&self.m_depth, "max_depth")? as i64,
                            "min_samples_leaf": num(&self.m_leaf, "min_samples_leaf")? as i64,
                            "random_state": num(&self.m_seed, "random_state")? as i64,
                            "test_ratio": num(&self.m_ratio, "test_ratio")?,
                            "horizon_weeks": num(&self.m_horizon, "horizon_weeks")? as i64,
                            "weather_scenario": self.m_weather,
                            "n_jobs": 2,
                        });
                        Ok(body)
                    })();
                    match result {
                        Ok(body) => {
                            let api = cx.api.clone();
                            self.pending = Pending::SaveModel;
                            self.rx = Some(spawn(cx.egui_ctx, move || api.put("/settings/model", &body)));
                        }
                        Err(msg) => cx.toast(msg, true),
                    }
                }
            });
            if !cx.is_admin { muted(ui, pal, "Anda masuk sebagai Petugas. Pengaturan model hanya dapat diubah oleh Admin."); }
        });
    }

    fn proc_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        card(ui, pal, |ui| {
            section_title(ui, pal, "Asumsi pengadaan");
            muted(ui, pal, "Dipakai saat membuat rekomendasi pengadaan dan simulasi asumsi.");
            ui.add_space(6.0);
            ui.add_enabled_ui(cx.is_admin, |ui| {
                egui::Grid::new("proc_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Lead time (hari, 0-365)"); ui.add(te(&mut self.p_lead).desired_width(100.0)); ui.end_row();
                    ui.label("Stok pengaman (hari, 0-365)"); ui.add(te(&mut self.p_safety).desired_width(100.0)); ui.end_row();
                    ui.label("Periode tinjauan (hari, 1-365)"); ui.add(te(&mut self.p_review).desired_width(100.0)); ui.end_row();
                    ui.label("Pembulatan unit (1-1000)"); ui.add(te(&mut self.p_round).desired_width(100.0)); ui.end_row();
                    ui.label("Horizon default (1-12 pekan)"); ui.add(te(&mut self.p_horizon).desired_width(100.0)); ui.end_row();
                });
                ui.add_space(6.0);
                if ui.add(primary_btn(pal, "Simpan asumsi pengadaan")).clicked() {
                    let parse = |s: &str, name: &str| -> Result<i64, String> { s.trim().parse::<i64>().map_err(|_| format!("{name} harus berupa bilangan bulat.")) };
                    let result = (|| -> Result<Value, String> {
                        Ok(json!({
                            "lead_time_days": parse(&self.p_lead, "Lead time")?,
                            "safety_stock_days": parse(&self.p_safety, "Stok pengaman")?,
                            "review_period_days": parse(&self.p_review, "Periode tinjauan")?,
                            "rounding_unit": parse(&self.p_round, "Pembulatan")?,
                            "default_horizon_weeks": parse(&self.p_horizon, "Horizon")?,
                        }))
                    })();
                    match result {
                        Ok(body) => {
                            let api = cx.api.clone();
                            self.pending = Pending::SaveProc;
                            self.rx = Some(spawn(cx.egui_ctx, move || api.put("/settings/procurement", &body)));
                        }
                        Err(msg) => cx.toast(msg, true),
                    }
                }
            });
            if !cx.is_admin { muted(ui, pal, "Hanya Admin yang dapat mengubah asumsi pengadaan."); }
        });
    }

    fn db_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx, st: &Value) {
        let pal = cx.pal;
        let db = &st["database"];
        card(ui, pal, |ui| {
            section_title(ui, pal, "Database");
            egui::Grid::new("db_grid").num_columns(2).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
                kv_row(ui, pal, "Jenis", s(db, "engine"));
                kv_row(ui, pal, "Ukuran", s(db, "size_label"));
                kv_row(ui, pal, "Status", if b(db, "connected") { "Terhubung" } else { "Tidak terhubung" });
                if !s(db, "path").is_empty() { kv_row(ui, pal, "Lokasi", s(db, "path")); }
                if !s(db, "relative_path").is_empty() { kv_row(ui, pal, "Path relatif", s(db, "relative_path")); }
                if !s(db, "last_modified").is_empty() { kv_row(ui, pal, "Terakhir diubah", s(db, "last_modified")); }
                let counts = &db["counts"];
                kv_row(ui, pal, "Jumlah data", &format!("{} pengguna · {} obat · {} penjualan · {} hari cuaca · {} prediksi", i(counts, "users"), i(counts, "medicines"), fmt_int(i(counts, "sales")), fmt_int(i(counts, "weather_days")), i(counts, "prediction_runs")));
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!is_pending(&self.rx), primary_btn(pal, "Buat Backup")).clicked() {
                    let api = cx.api.clone();
                    self.pending = Pending::Backup;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.post_empty("/settings/database/backup")));
                }
                if ui.add_enabled(!is_pending(&self.rx), btn("Restore Database (.db)")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Database SQLite", &["db"]).pick_file() {
                        match std::fs::read(&path) {
                            Ok(bytes) => {
                                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("restore.db").to_string();
                                let api = cx.api.clone();
                                self.pending = Pending::Restore;
                                self.rx = Some(spawn(cx.egui_ctx, move || {
                                    api.upload("/settings/database/restore?confirm=true", "file", &name, &bytes, &[], 300)
                                }));
                            }
                            Err(e) => cx.toast(format!("Gagal membaca berkas: {e}"), true),
                        }
                    }
                }
                if ui.add_enabled(!is_pending(&self.rx), btn("Reset Data Aplikasi")).clicked() { self.confirm_reset = true; }
            });
            muted(ui, pal, "Backup otomatis dibuat sebelum reset/restore. Restore akan mengeluarkan Anda dari sesi saat ini.");
        });
        ui.add_space(8.0);
        let backups = arr(st, "backups");
        card(ui, pal, |ui| {
            section_title(ui, pal, &format!("Daftar backup ({})", backups.len()));
            if backups.is_empty() { empty_state(ui, pal, "Belum ada berkas backup."); }
            else {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    egui::Grid::new("backup_grid").num_columns(4).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                        for h in ["Nama berkas", "Ukuran", "Dibuat", "Lokasi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                        ui.end_row();
                        for b in backups.iter().take(20) {
                            ui.label(s(b, "name")); ui.label(s(b, "size_label")); ui.label(fmt_datetime(s(b, "created_at"))); ui.label(s(b, "path"));
                            ui.end_row();
                        }
                    });
                });
            }
        });

        if self.confirm_reset {
            let mut close = false; let mut confirm = false;
            egui::Window::new("Reset data aplikasi").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Semua data operasional, model, dan riwayat akan dihapus. Akun pengguna tetap disimpan.").color(pal.text));
                ui.label(RichText::new("Backup otomatis dibuat sebelum data dihapus.").color(pal.muted).size(12.0));
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Ya, reset sekarang")).clicked() { confirm = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.confirm_reset = false; }
            if confirm {
                let api = cx.api.clone();
                self.pending = Pending::Reset;
                self.rx = Some(spawn(cx.egui_ctx, move || api.post_empty("/settings/database/reset?confirm=true")));
            }
        }
    }

    fn users_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                section_title(ui, pal, &format!("Pengguna ({})", self.users.len()));
                if ui.add(primary_btn(pal, "+ Tambah Pengguna")).clicked() {
                    self.show_user = true; self.u_edit = None; self.u_username.clear(); self.u_full_name.clear(); self.u_email.clear(); self.u_password.clear(); self.u_role = "petugas".into(); self.u_active = true;
                }
            });
            if self.users.is_empty() { empty_state(ui, pal, "Belum ada data pengguna."); }
            else {
                let users = self.users.clone();
                let mut edit_id: Option<i64> = None;
                let mut del_id: Option<i64> = None;
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    egui::Grid::new("users_grid").num_columns(7).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                        for h in ["Username", "Nama lengkap", "Email", "Peran", "Status", "Tema", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                        ui.end_row();
                        for u in &users {
                            ui.label(s(u, "username"));
                            ui.label(s(u, "full_name"));
                            ui.label(if s(u, "email").is_empty() { "-".into() } else { s(u, "email").to_string() });
                            badge(ui, pal, s(u, "role"), if s(u, "role") == "admin" { "primary" } else { "info" });
                            badge(ui, pal, if b(u, "is_active") { "Aktif" } else { "Nonaktif" }, if b(u, "is_active") { "success" } else { "danger" });
                            ui.label(s(u, "theme"));
                            ui.horizontal(|ui| {
                                if ui.add(small_btn("Ubah")).clicked() { edit_id = Some(i(u, "id")); }
                                if b(u, "is_active") && s(u, "username") != s(cx.user, "username") && ui.add(small_btn("Nonaktifkan")).clicked() { del_id = Some(i(u, "id")); }
                            });
                            ui.end_row();
                        }
                    });
                });
                if let Some(id) = edit_id {
                    if let Some(u) = users.iter().find(|u| i(u, "id") == id) {
                        self.show_user = true; self.u_edit = Some(id);
                        self.u_username = s(u, "username").to_string();
                        self.u_full_name = s(u, "full_name").to_string();
                        self.u_email = s(u, "email").to_string();
                        self.u_password.clear();
                        self.u_role = if s(u, "role").is_empty() { "petugas".into() } else { s(u, "role").to_string() };
                        self.u_active = b(u, "is_active");
                    }
                }
                if let Some(id) = del_id {
                    let api = cx.api.clone();
                    self.pending = Pending::DeleteUser;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.delete(&format!("/users/{id}"))));
                }
            }
        });

        if self.show_user {
            let mut close = false; let mut submit = false;
            egui::Window::new(if self.u_edit.is_some() { "Ubah pengguna" } else { "Tambah pengguna" }).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(380.0);
                egui::Grid::new("user_form").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Username");
                    ui.add_enabled(self.u_edit.is_none(), te(&mut self.u_username).desired_width(220.0)); ui.end_row();
                    ui.label("Nama lengkap"); ui.add(te(&mut self.u_full_name).desired_width(220.0)); ui.end_row();
                    ui.label("Email"); ui.add(te(&mut self.u_email).hint_text("opsional").desired_width(220.0)); ui.end_row();
                    ui.label(if self.u_edit.is_some() { "Password baru" } else { "Password" });
                    ui.add(te(&mut self.u_password).password(true).hint_text(if self.u_edit.is_some() { "kosongkan bila tetap" } else { "minimal 6 karakter" }).desired_width(220.0)); ui.end_row();
                    ui.label("Peran");
                    let roles = vec![("petugas".to_string(), "Petugas".to_string()), ("admin".into(), "Admin".into())];
                    combo(ui, "u_role", &mut self.u_role, &roles, 120.0); ui.end_row();
                    if self.u_edit.is_some() { ui.label("Aktif"); ui.checkbox(&mut self.u_active, "Akun aktif"); ui.end_row(); }
                });
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Simpan")).clicked() { submit = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.show_user = false; }
            if submit {
                if self.u_username.trim().len() < 3 || self.u_full_name.trim().len() < 3 {
                    cx.toast("Username minimal 3 karakter dan nama lengkap minimal 3 karakter.", true);
                } else if self.u_edit.is_none() && self.u_password.len() < 6 {
                    cx.toast("Password minimal 6 karakter.", true);
                } else if self.u_edit.is_some() && !self.u_password.is_empty() && self.u_password.len() < 6 {
                    cx.toast("Password baru minimal 6 karakter.", true);
                } else {
                    let api = cx.api.clone();
                    let email = if self.u_email.trim().is_empty() { Value::Null } else { json!(self.u_email.trim()) };
                    self.pending = Pending::SaveUser;
                    if let Some(id) = self.u_edit {
                        let mut body = json!({"full_name": self.u_full_name.trim(), "email": email, "role": self.u_role, "is_active": self.u_active});
                        if !self.u_password.is_empty() { body["password"] = json!(self.u_password); }
                        self.rx = Some(spawn(cx.egui_ctx, move || api.put(&format!("/users/{id}"), &body)));
                    } else {
                        let body = json!({"username": self.u_username.trim(), "full_name": self.u_full_name.trim(), "email": email, "password": self.u_password, "role": self.u_role});
                        self.rx = Some(spawn(cx.egui_ctx, move || api.post("/users", &body)));
                    }
                }
            }
        }
    }

    fn about_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx, st: &Value) {
        let pal = cx.pal;
        let app = &st["app"];
        card(ui, pal, |ui| {
            ui.label(RichText::new(s(app, "name")).size(22.0).strong().color(pal.primary));
            ui.label(RichText::new(format!("{} · Versi {}", s(app, "subtitle"), s(app, "version"))).color(pal.text_soft));
            ui.label(RichText::new(s(app, "tagline")).color(pal.muted));
            ui.add_space(8.0);
            egui::Grid::new("about_grid").num_columns(2).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
                kv_row(ui, pal, "Pengembang", s(app, "developer"));
                kv_row(ui, pal, "Tahun", s(app, "year"));
                kv_row(ui, pal, "Peran", &arr(app, "roles").iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "));
            });
            ui.add_space(8.0);
            section_title(ui, pal, "Modul aplikasi");
            ui.horizontal_wrapped(|ui| {
                for m in arr(app, "modules") { badge(ui, pal, m.as_str().unwrap_or(""), "primary"); }
            });
            ui.add_space(8.0);
            section_title(ui, pal, "Teknologi");
            ui.horizontal_wrapped(|ui| {
                for t in arr(app, "technology") { badge(ui, pal, t.as_str().unwrap_or(""), "neutral"); }
            });
            ui.add_space(8.0);
            let dataset = &st["dataset"];
            if let Some(obj) = dataset.as_object() {
                if !obj.is_empty() {
                    section_title(ui, pal, "Sumber data");
                    egui::Grid::new("about_ds").num_columns(2).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
                        for (k, v) in obj { kv_row(ui, pal, k, v.as_str().map(|x| x.to_string()).unwrap_or_else(|| v.to_string()).as_str()); }
                    });
                }
            }
        });
    }
}
