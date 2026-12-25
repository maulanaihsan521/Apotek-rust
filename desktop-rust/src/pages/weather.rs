//! Weather page: BMKG forecast, weather history CRUD and export.
use crate::theme::Palette;
use crate::ui::*;
use crate::pages::sales::urlencode;
use eframe::egui::{self, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Load, Save, Delete, Bmkg, Download }

pub struct WeatherPage {
    items: Vec<Value>,
    total: i64,
    page: i64,
    pages: i64,
    summary: Value,
    bmkg: Value,
    q: String,
    start: String,
    end: String,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    last_auto: Option<std::time::Instant>,
    show_form: bool,
    edit_id: Option<i64>,
    f_date: String,
    f_temp: String,
    f_rain: String,
    f_hum: String,
    confirm_delete: Option<i64>,
}

impl WeatherPage {
    pub fn new() -> Self {
        WeatherPage {
            items: vec![], total: 0, page: 1, pages: 1, summary: json!({}), bmkg: json!({}), q: String::new(), start: String::new(), end: String::new(),
            rx: None, pending: Pending::None, started: false, last_auto: None, show_form: false, edit_id: None,
            f_date: today_iso(), f_temp: String::new(), f_rain: String::new(), f_hum: String::new(), confirm_delete: None,
        }
    }

