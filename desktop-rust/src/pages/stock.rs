//! Stock page: inventory overview, opname adjustments, movement history and export.
use crate::theme::Palette;
use crate::ui::*;
use crate::pages::sales::urlencode;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Load, Adjust, History, Movements, Download }

pub struct StockPage {
    rows: Vec<Value>,
    summary: Value,
    movements: Vec<Value>,
    q: String,
    status: String,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    adjust_row: Option<Value>,
    f_sys: String,
    f_phys: String,
    f_type: String,
    f_note: String,
    f_opname: String,
    history_med: Option<Value>,
    history_rows: Vec<Value>,
}

impl StockPage {
    pub fn new() -> Self {
        StockPage {
            rows: vec![], summary: json!({}), movements: vec![], q: String::new(), status: String::new(), rx: None, pending: Pending::None,
            started: false, adjust_row: None, f_sys: String::new(), f_phys: String::new(), f_type: "opname".into(), f_note: String::new(), f_opname: String::new(),
            history_med: None, history_rows: vec![],
        }
    }

    fn filter(&self) -> String {
        let mut p: Vec<String> = Vec::new();
        if !self.q.trim().is_empty() { p.push(format!("q={}", urlencode(self.q.trim()))); }
        if !self.status.is_empty() { p.push(format!("status={}", self.status)); }
        if p.is_empty() { String::new() } else { format!("?{}", p.join("&")) }
    }

