//! Dashboard overview aggregation.
use crate::api::inventory_rows;
use crate::util::*;
use axum::extract::State;
use chrono::{Duration, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct LatestRun {
    pub id: i64,
    pub medicine_id: i64,
    pub model_name: String,
    pub start_date: NaiveDate,
}

pub fn latest_runs_by_medicine(conn: &Connection) -> Vec<LatestRun> {
    let mut stmt = match conn.prepare(
        "SELECT id, medicine_id, model_name, start_date FROM prediction_runs WHERE status = 'completed' ORDER BY created_at DESC, id DESC",
    ) { Ok(s) => s, Err(_) => return vec![] };
    let rows: Vec<LatestRun> = stmt
        .query_map([], |r| {
            let sd: String = r.get(3)?;
            Ok(LatestRun {
                id: r.get(0)?,
                medicine_id: r.get(1)?,
                model_name: r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "random_forest".into()),
                start_date: parse_date(&sd).unwrap_or_else(|| NaiveDate::from_ymd_opt(2026, 1, 5).unwrap()),
            })
        })
        .ok()
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    let mut seen = HashSet::new();
    rows.into_iter().filter(|r| seen.insert(r.medicine_id)).collect()
}

fn period_totals(conn: &Connection, start: NaiveDate, end: NaiveDate) -> (f64, i64) {
    conn.query_row(
        "SELECT COALESCE(SUM(total_price),0), COALESCE(SUM(quantity),0) FROM sales WHERE sale_date BETWEEN ?1 AND ?2",
        params![start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string()],
        |r| Ok((r.get::<_, f64>(0)?, r.get::<_, i64>(1)?)),
    )
    .unwrap_or((0.0, 0))
}

fn delta(current: f64, previous: f64) -> Value {
    if previous <= 0.0 {
        Value::Null
    } else {
        json!(py_round((current - previous) / previous * 100.0, 1))
    }
}

fn weekly_sales(conn: &Connection, start: NaiveDate, end: NaiveDate, medicine_id: Option<i64>) -> BTreeMap<NaiveDate, i64> {
    let first = monday(start);
    let mut values: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    let mut k = first;
    while k <= end {
        values.insert(k, 0);
        k += Duration::days(7);
    }
    let sql = format!(
        "SELECT sale_date, SUM(quantity) FROM sales WHERE sale_date BETWEEN ?1 AND ?2 {} GROUP BY sale_date",
        if medicine_id.is_some() { "AND medicine_id = ?3" } else { "" }
    );
    let mut stmt = match conn.prepare(&sql) { Ok(s) => s, Err(_) => return values };
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<(String, f64)> { Ok((r.get(0)?, r.get(1)?)) };
    let rows: Vec<(String, f64)> = if let Some(mid) = medicine_id {
        stmt.query_map(params![start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string(), mid], mapper)
    } else {
        stmt.query_map(params![start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string()], mapper)
    }
    .map(|it| it.flatten().collect())
    .unwrap_or_default();
    for (day, qty) in rows {
        if let Some(d) = parse_date(&day) {
            let wk = monday(d);
            if let Some(v) = values.get_mut(&wk) {
                *v += qty as i64;
            }
        }
    }
    values
}

