//! Prediction page: run demand forecast models and inspect evaluation results.
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Init, Options, Latest, Run, History, Comparison, Status, TrainAll, Download }

pub struct PredictionPage {
    options: Vec<Value>,
    med_id: Option<i64>,
    model: String,
    horizon: i64,
    start_date: String,
    save: bool,
    result: Option<Value>,
    history: Vec<Value>,
    comparison: Vec<Value>,
    status: Option<Value>,
    tab: usize,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    train_msg: Option<String>,
}

impl PredictionPage {
    pub fn new() -> Self {
        PredictionPage {
            options: vec![], med_id: None, model: "auto".into(), horizon: 4, start_date: String::new(), save: true,
            result: None, history: vec![], comparison: vec![], status: None, tab: 0, rx: None, pending: Pending::None,
            started: false, train_msg: None,
        }
    }

    fn fire<F>(&mut self, cx: &PageCtx, kind: Pending, f: F)
    where F: FnOnce() -> Result<Value, crate::api::ApiError> + Send + 'static {
        self.pending = kind;
        self.rx = Some(spawn(cx.egui_ctx, f));
    }

    fn load_options(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        // One worker loads options and the side tables together so pending results are never overwritten.
        self.fire(cx, Pending::Init, move || {
            let options = api.get("/predictions/options")?;
            let history = api.get("/predictions/history?limit=30")?;
            let comparison = api.get("/predictions/comparison")?;
            let status = api.get("/predictions/model/status")?;
            Ok(json!({"options": options, "history": history, "comparison": comparison, "status": status}))
        });
    }

    fn load_medicine_data(&mut self, cx: &PageCtx) {
        let Some(mid) = self.med_id else { return };
        let api = cx.api.clone();
        self.fire(cx, Pending::Latest, move || api.get(&format!("/predictions/latest?medicine_id={mid}")));
    }

    fn load_side_tables(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        self.fire(cx, Pending::History, move || {
            let history = api.get("/predictions/history?limit=30")?;
            let comparison = api.get("/predictions/comparison")?;
            let status = api.get("/predictions/model/status")?;
            Ok(json!({"history": history, "comparison": comparison, "status": status}))
        });
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Init, Ok(v)) => {
                self.options = v["options"].as_array().cloned().unwrap_or_default();
                self.history = arr(&v, "history").to_vec();
                self.comparison = arr(&v, "comparison").to_vec();
                self.status = Some(v["status"].clone());
                if self.med_id.is_none() {
                    self.med_id = self.options.first().and_then(|m| m.get("id").and_then(|x| x.as_i64()));
                }
                self.load_medicine_data(cx);
            }
            (Pending::Options, Ok(v)) => {
                self.options = v.as_array().cloned().unwrap_or_default();
                if self.med_id.is_none() {
                    self.med_id = self.options.first().and_then(|m| m.get("id").and_then(|x| x.as_i64()));
                }
                self.load_medicine_data(cx);
            }
            (Pending::Latest, Ok(v)) => {
                self.result = if b(&v, "available") { Some(v) } else { None };
            }
            (Pending::Run, Ok(v)) => {
                self.result = Some(v);
                cx.toast("Prediksi berhasil dijalankan.", false);
                self.load_side_tables(cx);
            }
            (Pending::History, Ok(v)) => {
                self.history = arr(&v, "history").to_vec();
                self.comparison = arr(&v, "comparison").to_vec();
                self.status = Some(v["status"].clone());
            }
            (Pending::TrainAll, Ok(v)) => {
                let msg = s(&v, "message").to_string();
                let failed = arr(&v, "failed").len();
                self.train_msg = Some(if failed > 0 { format!("{msg} {failed} obat gagal dilatih.") } else { msg.clone() });
                cx.toast(msg, failed > 0);
                self.load_side_tables(cx);
            }
            (Pending::Download, Ok(v)) => {
                cx.toast(format!("Berkas disimpan: {}", s(&v, "saved")), false);
            }
            (_, Ok(_)) => {}
            (_, Err(e)) => {
                cx.report(Err(e));
                if self.options.is_empty() { self.load_options(cx); }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started {
            self.started = true;
            self.load_options(cx);
        }
        self.handle(cx);
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Obat").color(pal.muted));
                let opts: Vec<(String, String)> = self.options.iter().map(|m| {
                    (i(m, "id").to_string(), format!("{}{} ({})", if b(m, "is_priority") { "* " } else { "" }, s(m, "name"), s(m, "code")))
                }).collect();
                let mut current = self.med_id.map(|v| v.to_string()).unwrap_or_default();
                let before = current.clone();
                combo(ui, "pred_med", &mut current, &opts, 230.0);
                if current != before {
                    self.med_id = current.parse::<i64>().ok();
                    self.result = None;
                    self.load_medicine_data(cx);
                }
                ui.label(RichText::new("Model").color(pal.muted));
                let models = [("auto", "Otomatis (WAPE terkecil)"), ("random_forest", "Random Forest"), ("decision_tree", "Decision Tree"), ("linear_regression", "Linear Regression")];
                let model_opts: Vec<(String, String)> = models.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
                combo(ui, "pred_model", &mut self.model, &model_opts, 200.0);
                ui.label(RichText::new("Horizon").color(pal.muted));
                let h_opts: Vec<(String, String)> = [1, 2, 4, 8, 12].iter().map(|h| (h.to_string(), format!("{h} pekan"))).collect();
                let mut h_cur = self.horizon.to_string();
                combo(ui, "pred_horizon", &mut h_cur, &h_opts, 90.0);
                if let Ok(h) = h_cur.parse::<i64>() { self.horizon = h; }
                ui.label(RichText::new("Mulai").color(pal.muted)).on_hover_text("Tanggal mulai prakiraan (YYYY-MM-DD). Kosongkan untuk otomatis.");
                ui.add(te(&mut self.start_date).hint_text("otomatis").desired_width(96.0));
                ui.checkbox(&mut self.save, "Simpan riwayat");
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let run_clicked = ui.add_enabled(!busy && self.med_id.is_some(), primary_btn(pal, "Jalankan Prediksi")).clicked();
                if run_clicked {
                    if let Some(mid) = self.med_id {
                        let start = self.start_date.trim().to_string();
                        if !start.is_empty() && parse_date_input(&start).is_none() {
                            cx.toast("Format tanggal mulai harus YYYY-MM-DD.", true);
                        } else {
                            let mut body = json!({"medicine_id": mid, "horizon_weeks": self.horizon, "model_name": self.model, "save": self.save});
                            if !start.is_empty() { body["start_date"] = json!(start); }
                            let api = cx.api.clone();
                            self.fire(cx, Pending::Run, move || api.post_json_long("/predictions/run", &body));
                        }
                    }
                }
                if busy { ui.spinner(); }
                if cx.is_admin {
                    if ui.add_enabled(!busy, btn("Latih Semua Model")).clicked() {
                        let api = cx.api.clone();
                        self.fire(cx, Pending::TrainAll, move || api.post_empty("/predictions/train-all"));
                    }
                }
                if ui.add_enabled(!busy, btn("Muat ulang")).clicked() {
                    self.load_options(cx);
                    self.load_side_tables(cx);
                }
                if let Some(msg) = &self.train_msg { ui.label(RichText::new(msg).color(pal.text_soft).size(12.0)); }
            });
        });
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let mut cur = self.tab as i64;
            if segmented(ui, pal, &mut cur, &[(0, "Hasil Prediksi"), (1, "Perbandingan Model"), (2, "Riwayat")]) {
                self.tab = cur as usize;
            }
            ui.add_space(6.0);
            if let Some(st) = &self.status {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = b(st, "ready");
                    badge(ui, pal, if ready { "Model siap" } else { "Model belum dilatih" }, if ready { "success" } else { "warning" });
                });
            }
        });
        ui.add_space(4.0);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            match self.tab {
                0 => self.result_ui(ui, cx),
                1 => self.comparison_ui(ui, cx),
                _ => self.history_ui(ui, cx),
            }
        });
    }

    fn result_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        let Some(r) = self.result.clone() else {
            empty_state(ui, pal, "Belum ada prediksi untuk obat ini. Pilih obat lalu tekan \"Jalankan Prediksi\".");
            return;
        };
        let model_name = s(&r, "model_name").to_string();
        let med = &r["medicine"];
        let run_id = i(&r, "run_id");
        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(s(med, "name")).size(16.0).strong().color(pal.text));
                badge(ui, pal, s(&r, "model_label"), "primary");
                badge(ui, pal, &format!("{} pekan", i(&r, "horizon_weeks")), "info");
                if b(&r, "is_demo") { badge(ui, pal, "DEMO", "warning"); }
                ui.label(RichText::new(format!("{} s.d. {}", fmt_date(s(&r, "start_date")), fmt_date(s(&r, "train_end")))).color(pal.muted).size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (fmt, label) in [("pdf", "PDF"), ("xlsx", "Excel"), ("csv", "CSV")] {
                        if run_id > 0 && ui.add(small_btn(label)).clicked() {
                            let fallback = format!("Prediksi_{}.{fmt}", s(med, "code"));
                            if let Some(rx) = spawn_download(cx, &format!("/predictions/{run_id}/export?fmt={fmt}"), &fallback) {
                                self.rx = Some(rx);
                                self.pending = Pending::Download;
                            }
                        }
                    }
                });
            });
            muted(ui, pal, &format!("Dibuat {} · basis pemilihan: {} · interval: {}", fmt_datetime(s(&r, "created_at")), s(&r, "selection_basis"), s(&r, "interval_method")));
        });
        ui.add_space(8.0);

        let metrics = r["metrics"].get(&model_name).cloned().unwrap_or(json!({}));
        ui.columns(4, |cols| {
            for (idx, (label, key, is_pct, tone, icon)) in [
                ("WAPE", "wape", true, "warning", "target"),
                ("MAPE", "mape", true, "info", "target"),
                ("MAE", "mae", false, "primary", "chart-column"),
                ("RMSE", "rmse", false, "purple", "chart-column"),
            ].iter().enumerate() {
                let val = metrics.get(*key).and_then(|v| v.as_f64()).map(|v| if *is_pct { format!("{}%", fmt_num(v, 2)) } else { fmt_num(v, 2) }).unwrap_or_else(|| "-".into());
                let hint = if *is_pct { "pada data uji kronologis" } else { "satuan unit" };
                stat_card(&mut cols[idx], pal, label, &val, hint, tone, icon);
            }
        });
        ui.add_space(10.0);

        ui.columns(2, |cols| {
            card(&mut cols[0], pal, |ui| {
                section_title(ui, pal, "Tabel prakiraan");
                let forecasts = arr(&r, "forecast");
                egui::Grid::new("pred_forecast_grid").num_columns(5).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                    for h in ["Pekan", "Tanggal", "Prediksi", "Batas Bawah", "Batas Atas"] {
                        ui.label(RichText::new(h).strong().color(pal.muted).size(12.0));
                    }
                    ui.end_row();
                    for item in forecasts {
                        ui.label(format!("{}", i(item, "week_number")));
                        ui.label(fmt_date(s(item, "date")));
                        ui.label(RichText::new(fmt_num0(f(item, "predicted"))).strong().color(pal.primary));
                        ui.label(fmt_num0(f(item, "lower_bound")));
                        ui.label(fmt_num0(f(item, "upper_bound")));
                        ui.end_row();
                    }
                });
                let total: f64 = forecasts.iter().map(|f| f.get("predicted").and_then(|v| v.as_f64()).unwrap_or(0.0)).sum();
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Total prakiraan: {} {}", fmt_num0(total), s(med, "unit"))).strong().color(pal.text));
            });
            card(&mut cols[1], pal, |ui| {
                section_title(ui, pal, "Grafik prakiraan");
                let forecasts = arr(&r, "forecast");
                let pred: Vec<[f64; 2]> = forecasts.iter().enumerate().map(|(idx, f)| [idx as f64 + 1.0, f.get("predicted").and_then(|v| v.as_f64()).unwrap_or(0.0)]).collect();
                let low: Vec<[f64; 2]> = forecasts.iter().enumerate().map(|(idx, f)| [idx as f64 + 1.0, f.get("lower_bound").and_then(|v| v.as_f64()).unwrap_or(0.0)]).collect();
                let high: Vec<[f64; 2]> = forecasts.iter().enumerate().map(|(idx, f)| [idx as f64 + 1.0, f.get("upper_bound").and_then(|v| v.as_f64()).unwrap_or(0.0)]).collect();
                Plot::new("pred_forecast_plot").height(210.0).legend(Legend::default()).show(ui, |plot_ui| {
                    if !high.is_empty() { plot_ui.line(Line::new("Batas atas", high).width(1.5).color(pal.warning_text)); }
                    if !pred.is_empty() { plot_ui.line(Line::new("Prakiraan", pred).width(2.5).color(pal.primary)); }
                    if !low.is_empty() { plot_ui.line(Line::new("Batas bawah", low).width(1.5).color(pal.info_text)); }
                });
            });
        });
        ui.add_space(8.0);

        ui.columns(2, |cols| {
            card(&mut cols[0], pal, |ui| {
                section_title(ui, pal, "Perbandingan metrik (data uji)");
                let metrics_all = r["metrics"].clone();
                egui::Grid::new("pred_metrics_tbl").num_columns(6).striped(true).spacing([8.0, 5.0]).show(ui, |ui| {
                    for h in ["Model", "MAE", "RMSE", "WAPE", "MAPE", "Akurasi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                    ui.end_row();
                    if let Some(obj) = metrics_all.as_object() {
                        for (name, m) in obj {
                            let label = if name == &model_name { RichText::new(format!("{} ★", name)).strong().color(pal.primary) } else { RichText::new(name.as_str()).color(pal.text) };
                            ui.label(label);
                            let fmt_opt = |k: &str| m.get(k).and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into());
                            ui.label(fmt_opt("mae")); ui.label(fmt_opt("rmse")); ui.label(fmt_opt("wape")); ui.label(fmt_opt("mape"));
                            ui.label(m.get("accuracy_indikatif").and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v, 2))).unwrap_or_else(|| "-".into()));
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(6.0);
                if let Some(base) = r.get("baseline").filter(|v| !v.is_null()) {
                    let beats = b(base, "primary_beats_baseline_test");
                    muted(ui, pal, &format!("Baseline {}: WAPE uji {}% · {} baseline", s(base, "label"), base["test_metrics"].get("wape").and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into()), if beats { "mengalahkan" } else { "belum mengalahkan" }));
                }
                muted(ui, pal, &format!("Data latih {} · validasi {} · uji {}", i(&r, "train_size"), i(&r, "validation_size"), i(&r, "test_size")));
            });
            card(&mut cols[1], pal, |ui| {
                section_title(ui, pal, "Kepentingan fitur");
                let feats = arr(&r, "feature_importance");
                if feats.is_empty() { empty_state(ui, pal, "Fitur belum tersedia."); }
                for feat in feats.iter().take(10) {
                    let imp = f(feat, "importance");
                    ui.horizontal(|ui| {
                        ui.add_sized([190.0, 16.0], egui::Label::new(RichText::new(s(feat, "label")).size(12.0).color(pal.text)));
                        let ratio = (imp / 1.0_f64.max(0.0001)).min(1.0) as f32;
                        ui.add(egui::ProgressBar::new((imp as f32).clamp(0.0, 1.0)).desired_width(140.0).desired_height(8.0).fill(pal.primary));
                        ui.label(RichText::new(format!("{:.1}%", imp * 100.0)).size(11.5).color(pal.muted));
                        let _ = ratio;
                    });
                }
            });
        });
        ui.add_space(8.0);

        if let Some(rb) = r.get("recursive_backtest").filter(|v| !v.is_null() && v.get("available").and_then(|x| x.as_bool()) == Some(true)) {
            card(ui, pal, |ui| {
                section_title(ui, pal, "Backtest rekursif rolling-origin");
                let agg = &rb["aggregate"];
                ui.horizontal_wrapped(|ui| {
                    badge(ui, pal, &format!("{} origin", i(rb, "origins")), "info");
                    badge(ui, pal, &format!("Horizon {} pekan", i(rb, "horizon_evaluated")), "primary");
                    ui.label(RichText::new(format!("WAPE rekursif {}% · baseline {}% · MAE {} · cakupan interval {}", fmt_opt_pct(agg.get("wape")), fmt_opt_pct(agg.get("baseline_wape")), agg.get("mae").and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into()), agg.get("coverage_holdout").and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v * 100.0, 1))).unwrap_or_else(|| "-".into()))).color(pal.text_soft));
                });
                muted(ui, pal, &format!("Origin {} s.d. {} · model {} · cakupan nominal 95%", fmt_date(s(rb, "first_origin")), fmt_date(s(rb, "last_origin")), s(rb, "model_name")));
                egui::Grid::new("pred_rb_grid").num_columns(6).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                    for h in ["Langkah", "WAPE", "Baseline WAPE", "MAE", "Cakupan", "Lebar interval"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                    ui.end_row();
                    for ph in arr(rb, "per_horizon") {
                        ui.label(format!("{}", i(ph, "step")));
                        ui.label(fmt_opt_pct(ph.get("wape")));
                        ui.label(fmt_opt_pct(ph.get("baseline_wape")));
                        ui.label(ph.get("mae").and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into()));
                        ui.label(ph.get("coverage_holdout").and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v * 100.0, 1))).unwrap_or_else(|| "-".into()));
                        ui.label(ph.get("interval_width").and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into()));
                        ui.end_row();
                    }
                });
            });
            ui.add_space(8.0);
        }

        let backtest = arr(&r, "backtest");
        if !backtest.is_empty() {
            card(ui, pal, |ui| {
                egui::CollapsingHeader::new(RichText::new(format!("Data uji kronologis ({} pekan)", backtest.len())).strong().color(pal.text)).show(ui, |ui| {
                    ui.columns(2, |cols| {
                        egui::ScrollArea::vertical().max_height(200.0).id_salt("bt_tbl").show(&mut cols[0], |ui| {
                            egui::Grid::new("pred_bt_grid").num_columns(3).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                                for h in ["Pekan", "Aktual", "Prediksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                                ui.end_row();
                                for row in backtest {
                                    ui.label(fmt_date(s(row, "week")));
                                    ui.label(fmt_num0(f(row, "actual")));
                                    ui.label(fmt_num0(f(row, "predicted")));
                                    ui.end_row();
                                }
                            });
                        });
                        let act: Vec<[f64; 2]> = backtest.iter().enumerate().map(|(idx, row)| [idx as f64, f(row, "actual")]).collect();
                        let pred: Vec<[f64; 2]> = backtest.iter().enumerate().map(|(idx, row)| [idx as f64, f(row, "predicted")]).collect();
                        Plot::new("pred_bt_plot").height(200.0).legend(Legend::default()).show(&mut cols[1], |plot_ui| {
                            plot_ui.line(Line::new("Aktual", act).width(2.0).color(pal.primary));
                            plot_ui.line(Line::new("Prediksi", pred).width(2.0).color(pal.accent));
                        });
                    });
                });
            });
        }
    }

    fn comparison_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        card(ui, pal, |ui| {
            section_title(ui, pal, "Perbandingan algoritma per obat");
            muted(ui, pal, "Metrik dihitung pada data uji kronologis terpisah.");
            ui.add_space(4.0);
            if self.comparison.is_empty() { empty_state(ui, pal, "Belum ada evaluasi model. Jalankan prediksi terlebih dahulu."); return; }
            egui::ScrollArea::horizontal().show(ui, |ui| {
                egui::Grid::new("pred_cmp_grid").num_columns(9).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                    for h in ["Obat", "Model", "MAE", "RMSE", "WAPE", "MAPE", "Akurasi", "Latih", "Uji"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                    ui.end_row();
                    for row in &self.comparison {
                        ui.label(s(row, "medicine_name"));
                        ui.label(if b(row, "is_demo") { format!("{} (demo)", s(row, "model_label")) } else { s(row, "model_label").to_string() });
                        let opt = |k: &str| row.get(k).and_then(|v| v.as_f64()).map(|v| fmt_num(v, 2)).unwrap_or_else(|| "-".into());
                        ui.label(opt("mae")); ui.label(opt("rmse")); ui.label(opt("wape")); ui.label(opt("mape"));
                        ui.label(row.get("accuracy_indikatif").and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v, 2))).unwrap_or_else(|| "-".into()));
                        ui.label(format!("{}", i(row, "train_size"))); ui.label(format!("{}", i(row, "test_size")));
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(st) = self.status.clone() {
            ui.add_space(8.0);
            card(ui, pal, |ui| {
                section_title(ui, pal, "Status model dan dataset");
                let ds = &st["dataset"];
                ui.horizontal_wrapped(|ui| {
                    badge(ui, pal, &format!("Model utama: {}", s(&st, "primary_model_label")), "primary");
                    badge(ui, pal, &format!("{} obat terlatih", i(&st, "trained_medicines")), "info");
                    badge(ui, pal, &format!("{} data penjualan", fmt_int(i(ds, "sales_records"))), "neutral");
                    ui.label(RichText::new(format!("{} s.d. {}", fmt_date(s(ds, "date_start")), fmt_date(s(ds, "date_end")))).color(pal.muted).size(12.0));
                });
                muted(ui, pal, &format!("Terakhir dilatih: {}", if s(&st, "last_trained_at").is_empty() { "-".to_string() } else { fmt_datetime(s(&st, "last_trained_at")) }));
                ui.add_space(4.0);
                muted(ui, pal, s(&st, "metrics_note"));
            });
        }
    }

    fn history_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        let pal = cx.pal;
        card(ui, pal, |ui| {
            section_title(ui, pal, "Riwayat prediksi");
            if self.history.is_empty() { empty_state(ui, pal, "Belum ada riwayat prediksi."); return; }
            let history = self.history.clone();
            let mut open_mid: Option<i64> = None;
            let mut export_id: Option<i64> = None;
            egui::ScrollArea::horizontal().show(ui, |ui| {
                egui::Grid::new("pred_hist_grid").num_columns(8).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                    for h in ["Dibuat", "Obat", "Model", "Horizon", "Mulai", "Status", "WAPE", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                    ui.end_row();
                    for row in &history {
                        ui.label(fmt_datetime(s(row, "created_at")));
                        ui.label(s(row, "medicine_name"));
                        ui.label(s(row, "model_label"));
                        ui.label(format!("{} pekan", i(row, "horizon_weeks")));
                        ui.label(fmt_date(s(row, "start_date")));
                        badge(ui, pal, s(row, "status"), if s(row, "status") == "completed" { "success" } else { "warning" });
                        let model = s(row, "model_name");
                        ui.label(row["metrics"].get(model).and_then(|m| m.get("wape")).and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v, 2))).unwrap_or_else(|| "-".into()));
                        ui.horizontal(|ui| {
                            if ui.add(small_btn("Lihat")).clicked() { open_mid = Some(i(row, "medicine_id")); }
                            if ui.add(small_btn("CSV")).clicked() { export_id = Some(i(row, "id")); }
                        });
                        ui.end_row();
                    }
                });
            });
            if let Some(mid) = open_mid {
                self.med_id = Some(mid);
                self.tab = 0;
            }
            if let Some(rid) = export_id {
                let fallback = format!("Prediksi_{rid}.csv");
                if let Some(rx) = spawn_download(cx, &format!("/predictions/{rid}/export?fmt=csv"), &fallback) {
                    self.rx = Some(rx);
                    self.pending = Pending::Download;
                }
            }
        });
        if let Some(mid) = self.med_id {
            let _ = mid;
            if self.tab == 0 && self.result.is_none() { self.load_medicine_data(cx); }
        }
    }
}

fn fmt_opt_pct(v: Option<&Value>) -> String {
    v.and_then(|x| x.as_f64()).map(|x| format!("{}%", fmt_num(x, 2))).unwrap_or_else(|| "-".into())
}
