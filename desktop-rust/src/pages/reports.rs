//! Reports page: build and preview operational reports and export PDF/XLSX/CSV.
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, RichText};
use egui_plot::{Bar, BarChart, Plot};
use serde_json::Value;

#[derive(PartialEq)]
enum Pending { None, Init, Load, Download }

pub struct ReportsPage {
    types: Vec<(String, String)>,
    rtype: String,
    start: String,
    end: String,
    report: Option<Value>,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
}

impl ReportsPage {
    pub fn new() -> Self {
        ReportsPage { types: vec![], rtype: "sales".into(), start: String::new(), end: String::new(), report: None, rx: None, pending: Pending::None, started: false }
    }

    fn load_report(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        let mut path = format!("/reports/summary?type={}", self.rtype);
        if let Some(d) = parse_date_input(&self.start) { path.push_str(&format!("&start={d}")); }
        if let Some(d) = parse_date_input(&self.end) { path.push_str(&format!("&end={d}")); }
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || api.get(&path)));
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Init, Ok(v)) => {
                self.types = arr(&v, "types").iter().map(|t| (s(t, "value").to_string(), s(t, "label").to_string())).collect();
                if self.start.is_empty() { self.start = s(&v["range"], "start").to_string(); }
                if self.end.is_empty() { self.end = s(&v["range"], "end").to_string(); }
                if self.rtype.is_empty() { self.rtype = "sales".into(); }
                self.load_report(cx);
            }
            (Pending::Load, Ok(v)) => { self.report = Some(v); }
            (Pending::Download, Ok(v)) => { cx.toast(format!("Berkas disimpan: {}", s(&v, "saved")), false); }
            (_, Ok(_)) => {}
            (_, Err(e)) => { cx.report(Err(e)); }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started {
            self.started = true;
            let api = cx.api.clone();
            self.pending = Pending::Init;
            self.rx = Some(spawn(cx.egui_ctx, move || {
                let types = api.get("/reports/types")?;
                let range = api.get("/reports/range")?;
                Ok(serde_json::json!({"types": types, "range": range}))
            }));
        }
        self.handle(cx);
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Jenis laporan").color(pal.muted));
                if self.types.is_empty() {
                    self.types = vec![("sales".into(), "Laporan Penjualan".into())];
                }
                combo(ui, "rep_type", &mut self.rtype, &self.types, 250.0);
                ui.label(RichText::new("Dari").color(pal.muted));
                ui.add(te(&mut self.start).hint_text("YYYY-MM-DD").desired_width(100.0));
                ui.label(RichText::new("Sampai").color(pal.muted));
                ui.add(te(&mut self.end).hint_text("YYYY-MM-DD").desired_width(100.0));
                if ui.add(primary_btn(pal, "Tampilkan")).clicked() { self.load_report(cx); }
                if busy { ui.spinner(); }
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                for (fmt, label) in [("pdf", "Ekspor PDF"), ("xlsx", "Ekspor Excel"), ("csv", "Ekspor CSV")] {
                    if ui.add(btn(label)).clicked() {
                        let mut path = format!("/reports/export?type={}&fmt={fmt}", self.rtype);
                        if let Some(d) = parse_date_input(&self.start) { path.push_str(&format!("&start={d}")); }
                        if let Some(d) = parse_date_input(&self.end) { path.push_str(&format!("&end={d}")); }
                        if let Some(rx) = spawn_download(cx, &path, &format!("Laporan.{fmt}")) { self.rx = Some(rx); self.pending = Pending::Download; }
                    }
                }
                muted(ui, pal, "Ekspor PDF menampilkan maksimal 80 baris; Excel memuat seluruh data.");
            });
        });
        ui.add_space(8.0);

        let Some(rep) = self.report.clone() else {
            empty_state(ui, pal, "Pilih jenis laporan lalu tekan \"Tampilkan\".");
            return;
        };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(s(&rep, "title")).size(17.0).strong().color(pal.text));
                    if let Some(meta) = rep.get("meta").and_then(|m| m.as_object()) {
                        for (k, v) in meta {
                            badge(ui, pal, &format!("{k}: {}", v.as_str().unwrap_or("")), "neutral");
                        }
                    }
                });
                ui.add_space(4.0);
                let pairs = summary_pairs(&rep);
                if !pairs.is_empty() {
                    egui::Grid::new("report_summary_grid").num_columns(2).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
                        for (k, v) in &pairs { kv_row(ui, pal, k, v); }
                    });
                }
            });
            ui.add_space(8.0);

            let chart = arr(&rep, "chart");
            let columns = arr(&rep, "columns");
            let rows = arr(&rep, "rows");
            if !chart.is_empty() {
                card(ui, pal, |ui| {
                    section_title(ui, pal, "Grafik ringkas");
                    let bars: Vec<Bar> = chart.iter().enumerate().map(|(idx, item)| {
                        let a = item.as_array().cloned().unwrap_or_default();
                        let val = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
                        Bar::new(idx as f64, val).width(0.55).name(a.first().and_then(|v| v.as_str()).unwrap_or("").to_string())
                    }).collect();
                    let names: Vec<String> = chart.iter().map(|item| item.as_array().and_then(|a| a.first()).and_then(|v| v.as_str()).unwrap_or("").to_string()).collect();
                    Plot::new("report_chart").height(200.0).show(ui, |plot_ui| {
                        plot_ui.bar_chart(BarChart::new("Ringkasan", bars).color(pal.primary));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (idx, n) in names.iter().enumerate() {
                            muted(ui, pal, &format!("{}. {}", idx + 1, n));
                        }
                    });
                });
                ui.add_space(8.0);
            }

            card(ui, pal, |ui| {
                section_title(ui, pal, &format!("Tabel laporan ({} baris)", rows.len()));
                if rows.is_empty() || columns.is_empty() {
                    empty_state(ui, pal, "Tidak ada baris untuk ditampilkan.");
                } else {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("report_rows_grid").num_columns(columns.len()).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                            for c in columns { ui.label(RichText::new(c.as_str().unwrap_or("")).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for row in rows {
                                if let Some(cells) = row.as_array() {
                                    for cell in cells {
                                        let text = match cell {
                                            Value::Null => "-".to_string(),
                                            Value::String(x) => x.clone(),
                                            other => other.to_string(),
                                        };
                                        ui.label(text);
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    });
                }
                if !s(&rep, "notes").is_empty() {
                    ui.add_space(8.0);
                    muted(ui, pal, s(&rep, "notes"));
                }
            });
        });
    }
}
