//! Dashboard page: Ringkasan Apotek (mirrors the original PySide6 dashboard layout).
use crate::api::ApiError;
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, Pos2, Rect, RichText, Stroke};
use egui_plot::{GridMark, Legend, Line, Plot};
use serde_json::{json, Value};

pub struct DashboardPage {
    pub weeks: i64,
    data: Option<Value>,
    rx: Option<Rx>,
    act_rx: Option<Rx>,
    proc_rx: Option<Rx>,
    ai_rx: Option<Rx>,
    ai_entry: Option<i64>,
    activities: Option<Vec<Value>>,
    show_acts: bool,
    show_period: bool,
    period_choice: i64,
    started: bool,
    processing: bool,
}

impl DashboardPage {
    pub fn new() -> Self {
        DashboardPage {
            weeks: 4,
            data: None,
            rx: None,
            act_rx: None,
            proc_rx: None,
            ai_rx: None,
            ai_entry: None,
            activities: None,
            show_acts: false,
            show_period: false,
            period_choice: 4,
            started: false,
            processing: false,
        }
    }

    pub fn open_period(&mut self) {
        self.period_choice = self.weeks;
        self.show_period = true;
    }

    fn load(&mut self, cx: &mut PageCtx) {
        let api = cx.api.clone();
        let path = format!("/dashboard/overview?weeks={}", self.weeks);
        self.rx = Some(spawn(cx.egui_ctx, move || api.get(&path)));
    }

    fn load_activities(&mut self, cx: &mut PageCtx) {
        let api = cx.api.clone();
        self.act_rx = Some(spawn(cx.egui_ctx, move || api.get("/activities?page_size=60")));
    }