    fn load(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        let mut params = vec![format!("page={}", self.page), "page_size=15".to_string()];
        if let Some(d) = parse_date_input(&self.start) { params.push(format!("start={d}")); }
        if let Some(d) = parse_date_input(&self.end) { params.push(format!("end={d}")); }
        if !self.q.trim().is_empty() { params.push(format!("q={}", urlencode(self.q.trim()))); }
        let list_path = format!("/weather?{}", params.join("&"));
        let sum_path = format!("/weather/summary?start={}&end={}", self.start.trim(), self.end.trim());
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || {
            let list = api.get(&list_path)?;
            let summary = api.get(&sum_path)?;
            let bmkg = api.get("/weather/bmkg/status")?;
            Ok(json!({"list": list, "summary": summary, "bmkg": bmkg}))
        }));
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Load, Ok(v)) => {
                let list = &v["list"];
                self.items = arr(list, "items").to_vec();
                self.total = i(list, "total");
                self.pages = i(list, "pages").max(1);
                self.summary = v["summary"].clone();
                self.bmkg = v["bmkg"].clone();
            }
            (Pending::Save, Ok(_)) => { cx.toast("Data cuaca disimpan.", false); self.show_form = false; self.load(cx); }
            (Pending::Delete, Ok(_)) => { cx.toast("Data cuaca dihapus.", false); self.load(cx); }
            (Pending::Bmkg, Ok(v)) => {
                cx.toast(s(&v, "message").to_string(), false);
                self.load(cx);
            }
            (Pending::Download, Ok(v)) => { cx.toast(format!("Berkas disimpan: {}", s(&v, "saved")), false); }
            (_, Ok(_)) => {}
            (_, Err(e)) => { cx.report(Err(e)); }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started { self.started = true; self.load(cx); self.last_auto = Some(std::time::Instant::now()); }
        self.handle(cx);
        let busy = is_pending(&self.rx);
        if !busy {
            if self.last_auto.map(|t| t.elapsed().as_secs() >= 120).unwrap_or(true) {
                self.load(cx);
                self.last_auto = Some(std::time::Instant::now());
            }
        }
        let pal = cx.pal;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Summary tiles (StatTile row, 4 across)
            ui.columns(4, |cols| {
                let temp = if self.summary.get("temperature").and_then(|v| v.as_f64()).is_some() { format!("{} °C", fmt_num(f(&self.summary, "temperature"), 1)) } else { "-".into() };
                let rain = if self.summary.get("rainfall").and_then(|v| v.as_f64()).is_some() { format!("{} mm", fmt_num(f(&self.summary, "rainfall"), 1)) } else { "-".into() };
                let hum = if self.summary.get("humidity").and_then(|v| v.as_f64()).is_some() { format!("{}%", fmt_num(f(&self.summary, "humidity"), 1)) } else { "-".into() };
                let days = format!("{} hari", fmt_int(i(&self.summary, "daily_count")));
                stat_card(&mut cols[0], pal, "Suhu rata-rata", &temp, "Rata-rata periode terpilih", "warning", "triangle-alert");
                stat_card(&mut cols[1], pal, "Curah hujan", &rain, "Akumulasi rata-rata harian", "info", "cloud-rain");
                stat_card(&mut cols[2], pal, "Kelembapan", &hum, "Rata-rata periode terpilih", "accent", "activity");
                stat_card(&mut cols[3], pal, "Hari tercatat", &days, "Data cuaca harian", "primary", "calendar-days");
            });
            ui.add_space(8.0);

            // BMKG forecast
            card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    section_title(ui, pal, "Prakiraan BMKG");
                    badge(ui, pal, s(&self.bmkg, "location"), "info");
                    let state = s(&self.bmkg, "state");
                    let (label, tone) = match state { "online" => ("Online", "success"), "cached" => ("Cache", "warning"), _ => ("Belum ada data", "neutral") };
                    badge(ui, pal, label, tone);
                    if !s(&self.bmkg, "updated").is_empty() { muted(ui, pal, &format!("Diperbarui {}", fmt_datetime(s(&self.bmkg, "updated")))); }
                    if cx.is_admin {
                        if ui.add_enabled(!busy, btn("Ambil Prakiraan BMKG")).on_hover_text("Mengambil data terbaru dari BMKG untuk Krandegan, Banjarnegara.").clicked() {
                            let api = cx.api.clone();
                            self.pending = Pending::Bmkg;
                            self.rx = Some(spawn(cx.egui_ctx, move || api.post_empty("/weather/bmkg/banjar")));
                        }
                    }
                });
                let days = arr(&self.bmkg, "days");
                if days.is_empty() {
                    muted(ui, pal, "Belum ada prakiraan BMKG tersimpan. Tekan \"Ambil Prakiraan BMKG\" untuk mengambil data (butuh internet).");
                } else {
                    ui.add_space(4.0);
                    let avail = ui.available_width();
                    let w = ((avail - 4.0 * 8.0) / 5.0).max(110.0);
                    ui.horizontal_wrapped(|ui| {
                        for d in days.iter().take(10) {
                            egui::Frame::new().fill(pal.surface_alt).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(10).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                                ui.set_min_width(w - 22.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(fmt_date(s(d, "date"))).size(12.0).color(pal.muted));
                                    let low = d.get("low").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                    let high = d.get("high").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                    ui.label(RichText::new(format!("{}-{}°C", fmt_num(low, 0), fmt_num(high, 0))).strong().color(pal.text));
                                    let desc = d.get("desc").or_else(|| d.get("description")).or_else(|| d.get("weather")).and_then(|v| v.as_str()).unwrap_or("");
                                    if !desc.is_empty() { ui.label(RichText::new(desc).size(11.5).color(pal.text_soft)); }
                                });
                            });
                        }
                    });
                }
            });
            ui.add_space(8.0);

            // Filters and actions
            card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Cari tanggal").color(pal.muted));
                    ui.add(te(&mut self.q).hint_text("YYYY-MM").desired_width(100.0));
                    ui.label(RichText::new("Dari").color(pal.muted));
                    ui.add(te(&mut self.start).hint_text("YYYY-MM-DD").desired_width(100.0));
                    ui.label(RichText::new("Sampai").color(pal.muted));
                    ui.add(te(&mut self.end).hint_text("YYYY-MM-DD").desired_width(100.0));
                    if ui.add(primary_btn(pal, "Terapkan")).clicked() { self.page = 1; self.load(cx); }
                    if ui.add(btn("Reset")).clicked() { self.q.clear(); self.start.clear(); self.end.clear(); self.page = 1; self.load(cx); }
                    if ui.add(primary_btn(pal, "+ Tambah Cuaca")).clicked() {
                        self.show_form = true; self.edit_id = None; self.f_date = today_iso(); self.f_temp.clear(); self.f_rain.clear(); self.f_hum.clear();
                    }
                    for (fmt, label) in [("csv", "Ekspor CSV"), ("xlsx", "Ekspor Excel"), ("pdf", "Ekspor PDF")] {
                        if ui.add(btn(label)).clicked() {
                            let path = format!("/weather/export?fmt={fmt}");
                            if let Some(rx) = spawn_download(cx, &path, &format!("Cuaca.{fmt}")) { self.rx = Some(rx); self.pending = Pending::Download; }
                        }
                    }
                    if busy { ui.spinner(); }
                });
            });
            ui.add_space(8.0);

            // Chart
            if !self.items.is_empty() {
                let labels = arr(&self.summary, "labels");
                let temps = arr(&self.summary, "temperature_series");
                let rains = arr(&self.summary, "rainfall_series");
                let _ = labels;
                card(ui, pal, |ui| {
                    section_title(ui, pal, "Tren cuaca");
                    ui.columns(2, |cols| {
                        let tpts: Vec<[f64; 2]> = temps.iter().enumerate().map(|(idx, v)| [idx as f64, v.as_f64().unwrap_or(0.0)]).collect();
                        let rpts: Vec<[f64; 2]> = rains.iter().enumerate().map(|(idx, v)| [idx as f64, v.as_f64().unwrap_or(0.0)]).collect();
                        Plot::new("weather_temp").height(180.0).legend(Legend::default()).show(&mut cols[0], |plot_ui| {
                            if !tpts.is_empty() { plot_ui.line(Line::new("Suhu (°C)", tpts).width(2.0).color(pal.primary)); }
                        });
                        Plot::new("weather_rain").height(180.0).legend(Legend::default()).show(&mut cols[1], |plot_ui| {
                            if !rpts.is_empty() { plot_ui.line(Line::new("Curah hujan (mm)", rpts).width(2.0).color(pal.info_text)); }
                        });
                    });
                });
                ui.add_space(8.0);
            }

            if self.show_form {
                card(ui, pal, |ui| {
                    section_title(ui, pal, if self.edit_id.is_some() { "Ubah data cuaca" } else { "Tambah data cuaca" });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Tanggal").color(pal.muted));
                        let date_edit = ui.add_enabled(self.edit_id.is_none(), te(&mut self.f_date).hint_text("YYYY-MM-DD").desired_width(100.0));
                        let _ = date_edit;
                        ui.label(RichText::new("Suhu (°C)").color(pal.muted));
                        ui.add(te(&mut self.f_temp).desired_width(70.0));
                        ui.label(RichText::new("Hujan (mm)").color(pal.muted));
                        ui.add(te(&mut self.f_rain).desired_width(70.0));
                        ui.label(RichText::new("Kelembapan (%)").color(pal.muted));
                        ui.add(te(&mut self.f_hum).desired_width(60.0));
                    });
                    ui.horizontal(|ui| {
                        if ui.add(primary_btn(pal, "Simpan")).clicked() {
                            let temp: Result<f64, _> = self.f_temp.trim().replace(',', ".").parse();
                            let rain: Result<f64, _> = self.f_rain.trim().replace(',', ".").parse();
                            let hum: Result<f64, _> = self.f_hum.trim().replace(',', ".").parse();
                            match (temp, rain, hum) {
                                (Ok(t), Ok(r), Ok(h)) => {
                                    if !(-10.0..=60.0).contains(&t) { cx.toast("Suhu harus -10 sampai 60 °C.", true); }
                                    else if !(0.0..=100.0).contains(&h) { cx.toast("Kelembapan harus 0 sampai 100%.", true); }
                                    else if r < 0.0 || r > 1000.0 { cx.toast("Curah hujan harus 0 sampai 1000 mm.", true); }
                                    else {
                                        let api = cx.api.clone();
                                        self.pending = Pending::Save;
                                        if let Some(id) = self.edit_id {
                                            let body = json!({"temperature": t, "rainfall": r, "humidity": h});
                                            self.rx = Some(spawn(cx.egui_ctx, move || api.put(&format!("/weather/{id}"), &body)));
                                        } else {
                                            let date = match parse_date_input(&self.f_date) { Some(d) => d, None => { cx.toast("Tanggal harus berformat YYYY-MM-DD.", true); String::new() } };
                                            if !date.is_empty() {
                                                let body = json!({"weather_date": date, "temperature": t, "rainfall": r, "humidity": h});
                                                self.rx = Some(spawn(cx.egui_ctx, move || api.post("/weather", &body)));
                                            }
                                        }
                                    }
                                }
                                _ => cx.toast("Suhu, curah hujan, dan kelembapan harus berupa angka.", true),
                            }
                        }
                        if ui.add(btn("Batal")).clicked() { self.show_form = false; self.edit_id = None; }
                    });
                });
                ui.add_space(8.0);
            }

            card(ui, pal, |ui| {
                if self.items.is_empty() {
                    empty_state(ui, pal, "Belum ada data cuaca.");
                } else {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("weather_grid").num_columns(7).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                            for h in ["Tanggal", "Suhu (°C)", "Curah Hujan (mm)", "Kelembapan (%)", "Sumber", "Data", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for row in &self.items {
                                ui.label(fmt_date(s(row, "weather_date")));
                                ui.label(fmt_num(f(row, "temperature"), 1));
                                ui.label(fmt_num(f(row, "rainfall"), 1));
                                ui.label(format!("{}%", fmt_num(f(row, "humidity"), 1)));
                                ui.label(s(row, "source"));
                                badge(ui, pal, if b(row, "is_demo") { "DEMO" } else { "AKTUAL" }, if b(row, "is_demo") { "warning" } else { "success" });
                                ui.horizontal(|ui| {
                                    if cx.is_admin {
                                        if ui.add(small_btn("Ubah")).clicked() {
                                            self.show_form = true; self.edit_id = Some(i(row, "id"));
                                            self.f_date = s(row, "weather_date").to_string();
                                            self.f_temp = format!("{}", f(row, "temperature"));
                                            self.f_rain = format!("{}", f(row, "rainfall"));
                                            self.f_hum = format!("{}", f(row, "humidity"));
                                        }
                                        if ui.add(small_btn("Hapus")).clicked() { self.confirm_delete = Some(i(row, "id")); }
                                    } else { muted(ui, pal, "-"); }
                                });
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(self.page > 1, small_btn("« Sebelumnya")).clicked() { self.page -= 1; self.load(cx); }
                        ui.label(RichText::new(format!("Halaman {} dari {} · {} hari", self.page, self.pages, fmt_int(self.total))).color(pal.text_soft));
                        if ui.add_enabled(self.page < self.pages, small_btn("Berikutnya »")).clicked() { self.page += 1; self.load(cx); }
                    });
                }
            });
        });

        if let Some(id) = self.confirm_delete {
            let mut close = false; let mut confirmed = false;
            egui::Window::new("Hapus data cuaca").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.label("Hapus data cuaca ini?");
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Hapus")).clicked() { confirmed = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if confirmed {
                let api = cx.api.clone();
                self.pending = Pending::Delete;
                self.rx = Some(spawn(cx.egui_ctx, move || api.delete(&format!("/weather/{id}"))));
                self.confirm_delete = None;
            } else if close { self.confirm_delete = None; }
        }
    }
}