fn forecast_summary(conn: &Connection, runs: &[&LatestRun]) -> Value {
    if runs.is_empty() {
        return json!({"weeks": [], "total": null, "horizon": 0, "insight_level": "warning",
            "insight": "Belum ada prakiraan. Jalankan analisis pada menu Prediksi Permintaan."});
    }
    let starts: HashSet<NaiveDate> = runs.iter().map(|r| r.start_date).collect();
    if starts.len() != 1 {
        return json!({"weeks": [], "total": null, "horizon": 0, "insight_level": "warning",
            "insight": "Periode prakiraan berbeda antarobat. Latih ulang model untuk periode yang sama."});
    }
    let first = *starts.iter().next().unwrap();
    let mut by_date: Vec<HashMap<NaiveDate, f64>> = Vec::new();
    for run in runs {
        let mut m = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT target_date, predicted_value FROM prediction_results WHERE run_id = ?1 AND kind = 'forecast'") {
            if let Ok(rows) = stmt.query_map(params![run.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))) {
                for (d, v) in rows.flatten() {
                    if let Some(dd) = parse_date(&d) { m.insert(dd, v); }
                }
            }
        }
        by_date.push(m);
    }
    let mut rows: Vec<Value> = Vec::new();
    for i in 0..4 {
        let day = first + Duration::weeks(i);
        if !by_date.iter().all(|s| s.contains_key(&day)) {
            break;
        }
        let value: f64 = by_date.iter().map(|s| s[&day]).sum();
        rows.push(json!({"label": format!("Minggu {}", i + 1), "date": day.format("%Y-%m-%d").to_string(), "value": round0(value)}));
    }
    if rows.is_empty() {
        return json!({"weeks": [], "total": null, "horizon": 0, "insight_level": "warning",
            "insight": "Prakiraan belum lengkap untuk pekan pertama."});
    }
    let first_val = rows[0]["value"].as_f64().unwrap_or(0.0);
    let last_val = rows[rows.len() - 1]["value"].as_f64().unwrap_or(0.0);
    let difference = last_val - first_val;
    let insight = if rows.len() < 4 {
        format!("Hanya {} pekan yang tersedia untuk semua model terpilih.", rows.len())
    } else if difference != 0.0 {
        let direction = if difference > 0.0 { "naik" } else { "turun" };
        format!("Prakiraan pekan keempat {} {} unit dari pekan pertama.", direction, fmt_thousands(difference.abs()))
    } else {
        "Prakiraan pekan pertama dan keempat sama.".to_string()
    };
    let total: f64 = rows.iter().map(|r| r["value"].as_f64().unwrap_or(0.0)).sum();
    json!({
        "weeks": rows, "horizon": rows.len().min(4), "total": total,
        "start": first.format("%Y-%m-%d").to_string(),
        "end": (first + Duration::days(7 * 4 - 1)).format("%Y-%m-%d").to_string(),
        "medicine_count": runs.len(), "insight": insight, "insight_level": "info",
    })
}

pub fn fmt_thousands(v: f64) -> String {
    let s = format!("{v:.0}");
    let neg = s.starts_with('-');
    let digits = s.trim_start_matches('-');
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    if neg { format!("-{out}") } else { out }
}

