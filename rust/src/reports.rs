//! Reports: summary and export (PDF/XLSX/CSV).
use crate::api::inventory_rows;
use crate::dashboard::latest_runs_by_medicine;
use crate::export::*;
use crate::ml::model_label;
use crate::procurement::status_label as procurement_status_label;
use crate::util::*;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;

pub const REPORT_TYPES: [(&str, &str); 6] = [
    ("sales", "Laporan Penjualan"),
    ("demand", "Laporan Permintaan Obat"),
    ("prediction", "Laporan Prediksi"),
    ("model_evaluation", "Laporan Evaluasi Model"),
    ("stock", "Laporan Stok"),
    ("procurement", "Laporan Rekomendasi Pengadaan"),
];

fn default_range(conn: &Connection) -> (chrono::NaiveDate, chrono::NaiveDate) {
    let bounds: (Option<String>, Option<String>) = conn.query_row("SELECT MIN(sale_date), MAX(sale_date) FROM sales", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((None, None));
    match (bounds.0.as_deref().and_then(parse_date), bounds.1.as_deref().and_then(parse_date)) {
        (Some(a), Some(b)) => (a, b),
        _ => { let t = today(); (t - Duration::days(30), t) }
    }
}

fn format_rupiah(v: f64) -> String {
    let s = format!("{v:.0}");
    let neg = s.starts_with('-');
    let digits = s.trim_start_matches('-');
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    if neg { format!("Rp -{out}") } else { format!("Rp {out}") }
}

fn fmt_dot_i(v: i64) -> String {
    let s = v.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    if v < 0 { format!("-{out}") } else { out }
}

fn fmt_dot_f(v: f64, decimals: usize) -> String {
    let s = format!("{:.*}", decimals, v);
    let (int_part, frac) = match s.split_once('.') { Some((a, b)) => (a.to_string(), Some(b.to_string())), None => (s, None) };
    let (sign, digits) = if let Some(r) = int_part.strip_prefix('-') { ("-", r.to_string()) } else { ("", int_part) };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    match frac { Some(f) => format!("{sign}{out},{f}"), None => format!("{sign}{out}") }
}

fn title_case(s: &str) -> String {
    s.split(' ').map(|w| {
        let mut cs = w.chars();
        match cs.next() { Some(c) => c.to_uppercase().collect::<String>() + cs.as_str(), None => String::new() }
    }).collect::<Vec<_>>().join(" ")
}

fn num_or(v: Option<f64>, or: Value) -> Value { v.map(|x| json!(x)).unwrap_or(or) }

pub fn build_report(conn: &Connection, report_type: &str, start_in: Option<chrono::NaiveDate>, end_in: Option<chrono::NaiveDate>, user_name: &str) -> Result<Value, String> {
    let (_, title) = REPORT_TYPES.iter().find(|(k, _)| *k == report_type).cloned().ok_or_else(|| "Jenis laporan tidak dikenal.".to_string())?;
    let (default_start, default_end) = default_range(conn);
    let start = start_in.unwrap_or(default_start);
    let end = end_in.unwrap_or(default_end);
    if start > end { return Err("Tanggal awal tidak boleh melebihi tanggal akhir.".into()); }
    let meta = json!({
        "Periode": format!("{} - {}", start.format("%d %b %Y"), end.format("%d %b %Y")),
        "Label data": DATA_LABEL,
        "Dibuat oleh": user_name,
    });
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut summary: Vec<(String, Value)> = Vec::new();
    let mut chart: Vec<(String, f64)> = Vec::new();
    let mut notes = String::new();
    let s_date = start.format("%Y-%m-%d").to_string();
    let e_date = end.format("%Y-%m-%d").to_string();

    match report_type {
        "sales" => {
            let mut stmt = conn.prepare(
                "SELECT m.name, COALESCE(m.unit,'Strip'), SUM(s.quantity), SUM(s.total_price), COUNT(s.id)
                 FROM medicines m JOIN sales s ON s.medicine_id = m.id WHERE s.sale_date BETWEEN ?1 AND ?2
                 GROUP BY m.id ORDER BY SUM(s.total_price) DESC",
            ).map_err(|e| e.to_string())?;
            let data: Vec<(String, String, f64, f64, i64)> = stmt.query_map(params![s_date, e_date], |r| Ok((
                r.get(0)?, r.get(1)?, r.get::<_, Option<f64>>(2)?.unwrap_or(0.0), r.get::<_, Option<f64>>(3)?.unwrap_or(0.0), r.get::<_, Option<i64>>(4)?.unwrap_or(0),
            ))).map_err(|e| e.to_string())?.flatten().collect();
            let total_qty: f64 = data.iter().map(|d| d.2).sum();
            let total_revenue: f64 = data.iter().map(|d| d.3).sum();
            let transactions: i64 = data.iter().map(|d| d.4).sum();
            summary = vec![
                ("Estimasi nilai permintaan".into(), json!(format_rupiah(total_revenue))),
                ("Total kuantitas".into(), json!(format!("{} unit", fmt_dot_i(total_qty as i64)))),
                ("Baris data mingguan".into(), json!(fmt_dot_i(transactions))),
                ("Jumlah obat".into(), json!(format!("{} jenis", data.len()))),
                ("Rata-rata per baris".into(), json!(if transactions > 0 { format_rupiah(total_revenue / transactions as f64) } else { "-".into() })),
            ];
            columns = ["Nama Obat", "Satuan", "Kuantitas", "Estimasi Nilai", "Baris Data"].iter().map(|s| s.to_string()).collect();
            rows = data.iter().map(|(name, unit, qty, rev, count)| vec![
                json!(name), json!(unit), json!(*qty as i64), json!(format_rupiah(*rev)), json!(count),
            ]).collect();
            chart = data.iter().take(7).map(|d| (d.0.clone(), d.3)).collect();
            notes = format!("Laporan disusun dari data permintaan yang tercatat pada database. {DATA_SOURCE_NOTE}");
        }
        "demand" => {
            let mut stmt = conn.prepare(
                "SELECT m.name, SUM(s.quantity), COUNT(DISTINCT strftime('%Y-%W', s.sale_date))
                 FROM medicines m JOIN sales s ON s.medicine_id = m.id WHERE s.sale_date BETWEEN ?1 AND ?2
                 GROUP BY m.id ORDER BY SUM(s.quantity) DESC",
            ).map_err(|e| e.to_string())?;
            let data: Vec<(String, f64, i64)> = stmt.query_map(params![s_date, e_date], |r| Ok((
                r.get(0)?, r.get::<_, Option<f64>>(1)?.unwrap_or(0.0), r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))).map_err(|e| e.to_string())?.flatten().collect();
            let total: f64 = data.iter().map(|d| d.1).sum();
            let weeks = ((end - start).num_days() + 1) as f64 / 7.0;
            let weeks_max = weeks.max(1.0);
            summary = vec![
                ("Total permintaan".into(), json!(format!("{} unit", fmt_dot_i(total as i64)))),
                ("Rata-rata per pekan".into(), json!(format!("{} unit", fmt_dot_f(total / weeks_max, 0)))),
                ("Jumlah obat".into(), json!(format!("{} jenis", data.len()))),
                ("Rentang".into(), json!(format!("{} - {}", start.format("%d %b %Y"), end.format("%d %b %Y")))),
            ];
            columns = ["Nama Obat", "Total Permintaan", "Rata-rata per Pekan", "Pekan Aktif"].iter().map(|s| s.to_string()).collect();
            rows = data.iter().map(|(name, qty, active)| vec![
                json!(name), json!(*qty as i64), json!(py_round(*qty / weeks_max, 1)), json!(active),
            ]).collect();
            chart = data.iter().take(7).map(|d| (d.0.clone(), d.1)).collect();
            notes = format!("{DATA_SOURCE_NOTE} Nilai rupiah dihitung dari harga jual terakhir pada master obat.");
        }
        "prediction" => {
            let latest = latest_runs_by_medicine(conn);
            let mut evaluations: HashMap<(i64, String), (Option<f64>, Option<f64>, Option<f64>, Option<f64>)> = HashMap::new();
            if let Ok(mut stmt) = conn.prepare("SELECT medicine_id, model_name, mae, rmse, wape, mape FROM model_evaluations") {
                if let Ok(rs) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<f64>>(2)?, r.get::<_, Option<f64>>(3)?, r.get::<_, Option<f64>>(4)?, r.get::<_, Option<f64>>(5)?))) {
                    for (mid, model, mae, rmse, wape, mape) in rs.flatten() { evaluations.insert((mid, model), (mae, rmse, wape, mape)); }
                }
            }
            let meds: Vec<(i64, String)> = conn.prepare("SELECT id, name FROM medicines WHERE COALESCE(is_active,1) = 1 ORDER BY name").ok()
                .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).ok().map(|it| it.flatten().collect())).unwrap_or_default();
            let mut total_forecast = 0.0;
            let mut model_counts: HashMap<String, i64> = HashMap::new();
            let mut wapes: Vec<f64> = Vec::new();
            for (mid, name) in &meds {
                let run = match latest.iter().find(|r| r.medicine_id == *mid) { Some(r) => r, None => continue };
                let forecast: f64 = conn.query_row("SELECT COALESCE(SUM(predicted_value),0) FROM prediction_results WHERE run_id = ?1 AND kind = 'forecast' AND week_number <= 4", params![run.id], |r| r.get(0)).unwrap_or(0.0);
                total_forecast += forecast;
                *model_counts.entry(run.model_name.clone()).or_insert(0) += 1;
                let ev = evaluations.get(&(*mid, run.model_name.clone()));
                if let Some(e) = ev { if let Some(w) = e.2 { wapes.push(w); } }
                rows.push(vec![
                    json!(name), json!(model_label(&run.model_name)), json!(round0(forecast)),
                    num_or(ev.and_then(|e| e.0), json!("-")), num_or(ev.and_then(|e| e.1), json!("-")),
                    num_or(ev.and_then(|e| e.2), json!("-")), num_or(ev.and_then(|e| e.3), json!("-")),
                ]);
            }
            let mut counts: Vec<(String, i64)> = model_counts.into_iter().collect();
            counts.sort_by(|a, b| b.1.cmp(&a.1));
            let selected_models = if counts.is_empty() { "-".to_string() } else {
                counts.iter().map(|(n, c)| format!("{} ({})", model_label(n), c)).collect::<Vec<_>>().join(", ")
            };
            summary = vec![
                ("Total prakiraan 4 pekan".into(), json!(format!("{} unit", fmt_dot_f(total_forecast, 0)))),
                ("Obat diprediksi".into(), json!(format!("{} jenis", rows.len()))),
                ("Rata-rata WAPE".into(), json!(if wapes.is_empty() { "-".into() } else { format!("{:.2}%", wapes.iter().sum::<f64>() / wapes.len() as f64) })),
                ("Model terpilih".into(), json!(format!("Otomatis per obat · {selected_models}"))),
            ];
            columns = ["Nama Obat", "Model", "Prakiraan 4 Pekan", "MAE", "RMSE", "WAPE (%)", "MAPE (%)"].iter().map(|s| s.to_string()).collect();
            chart = rows.iter().take(7).map(|r| (r[0].as_str().unwrap_or("").to_string(), r[2].as_f64().unwrap_or(0.0))).collect();
            notes = "Prakiraan merupakan estimasi model, bukan kepastian. WAPE dipakai sebagai ukuran kesalahan utama karena lebih stabil saat permintaan mingguan rendah. MAPE dihitung pada data uji kronologis; nilai aktual nol tidak diikutkan dalam perhitungan persentase.".into();
        }
        "model_evaluation" => {
            let mut stmt = conn.prepare(
                "SELECT m.name, e.model_name, e.mae, e.rmse, e.wape, e.mape, e.test_size FROM model_evaluations e JOIN medicines m ON m.id = e.medicine_id ORDER BY m.name, e.model_name",
            ).map_err(|e| e.to_string())?;
            let data: Vec<(String, String, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<i64>)> = stmt.query_map([], |r| Ok((
                r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
            ))).map_err(|e| e.to_string())?.flatten().collect();
            let mut avg_stmt = conn.prepare("SELECT model_name, AVG(mae), AVG(rmse), AVG(wape), AVG(mape) FROM model_evaluations GROUP BY model_name").map_err(|e| e.to_string())?;
            let averages: Vec<(String, Option<f64>, Option<f64>, Option<f64>, Option<f64>)> = avg_stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(|e| e.to_string())?.flatten().collect();
            for (name, mae, rmse, wape, mape) in &averages {
                summary.push((model_label(name).to_string(), json!(format!(
                    "MAE {:.2} | RMSE {:.2} | WAPE {:.2}% | MAPE {:.2}%",
                    mae.unwrap_or(0.0), rmse.unwrap_or(0.0), wape.unwrap_or(0.0), mape.unwrap_or(0.0)
                ))));
            }
            summary.push(("Catatan".into(), json!("Data uji dipisahkan kronologis; tidak ada pengacakan.")));
            columns = ["Nama Obat", "Model", "MAE", "RMSE", "WAPE (%)", "MAPE (%)", "Data Uji"].iter().map(|s| s.to_string()).collect();
            rows = data.iter().map(|(name, model, mae, rmse, wape, mape, test_size)| vec![
                json!(name), json!(model_label(model)), num_or(*mae, Value::Null), num_or(*rmse, Value::Null),
                num_or(*wape, Value::Null), num_or(*mape, Value::Null), test_size.map(|v| json!(v)).unwrap_or(Value::Null),
            ]).collect();
            chart = averages.iter().map(|(name, _, _, wape, _)| (model_label(name).chars().take(16).collect::<String>(), wape.unwrap_or(0.0))).collect();
            notes = "WAPE lebih rendah menunjukkan total kesalahan lebih kecil dibanding total permintaan. MAPE dilaporkan sebagai pembanding; pekan dengan nilai aktual nol tidak diikutkan.".into();
        }
        "stock" => {
            let rows_data = inventory_rows(conn);
            let total_phys: i64 = rows_data.iter().map(|r| r["physical_stock"].as_i64().unwrap_or(0)).sum();
            let count_status = |s: &str| rows_data.iter().filter(|r| r["status"].as_str() == Some(s)).count();
            summary = vec![
                ("Jumlah obat".into(), json!(format!("{} jenis", rows_data.len()))),
                ("Total stok fisik".into(), json!(format!("{} unit", fmt_dot_i(total_phys)))),
                ("Stok aman".into(), json!(format!("{} obat", count_status("aman")))),
                ("Perlu perhatian".into(), json!(format!("{} obat", count_status("perlu_perhatian")))),
                ("Kritis".into(), json!(format!("{} obat", count_status("kritis")))),
            ];
            columns = ["Kode", "Nama Obat", "Stok Sistem", "Stok Fisik", "Selisih", "Minimum", "Status", "Tanggal Opname"].iter().map(|s| s.to_string()).collect();
            rows = rows_data.iter().map(|r| vec![
                r["code"].clone(), r["name"].clone(), r["system_stock"].clone(), r["physical_stock"].clone(),
                r["difference"].clone(), r["min_stock"].clone(),
                json!(title_case(&r["status"].as_str().unwrap_or("").replace('_', " "))),
                r.get("last_opname_date").cloned().filter(|v| !v.is_null()).unwrap_or_else(|| json!("-")),
            ]).collect();
            chart = rows_data.iter().take(7).map(|r| (r["name"].as_str().unwrap_or("").to_string(), r["physical_stock"].as_f64().unwrap_or(0.0))).collect();
            notes = "Stok bersumber dari stock opname terakhir. Tanggal opname ditampilkan agar posisi stok tidak dibaca sebagai kondisi harian terkini.".into();
        }
        "procurement" => {
            let rec: Option<(i64, String, String, i64, f64)> = conn.query_row(
                "SELECT id, code, COALESCE(status,'draft'), COALESCE(period_weeks,4), COALESCE(total_estimated_cost,0) FROM procurement_recommendations ORDER BY created_at DESC LIMIT 1",
                [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            ).optional().map_err(|e| e.to_string())?;
            match rec {
                None => {
                    summary = vec![("Status".into(), json!("Belum ada rekomendasi pengadaan"))];
                    columns = ["Nama Obat", "Stok", "Prediksi", "Saran", "Final", "Urgensi"].iter().map(|s| s.to_string()).collect();
                    notes = "Buat rekomendasi terlebih dahulu melalui menu Rekomendasi Pengadaan.".into();
                }
                Some((id, code, status, period, total_cost)) => {
                    let mut stmt = conn.prepare(
                        "SELECT COALESCE(m.name,'-'), COALESCE(i.current_stock,0), COALESCE(i.predicted_demand,0), COALESCE(i.safety_stock,0),
                                COALESCE(i.recommended_qty,0), COALESCE(i.final_qty,0), COALESCE(i.urgency,'rendah'), COALESCE(i.unit_price,0),
                                COALESCE(i.received_qty,0), i.medicine_id FROM procurement_items i LEFT JOIN medicines m ON m.id = i.medicine_id WHERE i.recommendation_id = ?1 ORDER BY i.id",
                    ).map_err(|e| e.to_string())?;
                    let items: Vec<(String, i64, f64, i64, i64, i64, String, f64, i64, Option<i64>)> = stmt.query_map(params![id], |r| Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?,
                    ))).map_err(|e| e.to_string())?.flatten().collect();
                    let missing_costs = items.iter().filter(|i| i.7 <= 0.0).count();
                    summary = vec![
                        ("Kode rekomendasi".into(), json!(code)),
                        ("Status".into(), json!(procurement_status_label(&status))),
                        ("Periode".into(), json!(format!("{period} pekan"))),
                        ("Jumlah item".into(), json!(format!("{} obat", items.len()))),
                        (if missing_costs > 0 { "Perkiraan parsial".into() } else { "Total perkiraan".into() }, json!(format_rupiah(total_cost))),
                        ("Barang diterima".into(), json!(format!("{} dari {} unit", items.iter().map(|i| i.8).sum::<i64>(), items.iter().map(|i| i.5).sum::<i64>()))),
                    ];
                    columns = ["Nama Obat", "Stok Saat Ini", "Prediksi Kebutuhan", "Stok Pengaman", "Rekomendasi", "Jumlah Final", "Urgensi"].iter().map(|s| s.to_string()).collect();
                    rows = items.iter().map(|(name, current, predicted, safety, rec_qty, final_qty, urg, _price, _received, _mid)| vec![
                        json!(name), json!(current), json!(round0(*predicted)), json!(safety), json!(rec_qty), json!(final_qty), json!(title_case(urg)),
                    ]).collect();
                    chart = items.iter().take(7).map(|i| (i.0.clone(), i.5 as f64)).collect();
                    notes = "Rekomendasi dihitung dari prakiraan permintaan, stok fisik, stok pengaman, dan lead time. Angka adalah usulan yang perlu ditinjau manajemen.".to_string();
                    if missing_costs > 0 { notes.push_str(&format!(" Biaya belum mencakup {missing_costs} obat tanpa harga beli.")); }
                }
            }
        }
        _ => {}
    }
    let generated: DateTime<Utc> = Utc::now();
    Ok(json!({
        "type": report_type, "title": title, "meta": meta,
        "summary": summary.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "columns": columns, "rows": rows,
        "chart": chart.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "notes": notes, "start": s_date, "end": e_date,
        "generated_at": generated.format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string(),
    }))
}

