//! Procurement page: recommendations, simulation, approval, goods receipt and export.
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Load, OpenDetail, Generate, Simulate, Approve, Cancel, EditItem, Receive, Download }

pub struct ProcurementPage {
    list: Vec<Value>,
    selected: Option<Value>,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    show_generate: bool,
    gen_period: i64,
    gen_source: String,
    gen_notes: String,
    show_sim: bool,
    sim_period: String,
    sim_lead: String,
    sim_safety: String,
    sim_round: String,
    sim_source: String,
    sim_result: Option<Value>,
    edit_item: Option<(i64, i64, String, String)>,
    receive: Option<(i64, Vec<(i64, String, i64, String)>, String)>,
    confirm_cancel: Option<i64>,
}

impl ProcurementPage {
    pub fn new() -> Self {
        ProcurementPage {
            list: vec![], selected: None, rx: None, pending: Pending::None, started: false,
            show_generate: false, gen_period: 4, gen_source: "weekly".into(), gen_notes: String::new(),
            show_sim: false, sim_period: "4".into(), sim_lead: String::new(), sim_safety: String::new(), sim_round: String::new(), sim_source: "weekly".into(), sim_result: None,
            edit_item: None, receive: None, confirm_cancel: None,
        }
    }

    fn load(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || {
            let list = api.get("/procurement")?;
            let latest = api.get("/procurement/latest")?;
            Ok(json!({"list": list, "latest": latest}))
        }));
    }

    fn handle(&mut self, cx: &mut PageCtx) {
        let Some(res) = poll(&mut self.rx, cx.egui_ctx) else { return };
        let kind = std::mem::replace(&mut self.pending, Pending::None);
        match (kind, res) {
            (Pending::Load, Ok(v)) => {
                self.list = v["list"].as_array().cloned().unwrap_or_default();
                let latest = &v["latest"];
                if self.selected.is_none() && b(latest, "available") {
                    self.selected = Some(latest.clone());
                }
            }
            (Pending::OpenDetail, Ok(v)) => { self.selected = Some(v); }
            (Pending::Generate, Ok(v)) => {
                cx.toast(format!("Rekomendasi {} dibuat.", s(&v, "code")), false);
                self.selected = Some(v);
                self.show_generate = false;
                self.load(cx);
            }
            (Pending::Simulate, Ok(v)) => { self.sim_result = Some(v); }
            (Pending::Approve, Ok(v)) => {
                cx.toast(format!("Rekomendasi {} disetujui.", s(&v, "code")), false);
                self.selected = Some(v);
                self.load(cx);
            }
            (Pending::Cancel, Ok(v)) => {
                cx.toast(format!("Rekomendasi {} dibatalkan.", s(&v, "code")), false);
                self.selected = Some(v);
                self.load(cx);
            }
            (Pending::EditItem, Ok(v)) => { cx.toast("Jumlah pembelian diperbarui.", false); self.selected = Some(v); self.edit_item = None; self.load(cx); }
            (Pending::Receive, Ok(v)) => {
                cx.toast("Penerimaan barang dicatat.", false);
                self.selected = Some(v);
                self.receive = None;
                self.load(cx);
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

        ui.horizontal_wrapped(|ui| {
            if ui.add(primary_btn(pal, "+ Buat Rekomendasi")).clicked() { self.show_generate = true; self.gen_notes.clear(); }
            if ui.add(btn("Simulasi Asumsi")).clicked() { self.show_sim = true; }
            if ui.add(btn("Muat ulang")).clicked() { self.load(cx); }
            if busy { ui.spinner(); }
            muted(ui, pal, "Rekomendasi dihitung dari prakiraan permintaan, stok fisik, stok pengaman, dan lead time.");
        });
        ui.add_space(8.0);

        let panel_frame = |fill: egui::Color32| egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(12).inner_margin(egui::Margin::same(12));

        // Left: compact list panel
        egui::SidePanel::left("proc_list_panel").resizable(false).exact_width(300.0).frame(panel_frame(pal.surface)).show_inside(ui, |ui| {
            section_title(ui, pal, "Daftar rekomendasi");
            if self.list.is_empty() { empty_state(ui, pal, "Belum ada rekomendasi pengadaan."); }
            let rows = self.list.clone();
            let mut open_id: Option<i64> = None;
            egui::ScrollArea::vertical().id_salt("proc_list_scroll").auto_shrink([false, false]).show(ui, |ui| {
                for row in &rows {
                    let is_sel = self.selected.as_ref().map(|s| i(s, "id") == i(row, "id")).unwrap_or(false);
                    let frame = egui::Frame::new().fill(if is_sel { pal.primary_soft } else { pal.surface_alt }).stroke(egui::Stroke::new(1.0, if is_sel { pal.primary } else { pal.border })).corner_radius(9).inner_margin(egui::Margin::symmetric(10, 7));
                    let resp = frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(s(row, "code")).strong().color(pal.text));
                                ui.label(RichText::new(format!("{} pekan · {} · {}", i(row, "period_weeks"), s(row, "status_label"), fmt_date(s(row, "created_at")))).size(11.5).color(pal.muted));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                badge(ui, pal, s(row, "status_label"), status_tone(s(row, "status")));
                                ui.label(RichText::new(fmt_rupiah(f(row, "total_estimated_cost"))).size(12.0).color(pal.text_soft));
                            });
                        });
                    });
                    if resp.response.interact(egui::Sense::click()).clicked() {
                        open_id = Some(i(row, "id"));
                    }
                    ui.add_space(4.0);
                }
            });
            if let Some(id) = open_id {
                let api = cx.api.clone();
                self.pending = Pending::OpenDetail;
                self.rx = Some(spawn(cx.egui_ctx, move || api.get(&format!("/procurement/{id}"))));
            }
        });
        ui.add_space(8.0);

        // Right: detail panel with its own scroll and horizontally scrollable table
        egui::CentralPanel::default().frame(panel_frame(pal.surface)).show_inside(ui, |ui| {
            let Some(rec) = self.selected.clone() else {
                section_title(ui, pal, "Detail rekomendasi");
                empty_state(ui, pal, "Pilih rekomendasi di daftar, atau buat rekomendasi baru.");
                return;
            };
            egui::ScrollArea::vertical().id_salt("proc_detail_scroll").auto_shrink([false, false]).show(ui, |ui| {
                self.detail_ui(ui, cx, &rec);
            });
        });

        self.dialogs(cx);
    }

    fn detail_ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx, rec: &Value) {
        let pal = cx.pal;
        let id = i(rec, "id");
        let status = s(rec, "status");
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(s(rec, "code")).size(17.0).strong().color(pal.text));
            badge(ui, pal, s(rec, "status_label"), status_tone(status));
            badge(ui, pal, &format!("{} pekan", i(rec, "period_weeks")), "info");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (fmt, label) in [("pdf", "PDF"), ("xlsx", "Excel"), ("csv", "CSV")] {
                    if ui.add(small_btn(label)).clicked() {
                        let fallback = format!("Pengadaan_{}.{fmt}", s(rec, "code"));
                        if let Some(rx) = spawn_download(cx, &format!("/procurement/{id}/export?fmt={fmt}"), &fallback) { self.rx = Some(rx); self.pending = Pending::Download; }
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Total perkiraan: {}", fmt_rupiah(f(rec, "total_estimated_cost")))).strong().color(pal.primary));
            ui.label(RichText::new(format!("· Diterima {} dari {} unit", fmt_int(i(rec, "total_received_qty")), fmt_int(i(rec, "total_units")))).color(pal.text_soft).size(12.5));
            if !s(rec, "forecast_start").is_empty() { ui.label(RichText::new(format!("· Periode prakiraan {} s.d. {}", fmt_date(s(rec, "forecast_start")), fmt_date(s(rec, "forecast_end")))).color(pal.muted).size(12.0)); }
            if !s(rec, "notes").is_empty() { ui.label(RichText::new(format!("· Catatan: {}", s(rec, "notes"))).color(pal.muted).size(12.0)); }
        });
        ui.horizontal_wrapped(|ui| {
            if cx.is_admin && status == "draft" {
                if ui.add(primary_btn(pal, "Setujui")).clicked() {
                    let api = cx.api.clone();
                    self.pending = Pending::Approve;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.post_empty(&format!("/procurement/{id}/approve"))));
                }
                if ui.add(btn("Batalkan")).clicked() { self.confirm_cancel = Some(id); }
            }
            if cx.is_admin && b(rec, "can_receive") {
                if ui.add(primary_btn(pal, "Terima Barang")).clicked() {
                    let mut lines = Vec::new();
                    for item in arr(rec, "items") {
                        let remaining = i(item, "remaining_qty");
                        if remaining > 0 { lines.push((i(item, "id"), s(item, "name").to_string(), remaining, String::new())); }
                    }
                    self.receive = Some((id, lines, String::new()));
                }
            }
            if cx.is_admin && status == "draft" { muted(ui, pal, "Draf dapat diubah sebelum disetujui."); }
        });
        ui.add_space(6.0);

        egui::ScrollArea::horizontal().id_salt("proc_items_scroll").show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            egui::Grid::new("proc_items_grid").num_columns(13).striped(true).spacing([8.0, 5.0]).show(ui, |ui| {
                for h in ["Nama Obat", "Stok", "Prediksi", "Safety", "Min", "Saran", "Final", "Diterima", "Sisa", "Subtotal", "Urgensi", "Alasan", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                ui.end_row();
                let mut edit_req: Option<(i64, i64, String, String)> = None;
                for item in arr(rec, "items") {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(s(item, "name")).strong().color(pal.text));
                        ui.label(RichText::new(format!("{} · {}", s(item, "code"), s(item, "unit"))).size(11.0).color(pal.muted));
                    });
                    ui.label(fmt_int(i(item, "current_stock")));
                    ui.label(fmt_num(f(item, "predicted_demand"), 0));
                    ui.label(fmt_int(i(item, "safety_stock")));
                    ui.label(fmt_int(i(item, "min_stock")));
                    ui.label(fmt_int(i(item, "recommended_qty")));
                    ui.label(RichText::new(fmt_int(i(item, "final_qty"))).strong());
                    ui.label(fmt_int(i(item, "received_qty")));
                    ui.label(fmt_int(i(item, "remaining_qty")));
                    ui.label(fmt_rupiah(f(item, "subtotal")));
                    badge(ui, pal, urgency_label(s(item, "urgency")), status_tone(s(item, "urgency")));
                    ui.label(RichText::new(s(item, "reason")).size(11.5).color(pal.text_soft)).on_hover_text(s(item, "reason"));
                    ui.horizontal(|ui| {
                        if cx.is_admin && status == "draft" && ui.add(small_btn("Ubah")).clicked() {
                            edit_req = Some((id, i(item, "id"), format!("{}", i(item, "final_qty")), s(item, "adjustment_reason").to_string()));
                        }
                    });
                    if !s(item, "adjustment_reason").is_empty() {
                        // shown as tooltip on the reason cell; rendered under the name for clarity
                    }
                    ui.end_row();
                }
                if let Some(req) = edit_req { self.edit_item = Some(req); }
            });
        });
        if !s(rec, "received_at").is_empty() && !s(rec, "received_by_name").is_empty() {
            ui.add_space(4.0);
            muted(ui, pal, &format!("Penerimaan terakhir {} oleh {}", fmt_datetime(s(rec, "received_at")), s(rec, "received_by_name")));
        }
        let receipts = arr(rec, "receipts");
        if !receipts.is_empty() {
            ui.add_space(8.0);
            section_title(ui, pal, "Riwayat penerimaan barang");
            for rc in receipts {
                egui::Frame::new().fill(pal.surface_alt).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(9).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(s(rc, "code")).strong().color(pal.text));
                        ui.label(RichText::new(format!("{} · {} unit · oleh {}", fmt_datetime(s(rc, "received_at")), i(rc, "total_quantity"), s(rc, "received_by_name"))).size(12.0).color(pal.text_soft));
                        if !s(rc, "note").is_empty() { ui.label(RichText::new(format!("· {}", s(rc, "note"))).size(12.0).color(pal.muted)); }
                    });
                    for line in arr(rc, "items") {
                        ui.label(RichText::new(format!("• {} ({}) +{} {} -> stok {} menjadi {}", s(line, "name"), s(line, "code"), i(line, "quantity"), s(line, "unit"), i(line, "stock_before"), i(line, "stock_after"))).size(12.0).color(pal.text_soft));
                    }
                });
                ui.add_space(4.0);
            }
        }
    }

    fn dialogs(&mut self, cx: &mut PageCtx) {
        let pal = cx.pal;
        // Generate dialog
        if self.show_generate {
            let mut close = false; let mut submit = false;
            egui::Window::new("Buat rekomendasi pengadaan").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(400.0);
                egui::Grid::new("gen_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Periode (pekan)");
                    let opts: Vec<(String, String)> = (1..=12).map(|p| (p.to_string(), format!("{p} pekan"))).collect();
                    let mut cur = self.gen_period.to_string();
                    combo(ui, "gen_period", &mut cur, &opts, 120.0);
                    if let Ok(p) = cur.parse::<i64>() { self.gen_period = p; }
                    ui.end_row();
                    ui.label("Sumber prakiraan");
                    let src_opts = vec![("weekly".to_string(), "Prediksi mingguan".to_string()), ("live".into(), "Analisis bulanan (live)".into()), ("fixed".into(), "Rencana tetap (fixed)".into())];
                    combo(ui, "gen_source", &mut self.gen_source, &src_opts, 220.0);
                    ui.end_row();
                    ui.label("Catatan");
                    ui.add(te(&mut self.gen_notes).hint_text("opsional").desired_width(240.0));
                    ui.end_row();
                });
                if !cx.is_admin { ui.label(RichText::new("Sumber selain prediksi mingguan hanya untuk Admin.").size(11.5).color(pal.muted)); }
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Buat rekomendasi")).clicked() { submit = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.show_generate = false; }
            if submit {
                if !cx.is_admin && self.gen_source != "weekly" { cx.toast("Sumber selain prediksi mingguan hanya untuk Admin.", true); }
                else {
                    let mut body = json!({"forecast_source": self.gen_source, "period_weeks": self.gen_period});
                    if !self.gen_notes.trim().is_empty() { body["notes"] = json!(self.gen_notes.trim()); }
                    let api = cx.api.clone();
                    self.pending = Pending::Generate;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.post_json_long("/procurement/generate", &body)));
                }
            }
        }

        // Simulation dialog
        if self.show_sim {
            let mut close = false; let mut submit = false;
            egui::Window::new("Simulasi asumsi pengadaan").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(420.0);
                muted(ui, pal, "Nilai kosong memakai pengaturan pengadaan aktif. Simulasi tidak menyimpan data.");
                egui::Grid::new("sim_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Periode");
                    ui.add(te(&mut self.sim_period).hint_text("1-12 pekan").desired_width(80.0)); ui.end_row();
                    ui.label("Sumber prakiraan");
                    let src_opts = vec![("weekly".to_string(), "Prediksi mingguan".to_string()), ("live".into(), "Analisis bulanan (live)".into()), ("fixed".into(), "Rencana tetap (fixed)".into())];
                    combo(ui, "sim_source", &mut self.sim_source, &src_opts, 220.0); ui.end_row();
                    ui.label("Lead time (hari)"); ui.add(te(&mut self.sim_lead).hint_text("aktif").desired_width(80.0)); ui.end_row();
                    ui.label("Stok pengaman (hari)"); ui.add(te(&mut self.sim_safety).hint_text("aktif").desired_width(80.0)); ui.end_row();
                    ui.label("Pembulatan unit"); ui.add(te(&mut self.sim_round).hint_text("aktif").desired_width(80.0)); ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Jalankan simulasi")).clicked() { submit = true; }
                    if ui.add(btn("Tutup")).clicked() { close = true; }
                });
            });
            if close { self.show_sim = false; self.sim_result = None; }
            if submit {
                let mut body = json!({"forecast_source": self.sim_source});
                if let Ok(p) = self.sim_period.trim().parse::<i64>() { body["period_weeks"] = json!(p); }
                for (field, raw) in [("lead_time_days", &self.sim_lead), ("safety_stock_days", &self.sim_safety), ("rounding_unit", &self.sim_round)] {
                    if !raw.trim().is_empty() {
                        match raw.trim().parse::<i64>() { Ok(v) => body[field] = json!(v), Err(_) => { cx.toast(format!("{field} harus berupa angka bulat."), true); return; } }
                    }
                }
                let api = cx.api.clone();
                self.pending = Pending::Simulate;
                self.rx = Some(spawn(cx.egui_ctx, move || api.post_json_long("/procurement/simulate", &body)));
            }
        }

        // Simulation result window
        if let Some(sim) = self.sim_result.clone() {
            let mut close = false;
            egui::Window::new("Hasil simulasi pengadaan").collapsible(false).resizable(true).default_width(720.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    badge(ui, pal, &format!("Periode {} pekan", i(&sim, "period_weeks")), "info");
                    badge(ui, pal, if b(&sim, "changed") { "Asumsi berubah" } else { "Asumsi sama dengan aktif" }, if b(&sim, "changed") { "warning" } else { "success" });
                    muted(ui, pal, s(&sim, "forecast_label"));
                });
                let base = &sim["baseline"];
                let s2 = &sim["simulated"];
                let delta = &sim["delta"];
                ui.columns(3, |cols| {
                    for (idx, (title, obj, color)) in [("Baseline (aktif)", base, pal.text_soft), ("Skenario", s2, pal.primary), ("Selisih", delta, pal.warning_text)].iter().enumerate() {
                        egui::Frame::new().fill(pal.surface_alt).stroke(egui::Stroke::new(1.0, pal.border)).corner_radius(10).inner_margin(egui::Margin::same(10)).show(&mut cols[idx], |ui| {
                            ui.label(RichText::new(*title).size(12.0).color(pal.muted));
                            if *title == "Selisih" {
                                let units = i(delta, "total_units");
                                ui.label(RichText::new(format!("{}{} unit", if units > 0 { "+" } else { "" }, fmt_int(units))).size(16.0).strong().color(*color));
                                ui.label(RichText::new(format!("Biaya {}{}", if f(delta, "total_estimated_cost") >= 0.0 { "+" } else { "-" }, fmt_rupiah(f(delta, "total_estimated_cost").abs()))).size(12.0).color(pal.text_soft));
                                let pct = delta.get("cost_percent").and_then(|v| v.as_f64()).map(|v| format!("{}%", fmt_num(v, 1))).unwrap_or_else(|| "-".into());
                                ui.label(RichText::new(format!("{} · {} item berubah", pct, i(delta, "changed_items"))).size(11.5).color(pal.muted));
                            } else {
                                ui.label(RichText::new(format!("{} unit", fmt_int(i(obj, "total_units")))).size(16.0).strong().color(*color));
                                ui.label(RichText::new(fmt_rupiah(f(obj, "total_estimated_cost"))).size(12.0).color(pal.text_soft));
                                ui.label(RichText::new(format!("{} item", i(obj, "total_items"))).size(11.5).color(pal.muted));
                            }
                        });
                    }
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("sim_items").num_columns(10).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                            for h in ["Obat", "Stok", "Prediksi", "Saran (aktif)", "Final (aktif)", "Saran (skenario)", "Final (skenario)", "Selisih", "Selisih Biaya", "Urgensi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                            ui.end_row();
                            for it in arr(&sim, "items") {
                                ui.label(s(it, "name"));
                                ui.label(fmt_int(i(it, "current_stock")));
                                ui.label(fmt_num(f(it, "predicted_demand"), 0));
                                ui.label(fmt_int(i(&it["baseline"], "recommended_qty")));
                                ui.label(fmt_int(i(&it["baseline"], "final_qty")));
                                ui.label(fmt_int(i(&it["simulated"], "recommended_qty")));
                                ui.label(fmt_int(i(&it["simulated"], "final_qty")));
                                let dq = i(it, "delta_qty");
                                ui.label(RichText::new(format!("{}{}", if dq > 0 { "+" } else { "" }, dq)).color(if dq == 0 { pal.muted } else if dq > 0 { pal.primary } else { pal.danger_text }));
                                let dc = f(it, "delta_cost");
                                ui.label(format!("{}{}", if dc > 0.0 { "+" } else { "" }, fmt_rupiah(dc)));
                                let urg = if b(it, "urgency_changed") { format!("{} -> {}", urgency_label(s(&it["baseline"], "urgency")), urgency_label(s(&it["simulated"], "urgency"))) } else { urgency_label(s(&it["simulated"], "urgency")).to_string() };
                                ui.label(urg);
                                ui.end_row();
                            }
                        });
                    });
                });
                if ui.add(btn("Tutup")).clicked() { close = true; }
            });
            if close { self.sim_result = None; }
        }

        // Edit item dialog
        if let Some((rec_id, item_id, qty, reason)) = self.edit_item.clone() {
            let mut close = false; let mut submit = false;
            egui::Window::new("Ubah jumlah pembelian").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.set_width(360.0);
                egui::Grid::new("edit_item_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Jumlah final"); ui.add(te(&mut self.edit_item.as_mut().unwrap().2).desired_width(100.0)); ui.end_row();
                    ui.label("Alasan"); ui.add(te(&mut self.edit_item.as_mut().unwrap().3).hint_text("minimal 3 karakter").desired_width(240.0)); ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Simpan")).clicked() { submit = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.edit_item = None; }
            if submit {
                let (_, _, qty_s, reason_s) = self.edit_item.clone().unwrap();
                let qty: Result<i64, _> = qty_s.trim().parse();
                if reason_s.trim().chars().count() < 3 { cx.toast("Alasan minimal 3 karakter.", true); }
                else if let Ok(q) = qty {
                    let body = json!({"final_qty": q, "reason": reason_s.trim()});
                    let api = cx.api.clone();
                    self.pending = Pending::EditItem;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.patch(&format!("/procurement/{rec_id}/items/{item_id}"), &body)));
                } else { cx.toast("Jumlah final harus berupa bilangan bulat.", true); }
                let _ = qty;
            }
        }

        // Receive dialog
        if let Some((rec_id, _lines, _note)) = self.receive.clone() {
            let mut close = false; let mut submit = false;
            egui::Window::new("Terima barang").collapsible(false).resizable(true).default_width(460.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.label("Isi jumlah yang diterima untuk setiap item (boleh sebagian).");
                if let Some((_, lines, note)) = self.receive.as_mut() {
                    egui::Grid::new("recv_grid").num_columns(3).striped(true).spacing([8.0, 5.0]).show(ui, |ui| {
                        for h in ["Item", "Sisa", "Diterima"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                        ui.end_row();
                        for (item_id, name, remaining, qty) in lines.iter_mut() {
                            ui.label(RichText::new(format!("{name} (#{item_id})")).color(pal.text));
                            ui.label(format!("{remaining}"));
                            ui.add(te(qty).hint_text("0").desired_width(80.0));
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Catatan"); ui.add(te(note).hint_text("opsional").desired_width(300.0));
                    });
                }
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Catat penerimaan")).clicked() { submit = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if close { self.receive = None; }
            if submit {
                let Some((_, lines, note)) = self.receive.clone() else { return };
                let mut items_out: Vec<Value> = Vec::new();
                let mut invalid = false;
                for (item_id, _name, _remaining, qty) in &lines {
                    let raw = qty.trim();
                    if raw.is_empty() { continue; }
                    match raw.parse::<i64>() {
                        Ok(q) if q > 0 => items_out.push(json!({"item_id": item_id, "quantity": q})),
                        Ok(0) => {}
                        _ => { invalid = true; }
                    }
                }
                if invalid { cx.toast("Jumlah diterima harus berupa bilangan bulat.", true); }
                else if items_out.is_empty() { cx.toast("Pilih minimal satu item dengan jumlah diterima lebih dari 0.", true); }
                else {
                    let mut body = json!({"items": items_out});
                    if !note.trim().is_empty() { body["note"] = json!(note.trim()); }
                    let api = cx.api.clone();
                    self.pending = Pending::Receive;
                    self.rx = Some(spawn(cx.egui_ctx, move || api.post(&format!("/procurement/{rec_id}/receive"), &body)));
                }
            }
        }

        // Cancel confirm
        if let Some(id) = self.confirm_cancel {
            let mut close = false; let mut confirm = false;
            egui::Window::new("Batalkan rekomendasi").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.label("Batalkan rekomendasi pengadaan ini?");
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Batalkan rekomendasi")).clicked() { confirm = true; }
                    if ui.add(btn("Tutup")).clicked() { close = true; }
                });
            });
            if confirm {
                let api = cx.api.clone();
                self.pending = Pending::Cancel;
                self.rx = Some(spawn(cx.egui_ctx, move || api.post_empty(&format!("/procurement/{id}/cancel"))));
                self.confirm_cancel = None;
            } else if close { self.confirm_cancel = None; }
        }
    }
}