    fn load(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        let inv = format!("/inventory{}", self.filter());
        let sum = format!("/inventory/summary{}", self.filter());
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || {
            let rows = api.get(&inv)?;
            let summary = api.get(&sum)?;
            let movements = api.get("/inventory/movements?page=1&page_size=25")?;
            Ok(json!({"rows": rows, "summary": summary, "movements": movements}))
        }));
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Load, Ok(v)) => {
                self.rows = v["rows"].as_array().cloned().unwrap_or_default();
                self.summary = v["summary"].clone();
                self.movements = arr(&v["movements"], "items").to_vec();
            }
            (Pending::Adjust, Ok(_)) => {
                cx.toast("Stok berhasil disesuaikan.", false);
                self.adjust_row = None;
                self.load(cx);
            }
            (Pending::History, Ok(v)) => {
                self.history_rows = v.as_array().cloned().unwrap_or_default();
            }
            (Pending::Download, Ok(v)) => { cx.toast(format!("Berkas disimpan: {}", s(&v, "saved")), false); }
            (_, Ok(_)) => {}
            (_, Err(e)) => { cx.report(Err(e)); }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started { self.started = true; self.load(cx); }
        self.handle(cx);
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, key, tone) in [("Aman", "aman", "success"), ("Perlu perhatian", "perlu_perhatian", "warning"), ("Kritis", "kritis", "danger")] {
                    egui::Frame::new().fill(pal.surface_alt).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            badge(ui, pal, label, tone);
                            ui.label(RichText::new(format!("{} obat", fmt_int(i(&self.summary, key)))).strong().color(pal.text));
                        });
                    });
                }
                egui::Frame::new().fill(pal.surface_alt).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Total stok fisik").color(pal.muted).size(12.0));
                        ui.label(RichText::new(format!("{} unit", fmt_int(i(&self.summary, "total_units")))).strong().color(pal.primary));
                        ui.label(RichText::new(format!("· selisih {}", fmt_int(i(&self.summary, "difference")))).color(pal.muted).size(12.0));
                    });
                });
                if !s(&self.summary, "last_opname_date").is_empty() {
                    muted(ui, pal, &format!("Opname terakhir {}", fmt_date(s(&self.summary, "last_opname_date"))));
                }
            });
        });
        ui.add_space(8.0);

        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Cari").color(pal.muted));
                ui.add(te(&mut self.q).hint_text("nama / kode obat").desired_width(170.0));
                ui.label(RichText::new("Status").color(pal.muted));
                let opts = vec![("".to_string(), "Semua".to_string()), ("aman".into(), "Aman".into()), ("perlu_perhatian".into(), "Perlu perhatian".into()), ("kritis".into(), "Kritis".into())];
                combo(ui, "stock_status", &mut self.status, &opts, 140.0);
                if ui.add(primary_btn(pal, "Terapkan")).clicked() { self.load(cx); }
                if ui.add(btn("Reset")).clicked() { self.q.clear(); self.status.clear(); self.load(cx); }
                for (fmt, label) in [("csv", "Ekspor CSV"), ("xlsx", "Ekspor Excel"), ("pdf", "Ekspor PDF")] {
                    if ui.add(btn(label)).clicked() {
                        let path = format!("/inventory/export?fmt={fmt}{}", if self.filter().is_empty() { String::new() } else { format!("&{}", self.filter().trim_start_matches('?')) });
                        if let Some(rx) = spawn_download(cx, &path, &format!("Stok.{fmt}")) { self.rx = Some(rx); self.pending = Pending::Download; }
                    }
                }
                if busy { ui.spinner(); }
            });
        });
        ui.add_space(8.0);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            card(ui, pal, |ui| {
                if self.rows.is_empty() {
                    empty_state(ui, pal, "Tidak ada obat sesuai filter.");
                } else {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("stock_grid").num_columns(11).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                            for h in ["Kode", "Nama Obat", "Kategori", "Stok Sistem", "Stok Fisik", "Selisih", "Minimum", "Rata-rata/pekan", "Status", "Opname", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for row in &self.rows {
                                ui.label(s(row, "code"));
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(s(row, "name")).strong().color(pal.text));
                                    if b(row, "is_priority") { badge(ui, pal, "Prioritas", "primary"); }
                                });
                                ui.label(s(row, "category"));
                                ui.label(format!("{}", fmt_int(i(row, "system_stock"))));
                                ui.label(RichText::new(format!("{}", fmt_int(i(row, "physical_stock")))).strong());
                                let diff = i(row, "difference");
                                ui.label(RichText::new(format!("{}{}", if diff > 0 { "+" } else { "" }, diff)).color(if diff == 0 { pal.muted } else if diff < 0 { pal.danger_text } else { pal.success }));
                                ui.label(format!("{}", fmt_int(i(row, "min_stock"))));
                                ui.label(fmt_num(f(row, "avg_weekly_demand"), 1));
                                let st = s(row, "status");
                                let label = match st { "aman" => "Aman", "perlu_perhatian" => "Perlu perhatian", "kritis" => "Kritis", other => other };
                                badge(ui, pal, label, status_tone(st));
                                ui.label(if s(row, "last_opname_date").is_empty() { "-".into() } else { fmt_date(s(row, "last_opname_date")) });
                                ui.horizontal(|ui| {
                                    if ui.add(small_btn("Sesuaikan")).clicked() {
                                        self.adjust_row = Some(row.clone());
                                        self.f_sys = format!("{}", i(row, "system_stock"));
                                        self.f_phys = format!("{}", i(row, "physical_stock"));
                                        self.f_type = "opname".into();
                                        self.f_note.clear();
                                        self.f_opname = today_iso();
                                    }
                                    if ui.add(small_btn("Riwayat")).clicked() {
                                        let mid = i(row, "medicine_id");
                                        self.history_med = Some(row.clone());
                                        self.history_rows.clear();
                                        let api = cx.api.clone();
                                        self.pending = Pending::History;
                                        self.rx = Some(spawn(cx.egui_ctx, move || api.get(&format!("/inventory/{mid}/history"))));
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    });
                }
            });
            ui.add_space(8.0);
            card(ui, pal, |ui| {
                section_title(ui, pal, "Pergerakan stok terbaru");
                if self.movements.is_empty() { empty_state(ui, pal, "Belum ada pergerakan stok."); }
                else {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("stock_mov_grid").num_columns(7).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                            for h in ["Tanggal", "Obat", "Jenis", "Sebelum", "Sesudah", "Perubahan", "Catatan"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for m in &self.movements {
                                let date = if s(m, "date").is_empty() { s(m, "movement_date") } else { s(m, "date") };
                                let name = if s(m, "medicine_name").is_empty() { s(m, "name") } else { s(m, "medicine_name") };
                                ui.label(fmt_datetime(date));
                                ui.label(name);
                                badge(ui, pal, s(m, "change_type"), "neutral");
                                ui.label(format!("{}", i(m, "stock_before")));
                                ui.label(format!("{}", i(m, "stock_after")));
                                let ch = i(m, "quantity_change");
                                ui.label(format!("{}{}", if ch > 0 { "+" } else { "" }, ch));
                                ui.label(s(m, "note"));
                                ui.end_row();
                            }
                        });
                    });
                }
            });
        });

        // Adjust dialog
        if let Some(row) = self.adjust_row.clone() {
            let mut close = false;
            let mut submit = false;
            egui::Window::new("Sesuaikan stok").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(format!("{} ({})", s(&row, "name"), s(&row, "code"))).strong());
                egui::Grid::new("adj_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Stok sistem"); ui.add(te(&mut self.f_sys).desired_width(120.0)); ui.end_row();
                    ui.label("Stok fisik"); ui.add(te(&mut self.f_phys).desired_width(120.0)); ui.end_row();
                    ui.label("Jenis perubahan");
                    let opts = vec![("opname".to_string(), "Opname".to_string()), ("penambahan".into(), "Penambahan".into()), ("pengurangan".into(), "Pengurangan".into()), ("koreksi".into(), "Koreksi".into())];
                    combo(ui, "adj_type", &mut self.f_type, &opts, 150.0);
                    ui.end_row();
                    ui.label("Tanggal opname"); ui.add(te(&mut self.f_opname).hint_text("YYYY-MM-DD").desired_width(120.0)); ui.end_row();
                    ui.label("Catatan"); ui.add(te(&mut self.f_note).hint_text("minimal 3 karakter").desired_width(240.0)); ui.end_row();
                });
                ui.label(RichText::new("Stok fisik akan menjadi nilai baru. Perubahan dicatat pada riwayat pergerakan.").size(11.5).color(pal.muted));
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Simpan penyesuaian")).clicked() { submit = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.adjust_row = None; }
            if submit {
                let sys: Result<i64, _> = self.f_sys.trim().parse();
                let phys: Result<i64, _> = self.f_phys.trim().parse();
                let note = self.f_note.trim().to_string();
                if note.chars().count() < 3 { cx.toast("Catatan minimal 3 karakter.", true); }
                else if let (Ok(sys), Ok(phys)) = (sys, phys) {
                    if sys < 0 || phys < 0 { cx.toast("Stok tidak boleh negatif.", true); }
                    else {
                        let mut body = json!({"system_stock": sys, "physical_stock": phys, "change_type": self.f_type, "note": note});
                        if let Some(d) = parse_date_input(&self.f_opname) { body["last_opname_date"] = json!(d); }
                        let mid = i(&row, "medicine_id");
                        let api = cx.api.clone();
                        self.pending = Pending::Adjust;
                        self.rx = Some(spawn(cx.egui_ctx, move || api.post(&format!("/inventory/{mid}/adjust"), &body)));
                    }
                } else { cx.toast("Stok sistem dan fisik harus berupa bilangan bulat.", true); }
            }
        }

        // History dialog
        if let Some(row) = self.history_med.clone() {
            let mut close = false;
            egui::Window::new("Riwayat stok obat").collapsible(false).resizable(true).default_width(560.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.label(RichText::new(format!("{} ({})", s(&row, "name"), s(&row, "code"))).strong());
                if self.history_rows.is_empty() {
                    muted(ui, pal, "Belum ada riwayat pergerakan untuk obat ini.");
                } else {
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        egui::Grid::new("hist_grid").num_columns(6).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                            for h in ["Tanggal", "Jenis", "Sebelum", "Sesudah", "Perubahan", "Catatan"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for m in &self.history_rows {
                                ui.label(fmt_datetime(s(m, "date")));
                                ui.label(s(m, "change_type"));
                                ui.label(format!("{}", i(m, "stock_before")));
                                ui.label(format!("{}", i(m, "stock_after")));
                                let ch = i(m, "quantity_change");
                                ui.label(format!("{}{}", if ch > 0 { "+" } else { "" }, ch));
                                ui.label(s(m, "note"));
                                ui.end_row();
                            }
                        });
                    });
                }
                if ui.add(btn("Tutup")).clicked() { close = true; }
            });
            if close { self.history_med = None; }
        }
    }
}