fn summary_to_pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array().map(|a| a.iter().filter_map(|item| {
        let arr = item.as_array()?;
        let k = arr.first()?.as_str()?.to_string();
        let val = match arr.get(1)? { Value::String(s) => s.clone(), Value::Null => "-".into(), other => other.to_string() };
        Some((k, val))
    }).collect()).unwrap_or_default()
}

pub async fn types(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    Ok(Json(json!(REPORT_TYPES.iter().map(|(v, l)| json!({"value": v, "label": l})).collect::<Vec<_>>())))
}

pub async fn range(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let (s, e) = default_range(&conn);
    Ok(Json(json!({"start": s.format("%Y-%m-%d").to_string(), "end": e.format("%Y-%m-%d").to_string()})))
}

fn parse_q_date(q: &HashMap<String, String>, key: &str) -> Option<Option<chrono::NaiveDate>> {
    match q.get(key) {
        None => Some(None),
        Some(s) if s.is_empty() => Some(None),
        Some(s) => parse_date(s).map(Some),
    }
}

pub async fn summary(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let rtype = q.get("type").cloned().unwrap_or_else(|| "sales".into());
    let start = parse_q_date(&q, "start").ok_or_else(|| bad("Tanggal awal tidak valid."))?;
    let end = parse_q_date(&q, "end").ok_or_else(|| bad("Tanggal akhir tidak valid."))?;
    let report = build_report(&conn, &rtype, start, end, &user.full_name).map_err(bad)?;
    Ok(Json(report))
}