    fn find_ai_script() -> Option<std::path::PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(cwd) = std::env::current_dir() { candidates.push(cwd.join("ai_bridge.py")); }
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors() {
                candidates.push(anc.join("ai_bridge.py"));
                candidates.push(anc.join("app").join("ai_bridge.py"));
            }
        }
        candidates.into_iter().find(|p| p.exists())
    }

    fn run_ai_analysis(&mut self, cx: &mut PageCtx) {
        let Some(script) = Self::find_ai_script() else {
            cx.toast("File ai_bridge.py tidak ditemukan.", true);
            return;
        };
        let folder = rfd::FileDialog::new().pick_folder();
        let Some(folder) = folder else { return; };
        self.processing = true;
        let egui_ctx = cx.egui_ctx.clone();
        let script_clone = script.clone();
        let folder_str = folder.to_string_lossy().to_string();
        self.ai_rx = Some(spawn(cx.egui_ctx, move || {
            let output = std::process::Command::new("python")
                .arg(&script_clone)
                .arg("analyze")
                .arg(&folder_str)
                .output()
                .map_err(|e| ApiError::new(format!("Gagal menjalankan Python: {e}"), None))?;
            if !output.status.success() {
                let msg = String::from_utf8_lossy(&output.stderr).to_string();
                return Err(ApiError::new(if msg.trim().is_empty() { "Analisis AI gagal.".to_string() } else { msg }, None));
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let v: Value = serde_json::from_str(text.trim()).map_err(|e| ApiError::new(format!("Respons AI tidak valid: {e}"), None))?;
            if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                return Err(ApiError::new(err.to_string(), None));
            }
            Ok(v)
        }));
        let _ = egui_ctx;
    }

    fn collect_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let supported = |p: &std::path::Path| {
            matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(), Some("csv") | Some("xlsx") | Some("xls"))
        };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() { walk(&p, out); }
                    else if p.is_file() {
                        let ok = matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(), Some("csv") | Some("xlsx") | Some("xls"));
                        if ok { out.push(p); }
                    }
                }
            }
        }
        if root.is_file() {
            if supported(root) { out.push(root.to_path_buf()); }
        } else if root.is_dir() {
            walk(root, &mut out);
        }
        out
    }

    fn pick_and_process(&mut self, cx: &mut PageCtx, _ai: bool) {
        let files = if _ai {
            rfd::FileDialog::new().pick_folder().map(|p| Self::collect_files(&p)).unwrap_or_default()
        } else {
            rfd::FileDialog::new().add_filter("Data", &["csv", "xlsx", "xls"]).pick_file().map(|p| vec![p]).unwrap_or_default()
        };
        if files.is_empty() { return; }
        self.processing = true;
        let api = cx.api.clone();
        self.proc_rx = Some(spawn(cx.egui_ctx, move || {
            let mut imported = 0i64;
            let mut skipped = 0i64;
            let mut count = 0i64;
            for path in files {
                count += 1;
                let bytes = match std::fs::read(&path) { Ok(b) => b, Err(_) => continue };
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data.csv").to_string();
                let fields = vec![("import_type".to_string(), "auto".to_string())];
                let fr: Vec<(&str, String)> = fields.iter().map(|(a,b)| (a.as_str(), b.clone())).collect();
                let preview = match api.upload("/imports/preview", "file", &name, &bytes, &fr, 120) { Ok(v) => v, Err(_) => continue };
                let token = s(&preview, "file_token").to_string();
                let kind = s(&preview, "import_type").to_string();
                if token.is_empty() || kind.is_empty() { continue; }
                let mapping = preview.get("mapping").map(|v| v.to_string()).unwrap_or_default();
                let cfr: Vec<(&str, String)> = vec![
                    ("file_token", token.clone()),
                    ("import_type", kind.clone()),
                    ("mapping_json", mapping),
                    ("skip_duplicates", "true".to_string()),
                ];
                if let Ok(val) = api.upload("/imports/commit", "file", "", &[], &cfr, 120) {
                    imported += i(&val, "inserted");
                    skipped += i(&val, "skipped");
                }
            }
            Ok(json!({"imported": imported, "skipped": skipped, "files": count}))
        }));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started {
            self.started = true;
            self.load(cx);
        }
        if let Some(res) = poll(&mut self.rx, cx.egui_ctx) {
            match res {
                Ok(v) => self.data = Some(v),
                Err(e) => { cx.report(Err(e)); }
            }
        }
        if let Some(res) = poll(&mut self.act_rx, cx.egui_ctx) {
            if let Ok(v) = res {
                self.activities = Some(arr(&v, "items").to_vec());
            }
        }
        if let Some(res) = poll(&mut self.proc_rx, cx.egui_ctx) {
            self.processing = false;
            match res {
                Ok(v) => {
                    cx.toast(format!("Unggahan selesai: {} baris masuk, {} dilewati ({} berkas).", i(&v, "imported"), i(&v, "skipped"), i(&v, "files")), false);
                    self.load(cx);
                }
                Err(e) => { cx.report(Err(e)); }
            }
        }
        if let Some(res) = poll(&mut self.ai_rx, cx.egui_ctx) {
            match res {
                Ok(v) => {
                    self.ai_entry = v.get("entry").and_then(|x| x.as_i64());
                    if let Some(d) = v.get("data") { self.data = Some(d.clone()); }
                    cx.toast("Analisis AI selesai.", false);
                }
                Err(e) => { cx.report(Err(e)); }
            }
        }
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        let mut go: Option<String> = None;
        let mut reload = false;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Quick action row (original admin buttons for features not available in the Rust backend are omitted)
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                if cx.is_admin {
                    if ui.add_enabled(!self.processing, compact_btn("Analisis AI")).clicked() {
                        self.run_ai_analysis(cx);
                    }
                    if ui.add_enabled(!self.processing, compact_btn("Impor data")).clicked() {
                        self.pick_and_process(cx, false);
                    }
                }
                for (label, route) in [("Penjualan", "sales"), ("Stok", "stock"), ("Prediksi", "prediction")] {
                    if ui.add(compact_btn(label)).clicked() { go = Some(route.to_string()); }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ghost_btn(pal, "Muat ulang")).clicked() { reload = true; }
                    if busy { ui.spinner(); }
                });
            });
            ui.add_space(10.0);

            let Some(data) = self.data.clone() else {
                if busy {
                    ui.vertical_centered(|ui| { ui.add_space(40.0); ui.spinner(); ui.label(txt("Memuat ringkasan...", 13.0, pal.muted)); });
                } else {
                    empty_state(ui, pal, "Belum ada data ringkasan. Pastikan server berjalan dan data penjualan tersedia.");
                }
                return;
            };
            let kpis = &data["kpis"];
            let period = &data["period"];
            let start_label = fmt_date_id(s(period, "start"), true);
            let end_label = fmt_date_id(s(period, "end"), true);

            // ----- KPI cards (4 across) -----
            let gap = 14.0;
            ui.columns(4, |cols| {
                let kw = cols[0].available_width().max(140.0);
                let rev = data["kpis"].get("revenue").and_then(|v| v.as_f64());
                kpi_card(&mut cols[0], pal, kw, &Kpi {
                    label: "Nilai Permintaan", value: &compact_rupiah(rev), hint: "vs periode lalu",
                    delta: opt_f(kpis, "revenue_delta"), tone: "accent", icon: "wallet",
                });
                kpi_card(&mut cols[1], pal, kw, &Kpi {
                    label: "Total Permintaan", value: &format!("{} unit", fmt_num0(f(kpis, "demand"))), hint: "vs periode lalu",
                    delta: opt_f(kpis, "demand_delta"), tone: "info", icon: "pill",
                });
                kpi_card(&mut cols[2], pal, kw, &Kpi {
                    label: "Obat Prioritas", value: &format!("{} obat", fmt_int(i(kpis, "priority_count"))), hint: "Dipantau khusus",
                    delta: None, tone: "warning", icon: "triangle-alert",
                });
                kpi_card(&mut cols[3], pal, kw, &Kpi {
                    label: "Akurasi Indikatif",
                    value: &percent(opt_f(kpis, "accuracy"), 2),
                    hint: &format!("WAPE {}", percent(opt_f(kpis, "wape"), 2)),
                    delta: None, tone: "purple", icon: "target",
                });
            });
            ui.add_space(14.0);

            // ----- Middle row: trend chart (3) + forecast (2) -----
            let total_w = ui.available_width();
            let w_chart = ((total_w - gap) * 0.6).round();
            let w_pred = total_w - gap - w_chart;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                col(ui, w_chart, |ui| {
                    card(ui, pal, |ui| {
                        ui.set_min_width(w_chart - 36.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(bold_col("Tren mingguan", 17.0, pal.text));
                                ui.label(txt("Aktual dan prediksi uji.", 13.0, pal.muted));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let mut sel = self.weeks;
                                if segmented(ui, pal, &mut sel, &[(4, "4 Mgg"), (12, "12 Mgg"), (52, "1 Thn")]) {
                                    self.weeks = sel;
                                    reload = true;
                                }
                            });
                        });
                        ui.add_space(6.0);
                        let trend = &data["trend"];
                        let labels: Vec<String> = arr(trend, "labels").iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
                        let actual = arr(trend, "actual");
                        let predicted = arr(trend, "predicted");
                        let actual_pts: Vec<[f64; 2]> = actual.iter().enumerate().filter_map(|(idx, v)| v.as_f64().map(|y| [idx as f64, y])).collect();
                        let pred_pts: Vec<[f64; 2]> = predicted.iter().enumerate().filter_map(|(idx, v)| v.as_f64().map(|y| [idx as f64, y])).collect();
                        if actual_pts.is_empty() || !actual_pts.iter().any(|p| p[1] != 0.0) {
                            ui.add_space(60.0);
                            empty_state(ui, pal, "Belum ada data permintaan pada periode ini.");
                            ui.add_space(60.0);
                        } else {
                            let lines = labels.clone();
                            Plot::new("dash_trend").height(245.0).legend(Legend::default()).allow_scroll(false)
                                .x_axis_formatter(move |mark: GridMark, _fmt| {
                                    let idx = mark.value.round() as i64;
                                    if idx >= 0 && (idx as usize) < lines.len() { lines[idx as usize].clone() } else { String::new() }
                                })
                                .show(ui, |plot_ui| {
                                    if !actual_pts.is_empty() { plot_ui.line(Line::new("Aktual", actual_pts).width(2.2).color(pal.primary)); }
                                    if !pred_pts.is_empty() { plot_ui.line(Line::new("Prediksi", pred_pts).width(2.2).color(pal.accent)); }
                                });
                        }
                    });
                });
                col(ui, w_pred, |ui| {
                    card(ui, pal, |ui| {
                        ui.set_min_width(w_pred - 36.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        section_header_icon(ui, pal, "calendar-days", "Prakiraan permintaan", "Periode model.");
                        let ps = &data["prediction_summary"];
                        let weeks_arr = arr(ps, "weeks");
                        for idx in 0..4 {
                            ui.horizontal(|ui| {
                                ui.label(txt(&format!("Minggu {}", idx + 1), 13.5, pal.muted));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let val = weeks_arr.get(idx).and_then(|w| w.get("value")).and_then(|v| v.as_f64());
                                    let text = match val { Some(v) => format!("{} unit", fmt_num0(v)), None => "—".to_string() };
                                    ui.label(bold_col(&text, 17.0, pal.text));
                                });
                            });
                            if idx < 3 {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, 0.0, pal.border);
                            }
                        }
                        ui.add_space(2.0);
                        // Insight soft card
                        let mut insight = s(ps, "insight").to_string();
                        if insight.is_empty() {
                            let count = weeks_arr.len();
                            if count == 0 {
                                insight = "Belum ada prakiraan. Jalankan analisis pada menu Prediksi Permintaan.".to_string();
                            } else {
                                insight = format!("{count} pekan prakiraan tersedia dari model terbaru.");
                            }
                        }
                        egui::Frame::new().fill(pal.surface_alt).stroke(Stroke::new(1.0, pal.border)).corner_radius(10)
                            .inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    icon_box(ui, pal, "activity", "success", 31.0, 15.0);
                                    ui.add(egui::Label::new(txt(&insight, 12.0, pal.text_soft)).wrap());
                                });
                            });
                        ui.horizontal(|ui| {
                            let total = ps.get("total").and_then(|v| v.as_f64());
                            let total_text = match total { Some(t) if !weeks_arr.is_empty() => format!("Total {} unit", fmt_num0(t)), _ => "Total belum tersedia".to_string() };
                            ui.label(txt(&total_text, 12.0, pal.muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if link_btn(ui, pal, "Lihat detail  →").clicked() { go = Some("prediction".into()); }
                            });
                        });
                    });
                });
            });
            ui.add_space(14.0);

            // ----- Bottom row: top medicines (3) + stock status (2) -----
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                col(ui, w_chart, |ui| {
                    card(ui, pal, |ui| {
                        ui.set_min_width(w_chart - 36.0);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal(|ui| {
                            section_header_icon(ui, pal, "chart-column", "Obat dengan Permintaan Tertinggi", "Berdasarkan penjualan aktual pada periode aktif.");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if link_btn(ui, pal, "Lihat semua  →").clicked() { go = Some("sales".into()); }
                            });
                        });
                        ui.add_space(4.0);
                        let top = arr(&data, "top_medicines");
                        let cols = [("Nama Obat", 0.0_f32), ("Permintaan", 96.0), ("Prediksi", 76.0), ("Tren", 88.0)];
                        // Header row
                        let (hrect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
                        let p = ui.painter();
                        p.hline(hrect.x_range(), hrect.bottom() - 0.5, Stroke::new(1.0, pal.border));
                        let mut x = hrect.left() + 6.0;
                        let right_edge = hrect.right() - 6.0;
                        let name_w = (right_edge - x) - (96.0 + 76.0 + 88.0);
                        p.text(Pos2::new(x, hrect.center().y), egui::Align2::LEFT_CENTER, cols[0].0, egui::FontId::new(crate::theme::sz(13.0), crate::theme::bold_family()), pal.text_soft);
                        x += name_w;
                        p.text(Pos2::new(x + 96.0 - 6.0, hrect.center().y), egui::Align2::RIGHT_CENTER, cols[1].0, egui::FontId::new(crate::theme::sz(13.0), crate::theme::bold_family()), pal.text_soft);
                        x += 96.0;
                        p.text(Pos2::new(x + 76.0 - 6.0, hrect.center().y), egui::Align2::RIGHT_CENTER, cols[2].0, egui::FontId::new(crate::theme::sz(13.0), crate::theme::bold_family()), pal.text_soft);
                        x += 76.0;
                        p.text(Pos2::new(x + 88.0 / 2.0, hrect.center().y), egui::Align2::CENTER_CENTER, cols[3].0, egui::FontId::new(crate::theme::sz(13.0), crate::theme::bold_family()), pal.text_soft);
                        if top.is_empty() {
                            ui.add_space(20.0);
                            ui.vertical_centered(|ui| { ui.label(txt("Belum ada data permintaan pada periode ini.", 13.0, pal.muted)); });
                            ui.add_space(20.0);
                        } else {
                            for item in top {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::hover());
                                let p = ui.painter();
                                p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, pal.border));
                                let x0 = r.left() + 6.0;
                                let right = r.right() - 6.0;
                                let nw = (right - x0) - (96.0 + 76.0 + 88.0);
                                let name = s(item, "name");
                                let clipped = p.layout(name.to_string(), egui::FontId::new(crate::theme::sz(14.0), crate::theme::semi_family()), pal.text, name_w - 8.0);
                                p.galley(Pos2::new(x0, r.center().y - clipped.size().y * 0.5), clipped, pal.text);
                                let c1 = x0 + nw;
                                p.text(Pos2::new(c1 + 96.0 - 6.0, r.center().y), egui::Align2::RIGHT_CENTER, fmt_num0(f(item, "sold")), egui::FontId::new(crate::theme::sz(13.0), crate::theme::semi_family()), pal.text_soft);
                                let c2 = c1 + 96.0;
                                let pred = item.get("predicted").and_then(|v| v.as_f64());
                                let pred_text = match pred { Some(v) => fmt_num0(v), None => "—".to_string() };
                                p.text(Pos2::new(c2 + 76.0 - 6.0, r.center().y), egui::Align2::RIGHT_CENTER, pred_text, egui::FontId::new(crate::theme::sz(13.5), crate::theme::bold_family()), pal.primary);
                                let c3 = c2 + 76.0;
                                // sparkline in the last 88px column
                                let spark: Vec<f64> = arr(item, "sparkline").iter().filter_map(|v| v.as_f64()).collect();
                                let sr = Rect::from_min_size(Pos2::new(c3 + 6.0, r.center().y - 15.0), egui::vec2(76.0, 30.0));
                                if !spark.is_empty() {
                                    let max = spark.iter().cloned().fold(0.0_f64, f64::max).max(1.0);
                                    let n = spark.len() as f32;
                                    let gapw = sr.width() / n;
                                    let bw = (gapw * 0.62).max(1.5);
                                    for (i, v) in spark.iter().enumerate() {
                                        let h = ((*v / max) as f32 * (sr.height() - 2.0)).max(1.5);
                                        let bx = sr.left() + i as f32 * gapw + (gapw - bw) / 2.0;
                                        let bar = Rect::from_min_max(Pos2::new(bx, sr.bottom() - h), Pos2::new(bx + bw, sr.bottom()));
                                        p.rect_filled(bar, 1.5, if i + 1 == spark.len() { pal.primary } else { pal.border_strong });
                                    }
                                }
                            }
                        }
                    });
                });
                col(ui, w_pred, |ui| {
                    card(ui, pal, |ui| {
                        ui.set_min_width(w_pred - 36.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            section_header_icon(ui, pal, "boxes", "Status Persediaan", "Ringkasan status stok seluruh obat aktif.");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if link_btn(ui, pal, "Lihat Detail  →").clicked() { go = Some("stock".into()); }
                            });
                        });
                        let stock = &data["stock"];
                        ui.add_space(6.0);
                        mini_bars(ui, pal, &[
                            ("Aman", f(stock, "aman"), f(stock, "percent_aman"), pal.success),
                            ("Perlu perhatian", f(stock, "perlu_perhatian"), f(stock, "percent_perhatian"), pal.warning),
                            ("Kritis", f(stock, "kritis"), f(stock, "percent_kritis"), pal.danger),
                        ]);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(txt(&format!("{} obat aktif dipantau", fmt_num0(f(stock, "total"))), 12.0, pal.muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(txt(&format!("{start_label} – {end_label}"), 12.0, pal.muted));
                            });
                        });
                    });
                });
            });
            ui.add_space(14.0);

            // ----- Activities -----
            card(ui, pal, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    section_header_icon(ui, pal, "activity", "Aktivitas Terbaru", "Jejak audit perubahan data dan proses sistem.");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if link_btn(ui, pal, "Lihat semua  →").clicked() {
                            self.show_acts = true;
                            self.load_activities(cx);
                        }
                    });
                });
                let acts: Vec<Value> = arr(&data, "activities").to_vec();
                if acts.is_empty() {
                    ui.add_space(14.0);
                    ui.vertical_centered(|ui| { ui.label(txt("Belum ada aktivitas tercatat.", 13.0, pal.muted)); });
                    ui.add_space(14.0);
                } else {
                    let three_w = ui.available_width();
                    let cell_gap = 18.0;
                    let cell_w = (three_w - 2.0 * cell_gap) / 3.0;
                    let rows = (acts.len() + 2) / 3;
                    for row in 0..rows {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = cell_gap;
                            for colidx in 0..3 {
                                let idx = row * 3 + colidx;
                                if idx >= acts.len() { break; }
                                let a = &acts[idx];
                                col(ui, cell_w, |ui| {
                                    let (icon, tone) = activity_icon(s(a, "type"));
                                    ui.horizontal_top(|ui| {
                                        icon_box(ui, pal, icon, tone, 32.0, 15.0);
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.add(egui::Label::new(txt(s(a, "description"), 12.0, pal.text)).wrap());
                                            ui.label(txt(&format!("{} · {}", s(a, "user"), relative_time(s(a, "created_at"))), 11.5, pal.muted));
                                        });
                                    });
                                });
                            }
                            ui.add_space(cell_gap);
                        });
                        ui.add_space(6.0);
                    }
                }
            });
            ui.add_space(6.0);
        });

        if reload { self.load(cx); }
        if let Some(route) = go { cx.go_page = Some(route); }

        // ----- Period dialog -----
        if self.show_period {
            let mut close = false;
            let mut apply = false;
            egui::Window::new("Periode Analisis").collapsible(false).resizable(false).title_bar(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                        ui.set_width(380.0);
                        ui.label(bold_col("Periode Analisis", 16.0, pal.text));
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(txt("Pilih panjang periode ringkasan. Grafik menggunakan pekan permintaan terakhir yang tersedia.", 13.0, pal.muted)).wrap());
                        ui.add_space(8.0);
                        let mut sel = self.period_choice;
                        segmented(ui, pal, &mut sel, &[(4, "4 Minggu"), (12, "12 Minggu"), (52, "52 Minggu")]);
                        self.period_choice = sel;
                        ui.add_space(10.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(primary_btn(pal, "Terapkan")).clicked() { apply = true; }
                            if ui.add(btn("Batal")).clicked() { close = true; }
                        });
                    });
                });
            if apply {
                self.weeks = self.period_choice;
                self.show_period = false;
                self.load(cx);
            }
            if close { self.show_period = false; }
        }

        // ----- All activities dialog -----
        if self.show_acts {
            let mut open = true;
            let mut close_acts = false;
            let items: Vec<Value> = self.activities.clone().unwrap_or_else(|| arr(&self.data.clone().unwrap_or(Value::Null), "activities").to_vec());
            let mut win = egui::Window::new("Semua Aktivitas").collapsible(false).resizable(false)
                .default_width(640.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]);
            win = win.open(&mut open);
            win.show(cx.egui_ctx, |ui| {
                    ui.set_width(600.0);
                    ui.label(bold_col("Riwayat Aktivitas", 17.0, pal.text));
                    ui.add_space(4.0);
                    banner(ui, pal, &format!("{} aktivitas tercatat", items.len()), "info");
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        for item in &items {
                            let (icon, tone) = activity_icon(s(item, "type"));
                            ui.horizontal_top(|ui| {
                                icon_box(ui, pal, icon, tone, 30.0, 14.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.add(egui::Label::new(txt(s(item, "description"), 12.0, pal.text)).wrap());
                                    ui.label(txt(&format!("{} · {}", s(item, "user"), relative_time(s(item, "created_at"))), 11.5, pal.muted));
                                });
                            });
                            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 0.0, pal.border);
                            ui.add_space(4.0);
                        }
                        if items.is_empty() { muted(ui, pal, "Belum ada aktivitas tercatat."); }
                    });
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(btn("Tutup")).clicked() { close_acts = true; }
                        if ui.add(ghost_btn(pal, "Muat ulang")).clicked() { self.load_activities(cx); }
                    });
                });
            self.show_acts = open && !close_acts;
        }
    }
}

fn col(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(width);
        add(ui);
    });
}

fn activity_icon(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "sale" => ("shopping-bag", "primary"),
        "stock" => ("boxes", "warning"),
        "prediction" => ("chart-column", "info"),
        "training" => ("settings", "purple"),
        "procurement" => ("clipboard-list", "success"),
        "login" | "logout" => ("user-round", "info"),
        "import" => ("file-text", "info"),
        "backup" => ("boxes", "success"),
        "medicine" => ("pill", "primary"),
        "weather" => ("cloud-rain", "info"),
        "account" | "user" => ("user-round", "primary"),
        _ => ("activity", "neutral"),
    }
}

#[allow(dead_code)]
fn _unused_dash(_: Palette, _: RichText) {}
