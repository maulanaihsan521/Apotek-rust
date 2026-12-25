//! Sales page: list, filter, add/edit/delete transactions and export.
use crate::theme::Palette;
use crate::ui::*;
use eframe::egui::{self, RichText};
use serde_json::{json, Value};

#[derive(PartialEq)]
enum Pending { None, Load, Save, Delete, Download }

pub struct SalesPage {
    items: Vec<Value>,
    total: i64,
    page: i64,
    pages: i64,
    summary: Value,
    medicines: Vec<Value>,
    q: String,
    start: String,
    end: String,
    rx: Option<Rx>,
    pending: Pending,
    started: bool,
    show_form: bool,
    edit_id: Option<i64>,
    f_date: String,
    f_med: Option<i64>,
    f_qty: String,
    f_price: String,
    f_txn: String,
    confirm_delete: Option<i64>,
}

impl SalesPage {
    pub fn new() -> Self {
        SalesPage {
            items: vec![], total: 0, page: 1, pages: 1, summary: json!({}), medicines: vec![],
            q: String::new(), start: String::new(), end: String::new(), rx: None, pending: Pending::None, started: false,
            show_form: false, edit_id: None, f_date: today_iso(), f_med: None, f_qty: String::new(), f_price: String::new(), f_txn: String::new(),
            confirm_delete: None,
        }
    }

    fn filter_query(&self, with_page: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.q.trim().is_empty() { parts.push(format!("q={}", urlencode(self.q.trim()))); }
        if let Some(d) = parse_date_input(&self.start) { parts.push(format!("start={d}")); }
        if let Some(d) = parse_date_input(&self.end) { parts.push(format!("end={d}")); }
        if with_page { parts.push(format!("page={}", self.page)); parts.push("page_size=15".into()); }
        if parts.is_empty() { String::new() } else { format!("?{}", parts.join("&")) }
    }