pub async fn export(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let rtype = q.get("type").cloned().unwrap_or_else(|| "sales".into());
    let fmt = q.get("fmt").cloned().unwrap_or_else(|| "pdf".into());
    let start_raw = q.get("start").cloned();
    let end_raw = q.get("end").cloned();
    let start = parse_q_date(&q, "start").ok_or_else(|| bad("Tanggal awal tidak valid."))?;
    let end = parse_q_date(&q, "end").ok_or_else(|| bad("Tanggal akhir tidak valid."))?;
    let report = build_report(&conn, &rtype, start, end, &user.full_name).map_err(bad)?;
    let title = report["title"].as_str().unwrap_or("").to_string();
    let columns: Vec<String> = report["columns"].as_array().cloned().unwrap_or_default().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let data_rows: Vec<Vec<Value>> = report["rows"].as_array().cloned().unwrap_or_default().iter().map(|r| r.as_array().cloned().unwrap_or_default()).collect();
    let meta: Vec<(String, String)> = report["meta"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
    let raw_name = format!("{}_{}_{}", title.replace(' ', "_"), start_raw.unwrap_or_default(), end_raw.unwrap_or_default());
    let filename = raw_name.trim_matches('_').to_string();
    if fmt == "xlsx" { return Ok(xlsx_response(&title, &meta, &columns, &data_rows, &filename)); }
    if fmt == "csv" { return Ok(csv_response(&columns, &data_rows, &filename)); }
    if fmt != "pdf" { return Err(bad("Format ekspor harus pdf, xlsx, atau csv.")); }
    let max_rows = 80usize;
    let mut rows: Vec<Vec<Value>> = data_rows.iter().take(max_rows).cloned().collect();
    let mut note = report["notes"].as_str().unwrap_or("").to_string();
    if data_rows.len() > max_rows {
        note.push_str(&format!(" Tabel menampilkan {max_rows} dari {} baris; ekspor Excel memuat seluruh data.", data_rows.len()));
    }
    let summary_pairs = summary_to_pairs(&report["summary"]);
    let _ = &mut rows;
    Ok(pdf_response(&title, &meta, &summary_pairs, &columns, &rows, &filename, Some(&note)))
}