pub fn dashboard_overview(
    conn: &Connection,
    weeks_in: i64,
    start_in: Option<NaiveDate>,
    end_in: Option<NaiveDate>,
) -> ApiResult<Value> {
    let weeks = weeks_in.clamp(1, 52);
    let max_date: Option<String> = conn.query_row("SELECT MAX(sale_date) FROM sales", [], |r| r.get(0)).unwrap_or(None);
    let max_date = max_date.as_deref().and_then(parse_date);
    let end = end_in.or(max_date).unwrap_or_else(today);
    let start = start_in.unwrap_or_else(|| end - Duration::days(weeks * 7 - 1));
    if start > end {
        return Err(unprocessable("Rentang tanggal ringkasan tidak valid."));
    }
    let period_days = (end - start).num_days() + 1;
    let prev_end = start - Duration::days(1);
    let prev_start = prev_end - Duration::days(period_days - 1);
    let (revenue, demand) = period_totals(conn, start, end);
    let (prev_revenue, prev_demand) = period_totals(conn, prev_start, prev_end);
    let priority_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM medicines WHERE is_priority = 1 AND COALESCE(is_active,1) = 1", [], |r| r.get(0))
        .unwrap_or(0);
    let active_ids: HashSet<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM medicines WHERE COALESCE(is_active,1) = 1").unwrap();
        let v: Vec<i64> = stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect();
        v.into_iter().collect()
    };
    let all_latest = latest_runs_by_medicine(conn);
    let latest_runs: Vec<&LatestRun> = all_latest.iter().filter(|r| active_ids.contains(&r.medicine_id)).collect();

    let mut evaluations: Vec<(Option<f64>, f64, bool)> = Vec::new();
    for run in &latest_runs {
        let row = conn
            .query_row(
                "SELECT e.mape, e.wape, m.is_priority FROM model_evaluations e JOIN medicines m ON m.id = e.medicine_id
                 WHERE e.medicine_id = ?1 AND e.model_name = ?2 AND e.wape IS NOT NULL LIMIT 1",
                params![run.medicine_id, run.model_name],
                |r| Ok((r.get::<_, Option<f64>>(0)?, r.get::<_, f64>(1)?, r.get::<_, Option<bool>>(2)?.unwrap_or(false))),
            )
            .optional()
            .unwrap_or(None);
        if let Some(v) = row { evaluations.push(v); }
    }
    let priority_wapes: Vec<f64> = evaluations.iter().filter(|e| e.2).map(|e| e.1).collect();
    let all_wapes: Vec<f64> = evaluations.iter().map(|e| e.1).collect();
    let wape_values = if !priority_wapes.is_empty() { priority_wapes.clone() } else { all_wapes };
    let wape = if wape_values.is_empty() { None } else { Some(py_round(wape_values.iter().sum::<f64>() / wape_values.len() as f64, 2)) };
    let priority_mapes: Vec<f64> = evaluations.iter().filter(|e| e.2).filter_map(|e| e.0).collect();
    let all_mapes: Vec<f64> = evaluations.iter().filter_map(|e| e.0).collect();
    let mape_values = if !priority_mapes.is_empty() { priority_mapes.clone() } else { all_mapes };
    let mape = if mape_values.is_empty() { None } else { Some(py_round(mape_values.iter().sum::<f64>() / mape_values.len() as f64, 2)) };

    let weekly = weekly_sales(conn, start, end, None);
    let partial: HashSet<NaiveDate> = weekly.keys().cloned().filter(|d| *d < start || (end - *d).num_days() < 6).collect();
    let mut backtests: Vec<HashMap<NaiveDate, f64>> = Vec::new();
    for run in &latest_runs {
        let mut m = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT target_date, predicted_value FROM prediction_results WHERE run_id = ?1 AND kind = 'backtest'") {
            if let Ok(rows) = stmt.query_map(params![run.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))) {
                for (d, v) in rows.flatten() {
                    if let Some(dd) = parse_date(&d) { m.insert(dd, v); }
                }
            }
        }
        backtests.push(m);
    }
    let labels: Vec<String> = weekly.keys().map(|d| {
        let base = if *d < start { start } else { *d };
        format!("{}{}", base.format("%d %b"), if partial.contains(d) { "*" } else { "" })
    }).collect();
    let week_list: Vec<String> = weekly.keys().map(|d| d.format("%Y-%m-%d").to_string()).collect();
    let actual: Vec<i64> = weekly.values().cloned().collect();
    let predicted: Vec<Value> = weekly.keys().map(|d| {
        if !partial.contains(d) && backtests.iter().any(|s| s.contains_key(d)) {
            let sum: f64 = backtests.iter().filter_map(|s| s.get(d)).sum();
            json!(round0(sum))
        } else {
            Value::Null
        }
    }).collect();
    let trend = json!({"labels": labels, "weeks": week_list, "actual": actual, "predicted": predicted});
    let mut summary = forecast_summary(conn, &latest_runs);
    summary["active_count"] = json!(active_ids.len());

    // Top medicines
    let mut stmt = conn
        .prepare(
            "SELECT m.id, m.name, m.unit, SUM(s.quantity) AS sold FROM medicines m JOIN sales s ON s.medicine_id = m.id
             WHERE s.sale_date BETWEEN ?1 AND ?2 GROUP BY m.id ORDER BY SUM(s.quantity) DESC LIMIT 5",
        )
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    let top_rows: Vec<(i64, String, String, i64)> = stmt
        .query_map(params![start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "Strip".into()), r.get::<_, Option<f64>>(3)?.unwrap_or(0.0) as i64))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    let mut top_medicines = Vec::new();
    for (med_id, name, unit, sold) in top_rows {
        let spark: Vec<i64> = weekly_sales(conn, start, end, Some(med_id)).values().cloned().collect();
        let mut predicted_total: Value = Value::Null;
        if let Some(run) = latest_runs.iter().find(|r| r.medicine_id == med_id) {
            let mut by_week: HashMap<i64, f64> = HashMap::new();
            if let Ok(mut s2) = conn.prepare("SELECT week_number, predicted_value FROM prediction_results WHERE run_id = ?1 AND kind = 'forecast' ORDER BY week_number") {
                if let Ok(rows) = s2.query_map(params![run.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))) {
                    for (w, v) in rows.flatten() { by_week.insert(w, v); }
                }
            }
            if [1, 2, 3, 4].iter().all(|w| by_week.contains_key(w)) {
                predicted_total = json!(round0([1, 2, 3, 4].iter().map(|w| by_week[w]).sum()));
            }
        }
        top_medicines.push(json!({
            "medicine_id": med_id, "name": name, "unit": unit, "sold": sold,
            "predicted": predicted_total, "sparkline": spark,
        }));
    }

    let inventory = inventory_rows(conn);
    let mut aman = 0i64; let mut perlu = 0i64; let mut kritis = 0i64;
    for row in &inventory {
        match row["status"].as_str().unwrap_or("") {
            "aman" => aman += 1,
            "perlu_perhatian" => perlu += 1,
            "kritis" => kritis += 1,
            _ => {}
        }
    }
    let total_stock = (aman + perlu + kritis).max(1) as f64;
    let stock = json!({
        "aman": aman, "perlu_perhatian": perlu, "kritis": kritis, "total": aman + perlu + kritis,
        "percent_aman": py_round(aman as f64 / total_stock * 100.0, 1),
        "percent_perhatian": py_round(perlu as f64 / total_stock * 100.0, 1),
        "percent_kritis": py_round(kritis as f64 / total_stock * 100.0, 1),
    });

    let mut stmt = conn
        .prepare("SELECT a.id, a.activity_type, a.description, COALESCE(u.full_name,'Sistem'), a.created_at FROM activity_logs a LEFT JOIN users u ON u.id = a.user_id ORDER BY a.created_at DESC LIMIT 6")
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    let activities: Vec<Value> = stmt
        .query_map([], |r| {
            let created: String = r.get(4)?;
            Ok(json!({"id": r.get::<_, i64>(0)?, "type": r.get::<_, String>(1)?, "description": r.get::<_, String>(2)?, "user": r.get::<_, String>(3)?, "created_at": iso_from_db(&created)}))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();

    let accuracy = wape.map(|w| py_round((100.0 - w).max(0.0), 2));
    Ok(json!({
        "period": {
            "start": start.format("%Y-%m-%d").to_string(),
            "end": end.format("%Y-%m-%d").to_string(),
            "label": format!("{} - {}", start.format("%d %b"), end.format("%d %b %Y")),
            "weeks": weeks,
            "last_sale": max_date.map(|d| d.format("%Y-%m-%d").to_string()),
        },
        "kpis": {
            "revenue": py_round(revenue, 2),
            "revenue_delta": delta(revenue, prev_revenue),
            "demand": demand,
            "demand_delta": delta(demand as f64, prev_demand as f64),
            "priority_count": priority_count,
            "mape": mape,
            "wape": wape,
            "accuracy": accuracy,
            "accuracy_indikatif": accuracy,
            "priority_only": !priority_wapes.is_empty(),
            "wape_label": "Rata-rata WAPE model utama",
            "wape_medicine_count": wape_values.len(),
            "mape_label": "Rata-rata model utama",
            "mape_medicine_count": mape_values.len(),
        },
        "trend": trend,
        "prediction_summary": summary,
        "top_medicines": top_medicines,
        "stock": stock,
        "activities": activities,
        "is_demo": false,
        "data_label": DATA_LABEL,
        "data_note": "Data aktual dari transaksi penjualan harian kasir Apotek Pahala, diagregasi mingguan untuk analitik dan prediksi.",
    }))
}

pub async fn overview(
    State(st): State<Shared>,
    headers: axum::http::HeaderMap,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
) -> ApiResult<axum::Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let weeks = q.get("weeks").and_then(|v| v.parse::<i64>().ok()).unwrap_or(4);
    if !(1..=52).contains(&weeks) {
        return Err(unprocessable("weeks harus antara 1 dan 52."));
    }
    let start = q.get("start").and_then(|s| parse_date(s));
    let end = q.get("end").and_then(|s| parse_date(s));
    if q.get("start").map(|s| !s.is_empty()).unwrap_or(false) && start.is_none() {
        return Err(unprocessable("Rentang tanggal ringkasan tidak valid."));
    }
    if q.get("end").map(|s| !s.is_empty()).unwrap_or(false) && end.is_none() {
        return Err(unprocessable("Rentang tanggal ringkasan tidak valid."));
    }
    Ok(axum::Json(dashboard_overview(&conn, weeks, start, end)?))
}