    fn load(&mut self, cx: &PageCtx) {
        let api = cx.api.clone();
        let list_path = format!("/sales{}", self.filter_query(true));
        let sum_path = format!("/sales/summary{}", self.filter_query(false));
        self.pending = Pending::Load;
        self.rx = Some(spawn(cx.egui_ctx, move || {
            let list = api.get(&list_path)?;
            let summary = api.get(&sum_path)?;
            let medicines = api.get("/medicines")?;
            Ok(json!({"list": list, "summary": summary, "medicines": medicines}))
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
                let meds = arr(&v, "medicines").to_vec();
                if meds.len() != self.medicines.len() || self.f_med.is_none() {
                    self.medicines = meds;
                    if self.f_med.is_none() { self.f_med = self.medicines.first().and_then(|m| m.get("id").and_then(|x| x.as_i64())); }
                }
            }
            (Pending::Save, Ok(_)) => {
                cx.toast(if self.edit_id.is_some() { "Transaksi penjualan diperbarui." } else { "Transaksi penjualan ditambahkan." }, false);
                self.show_form = false;
                self.edit_id = None;
                self.load(cx);
            }
            (Pending::Delete, Ok(_)) => {
                cx.toast("Transaksi penjualan dihapus.", false);
                self.load(cx);
            }
            (Pending::Download, Ok(v)) => { cx.toast(format!("Berkas disimpan: {}", s(&v, "saved")), false); }
            (_, Ok(_)) => {}
            (_, Err(e)) => { cx.report(Err(e)); }
        }
    }

    fn open_form(&mut self, row: Option<&Value>) {
        self.show_form = true;
        match row {
            Some(r) => {
                self.edit_id = Some(i(r, "id"));
                self.f_date = s(r, "sale_date").to_string();
                self.f_med = Some(i(r, "medicine_id"));
                self.f_qty = format!("{}", i(r, "quantity"));
                self.f_price = format!("{}", f(r, "unit_price"));
                self.f_txn = s(r, "transaction_code").to_string();
            }
            None => {
                self.edit_id = None;
                self.f_date = today_iso();
                self.f_med = self.medicines.first().and_then(|m| m.get("id").and_then(|x| x.as_i64()));
                self.f_qty.clear();
                let price = self.medicines.iter().find(|m| Some(i(m, "id")) == self.f_med).map(|m| f(m, "price")).unwrap_or(0.0);
                self.f_price = format!("{}", price);
                self.f_txn.clear();
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut PageCtx) {
        if !self.started { self.started = true; self.load(cx); }
        self.handle(cx);
        let pal = cx.pal;
        let busy = is_pending(&self.rx);

        // Summary tiles (StatTile row, 4 across)
        ui.columns(4, |cols| {
            let transactions = f(&self.summary, "transactions");
            let revenue = f(&self.summary, "revenue");
            let avg = if transactions > 0.0 { revenue / transactions } else { 0.0 };
            stat_card(&mut cols[0], pal, "Baris data", &fmt_int(transactions as i64), "Transaksi penjualan tercatat", "primary", "shopping-bag");
            stat_card(&mut cols[1], pal, "Estimasi kuantitas", &format!("{} unit", fmt_int(f(&self.summary, "quantity") as i64)), "", "info", "boxes");
            stat_card(&mut cols[2], pal, "Estimasi nilai", &fmt_rupiah(revenue), "", "accent", "wallet");
            stat_card(&mut cols[3], pal, "Rata-rata per baris", &fmt_rupiah(avg), "", "purple", "chart-column");
        });
        ui.add_space(10.0);

        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Cari").color(pal.muted));
                ui.add(te(&mut self.q).hint_text("nama obat / kode / transaksi").desired_width(180.0));
                ui.label(RichText::new("Dari").color(pal.muted));
                ui.add(te(&mut self.start).hint_text("YYYY-MM-DD").desired_width(96.0));
                ui.label(RichText::new("Sampai").color(pal.muted));
                ui.add(te(&mut self.end).hint_text("YYYY-MM-DD").desired_width(96.0));
                if ui.add(primary_btn(pal, "Terapkan")).clicked() { self.page = 1; self.load(cx); }
                if ui.add(btn("Reset")).clicked() { self.q.clear(); self.start.clear(); self.end.clear(); self.page = 1; self.load(cx); }
                if busy { ui.spinner(); }
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary_btn(pal, "+ Tambah Penjualan")).clicked() { self.open_form(None); }
                for (fmt, label) in [("csv", "Ekspor CSV"), ("xlsx", "Ekspor Excel"), ("pdf", "Ekspor PDF")] {
                    if ui.add(btn(label)).clicked() {
                        let path = format!("/sales/export?fmt={}{}", fmt, if self.filter_query(false).is_empty() { String::new() } else { format!("&{}", self.filter_query(false).trim_start_matches('?')) });
                        if let Some(rx) = spawn_download(cx, &path, &format!("Penjualan.{fmt}")) { self.rx = Some(rx); self.pending = Pending::Download; }
                    }
                }
                muted(ui, pal, &format!("{} baris data", fmt_int(self.total)));
            });
        });
        ui.add_space(8.0);

        if self.show_form {
            let meds = self.medicines.clone();
            card(ui, pal, |ui| {
                section_title(ui, pal, if self.edit_id.is_some() { "Ubah transaksi penjualan" } else { "Tambah transaksi penjualan" });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Tanggal").color(pal.muted));
                    ui.add(te(&mut self.f_date).hint_text("YYYY-MM-DD").desired_width(100.0));
                    ui.label(RichText::new("Obat").color(pal.muted));
                    let opts: Vec<(String, String)> = meds.iter().map(|m| (i(m, "id").to_string(), format!("{} ({})", s(m, "name"), s(m, "code")))).collect();
                    let mut cur = self.f_med.map(|v| v.to_string()).unwrap_or_default();
                    let before = cur.clone();
                    combo(ui, "sale_med", &mut cur, &opts, 230.0);
                    if cur != before {
                        self.f_med = cur.parse::<i64>().ok();
                        if let Some(m) = meds.iter().find(|m| Some(i(m, "id")) == self.f_med) {
                            if self.edit_id.is_none() || self.f_price.trim().is_empty() { self.f_price = format!("{}", f(m, "price")); }
                        }
                    }
                    ui.label(RichText::new("Jumlah").color(pal.muted));
                    ui.add(te(&mut self.f_qty).desired_width(70.0));
                    ui.label(RichText::new("Harga satuan").color(pal.muted));
                    ui.add(te(&mut self.f_price).desired_width(90.0));
                    ui.label(RichText::new("Kode transaksi").color(pal.muted));
                    ui.add(te(&mut self.f_txn).hint_text("opsional").desired_width(120.0));
                });
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Simpan")).clicked() {
                        let date = match parse_date_input(&self.f_date) { Some(d) => d, None => { cx.toast("Tanggal harus berformat YYYY-MM-DD.", true); String::new() } };
                        let qty: Result<i64, _> = self.f_qty.trim().parse();
                        let price: Result<f64, _> = self.f_price.trim().replace(',', ".").parse();
                        if !date.is_empty() {
                            match (self.f_med, qty, price) {
                                (Some(mid), Ok(q), Ok(p)) if q > 0 && p >= 0.0 => {
                                    let mut body = json!({"sale_date": date, "medicine_id": mid, "quantity": q, "unit_price": p});
                                    if !self.f_txn.trim().is_empty() { body["transaction_code"] = json!(self.f_txn.trim()); }
                                    if self.edit_id.is_none() && self.f_txn.trim().is_empty() { body["transaction_code"] = json!(""); }
                                    let api = cx.api.clone();
                                    let path = match self.edit_id { Some(id) => format!("/sales/{id}"), None => "/sales".into() };
                                    let method = if self.edit_id.is_some() { "PUT" } else { "POST" };
                                    self.pending = Pending::Save;
                                    self.rx = Some(spawn(cx.egui_ctx, move || api.request(method, &path, Some(&body), 60)));
                                }
                                _ => cx.toast("Periksa jumlah (bilangan bulat > 0) dan harga (>= 0).", true),
                            }
                        }
                    }
                    if ui.add(btn("Batal")).clicked() { self.show_form = false; self.edit_id = None; }
                    muted(ui, pal, "Total dihitung otomatis oleh server (jumlah × harga).");
                });
            });
            ui.add_space(8.0);
        }

        card(ui, pal, |ui| {
            if self.items.is_empty() {
                empty_state(ui, pal, "Belum ada data penjualan. Tambahkan transaksi atau impor data penjualan.");
            } else {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    egui::Grid::new("sales_grid").num_columns(9).striped(true).spacing([10.0, 5.0]).show(ui, |ui| {
                        for h in ["Tanggal", "Kode", "Obat", "Jumlah", "Harga", "Total", "Sumber", "Kode Transaksi", "Aksi"] { ui.label(RichText::new(h).strong().color(pal.muted).size(12.0)); }
                        ui.end_row();
                        let rows = self.items.clone();
                        for row in &rows {
                            ui.label(fmt_date(s(row, "sale_date")));
                            ui.label(s(row, "medicine_code"));
                            ui.label(s(row, "medicine_name"));
                            ui.label(format!("{} {}", fmt_int(i(row, "quantity")), s(row, "unit")));
                            ui.label(fmt_rupiah(f(row, "unit_price")));
                            ui.label(RichText::new(fmt_rupiah(f(row, "total_price"))).strong().color(pal.text));
                            let src = s(row, "source");
                            badge(ui, pal, if src.is_empty() { "manual" } else { src }, if src == "import" { "info" } else { "neutral" });
                            ui.label(s(row, "transaction_code"));
                            ui.horizontal(|ui| {
                                if cx.is_admin {
                                    if ui.add(small_btn("Ubah")).clicked() { self.open_form(Some(row)); }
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
                    ui.label(RichText::new(format!("Halaman {} dari {}", self.page, self.pages)).color(pal.text_soft));
                    if ui.add_enabled(self.page < self.pages, small_btn("Berikutnya »")).clicked() { self.page += 1; self.load(cx); }
                });
            }
        });

        if let Some(id) = self.confirm_delete {
            let mut close = false;
            let mut confirmed = false;
            egui::Window::new("Hapus transaksi").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(cx.egui_ctx, |ui| {
                ui.label("Hapus transaksi penjualan ini? Tindakan ini tidak dapat dibatalkan.");
                ui.horizontal(|ui| {
                    if ui.add(primary_btn(pal, "Hapus")).clicked() { confirmed = true; }
                    if ui.add(btn("Batal")).clicked() { close = true; }
                });
            });
            if confirmed {
                let api = cx.api.clone();
                self.pending = Pending::Delete;
                self.rx = Some(spawn(cx.egui_ctx, move || api.delete(&format!("/sales/{id}"))));
                self.confirm_delete = None;
            } else if close {
                self.confirm_delete = None;
            }
        }
    }
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}
